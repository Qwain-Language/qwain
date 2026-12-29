//! Memory-only reuse. No persisted values, fingerprints or externally supplied verdicts.
use super::{Arc, BTreeMap, BTreeSet, Result, Script, Snapshot};
use crate::script::{typed::TypedFunction, with_stack, Example, ExampleResult, LocatedExpr};

/// One root of a static impact query, not a claim that any value changed.
#[derive(Debug, PartialEq, Eq)]
pub struct FunctionChange {
    pub id: String,
    /// Only callers that omit this argument rely on the edited default.
    /// None means the whole declaration may affect its callers.
    pub default: Option<String>,
}

impl Snapshot {
    pub(in crate::script) fn reusable(
        &self,
        files: &BTreeMap<String, (&str, &str)>,
    ) -> BTreeMap<String, Arc<Script>> {
        let mut ready: BTreeMap<_, _> = self
            .modules
            .iter()
            .filter(|&(name, (path, script))| {
                files.get(name) == Some(&(path.as_str(), script.source()))
            })
            .map(|(name, (_, script))| (name.clone(), Arc::clone(script)))
            .collect();
        loop {
            let count = ready.len();
            let names: BTreeSet<_> = ready.keys().cloned().collect();
            ready.retain(|_, script| {
                script
                    .imported_modules()
                    .all(|s| names.contains(s.module_name()))
            });
            if ready.len() == count {
                return ready;
            }
        }
    }

    /// True only for the very same checked module, including linked dependencies.
    pub fn shares(&self, other: &Self, path: &str) -> bool {
        matches!((self.file(path), other.file(path)), (Ok(a), Ok(b)) if std::ptr::eq(a, b))
    }

    /// Use the same parsed edits that invalidate example results. A change to
    /// names, imports or types requires a full check and has no precise list.
    pub fn changes_since(&self, old: &Self) -> Option<Vec<FunctionChange>> {
        let edits = self.changes(old)?;
        let mut roots = Vec::new();
        for (module, function, param) in &edits {
            if param.is_some() && edits.contains(&(module.clone(), function.clone(), None)) {
                continue;
            }
            let f = &self.modules[module].1.functions[function];
            roots.push(FunctionChange {
                id: format!("{module}.{function}"),
                default: param.map(|i| f.params[i].name.clone()),
            });
        }
        Some(roots)
    }

    /// Example edits do not change the call graph. Report them separately so
    /// changing or deleting an assertion cannot look like the same passing test.
    pub fn changed_examples(&self, old: &Self) -> Vec<String> {
        type Cases<'a> = (Option<&'a LocatedExpr>, &'a [Example]);
        fn cases(snapshot: &Snapshot) -> BTreeMap<String, Cases<'_>> {
            let mut cases = BTreeMap::new();
            for (module, (_, script)) in &snapshot.modules {
                for f in script.local_functions().filter(|f| !f.examples.is_empty()) {
                    let rows = (f.example_where.as_deref(), f.examples.as_slice());
                    cases.insert(format!("{module}.{}", f.name), rows);
                }
            }
            cases
        }
        let before = cases(old);
        let after = cases(self);
        before
            .keys()
            .chain(after.keys())
            .filter(|id| before.get(*id) != after.get(*id))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    // Structural changes can change name resolution anywhere in the graph.
    // In that case discard all receipts. For local edits compare parsed trees.
    fn changes(&self, old: &Self) -> Option<BTreeSet<Use>> {
        if self.entry != old.entry || self.modules.len() != old.modules.len() {
            return None;
        }
        let mut changed = BTreeSet::new();
        for (name, (path, script)) in &self.modules {
            let (prior_path, prev) = old.modules.get(name)?;
            if path != prior_path {
                return None;
            }
            if Arc::ptr_eq(script, prev) {
                continue;
            }
            if script.aliases != prev.aliases
                || script.rules != prev.rules
                || script.field_contracts != prev.field_contracts
                || script.implements != prev.implements
                || script.records != prev.records
                || script.exported_records != prev.exported_records
                || script.variants != prev.variants
                || !script.imported_symbols().eq(prev.imported_symbols())
                || !script.functions.keys().eq(prev.functions.keys())
            {
                return None;
            }
            for (key, f) in &script.functions {
                let before = &prev.functions[key];
                if f.standard != before.standard
                    || f.exported != before.exported
                    || f.aggregate != before.aggregate
                    || f.generic_item != before.generic_item
                    || f.empty_none != before.empty_none
                    || f.constraint != before.constraint
                    || f.effects != before.effects
                    || f.result != before.result
                    || f.params.len() != before.params.len()
                {
                    return None;
                }
                if !script.is_local(f) {
                    continue;
                }
                for (i, (a, b)) in f.params.iter().zip(&before.params).enumerate() {
                    if a.ty != b.ty
                        || a.name != b.name
                        || a.default.is_some() != b.default.is_some()
                    {
                        return None;
                    }
                    if a.default != b.default {
                        changed.insert((name.clone(), key.clone(), Some(i)));
                    }
                }
                if f.body != before.body || f.contracts != before.contracts {
                    changed.insert((name.clone(), key.clone(), None));
                }
            }
        }
        Some(changed)
    }
}

// A call and the defaults it actually consumed, including setup and assertions.
type Use = (String, String, Option<usize>);
#[derive(Default)]
pub(in crate::script) struct Dependencies {
    calls: BTreeSet<Use>,
    bytes: usize,
}

