//! Host for the script interpreter. Paths from a program are never used
//! directly to open files. Only paths supplied by the user can be granted.
mod save;

use super::{budget, manifest};
use qwain_core::script::{
    Engine, FileHost, MemoryFailure, MemoryProfile, Script, Usage, MAX_MODULE_FILES,
};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Reuse the host's create-only publication primitive without giving a
/// running program a file grant. Never observe or replace an existing file.
pub(super) fn publish_new(path: &Path, text: &str) -> Result<()> {
    let path = path.to_str().ok_or("save.name")?;
    let target = save::Target::grant(path)?;
    target.publish_package(text)?;
    Ok(())
}

// Only explicit paths or named manifest members enter this snapshot. No directory traversal
// or import-directed file probing. Program input permissions remain separate.
pub(super) fn load<'a>(file: &str, options: &'a [String]) -> Result<(Script, &'a [String])> {
    let manifest = manifest::root(file);
    let (files, options) = if let Some(root) = manifest {
        let (name, remaining) = manifest::select(options)?;
        if remaining
            .first()
            .is_some_and(|s| matches!(s.as_str(), "--module" | "--module-root"))
        {
            return Err("manifest.closed_modules".into());
        }
        (manifest::Project::open(root)?.sources(name)?, remaining)
    } else if options
        .first()
        .is_some_and(|s| matches!(s.as_str(), "--module" | "--module-root"))
    {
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
    let program = Script::parse_project(snapshot[0].0, &snapshot).map_err(|e| {
        if e.contains(" import.unknown ") && manifest.is_none() {
            let names = files.iter().skip(1)
                .filter_map(|(path, _)| path.rsplit_once('.').map(|(name, _)| name.replace('/', ".")))
                .collect::<Vec<_>>().join(", ");
            format!("{file}:{e}. Explicit modules [{names}]. Use --module-root DIR before --module to name them from DIR.")
        } else {
            format!("{file}:{e}")
        }
    })?;
    Ok((program, options))
}

pub(super) type Sources = Vec<(String, String)>;
pub(super) fn sources<'a>(
    file: &str,
    mut options: &'a [String],
) -> Result<(Sources, &'a [String])> {
    // This directory names explicit sources only. It never adds a file.
    let entry = Path::new(file).canonicalize()?;
    let root = match options {
        [flag, dir, rest @ ..] if flag == "--module-root" && !dir.starts_with("--") => {
            options = rest;
            let root = Path::new(dir).canonicalize().map_err(|_| "module.root")?;
            if !root.is_dir() {
                return Err("module.root".into());
            }
            root
        }
        [flag, ..] if flag == "--module-root" => return Err("module.root".into()),
        _ => entry.parent().ok_or("module.root")?.to_owned(),
    };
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
    let mut files = Vec::new();
    for path in paths {
        let full = Path::new(path)
            .canonicalize()
            .map_err(|e| format!("{path}: {e}"))?;
        let relative = full
            .strip_prefix(&root)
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
        super::examples::mismatch(file, row);
    }
    println!("{passed}/{} examples passed", rows.len());
    Ok(passed == rows.len())
}

