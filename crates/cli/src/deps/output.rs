//! Publish verified buffers in a trusted, stable directory. No overwrites.
//! Write the manifest last. All of its inputs must be in place before
//! the review can be opened as a project.
use super::{lock, manifest, script, Lock, Project, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub(super) fn unchanged(project: &Project) -> Result<()> {
    if manifest::read(&project.root, manifest::NAME)? != project.config {
        return Err("deps.stale_manifest".into());
    }
    Ok(())
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// The relative name comes from a validated manifest or package descriptor.
pub(super) fn create(root: &Path, relative: &str, text: &str) -> Result<()> {
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        if parts.peek().is_none() {
            break;
        }
        if let Err(e) = private_dir(&path) {
            if e.kind() != ErrorKind::AlreadyExists {
                return Err(e.into());
            }
        }
        let meta = path.symlink_metadata()?;
        if manifest::linked(&meta) || !meta.is_dir() || !path.canonicalize()?.starts_with(root) {
            return Err(format!("deps.directory {relative}").into());
        }
    }
    script::publish_new(&path, text).map_err(|e| format!("{relative}: {e}").into())
}

pub(super) fn other_entries(project: &Project, entry: &str) -> Result<script::Sources> {
    let mut files = Vec::new();
    for (_, path) in project.manifest.entries() {
        if path != entry {
            files.push((path.to_owned(), manifest::read(&project.root, path)?));
        }
    }
    Ok(files)
}

pub(super) fn export(
    project: &Project,
    original: &Lock,
    candidate: &Lock,
    sources: &script::Sources,
    mut files: script::Sources,
    dir: &Path,
) -> Result<()> {
    // All entries stay available. No adjacent files or extra package contents
    // are copied. Include a verified offline source for every restored module.
    for (path, text) in sources {
        if let Some((name, file)) = path.strip_prefix("vendor/").and_then(|p| p.split_once('/')) {
            files.push((format!("{}/{file}", candidate.0[name].source), text.clone()));
        }
    }
    unchanged(project)?;
    if Lock::read(project)? != *original {
        return Err("deps.stale_lock".into());
    }
    private_dir(dir).map_err(|e| format!("deps.new_directory: {e}"))?;
    let root = dir.canonicalize()?;
    for (path, text) in files.iter().chain(sources) {
        create(&root, path, text)?;
    }
    create(&root, lock::NAME, &candidate.text())?;
    create(&root, manifest::NAME, &project.config)
}
