//! Host for the script interpreter. Paths from a program are never used
//! directly to open files. Only an argument supplied by the user can be read.
use super::manifest;
use qwain_core::script::{FileHost, Script, Usage, MAX_MODULE_FILES};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// Only explicit paths or named manifest members enter this snapshot. No directory traversal
// or import-directed file probing. Program input permissions remain separate.
pub(super) fn load<'a>(file: &str, options: &'a [String]) -> Result<(Script, &'a [String])> {
    let (files, options) = if let Some(root) = manifest::root(file) {
        let (name, remaining) = manifest::select(options)?;
        if remaining.first().is_some_and(|s| s == "--module") {
            return Err("manifest.closed_modules".into());
        }
        (manifest::Project::open(root)?.sources(name)?, remaining)
    } else if options.first().is_some_and(|s| s == "--module") {
        sources(file, options)?
    } else {
        let program =
            Script::parse(&super::read_source(file)?).map_err(|e| format!("{file}:{e}"))?;
        return Ok((program, options));
    };
    let snapshot: Vec<_> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let program =
        Script::parse_project(snapshot[0].0, &snapshot).map_err(|e| format!("{file}:{e}"))?;
    Ok((program, options))
}

pub(super) type Sources = Vec<(String, String)>;
pub(super) fn sources<'a>(
    file: &str,
    mut options: &'a [String],
) -> Result<(Sources, &'a [String])> {
    let mut paths = vec![file];
    while let [flag, rest @ ..] = options {
        if flag != "--module" {
            break;
        }
        let [path, rest @ ..] = rest else {
            return Err(super::USAGE.into());
        };
        if paths.len() >= MAX_MODULE_FILES {
            return Err("limit.modules".into());
        }
        paths.push(path);
        options = rest;
    }
    let entry = Path::new(file).canonicalize()?;
    let root = entry.parent().ok_or("module.root")?;
    let mut files = Vec::new();
    for path in paths {
        let full = Path::new(path)
            .canonicalize()
            .map_err(|e| format!("{path}: {e}"))?;
        let relative = full
            .strip_prefix(root)
            .map_err(|_| format!("module.outside_root {path}"))?;
        if !full.is_file()
            || !matches!(
                full.extension().and_then(|s| s.to_str()),
                Some("qw" | "qwain")
            )
        {
            return Err(format!("module.path {path}").into());
        }
        let name = relative
            .to_str()
            .ok_or("module.path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let source = super::read_source(full.to_str().ok_or("module.path")?)?;
        files.push((name, source));
    }
    Ok((files, options))
}

pub(super) fn check(source: &str, file: &str, test: bool) -> Result<bool> {
    let program = Script::parse(source).map_err(|e| format!("{file}:{e}"))?;
    if !test {
        println!("checked: {} functions", program.function_count());
        return Ok(true);
    }
    report(file, program.test().map_err(|e| format!("{file}:{e}"))?)
}

pub(super) fn typed(cmd: &str, file: &str, options: &[String]) -> Result<bool> {
    let (typed, options) = match options {
        [flag, rest @ ..] if cmd == "test" && flag == "--typed" => (true, rest),
        _ => (false, options),
    };
    let (name, options) = match options {
        [name, rest @ ..] if cmd == "ir" => (Some(name), rest),
        _ => (None, options),
    };
    let (program, options) = load(file, options)?;
    match (cmd, name, typed, options) {
        ("ir", Some(name), _, []) => {
            let plan = if name == "main" {
                program.typed_entry()
            } else {
                program.typed(name)
            }
            .map_err(|e| format!("{file}:{e}"))?;
            print!("{plan}");
            Ok(true)
        }
        ("check", _, _, []) => {
            println!("checked: {} functions", program.function_count());
            Ok(true)
        }
        ("test", _, false, []) => report(file, program.test().map_err(|e| format!("{file}:{e}"))?),
        ("test", _, true, []) => report(
            file,
            program
                .test_typed_all()
                .map_err(|e| format!("{file}:{e}"))?,
        ),
        ("test", _, true, [name]) => report(
            file,
            program
                .test_typed(name)
                .map_err(|e| format!("{file}:{e}"))?,
        ),
        _ => Err(super::USAGE.into()),
    }
}

fn report(file: &str, rows: Vec<qwain_core::script::ExampleResult>) -> Result<bool> {
    if rows.is_empty() {
        return Err("example.none".into());
    }
    let mut passed = 0;
    for row in &rows {
        if row.passed() {
            passed += 1;
            continue;
        }
        eprintln!(
            "{file}:{} example.mismatch {} expected {:?} got {:?}",
            row.line, row.function, row.expected, row.actual
        );
        if row.expected_receiver != row.actual_receiver {
            eprintln!(
                "  state expected {:?} got {:?}",
                row.expected_receiver, row.actual_receiver
            );
        }
    }
    println!("{passed}/{} examples passed", rows.len());
    Ok(passed == rows.len())
}

pub(super) fn run(file: &str, options: &[String]) -> Result<bool> {
    let use_manifest = manifest::root(file).is_some();
    let mut typed = options.first().is_some_and(|s| s == "--typed");
    let (program, mut options) = load(file, &options[usize::from(typed)..])?;
    if use_manifest && !typed && options.first().is_some_and(|s| s == "--typed") {
        typed = true;
        options = &options[1..];
    }
    let mut host = Files::default();
    while let [flag, rest @ ..] = options {
        match flag.as_str() {
            "--budget" if !host.report => {
                host.report = true;
                options = rest;
            }
            "--" => {
                options = rest;
                break;
            }
            "--allow-read" | "--out" => {
                let [path, tail @ ..] = rest else {
                    return Err(super::USAGE.into());
                };
                if path.is_empty() || path.starts_with("--") {
                    return Err(super::USAGE.into());
                }
                if flag == "--allow-read" {
                    host.permits.push(path);
                } else {
                    if host.out.is_some() {
                        return Err(super::USAGE.into());
                    }
                    let dir = Path::new(path);
                    // A dangling link also occupies the requested directory name.
                    match fs::symlink_metadata(dir) {
                        Ok(_) => return Err("output.exists".into()),
                        Err(e) if e.kind() == ErrorKind::NotFound => (),
                        Err(e) => return Err(e.into()),
                    }
                    host.out = Some(dir);
                }
                options = tail;
            }
            _ if flag.starts_with("--") => return Err(super::USAGE.into()),
            _ => {
                if !use_manifest && host.permits.is_empty() && host.out.is_none() {
                    host.permits.push(flag);
                }
                break;
            }
        }
    }
    let result = if typed {
        program.run_typed_with_host(options, host)
    } else {
        program.run_with_host(options, host)
    };
    match result {
        Ok(out) => {
            std::io::stdout().lock().write_all(out.as_bytes())?;
            Ok(true)
        }
        Err(e) if e.starts_with("main.error") => {
            eprintln!("{file}: {e}");
            Ok(false)
        }
        Err(e) => Err(format!("{file}:{e}").into()),
    }
}

#[derive(Default)]
struct Files<'a> {
    report: bool,
    permits: Vec<&'a String>,
    out: Option<&'a Path>,
    created: bool,
}

