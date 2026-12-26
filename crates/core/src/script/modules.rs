//! Resolve a closed set of input files. Source imports are names, never paths
//! to open. Each module is checked and linked in its own lexical environment.
use super::*;

/// Upper bound on explicitly supplied files, including the entry point.
pub const MAX_MODULE_FILES: usize = 32;

fn name(path: &str) -> Result<String> {
    let stem = path
        .strip_suffix(".qw")
        .or_else(|| path.strip_suffix(".qwain"));
    let Some(stem) = stem.filter(|s| s.len() <= 256 && s.split('/').all(crate::syntax::is_name))
    else {
        return Err(format!("module.path {path}"));
    };
    if stem == "std" || stem.starts_with("std/") {
        return Err(format!("module.reserved {path}"));
    }
    Ok(stem.replace('/', "."))
}

#[derive(Default)]
pub(super) struct Project<'a> {
    files: BTreeMap<String, (&'a str, &'a str)>,
    active: Vec<String>,
    ready: BTreeMap<String, Arc<Script>>,
}

impl Script {
    /// Parse the entry file and its transitive imports from a supplied snapshot.
    /// Each pair is (relative path with forward slashes, UTF-8 source).
    pub fn parse_project(entry: &str, files: &[(&str, &str)]) -> Result<Self> {
        if files.len() > MAX_MODULE_FILES {
            return Err("limit.modules".into());
        }
        let mut project = Project::default();
        for &(path, source) in files {
            if source.len() > crate::MAX_SOURCE {
                return Err(format!("{path}:limit.source"));
            }
            if let Some((other, _)) = project.files.insert(name(path)?, (path, source)) {
                return Err(format!("module.duplicate {other} {path}"));
            }
        }
        let root = name(entry)?;
        let &(_, source) = project
            .files
            .get(&root)
            .filter(|(path, _)| *path == entry)
            .ok_or_else(|| format!("module.entry {entry}"))?;
        project.active.push(root.clone());
        with_stack(|| parse::module(source, &root, &mut project))
    }

    /// Dotted module name. Standalone scripts have no path and use "".
    pub fn module_name(&self) -> &str {
        &self.module
    }

    /// Direct dependencies once each, ordered by their first symbol in the sorted import map.
    pub fn imported_modules(&self) -> impl Iterator<Item = &Script> {
        let mut seen = std::collections::BTreeSet::new();
        self.imports
            .values()
            .map(Arc::as_ref)
            .filter(move |s| seen.insert(s.module_name()))
    }

    pub(super) fn owner(&self, function: &str) -> &Script {
        self.imports.get(function).map_or(self, Arc::as_ref)
    }
}

impl Project<'_> {
    pub(super) fn library(&self) -> bool {
        self.active.len() > 1
    }

    pub(super) fn import(&mut self, path: &str) -> Result<(Arc<Script>, Arc<Function>)> {
        let unknown = || format!("import.unknown {path}");
        let (unit, symbol) = path.rsplit_once('.').ok_or_else(unknown)?;
        let &(file, source) = self.files.get(unit).ok_or_else(unknown)?;
        if let Some(start) = self.active.iter().position(|k| k == unit) {
            return Err(format!(
                "import.cycle {} -> {unit}",
                self.active[start..].join(" -> ")
            ));
        }
        let module = if let Some(module) = self.ready.get(unit) {
            Arc::clone(module)
        } else {
            self.active.push(unit.to_owned());
            let module = parse::module(source, unit, self).map_err(|e| format!("{file}:{e}"))?;
            self.active.pop();
            let module = Arc::new(module);
            self.ready.insert(unit.to_owned(), Arc::clone(&module));
            module
        };
        let function = module.functions.get(symbol).ok_or_else(unknown)?;
        if !function.exported || module.imports.contains_key(symbol) {
            return Err(format!("import.private {path}"));
        }
        let function = Arc::clone(function);
        Ok((module, function))
    }
}
