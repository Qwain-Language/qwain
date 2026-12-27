//! One failing example, one expression, one immutable source snapshot.
//! A proposal carries no range, test result or authority to write.
use super::*;
use project::Snapshot;
use std::collections::BTreeSet;

const MAX_EXAMPLES: usize = 256;
const MAX_SITES: usize = 64;

#[derive(Clone, Copy, Debug)]
pub enum RepairMode<'a> {
    /// Just the evidence. Never run a speculative edit.
    Inspect,
    /// A bounded search using the same single-token alternatives as Why ranking.
    Probe,
    /// A file-local target from this snapshot. Standalone files use the empty path.
    Check {
        path: &'a str,
        target: &'a str,
        replacement: &'a str,
    },
}

#[derive(Debug)]
pub struct Repair {
    pub failure: ExampleResult,
    pub files: usize,
    pub total: usize,
    pub failures: usize,
    pub probes: usize,
    pub limited: bool,
    pub sites: Vec<RepairSite>,
}

#[derive(Debug)]
pub struct RepairSite {
    pub path: String,
    pub target: String,
    /// An independently editable index shares its enclosing expression's event.
    pub parent: Option<String>,
    pub function: String,
    pub line: usize,
    pub offset: usize,
    pub original: String,
    pub expected: String,
    /// First contributing event in the selected Why recording.
    pub event: usize,
    pub action: WhyAction,
    pub value: Option<Value>,
    pub hits: usize,
    pub tried: usize,
    /// Present only after every example passed with its original requirements.
    pub replacement: Option<String>,
}

impl Script {
    pub fn repair(&self, line: usize, mode: RepairMode<'_>) -> Result<Repair> {
        if !self.module_name().is_empty() {
            return Err("repair.project_required".into());
        }
        Scope::Single(self).repair("", line, mode)
    }
}

impl Snapshot {
    /// The failing example and the expression it depends on can be in different files.
    pub fn repair(&self, path: &str, line: usize, mode: RepairMode<'_>) -> Result<Repair> {
        Scope::Project(self).repair(path, line, mode)
    }
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Single(&'a Script),
    Project(&'a Snapshot),
}

type Suite = BTreeMap<(String, usize), ExampleResult>;

fn contributing_steps<'a>(
    failure: &ExampleResult,
    steps: &'a [WhyStep],
) -> Result<Vec<&'a WhyStep>> {
    let slice = rank::evidence(failure, steps)?;
    // Selecting one field of a returned record deliberately skips the whole
    // record in Why. A computation that supplied that field can still identify
    // its enclosing expression. Keep sibling fields out of the slice.
    let key = |step: &WhyStep| (step.node.as_ref().map(|n| n.call), step.line);
    let mut projected: BTreeSet<_> = steps
        .iter()
        .filter(|s| s.statement_root())
        .map(key)
        .collect();
    for step in &slice {
        if step.statement_root() {
            projected.remove(&key(step));
        }
    }
    Ok(slice
        .into_iter()
        .filter(|s| {
            s.statement_root() || (s.action == WhyAction::Compute && projected.contains(&key(s)))
        })
        .collect())
}