pub(super) fn engine(typed: bool) -> Engine {
    if typed {
        Engine::Typed
    } else {
        Engine::Source
    }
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
            "--profile" if host.profile.is_none() => {
                host.profile = Some(MemoryProfile::default());
                options = rest;
            }
            "--" => {
                options = rest;
                break;
            }
            "--allow-read" | "--allow-save" | "--out" => {
                let [path, tail @ ..] = rest else {
                    return Err(super::USAGE.into());
                };
                if path.is_empty() || path.starts_with("--") {
                    return Err(super::USAGE.into());
                }
                if flag == "--allow-read" {
                    host.permits.push(path);
                } else if flag == "--allow-save" {
                    if host.save.is_some() {
                        return Err(super::USAGE.into());
                    }
                    host.save = Some(save::Target::grant(path)?);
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
                if !use_manifest
                    && host.permits.is_empty()
                    && host.out.is_none()
                    && host.save.is_none()
                {
                    host.legacy_input = true;
                    host.permits.push(flag);
                }
                break;
            }
        }
    }
    if host.profile.is_some() && !host.report {
        host.modules = program.profile_modules();
    }
    let result = program.run_main(engine(typed), options, host);
    match result {
        Ok(out) => {
            // A short answer without a newline can stay in the stdout buffer.
            // Report delivery failure even if the save already succeeded.
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(out.as_bytes())
                .and_then(|_| stdout.flush())
                .map_err(|error| format!("io.stdout {error}"))?;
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
    profile: Option<MemoryProfile>,
    modules: Vec<&'a str>,
    permits: Vec<&'a String>,
    legacy_input: bool,
    save: Option<save::Target<'a>>,
    out: Option<&'a Path>,
    output_dir: Option<File>,
}

impl FileHost for Files<'_> {
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        self.profile.as_mut()
    }

    fn report_run(&mut self, u: Usage, failure: Option<MemoryFailure>) {
        if self.report {
            eprintln!("{}", budget::json(u, failure, self.profile.as_ref()));
        } else if let Some(profile) = &self.profile {
            budget::show(u, profile, &self.modules);
        }
    }

    fn open_bytes(&mut self, requested: &str) -> std::result::Result<Box<dyn BufRead>, String> {
        if self.legacy_input {
            return Err("effect.read_denied".into());
        }
        self.open(requested)
    }

    fn open(&mut self, requested: &str) -> std::result::Result<Box<dyn BufRead>, String> {
        let path = self
            .permits
            .iter()
            .find(|p| p.as_str() == requested)
            .ok_or("effect.read_denied")?;
        if let Some(target) = self.save.as_ref().filter(|s| s.path == requested) {
            target.check_input()?;
        }
        if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
            return Err("io.not_file".into());
        }
        let input = File::open(path).map_err(|e| e.to_string())?;
        if !input.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("io.not_file".into());
        }
        Ok(Box::new(BufReader::new(input)))
    }

    fn observed_text(&mut self, path: &str, text: &str) {
        if let Some(target) = self.save.as_mut().filter(|s| s.path == path) {
            target.observe(text);
        }
    }

    fn observed_bytes(&mut self, path: &str, bytes: &[u8]) {
        if let Some(target) = self.save.as_mut().filter(|s| s.path == path) {
            target.observe(bytes);
        }
    }

    fn check_save(&mut self, path: &str) -> std::result::Result<(), String> {
        self.save
            .as_ref()
            .ok_or("effect.save_denied")?
            .check(path)?;
        Ok(())
    }

    fn save(&mut self, path: &str, text: &str) -> std::result::Result<(), String> {
        self.save_bytes(path, text.as_bytes())
    }

    fn save_bytes(&mut self, path: &str, data: &[u8]) -> std::result::Result<(), String> {
        self.save
            .as_ref()
            .ok_or("effect.save_denied")?
            .publish(path, data)?;
        Ok(())
    }

    fn create(&mut self, name: &str, text: &str) -> std::result::Result<(), String> {
        self.create_bytes(name, text.as_bytes())
    }

    fn create_bytes(&mut self, name: &str, data: &[u8]) -> std::result::Result<(), String> {
        let dir = self.out.ok_or("effect.create_denied")?;
        if !output_name(name) {
            return Err("output.name".into());
        }
        if let Some(held) = &self.output_dir {
            return publish(dir, held, name, data);
        }
        fs::create_dir(dir).map_err(|e| e.to_string())?;
        let result = open_output_dir(dir)
            .map_err(|e| e.to_string())
            .and_then(|held| {
                publish(dir, &held, name, data)?;
                self.output_dir = Some(held);
                Ok(())
            });
        // On failure the handle has closed, so even Windows can remove the
        // empty directory for a retry. Never recurse or remove a checkpoint.
        if result.is_err() {
            let _ = fs::remove_dir(dir);
        }
        result
    }
}

fn open_output_dir(dir: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        // Open the directory itself and deny renames while the host holds it.
        options
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    options.read(true).open(dir)
}

// The parent must remain trusted. This check and publication are separate
// path operations. On Unix the open handle also prevents inode reuse.
fn is_original_output_dir(dir: &Path, held: &File) -> std::io::Result<bool> {
    let current = fs::symlink_metadata(dir)?;
    let original = held.metadata()?;
    if !current.is_dir() || !original.is_dir() || current.is_symlink() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(current.dev() == original.dev() && current.ino() == original.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        let attributes = current.file_attributes() | original.file_attributes();
        Ok(attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
    #[cfg(not(any(windows, unix)))]
    Ok(true)
}

// Link only after a successful sync. A stopped process can leave a staging
// file but never a partial checkpoint.
fn publish(dir: &Path, held: &File, name: &str, data: &[u8]) -> std::result::Result<(), String> {
    if !is_original_output_dir(dir, held).map_err(|e| e.to_string())? {
        return Err("output.directory".into());
    }
    let temp = dir.join(".qwain-partial");
    let mut f = File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = f.write_all(data).and_then(|_| f.sync_all());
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
    !reserved_name(name)
}

fn reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
        || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.get(3..), Some("¹" | "²" | "³"))
}

#[cfg(any(unix, windows))]
#[test]
fn checkpoints_stay_in_the_original_output_directory() {
    let root = std::env::temp_dir().join(format!("qwain-output-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("out");
    let moved = root.join("moved");
    let mut host = Files {
        out: Some(&dir),
        ..Files::default()
    };
    host.create("first", "saved").unwrap();
    match fs::rename(&dir, &moved) {
        Ok(()) => {
            fs::create_dir(&dir).unwrap();
            assert_eq!(
                host.create("second", "new").unwrap_err(),
                "output.directory"
            );
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        }
        Err(_) if cfg!(windows) => {
            // The open directory handle denies renames until the host is dropped.
            host.create("second", "new").unwrap();
            drop(host);
            fs::rename(&dir, &moved).unwrap();
            assert_eq!(fs::read(moved.join("second")).unwrap(), b"new");
        }
        Err(e) => panic!("rename: {e}"),
    }
    assert_eq!(fs::read(moved.join("first")).unwrap(), b"saved");
    fs::remove_dir_all(root).unwrap();
}
