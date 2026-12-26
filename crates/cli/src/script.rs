//! Host for the script interpreter. Paths from a program are never used
//! directly to open files. Only an argument supplied by the user can be read.
use super::manifest;
use qwain_core::script::{Script, MAX_MODULE_FILES};
use std::io::{Read, Write};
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
    let (permit, args) = match options {
        [flag, path, rest @ ..] if flag == "--allow-read" => {
            let args = match rest {
                [separator, args @ ..] if separator == "--" => args,
                _ => rest,
            };
            (Some(path), args)
        }
        [flag] if flag == "--allow-read" => return Err(super::USAGE.into()),
        [flag, rest @ ..] if flag == "--" => (None, rest),
        [flag, ..] if flag.starts_with("--") => return Err(super::USAGE.into()),
        _ if use_manifest => (None, options),
        _ => (options.first(), options),
    };
    let reader = |requested: &str| {
        let path = permit
            .filter(|p| p.as_str() == requested)
            .ok_or("effect.read_denied")?;
        let mut data = String::new();
        if !std::fs::metadata(path)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err("io.not_file".into());
        }
        let input = std::fs::File::open(path).map_err(|e| e.to_string())?;
        if !input.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("io.not_file".into());
        }
        input
            .take(1_048_577)
            .read_to_string(&mut data)
            .map_err(|e| e.to_string())?;
        Ok(data)
    };
    let result = if typed {
        program.run_typed(args, reader)
    } else {
        program.run(args, reader)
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
