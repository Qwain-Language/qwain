//! The only disk adapter for qwain.toml. Imports, editor buffers and
//! program arguments never extend the list of files read by this adapter.
use super::{answer::quoted, diagnose::join, script::Sources};
use qwain_core::{script::project::Manifest, MAX_SOURCE};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub(super) const NAME: &str = "qwain.toml";

pub(super) fn present() -> bool {
    !matches!(fs::symlink_metadata(NAME),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

pub(super) fn root(input: &str) -> Option<&Path> {
    let path = Path::new(input);
    if path.file_name().is_some_and(|s| s == NAME) {
        Some(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
    } else {
        path.is_dir().then_some(path)
    }
}

pub(super) fn select(args: &[String]) -> Result<(Option<&str>, &[String])> {
    match args {
        [flag, name, rest @ ..] if flag == "--entry" && !name.starts_with('-') => {
            Ok((Some(name), rest))
        }
        [flag, ..] if flag == "--entry" => Err("manifest.entry_required".into()),
        _ => Ok((None, args)),
    }
}

pub(super) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include junctions as well as symlinks.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(super) fn read(root: &Path, relative: &str) -> Result<String> {
    optional(root, relative)?.ok_or_else(|| format!("{relative}: file not found").into())
}

pub(super) fn optional(root: &Path, relative: &str) -> Result<Option<String>> {
    bytes(root, relative)?
        .map(|data| {
            String::from_utf8(data).map_err(|_| format!("{relative}: invalid UTF-8").into())
        })
        .transpose()
}

pub(super) fn bytes(root: &Path, relative: &str) -> Result<Option<Vec<u8>>> {
    let mut path = root.to_path_buf();
    // Only literal metadata names or paths validated by Core reach here.
    for segment in relative.split('/') {
        path.push(segment);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{relative}: {e}").into()),
        };
        if linked(&meta) {
            return Err(format!("manifest.link {relative}").into());
        }
    }
    let file = path.canonicalize()?;
    if !file.starts_with(root) || !file.is_file() {
        return Err(format!("manifest.path {relative}").into());
    }
    let input = fs::File::open(&file)?;
    let meta = input.metadata()?;
    if !meta.is_file() {
        return Err(format!("manifest.path {relative}").into());
    }
    if meta.len() > MAX_SOURCE as u64 {
        return Err(format!("{relative}:limit.source").into());
    }
    let mut text = Vec::new();
    input
        .take(MAX_SOURCE as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|e| format!("{relative}: {e}"))?;
    if text.len() > MAX_SOURCE {
        return Err(format!("{relative}:limit.source").into());
    }
    Ok(Some(text))
}

pub(super) struct Project {
    pub(super) root: PathBuf,
    pub(super) manifest: Manifest,
    pub(super) config: String,
}

impl Project {
    pub(super) fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let config = read(&root, NAME)?;
        let manifest = Manifest::parse(&config)?;
        Ok(Self {
            root,
            manifest,
            config,
        })
    }

    fn pinned(&self, path: &str) -> bool {
        !self.manifest.dependencies().is_empty() && path.starts_with("vendor/")
    }

    fn collect<'a>(
        &self,
        paths: impl Iterator<Item = &'a str>,
        locked: Option<&super::deps::Lock>,
    ) -> Result<Sources> {
        paths
            .map(|path| {
                let source = if self.pinned(path) {
                    locked.ok_or("deps.unpinned")?.installed(self, path)?
                } else {
                    read(&self.root, path)?
                };
                Ok((path.into(), source))
            })
            .collect()
    }

    pub(super) fn sources(&self, name: Option<&str>) -> Result<Sources> {
        self.locked_sources(name, &super::deps::Lock::read(self)?)
    }

    pub(super) fn locked_sources(
        &self,
        name: Option<&str>,
        lock: &super::deps::Lock,
    ) -> Result<Sources> {
        let entry = self.manifest.entry(name)?;
        self.collect(
            std::iter::once(entry).chain(self.manifest.modules()),
            Some(lock),
        )
    }

    // Only this explicit export is intended for an agent. Never resolve
    // imports or load other files first and then try to redact the graph.
    pub(super) fn agent(&self) -> Result<bool> {
        // An agent view with no package files never opens even the lock.
        let lock = self
            .manifest
            .agent_files()
            .any(|path| self.pinned(path))
            .then(|| super::deps::Lock::read(self))
            .transpose()?;
        let files = self.collect(self.manifest.agent_files(), lock.as_ref())?;
        println!(
            r#"{{"schema":"qwain.agent.v1","files":[{}]}}"#,
            source_json(&files)
        );
        Ok(true)
    }

    fn entries(&self) -> String {
        join(self.manifest.entries(), |(name, path)| {
            format!(r#"{{"name":{},"path":{}}}"#, quoted(name), quoted(path))
        })
    }

    pub(super) fn list(&self, json: bool) -> Result<bool> {
        if json {
            println!(
                r#"{{"schema":"qwain.manifest.v1","entries":[{}],"modules":[{}],"agent":{{"read":[{}]}}}}"#,
                self.entries(),
                join(self.manifest.modules(), quoted),
                join(self.manifest.agent_files(), quoted)
            );
        } else {
            for (name, path) in self.manifest.entries() {
                println!("entry {name}  {path}");
            }
            for path in self.manifest.modules() {
                println!("module  {path}");
            }
            let files = self.manifest.agent_files().collect::<Vec<_>>();
            if files.is_empty() {
                println!("agent.read  (none)");
            }
            for path in files {
                println!("agent.read  {path}");
            }
        }
        Ok(true)
    }

    pub(super) fn workspace(&self, name: Option<&str>) -> Result<bool> {
        let lock = super::deps::Lock::read(self)?;
        let files = self.locked_sources(name, &lock)?;
        let pins = if self.manifest.dependencies().is_empty() {
            String::new()
        } else {
            let names = self
                .manifest
                .modules()
                .filter(|path| path.starts_with("vendor/"));
            format!(
                r#","lock":{},"pinned":[{}]"#,
                quoted(&lock.fingerprint()),
                join(names, quoted)
            )
        };
        let entries = self.entries();
        println!(
            r#"{{"schema":"qwain.workspace.v1","entry":{},"entries":[{entries}],"files":[{}]{pins}}}"#,
            quoted(&files[0].0),
            source_json(&files)
        );
        Ok(true)
    }
}

pub(super) fn source_json(files: &Sources) -> String {
    join(files, |(path, text)| {
        format!(r#"{{"path":{},"source":{}}}"#, quoted(path), quoted(text))
    })
}