impl FileHost for Files<'_> {
    fn report_usage(&mut self, u: Usage) {
        if self.report {
            eprintln!(
                r#"{{"schema":"qwain.budget.v1","main_bytes":{},"row_bytes":{},"rows":{},"steps":{},"shared_read_bytes":{},"list_bindings":{},"detach_bytes":{},"shared_return_bytes":{}}}"#,
                u.main_bytes,
                u.row_bytes,
                u.rows,
                u.steps,
                u.shared_read_bytes,
                u.list_bindings,
                u.detach_bytes,
                u.shared_return_bytes
            );
        }
    }

    fn open(&mut self, requested: &str) -> std::result::Result<Box<dyn BufRead>, String> {
        let path = self
            .permits
            .iter()
            .find(|p| p.as_str() == requested)
            .ok_or("effect.read_denied")?;
        if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
            return Err("io.not_file".into());
        }
        let input = File::open(path).map_err(|e| e.to_string())?;
        if !input.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("io.not_file".into());
        }
        Ok(Box::new(BufReader::new(input)))
    }

    fn create(&mut self, name: &str, text: &str) -> std::result::Result<(), String> {
        let dir = self.out.ok_or("effect.create_denied")?;
        if !output_name(name) {
            return Err("output.name".into());
        }
        let fresh = !self.created;
        if fresh {
            fs::create_dir(dir).map_err(|e| e.to_string())?;
            self.created = true;
        }
        let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
        if !meta.is_dir() || meta.is_symlink() {
            return Err("output.directory".into());
        }
        let result = publish(dir, name, text);
        // A failed first write may be retried. Never recurse into a directory
        // or remove a completed checkpoint or a file we didn't create.
        if fresh && result.is_err() && fs::remove_dir(dir).is_ok() {
            self.created = false;
        }
        result
    }
}

// The parent must remain trusted. Link only after a successful sync, so a
// stopped process can leave a staging file but never a partial checkpoint.
fn publish(dir: &Path, name: &str, text: &str) -> std::result::Result<(), String> {
    let temp = dir.join(".qwain-partial");
    let mut f = File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = f.write_all(text.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    let result = result.map_err(|e| e.to_string()).and_then(|_| {
        fs::hard_link(&temp, dir.join(name)).map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                "output.exists".into()
            } else {
                format!("output.publish {e}. Choose a new --out directory on a filesystem that supports hard links, such as NTFS.")
            }
        })
    });
    let cleaned = fs::remove_file(temp).map_err(|e| e.to_string());
    result.and(cleaned)
}

fn output_name(name: &str) -> bool {
    if name.len() > 128
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
}
