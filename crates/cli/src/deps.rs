//! Explicit, offline operations on the files declared in qwain.toml.
//! No directory walk, network access, package hooks or implicit restore.
use crate::{
    answer::quoted,
    diagnose::join,
    manifest::{self, Project},
    script, USAGE,
};
use digest::sha256;
pub(super) use lock::Lock;
use lock::Package;
use std::path::Path;

mod digest;
mod lock;
mod output;
mod preview;
mod probe;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn run(args: &[String]) -> Result<bool> {
    let (args, json) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let result = dispatch(args, json);
    if let Err(e) = &result {
        if json {
            let schema = if args.first().is_some_and(|s| s == "preview")
                || args.get(1).is_some_and(|s| s == "preview")
            {
                "qwain.deps.preview.v1"
            } else {
                "qwain.deps.v1"
            };
            println!(
                r#"{{"schema":"{schema}","ok":false,"complete":false,"error":{}}}"#,
                quoted(&e.to_string())
            );
        }
    }
    result
}

fn dispatch(args: &[String], json: bool) -> Result<bool> {
    if args.iter().any(|arg| arg == "--agent") {
        return Err("agent.scope".into());
    }
    let (root, action) = match args {
        [dir, rest @ ..]
            if !dir.starts_with('-') && !matches!(dir.as_str(), "pin" | "restore" | "preview") =>
        {
            (manifest::root(dir).ok_or("deps.project")?, rest)
        }
        _ => (Path::new("."), args),
    };
    let project = Project::open(root)?;
    match action {
        [cmd, rest @ ..] if cmd == "pin" => pin(&project, rest, json),
        [cmd, name, version, dir, options @ ..] if cmd == "preview" => {
            preview::run(&project, name, version, dir, options, json)
        }
        [] => inspect(&project, &Lock::read(&project)?, json)?.report("status", json),
        [cmd] if cmd == "restore" => restore(&project, json),
        _ => Err(USAGE.into()),
    }
}

fn pin(project: &Project, args: &[String], json: bool) -> Result<bool> {
    if args.is_empty() || !args.chunks_exact(3).remainder().is_empty() {
        return Err(USAGE.into());
    }
    let mut lock = Lock::default();
    for spec in args.chunks_exact(3) {
        let name = &spec[0];
        if lock.0.contains_key(name) {
            return Err("deps.duplicate".into());
        }
        let (package, _) = Package::snapshot(project, name, &spec[1], &spec[2])?;
        lock.0.insert(name.clone(), package);
    }
    lock.validate(project)?;
    let current = Lock::load(project)?;
    if let Some(current) = &current {
        for (name, p) in &lock.0 {
            let old = &current.0[name];
            if old.version == p.version && old.hashes != p.hashes {
                return Err(format!("deps.version_conflict {name} {}", p.version).into());
            }
        }
        if *current != lock {
            return Err(
                "deps.already_pinned: use qwain deps preview to review another version".into(),
            );
        }
    }
    let inventory = inspect(project, &lock, json)?;
    if !inventory.modified && current.is_none() {
        output::unchanged(project)?;
        script::publish_new(&project.root.join(lock::NAME), &lock.text())?;
    }
    inventory.report("pin", json)
}

fn restore(project: &Project, json: bool) -> Result<bool> {
    let lock = Lock::read(project)?;
    let mut inventory = inspect(project, &lock, json)?;
    if !inventory.modified && !inventory.missing.is_empty() {
        // Preflight every input before publishing even one new module.
        let mut copies = Vec::new();
        for (path, source, expected) in &inventory.missing {
            let text = manifest::read(&project.root, source)?;
            let found = sha256(text.as_bytes());
            if found != *expected {
                return Err(format!(
                    "deps.source_mismatch {source} expected {expected} found {found}"
                )
                .into());
            }
            copies.push((path, text));
        }
        output::unchanged(project)?;
        if Lock::read(project)? != lock {
            return Err("deps.stale_lock".into());
        }
        for (path, text) in copies {
            if let Err(error) = output::create(&project.root, path, &text) {
                // A concurrent restore may already have published this exact
                // module. Never accept a partially staged or different file.
                if manifest::optional(&project.root, path)?.as_deref() != Some(text.as_str()) {
                    return Err(error);
                }
            }
        }
        inventory = inspect(project, &lock, json)?;
    }
    inventory.report("restore", json)
}

struct Inventory {
    missing: Vec<(String, String, String)>,
    modified: bool,
    rows: Vec<String>,
}

fn inspect(project: &Project, lock: &Lock, json: bool) -> Result<Inventory> {
    let mut missing = Vec::new();
    let mut modified = false;
    let mut rows = Vec::new();
    for (name, package) in &lock.0 {
        let mut files = Vec::new();
        if !json {
            rows.push(format!("{name} {}  {}", package.version, package.source));
        }
        for (file, expected) in &package.hashes {
            let path = format!("vendor/{name}/{file}");
            let actual = manifest::bytes(&project.root, &path)?.map(|s| sha256(&s));
            let state = match &actual {
                None => {
                    missing.push((
                        path.clone(),
                        format!("{}/{file}", package.source),
                        expected.clone(),
                    ));
                    "missing"
                }
                Some(hash) if hash == expected => "verified",
                Some(_) => {
                    modified = true;
                    "modified"
                }
            };
            if !json {
                rows.push(format!("  {state}  {path}  sha256 {expected}"));
                if let Some(hash) = actual.as_ref().filter(|h| *h != expected) {
                    rows.push(format!("    found  {hash}"));
                }
            } else {
                files.push(format!(
                    r#"{{"path":{},"state":"{state}","expected":{},"actual":{}}}"#,
                    quoted(&path),
                    quoted(expected),
                    actual
                        .as_deref()
                        .map(quoted)
                        .unwrap_or_else(|| "null".into())
                ));
            }
        }
        if json {
            rows.push(format!(
                r#"{{"name":{},"version":{},"source":{},"files":[{}]}}"#,
                quoted(name),
                quoted(&package.version),
                quoted(&package.source),
                files.join(",")
            ));
        }
    }
    Ok(Inventory {
        missing,
        modified,
        rows,
    })
}

impl Inventory {
    fn report(self, action: &str, json: bool) -> Result<bool> {
        let Self {
            missing,
            modified,
            rows,
        } = self;
        let ready = !modified && missing.is_empty();
        let ok = ready || action == "pin" && !modified;
        let hint = if modified {
            Some("Keep your edits. Move modified files aside before running qwain deps restore.")
        } else if !ready {
            Some("Run qwain deps restore in the project directory.")
        } else {
            None
        };
        if json {
            println!(
                r#"{{"schema":"qwain.deps.v1","action":"{action}","ok":{ok},"ready":{ready},"algorithm":"sha256","packages":[{}],"hint":{}}}"#,
                rows.join(","),
                hint.map(quoted).unwrap_or_else(|| "null".into())
            );
        } else {
            if rows.is_empty() {
                println!("No dependencies declared.");
            }
            for line in rows {
                println!("{line}");
            }
            if !modified && action == "pin" {
                println!("Pinned in qwain.lock.");
            }
            if let Some(hint) = hint {
                println!("{hint}");
            }
        }
        Ok(ok)
    }
}
