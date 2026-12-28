//! Resolve a closed set of input files. Source imports are names, never paths
//! to open. Each module is checked and linked in its own lexical environment.
use super::*;

/// Upper bound on explicitly supplied files, including the entry point.
pub const MAX_MODULE_FILES: usize = 32;

pub(super) fn name(path: &str) -> Result<String> {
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
        let (mut project, root, source) = Project::inputs(entry, files)?;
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

    pub(super) fn owner(&self, symbol: &str) -> &Script {
        self.imports.get(symbol).map_or(self, Arc::as_ref)
    }

    fn type_conflict(&self, name: &str) -> bool {
        self.aliases.contains_key(name)
            || self.variants.contains_key(name)
            || self.variants.values().any(|(ty, _)| ty == name)
    }

    pub(super) fn validate_imports(&self) -> Result<()> {
        // Imports may appear in any order. Check their public signatures only
        // once every name is bound and the defining modules have been checked.
        for (symbol, owner) in &self.imports {
            if self.type_conflict(symbol)
                || (self.functions.contains_key(symbol) && self.records.contains_key(symbol))
            {
                return Err(format!("import.conflict {symbol}"));
            }
            self.check_interface(owner, symbol)?;
        }
        Ok(())
    }

    pub(super) fn validate_exports(&self) -> Result<()> {
        for name in self.records.keys() {
            if self.functions.contains_key(name)
                || self.type_conflict(name)
                || matches!(
                    name.as_str(),
                    "Unit"
                        | "int"
                        | "str"
                        | "bool"
                        | "IoError"
                        | "Bytes"
                        | "T"
                        | "Some"
                        | "None"
                        | "Ok"
                        | "Err"
                        | "main"
                        | "split"
                        | "List"
                        | "Option"
                        | "Result"
                        | "Dict"
                )
            {
                return Err(format!("module.conflict {name}"));
            }
        }
        for name in &self.exported_records {
            self.check_interface(self, name)?;
        }
        for f in self
            .functions
            .values()
            .filter(|f| f.exported && self.is_local(f))
        {
            self.check_interface(self, &f.name)?;
        }
        Ok(())
    }

    fn check_interface(&self, owner: &Script, symbol: &str) -> Result<()> {
        let (params, generic) = if let Some(fields) = owner.records.get(symbol) {
            (fields, false)
        } else {
            let f = &owner.functions[symbol];
            self.check_public_type(owner, &f.result, f.generic_item)?;
            (&f.params, f.generic_item)
        };
        for field in params {
            self.check_public_type(owner, &field.ty, generic)?;
        }
        Ok(())
    }

    // The owner has already validated type syntax and depth. Its module name
    // uniquely identifies a declaration within this closed project snapshot.
    fn check_public_type(&self, owner: &Script, ty: &str, generic: bool) -> Result<()> {
        if let Some((_, parts)) = types::components(ty) {
            for part in parts {
                self.check_public_type(owner, part, generic)?;
            }
        } else if owner.records.contains_key(ty) {
            let origin = owner.owner(ty);
            let path = format!("{}.{ty}", origin.module_name());
            if !origin.exported_records.contains(ty) {
                return Err(format!("module.private_type {path}"));
            }
            if !self.records.contains_key(ty) {
                return Err(format!("import.required {path}"));
            }
            if self.owner(ty).module_name() != origin.module_name() {
                return Err(format!("import.type_origin {path}"));
            }
        } else if ty == "T" && !generic {
            return Err("module.unsupported_type T".into());
        } else if self.aliases.contains_key(ty) || self.records.contains_key(ty) {
            return Err(format!("import.conflict {ty}"));
        }
        Ok(())
    }
}

impl<'a> Project<'a> {
    fn inputs(entry: &str, files: &[(&'a str, &'a str)]) -> Result<(Self, String, &'a str)> {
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
        Ok((project, root, source))
    }

    pub(super) fn refresh(
        entry: &str,
        files: &[(&'a str, &'a str)],
        old: Option<&project::Snapshot>,
    ) -> Result<Arc<Script>> {
        // Always validate the entire input, even when the entry itself is unchanged.
        let (mut project, root, source) = Self::inputs(entry, files)?;
        if let Some(old) = old.filter(|s| s.entry() == entry) {
            project.ready = old.reusable(&project.files);
            if let Some(script) = project.ready.remove(&root) {
                return Ok(script);
            }
        }
        project.active.push(root.clone());
        with_stack(|| parse::module(source, &root, &mut project).map(Arc::new))
    }

    pub(super) fn library(&self) -> bool {
        self.active.len() > 1
    }

    pub(super) fn import(
        &mut self,
        target: &mut Script,
        path: &str,
    ) -> Result<Option<Arc<Function>>> {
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
        if module.imports.contains_key(symbol) {
            return Err(format!("import.private {path}"));
        }
        let function = if let Some(fields) = module.records.get(symbol) {
            if !module.exported_records.contains(symbol) {
                return Err(format!("import.private {path}"));
            }
            if target.records.contains_key(symbol) || target.functions.contains_key(symbol) {
                return Err(format!("import.conflict {symbol}"));
            }
            target.records.insert(symbol.into(), fields.clone());
            None
        } else {
            let function = module.functions.get(symbol).ok_or_else(unknown)?;
            if !function.exported {
                return Err(format!("import.private {path}"));
            }
            Some(Arc::clone(function))
        };
        target.imports.insert(symbol.into(), module);
        Ok(function)
    }
}