impl<'a> Scope<'a> {
    fn file(self, path: &str) -> Result<&'a Script> {
        match self {
            Self::Single(s) if path.is_empty() => Ok(s),
            Self::Single(_) => Err("repair.outside_slice".into()),
            Self::Project(p) => p.file(path),
        }
    }

    fn files(self) -> Vec<(&'a str, &'a Script)> {
        match self {
            Self::Single(s) => vec![("", s)],
            Self::Project(p) => p.files().collect(),
        }
    }

    // Keep the original requirements only. Compare trial results as they arrive.
    // One extra VM budget bounds the values retained across the whole request.
    fn tests(self, baseline: Option<&Suite>) -> Result<Suite> {
        let files = self.files();
        let total: usize = files
            .iter()
            .flat_map(|(_, s)| s.local_functions())
            .map(|f| f.examples.len())
            .sum();
        if total > MAX_EXAMPLES {
            return Err("repair.example_limit".into());
        }
        if baseline.is_some_and(|before| before.len() != total) {
            return Err("repair.changed_example".into());
        }
        with_stack(|| {
            let mut rows = Suite::new();
            let mut budget = Vm::new(files[0].1, &[], None);
            for (path, script) in files {
                script
                    .visit_typed_examples(|row| {
                        let key = (path.to_owned(), row.line);
                        if let Some(before) = baseline {
                            if !before.get(&key).is_some_and(|old| same_example(old, &row)) {
                                return Err(format!("{} repair.changed_example", row.line));
                            }
                            if !row.passed() {
                                return Err(format!("{} repair.example_failed", row.line));
                            }
                        } else {
                            for value in row
                                .inputs
                                .iter()
                                .chain(&row.receiver)
                                .chain([&row.actual, &row.expected])
                                .chain(&row.actual_receiver)
                                .chain(&row.expected_receiver)
                            {
                                budget.charge(value).map_err(|_| "repair.value_limit")?;
                            }
                            if rows.insert(key, row).is_some() {
                                return Err("repair.ambiguous_example".into());
                            }
                        }
                        Ok(())
                    })
                    .map_err(|e| located(path, &e))?;
            }
            Ok(rows)
        })
    }

    fn repair(self, path: &str, line: usize, mode: RepairMode<'_>) -> Result<Repair> {
        let (failure, trace) = self.file(path)?.trace_line(line)?;
        if failure.passed() {
            return Err(format!("{line} repair.passed"));
        }
        let files = self.files();
        let mut maps = BTreeMap::new();
        let mut seen = BTreeMap::new();
        let mut sites: Vec<RepairSite> = Vec::new();
        for step in contributing_steps(&failure, &trace.steps)? {
            let Some(&(owner, script)) = files.iter().find(|(_, s)| s.module_name() == step.module)
            else {
                continue;
            }; // Standard library.
            if !maps.contains_key(owner) {
                maps.insert(owner, script.expression_targets()?);
            }
            let map = &maps[owner];
            let Some(root) = map.root_at(&step.function, step.line) else {
                continue;
            };
            for target in std::iter::once(root).chain(map.index_of(root)) {
                let key = (owner, target.offset);
                if let Some(&i) = seen.get(&key) {
                    let site: &mut RepairSite = &mut sites[i];
                    site.hits += 1;
                    continue;
                }
                if sites.len() == MAX_SITES {
                    return Err("repair.site_limit".into());
                }
                seen.insert(key, sites.len());
                sites.push(RepairSite {
                    path: owner.into(),
                    target: target.id.clone(),
                    parent: (target.id != root.id).then(|| root.id.clone()),
                    function: target.function.clone(),
                    line: target.line,
                    offset: target.offset,
                    original: target.expression.clone(),
                    expected: target.expected.to_string(),
                    event: step.node.as_ref().ok_or("why.graph_required")?.id,
                    action: step.action.clone(),
                    value: (target.id == root.id).then(|| step.value.clone()).flatten(),
                    hits: 1,
                    tried: 0,
                    replacement: None,
                });
            }
        }
        let before = self.tests(None)?;
        let mut report = Repair {
            failure,
            files: files.len(),
            total: before.len(),
            failures: before.values().filter(|row| !row.passed()).count(),
            probes: 0,
            limited: false,
            sites,
        };
        let check = |site: &RepairSite, replacement: &str| -> Result<()> {
            let map = &maps[site.path.as_str()];
            let verify = |trial: Scope<'_>| -> Result<()> {
                // Discard a failed guess before running the rest of a large project.
                if matches!(mode, RepairMode::Probe)
                    && before.len() > 8
                    && !trial.file(path)?.test_example(line)?.passed()
                {
                    return Err("repair.example_failed".into());
                }
                trial.tests(Some(&before)).map(|_| ())
            };
            match self {
                Self::Single(_) => verify(Scope::Single(
                    &map.replace_checked(&site.target, replacement)?,
                )),
                Self::Project(p) => verify(Scope::Project(&p.replace_target(
                    &site.path,
                    map,
                    &site.target,
                    replacement,
                )?)),
            }
        };
        match mode {
            RepairMode::Inspect => {}
            RepairMode::Check {
                path,
                target,
                replacement,
            } => {
                let site = report
                    .sites
                    .iter_mut()
                    .find(|s| s.path == path && s.target == target)
                    .ok_or("repair.outside_slice")?;
                check(site, replacement)?;
                site.replacement = Some(replacement.into());
                site.tried = 1;
                report.probes = 1;
            }
            RepairMode::Probe => report.search(check),
        }
        Ok(report)
    }
}

fn located(path: &str, error: &str) -> String {
    if path.is_empty() {
        error.to_owned()
    } else {
        format!("{path}:{error}")
    }
}

impl Repair {
    fn search(&mut self, check: impl Fn(&RepairSite, &str) -> Result<()>) {
        let probes = self
            .sites
            .iter()
            .enumerate()
            // The same tokens are already tried on the enclosing expression.
            .filter(|(_, site)| site.parent.is_none())
            .map(|(i, site)| (i, rank::alternatives(&site.original, site.line)))
            .collect();
        (self.probes, self.limited) = rank::search(probes, |i, text| {
            let site = &mut self.sites[i];
            site.tried += 1;
            site.replacement = check(site, text).is_ok().then(|| text.to_owned());
            site.replacement.is_some()
        });
    }
}
