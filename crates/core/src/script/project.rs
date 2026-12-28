//! One closed import graph for the CLI, editors and agent clients.
//! Only the host knows where the bytes came from. Analysis never evaluates examples.
use super::{editor::Declaration, modules, Arc, BTreeMap, Result, Script};
use std::collections::{BTreeSet, VecDeque};

mod incremental;
pub(super) use incremental::Dependencies;
pub use incremental::{FileTests, FunctionChange, TestSession};
mod manifest;
pub use manifest::Manifest;
mod probe;
pub use super::question::MAX_PROBE_PAIRS;
pub use probe::{
    CheckedPair, ProbeDecision, ProbeOutcome, ProbeQuestion, ProbeReport, ProbeSpec, ProbeVerdict,
    MAX_PROBE_ANSWER,
};

#[derive(Clone, Debug)]
pub struct Snapshot {
    entry: String,
    modules: BTreeMap<String, (String, Arc<Script>)>,
}

impl Snapshot {
    pub fn parse(entry: &str, files: &[(&str, &str)]) -> Result<Self> {
        Self::refresh(None, entry, files)
    }

    /// Keep a parsed module only when its source, path and entire import closure match.
    pub fn refresh(previous: Option<&Self>, entry: &str, files: &[(&str, &str)]) -> Result<Self> {
        let root = modules::Project::refresh(entry, files, previous)?;
        let paths = files
            .iter()
            .map(|(p, _)| Ok((modules::name(p)?, *p)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut pending = vec![root];
        let mut units = BTreeMap::new();
        while let Some(script) = pending.pop() {
            let name = script.module_name();
            if units.contains_key(name) {
                continue;
            }
            pending.extend(script.imports.values().cloned());
            units.insert(name.to_owned(), (paths[name].to_owned(), script));
        }
        Ok(Self {
            entry: entry.into(),
            modules: units,
        })
    }

    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// Reachable files only, once each, including shared transitive imports.
    pub fn files(&self) -> impl Iterator<Item = (&str, &Script)> {
        self.modules
            .values()
            .map(|(path, script)| (path.as_str(), script.as_ref()))
    }

    pub fn file(&self, path: &str) -> Result<&Script> {
        self.files()
            .find(|(p, _)| *p == path)
            .map(|(_, s)| s)
            .ok_or_else(|| format!("project.unreachable {path}"))
    }

    /// Replace one file-local target and recheck its function and callees
    /// against the same imports. The original snapshot stays unchanged.
    pub fn replace_expression(&self, path: &str, id: &str, text: &str) -> Result<Self> {
        self.replace_target(path, &self.file(path)?.expression_targets()?, id, text)
    }

    pub(super) fn replace_target(
        &self,
        path: &str,
        map: &super::ExpressionTargets<'_>,
        id: &str,
        text: &str,
    ) -> Result<Self> {
        if !std::ptr::eq(map.script, self.file(path)?) {
            return Err("edit.stale_revision".into());
        }
        map.replace_with(
            id,
            text,
            |source| self.with_source(path, source),
            |snapshot| snapshot.file(path),
        )
    }

    pub(super) fn with_source(&self, path: &str, source: &str) -> Result<Self> {
        self.file(path)?;
        let files: Vec<_> = self
            .files()
            .map(|(p, s)| (p, if p == path { source } else { s.source() }))
            .collect();
        Self::refresh(Some(self), self.entry(), &files)
    }

    pub fn index(&self) -> Index<'_> {
        Index {
            files: self
                .files()
                .map(|(path, script)| Unit {
                    path,
                    script,
                    functions: script.function_info(),
                })
                .collect(),
        }
    }
}

pub struct Unit<'a> {
    pub path: &'a str,
    pub script: &'a Script,
    pub functions: Vec<FunctionInfo<'a>>,
}

pub struct FunctionInfo<'a> {
    pub declaration: Declaration<'a>,
    pub id: String,
    pub public: bool,
    pub aggregate: bool,
    pub defaults: Vec<&'a str>,
    pub slots: Result<Vec<(String, String)>>,
    /// Each direct local or imported callee and the parameters omitted by at least one call.
    pub calls: BTreeMap<String, BTreeSet<String>>,
}

impl Script {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn imported_symbols(&self) -> impl Iterator<Item = (&str, &str)> {
        self.imports
            .iter()
            .map(|(s, owner)| (s.as_str(), owner.module_name()))
    }

