//! The manifest owns the file list. A lock may supply versions, local
//! directories and hashes, but never additional files to read or install.
use super::{digest::sha256, manifest, Project, Result};
use crate::script::Sources;
use std::collections::BTreeMap;
use std::fmt::Write;

pub(super) const NAME: &str = "qwain.lock";
const HEADER: &str = "qwain.lock 1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Package {
    pub version: String,
    pub source: String,
    pub hashes: BTreeMap<String, String>,
}

impl Package {
    fn new(project: &Project, version: &str, source: &str) -> Result<Self> {
        // Versions are exact labels. No ranges or implicit upgrades.
        if version.len() > 64
            || !version.as_bytes().first().is_some_and(u8::is_ascii_digit)
            || !version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        {
            return Err("deps.version".into());
        }
        if !project.manifest.valid_package_dir(source) {
            return Err("deps.source_path".into());
        }
        Ok(Self {
            version: version.into(),
            source: source.into(),
            hashes: BTreeMap::new(),
        })
    }

    pub fn snapshot(
        project: &Project,
        name: &str,
        version: &str,
        dir: &str,
    ) -> Result<(Self, Sources)> {
        let files = project
            .manifest
            .dependencies()
            .get(name)
            .ok_or("deps.unknown_package")?;
        let mut package = Self::new(project, version, dir)?;
        let mut sources = Vec::new();
        for file in files {
            let text = manifest::read(&project.root, &format!("{dir}/{file}"))?;
            package.hashes.insert(file.clone(), sha256(text.as_bytes()));
            sources.push((format!("vendor/{name}/{file}"), text));
        }
        Ok((package, sources))
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Lock(pub(super) BTreeMap<String, Package>);

impl Lock {
    pub(crate) fn fingerprint(&self) -> String {
        sha256(self.text().as_bytes())
    }

    pub(super) fn validate(&self, project: &Project) -> Result<()> {
        if !self.0.keys().eq(project.manifest.dependencies().keys()) {
            return Err("deps.packages: pin all declared dependencies together".into());
        }
        let mut dirs = Vec::<String>::new();
        for package in self.0.values() {
            let dir = format!("{}/", package.source.to_ascii_lowercase());
            if dirs
                .iter()
                .any(|other| other.starts_with(&dir) || dir.starts_with(other))
            {
                return Err("deps.source_overlap".into());
            }
            dirs.push(dir);
        }
        Ok(())
    }

    pub(super) fn text(&self) -> String {
        let mut out = format!("{HEADER}\n");
        for (name, p) in &self.0 {
            writeln!(out, "package {name} {} {}", p.version, p.source).unwrap();
            for (file, hash) in &p.hashes {
                writeln!(out, "{hash}  {file}").unwrap();
            }
        }
        out
    }

    pub(crate) fn read(project: &Project) -> Result<Self> {
        if project.manifest.dependencies().is_empty() {
            return Ok(Self::default());
        }
        Self::load(project)?.ok_or_else(|| {
            let names = project.manifest.dependencies().keys().cloned().collect::<Vec<_>>().join(", ");
            format!("deps.lock_missing {names}: restore qwain.lock or run qwain deps pin on trusted sources").into()
        })
    }

    pub(super) fn load(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = manifest::optional(&project.root, NAME)? else {
            return Ok(None);
        };
        let mut lock = Self::default();
        let mut lines = raw.lines();
        if lines.next() != Some(HEADER) {
            return Err("deps.lock_format".into());
        }
        for (name, files) in project.manifest.dependencies() {
            let invalid = || format!("deps.lock_mismatch {name}");
            let line = lines.next().ok_or_else(invalid)?;
            let mut fields = line.split(' ');
            if fields.next() != Some("package") || fields.next() != Some(name.as_str()) {
                return Err(invalid().into());
            }
            let mut p = Package::new(
                project,
                fields.next().ok_or_else(invalid)?,
                fields.next().ok_or_else(invalid)?,
            )?;
            if fields.next().is_some() {
                return Err(invalid().into());
            }
            let mut ordered: Vec<_> = files.iter().collect();
            ordered.sort();
            for file in ordered {
                let (hash, path) = lines
                    .next()
                    .and_then(|line| line.split_once("  "))
                    .ok_or_else(invalid)?;
                if file != path
                    || hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(invalid().into());
                }
                p.hashes.insert(file.clone(), hash.into());
            }
            lock.0.insert(name.clone(), p);
        }
        if lines.next().is_some() {
            return Err("deps.lock_extra".into());
        }
        lock.validate(project)?;
        Ok(Some(lock))
    }

    /// Check the exact buffer that the compiler, editor or agent will receive.
    pub(crate) fn installed(&self, project: &Project, path: &str) -> Result<String> {
        let (name, file) = path
            .strip_prefix("vendor/")
            .and_then(|p| p.split_once('/'))
            .ok_or("deps.unpinned")?;
        let hash = self
            .0
            .get(name)
            .and_then(|p| p.hashes.get(file))
            .ok_or("deps.unpinned")?;
        let bytes = manifest::bytes(&project.root, path)?.ok_or_else(|| {
            format!("deps.missing {path}: run qwain deps restore in the project directory")
        })?;
        if sha256(&bytes) != *hash {
            return Err(
                format!("deps.modified {path}: inspect your changes with qwain deps").into(),
            );
        }
        Ok(String::from_utf8(bytes).map_err(|_| format!("{path}: invalid UTF-8"))?)
    }
}