impl Dependencies {
    // Unlike the VM, lowering visits skipped branches and all defaults.
    // Record the full static closure before reusing a successful type check.
    pub(in crate::script) fn plan(&mut self, root: &TypedFunction<'_>) -> bool {
        let mut pending = vec![root.clone()];
        let mut visited = BTreeSet::new();
        while let Some(f) = pending.pop() {
            // The same declaration can have multiple concrete sets of
            // callees. Visit each node once, even on a recursive edge.
            if !visited.insert(f.node_index()) {
                continue;
            }
            if !self.record(f.module_name(), f.name(), None) {
                return false;
            }
            pending.extend(f.callees());
        }
        true
    }

    pub(in crate::script) fn record(
        &mut self,
        module: &str,
        function: &str,
        param: Option<usize>,
    ) -> bool {
        if self.calls.insert((module.into(), function.into(), param)) {
            self.bytes += module.len() + function.len() + 128;
        }
        self.bytes <= 64 * 1024
    }
}

#[derive(Default)]
pub struct FileTests {
    pub path: String,
    pub passed: Vec<usize>,
    pub failures: Vec<ExampleResult>,
    pub reused: Vec<usize>,
    pub executed: Vec<usize>,
    pub checked: Vec<String>,
}

// Keys are local to the last successfully checked snapshot. Even a failed
// example is executed again, so no return values need to be retained.
type Key = (String, String, usize);
#[derive(Default)]
pub struct TestSession {
    previous: Option<Snapshot>,
    passed: BTreeMap<Key, Arc<Dependencies>>,
    plans: BTreeMap<(String, String), Arc<Dependencies>>,
}

impl TestSession {
    /// Check both interpreters on the first run and whenever a dependency changes.
    /// A failed parse or lowering cannot commit a partial set of passing examples.
    pub fn check(&mut self, current: &Snapshot) -> Result<Vec<FileTests>> {
        let changed = self.previous.as_ref().and_then(|old| current.changes(old));
        let edited = changed.as_ref().map(|changes| {
            changes
                .iter()
                .map(|(module, name, _)| (module.clone(), name.clone(), None))
                .collect::<BTreeSet<_>>()
        });
        let mut remaining = 4 * 1024 * 1024usize;
        let mut plans = BTreeMap::new();
        let mut next = BTreeMap::new();
        let mut report = vec![];
        for (path, script) in current.files() {
            let mut rows = FileTests {
                path: path.into(),
                ..FileTests::default()
            };
            let old = self.previous.as_ref().and_then(|prev| prev.file(path).ok());
            for f in script.local_functions().filter(|f| !f.examples.is_empty()) {
                let mut run = vec![];
                for (i, case) in f.examples.iter().enumerate() {
                    let key = (path.to_owned(), f.name.clone(), i);
                    let reusable = self.passed.get(&key).filter(|deps| {
                        changed
                            .as_ref()
                            .is_some_and(|set| deps.calls.is_disjoint(set))
                            && (!f.generic_item
                                || edited
                                    .as_ref()
                                    .is_some_and(|set| deps.calls.is_disjoint(set)))
                            && old
                                .and_then(|s| s.functions.get(&f.name))
                                .filter(|prior| prior.example_where == f.example_where)
                                .and_then(|prior| prior.examples.get(i))
                                == Some(case)
                    });
                    if let Some(deps) = reusable {
                        let cost = deps.bytes + path.len() + f.name.len() + 128;
                        if remaining >= cost {
                            remaining -= cost;
                            next.insert(key, Arc::clone(deps));
                        }
                        rows.reused.push(case.line);
                        rows.passed.push(case.line);
                    } else {
                        run.push((key, case));
                    }
                }
                let root = (path.to_owned(), f.name.clone());
                let prior = self.plans.get(&root).filter(|deps| {
                    edited
                        .as_ref()
                        .is_some_and(|set| deps.calls.is_disjoint(set))
                });
                if let Some(deps) = prior.filter(|_| run.is_empty()) {
                    let cost = deps.bytes + path.len() + f.name.len() + 128;
                    if remaining >= cost {
                        remaining -= cost;
                        plans.insert(root, Arc::clone(deps));
                    }
                    continue;
                }
                let plan = with_stack(|| script.example_plan(&f.name))
                    .map_err(|e| format!("{path}:{e}"))?;
                if plan.shared.is_none() && run.is_empty() {
                    continue;
                }
                rows.checked.push(f.name.clone());
                let mut deps = Dependencies::default();
                if remaining > 0 && plan.shared.as_ref().is_some_and(|shared| deps.plan(shared)) {
                    let cost = deps.bytes + path.len() + f.name.len() + 128;
                    if remaining >= cost {
                        remaining -= cost;
                        plans.insert(root, Arc::new(deps));
                    }
                }
                if !run.is_empty() {
                    with_stack(|| {
                        for (key, case) in run {
                            let (row, deps) =
                                script.check_case(f, case, Some(&plan), remaining > 0)?;
                            rows.executed.push(case.line);
                            if row.passed() {
                                rows.passed.push(case.line);
                                if let Some(deps) = deps {
                                    let cost = deps.bytes + path.len() + f.name.len() + 128;
                                    if remaining >= cost {
                                        remaining -= cost;
                                        next.insert(key, Arc::new(deps));
                                    }
                                }
                            } else {
                                rows.failures.push(row);
                            }
                        }
                        Ok(())
                    })
                    .map_err(|e| format!("{path}:{e}"))?;
                }
            }
            rows.passed.sort_unstable();
            rows.executed.sort_unstable();
            rows.reused.sort_unstable();
            rows.failures.sort_by_key(|r| r.line);
            report.push(rows);
        }
        self.previous = Some(current.clone());
        self.passed = next;
        self.plans = plans;
        Ok(report)
    }
}