    pub fn function_info(&self) -> Vec<FunctionInfo<'_>> {
        // A generic declaration alone cannot reveal which record methods
        // its callers selected. Merge the dependency edges of those plans.
        let mut bound = BTreeMap::<&str, BTreeMap<String, BTreeSet<String>>>::new();
        let mut info: Vec<_> = self
            .declarations()
            .into_iter()
            .map(|declaration| {
                let name = declaration.name;
                let f = &self.functions[name];
                let mut calls = BTreeMap::new();
                let plan = if name == "main" {
                    self.typed_entry()
                } else {
                    self.typed(name)
                };
                let slots = plan.and_then(|plan| {
                    let examples = self.example_specializations(f)?;
                    for generic in std::iter::once(&plan)
                        .chain(examples.iter())
                        .flat_map(|p| p.local_generics())
                    {
                        let edges = bound.entry(generic.name()).or_default();
                        for target in generic.callees() {
                            let callee = target.name();
                            if self.owner(callee).functions[callee].standard.is_none() {
                                edges
                                    .entry(format!("{}.{callee}", target.module_name()))
                                    .or_default()
                                    .extend(generic.omitted(callee).iter().cloned());
                            }
                        }
                    }
                    for target in plan.callees() {
                        let callee = target.name();
                        if self.owner(callee).functions[callee].standard.is_some() {
                            continue;
                        }
                        calls.insert(
                            format!("{}.{callee}", target.module_name()),
                            plan.omitted(callee).clone(),
                        );
                    }
                    Ok(plan
                        .slots()
                        .iter()
                        .map(|s| {
                            (
                                s.name.clone(),
                                s.declared.clone().unwrap_or_else(|| s.ty.to_string()),
                            )
                        })
                        .collect())
                });
                FunctionInfo {
                    declaration,
                    id: format!("{}.{name}", self.module_name()),
                    public: f.exported,
                    aggregate: f.aggregate,
                    defaults: f
                        .params
                        .iter()
                        .filter(|p| p.default.is_some())
                        .map(|p| p.name.as_str())
                        .collect(),
                    slots,
                    calls,
                }
            })
            .collect();
        for item in &mut info {
            if let Some(edges) = bound.remove(item.declaration.name) {
                item.calls.extend(edges);
            }
        }
        info
    }
}

pub struct Index<'a> {
    pub files: Vec<Unit<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Affected<'a> {
    pub path: &'a str,
    pub line: usize,
    pub examples: &'a [usize],
    /// One shortest path from the affected function to the changed declaration.
    pub chain: Vec<&'a str>,
}

impl Index<'_> {
    pub fn complete(&self) -> bool {
        self.files
            .iter()
            .all(|u| u.functions.iter().all(|f| f.slots.is_ok()))
    }

    /// A default-only change filters the first reverse edge. Further callers
    /// depend on the result regardless of their own argument lists.
    pub fn impact(&self, target: &str, default: Option<&str>) -> Result<Vec<Affected<'_>>> {
        let mut functions = BTreeMap::new();
        let mut callers = BTreeMap::<&str, BTreeSet<&str>>::new();
        for unit in &self.files {
            for f in &unit.functions {
                if let Err(e) = &f.slots {
                    return Err(format!("project.incomplete {}:{e}", unit.path));
                }
                let id = f.id.as_str();
                if functions.insert(id, (unit.path, f)).is_some() {
                    return Err(format!("project.ambiguous {id}"));
                }
                for (to, omitted) in &f.calls {
                    if to == target && default.is_some_and(|p| !omitted.contains(p)) {
                        continue;
                    }
                    callers.entry(to).or_default().insert(id);
                }
            }
        }
        let (&start, (_, root)) = functions
            .get_key_value(target)
            .ok_or_else(|| format!("project.unknown {target}"))?;
        if let Some(p) = default {
            if !root.defaults.contains(&p) {
                return Err(format!("project.no_default {target} {p}"));
            }
        }
        let mut result = Vec::new();
        let mut seen = BTreeSet::from([start]);
        let mut queue = VecDeque::from([vec![start]]);
        while let Some(chain) = queue.pop_front() {
            let id = chain[0];
            let (path, f) = functions[id];
            if let Some(parents) = callers.get(id) {
                for &parent in parents {
                    if seen.insert(parent) {
                        let mut next = vec![parent];
                        next.extend_from_slice(&chain);
                        queue.push_back(next);
                    }
                }
            }
            result.push(Affected {
                path,
                line: f.declaration.line,
                examples: &f.declaration.examples,
                chain,
            });
        }
        Ok(result)
    }
}
