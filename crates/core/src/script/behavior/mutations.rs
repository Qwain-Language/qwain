//! Change one checked expression at a time. A surviving change is an
//! observation about the examples, never a verdict on either implementation.
use super::{audit, guard_literals, Snapshot};
use crate::script::{
    expr, with_stack, CallObserver, Env, ExampleResult, ExpressionTarget, Function, Result, Script,
    Value, Vm,
};
use std::collections::BTreeMap;

mod callers;
mod operators;
mod pair;
pub use pair::{MutationDecision, MutationPair, PairPrompt, PairRepair};
mod probes;

const MAX_MUTATIONS: usize = 64;
const MAX_EXAMPLES: usize = 512;
const MAX_REPLAYS: usize = 4096;

#[derive(Debug)]
pub struct MutationReport {
    pub examples: usize,
    pub changes: Vec<Mutation>,
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct MutationCaller {
    pub path: String,
    pub function: String,
    pub line: usize,
}

#[derive(Debug)]
pub struct Mutation {
    pub path: String,
    pub function: String,
    pub line: usize,
    /// Zero-based UTF-8 byte offset of the fragment in the original file.
    pub offset: usize,
    pub before: String,
    pub after: String,
    /// First example whose execution reached a helper without examples of its own.
    /// This is distinct from the example (if any) that detected the edit.
    pub via: Option<MutationCaller>,
    pub outcome: MutationOutcome,
    /// A second example for a directly tested function with no callers to check.
    pub contrast: Option<MutationOutcome>,
    /// Independent checks at the boundaries exercised by existing examples.
    pub callers: Vec<MutationImpact>,
}

#[derive(Debug)]
pub struct MutationImpact {
    pub caller: MutationCaller,
    pub outcome: MutationOutcome,
    /// A separate, optional search varying one coordinate of the first example.
    pub contrast: Option<MutationOutcome>,
}

#[derive(Debug)]
pub enum MutationOutcome {
    Detected {
        path: String,
        line: usize,
    },
    /// Same return value on every declared input, in both interpreters.
    Equivalent {
        inputs: usize,
    },
    /// A replayed example distinguishes the two implementations.
    Uncovered {
        search: MutationSearch,
        witness: MutationWitness,
    },
    /// Neither a replayed difference nor a completed proof.
    Unknown {
        search: MutationSearch,
        reason: &'static str,
    },
    Incomplete(String),
}

#[derive(Debug, Default)]
pub struct MutationSearch {
    pub probes: usize,
    /// Pairs for which both implementations returned comparable values.
    pub compared: usize,
    pub domain_size: Option<usize>,
}

#[derive(Debug)]
pub struct MutationWitness {
    /// A replayed observation of the original, still subject to human review.
    pub example: String,
    pub changed_result: String,
    /// Parameter or field changed relative to the first example.
    pub varied: Option<String>,
    /// Both versions were given the same record returned by the original.
    pub from_result: bool,
    original_result: Box<Value>,
    /// For a caller example, did both runs invoke the edited function on the
    /// exact arguments of the direct witness? Other calls may also contribute.
    pub same_input: Option<bool>,
    inputs: Vec<Value>,
}

#[derive(Debug, Default)]
pub struct MutationCounts {
    pub detected: usize,
    pub equivalent: usize,
    pub uncovered: usize,
    pub unknown: usize,
    pub incomplete: usize,
}

impl MutationReport {
    pub fn counts(&self) -> MutationCounts {
        let mut counts = MutationCounts::default();
        for change in &self.changes {
            match change.outcome {
                MutationOutcome::Detected { .. } => counts.detected += 1,
                MutationOutcome::Equivalent { .. } => counts.equivalent += 1,
                MutationOutcome::Uncovered { .. } => counts.uncovered += 1,
                MutationOutcome::Unknown { .. } => counts.unknown += 1,
                MutationOutcome::Incomplete(_) => counts.incomplete += 1,
            }
        }
        counts
    }

    pub fn status(&self) -> &'static str {
        let counts = self.counts();
        if self.truncated || counts.incomplete > 0 {
            "incomplete"
        } else if self.changes.is_empty() {
            "no_changes"
        } else if counts.uncovered > 0 {
            "uncovered"
        } else if counts.unknown > 0 {
            "unknown"
        } else if counts.equivalent == 0 {
            "detected"
        } else if counts.detected == 0 {
            "equivalent"
        } else {
            "resolved"
        }
    }
}

impl Snapshot {
    /// Test the reachable graph first, then replay it for each independent edit.
    /// The optional name restricts edits only, never the examples used as evidence.
    pub fn mutation_audit(&self, function: Option<&str>) -> Result<MutationReport> {
        with_stack(|| audit(self, function))
    }
}

#[derive(Default)]
struct Target {
    via: Option<MutationCaller>,
    seeds: probes::Seeds,
    links: callers::Links,
}

// Keys are declaration owners, not import sites or unqualified global names.
// None means selected but not yet reached by any example.
type Targets<'a> = BTreeMap<&'a str, BTreeMap<&'a str, Option<Target>>>;

struct Calls<'a, 'b> {
    targets: &'a mut Targets<'b>,
    remaining: &'a mut usize,
    root: &'a callers::Root<'a>,
    index: usize,
    line: usize,
}

impl CallObserver for Calls<'_, '_> {
    fn observe(&mut self, module: &str, f: &Function, env: &Env) {
        if f.standard.is_some() || (module == self.root.module && f.name == self.root.name) {
            return;
        }
        let Some(slot) = self
            .targets
            .get_mut(module)
            .and_then(|m| m.get_mut(f.name.as_str()))
        else {
            return;
        };
        let target = slot.get_or_insert_with(|| Target {
            via: Some(self.root.location(self.line)),
            ..Target::default()
        });
        target
            .links
            .remember(self.root, self.index, self.line, f, env);
        if f.examples.is_empty() && *self.remaining > 0 && target.seeds.remember_call(f, env) {
            *self.remaining -= 1;
        }
    }
}

fn baseline<'a>(base: &'a Snapshot, targets: &mut Targets<'_>) -> Result<Vec<callers::Root<'a>>> {
    let mut remaining = MAX_EXAMPLES;
    let mut roots = vec![];
    for (path, script) in base.files() {
        for f in script.local_functions().filter(|f| !f.examples.is_empty()) {
            let plan = script
                .example_plan(&f.name)
                .map_err(|e| format!("{path} {e}"))?;
            let mut root = callers::Root::new(base, path, script, f);
            for case in &f.examples {
                let mut calls = Calls {
                    targets,
                    remaining: &mut remaining,
                    root: &root,
                    index: roots.len(),
                    line: case.line,
                };
                let mut vm = Vm::new(script, &[], None);
                vm.call_observer = Some(&mut calls);
                let (row, _) = script
                    .check_case_in(f, case, Some(&plan), &mut vm)
                    .map_err(|e| format!("{path} {e}"))?;
                if !row.passed() {
                    return Err(format!("mutations.baseline_failed {path}:{}", row.line));
                }
                if let Some(Some(target)) = targets
                    .get_mut(script.module_name())
                    .and_then(|m| m.get_mut(f.name.as_str()))
                {
                    target.seeds.remember(&row);
                }
                root.seeds.remember(&row);
            }
            roots.push(root);
        }
    }
    Ok(roots)
}

fn audit(base: &Snapshot, filter: Option<&str>) -> Result<MutationReport> {
    let selected = |f: &Function| filter.is_none_or(|name| f.name == name);
    let mut examples = 0;
    let mut names = 0;
    let mut selected_targets = Targets::new();
    for (_, script) in base.files() {
        for f in script.local_functions() {
            examples += f.examples.len();
            if selected(f) {
                names += 1;
                selected_targets
                    .entry(script.module_name())
                    .or_default()
                    .insert(&f.name, (!f.examples.is_empty()).then(Target::default));
            }
        }
    }
    if filter.is_some() && names != 1 {
        return Err(if names == 0 {
            "mutations.unknown_function"
        } else {
            "mutations.ambiguous_function"
        }
        .into());
    }
    if examples == 0 {
        return Err("mutations.no_examples".into());
    }
    if examples > MAX_EXAMPLES {
        return Err("mutations.example_limit".into());
    }
    let roots = baseline(base, &mut selected_targets)?;
    if selected_targets
        .values()
        .all(|m| m.values().all(Option::is_none))
    {
        return Err("mutations.no_examples".into());
    }

    let mut fuel = probes::Budget::default();
    let mut report = local_changes(base, &selected_targets, examples, &mut fuel)?;
    // Caller probes only spend fuel left after local checks, including when
    // a change limit truncated the original audit.
    callers::check(base, &selected_targets, &roots, &mut report, &mut fuel)?;
    Ok(report)
}

fn local_changes(
    base: &Snapshot,
    selected_targets: &Targets<'_>,
    examples: usize,
    fuel: &mut probes::Budget,
) -> Result<MutationReport> {
    let mut report = MutationReport {
        examples,
        changes: vec![],
        truncated: false,
    };
    // Preserve the original order and budgets for direct examples first.
    for indirect in [false, true] {
        for (path, script) in base.files() {
            let Some(local) = selected_targets.get(script.module_name()) else {
                continue;
            };
            if !local
                .values()
                .flatten()
                .any(|t| t.via.is_some() == indirect)
            {
                continue;
            }
            let targets = script.expression_targets()?;
            for site in targets
                .roots()
                .filter(|s| s.examples.is_empty() == indirect)
            {
                let Some(Some(target)) = local.get(site.function.as_str()) else {
                    continue;
                };
                for edit in operators::changes(site)? {
                    if report.changes.len() == MAX_MUTATIONS
                        || (report.changes.len() + 1) * examples > MAX_REPLAYS
                    {
                        report.truncated = true;
                        return Ok(report);
                    }
                    let mut run = || {
                        let changed =
                            base.replace_target(path, &targets, &site.id, &edit.replacement)?;
                        if let Some((path, line)) = replay(base, &changed)? {
                            return Ok(MutationOutcome::Detected { path, line });
                        }
                        target.seeds.search(
                            base,
                            &changed,
                            path,
                            &site.function,
                            probes::Goal::Local(edit.boundary),
                            fuel,
                        )
                    };
                    report.changes.push(Mutation {
                        path: path.into(),
                        function: site.function.clone(),
                        line: site.line,
                        offset: edit.offset,
                        before: edit.before,
                        after: edit.after,
                        via: target.via.clone(),
                        callers: vec![],
                        contrast: None,
                        outcome: run().unwrap_or_else(MutationOutcome::Incomplete),
                    });
                }
            }
        }
    }
    Ok(report)
}

// Stream the rows. A suite may contain large, unrelated expected values.
// Engine errors and resource limits never count as a detected change.
fn replay(base: &Snapshot, changed: &Snapshot) -> Result<Option<(String, usize)>> {
    let mut failure = None;
    for (path, script) in changed.files() {
        let original = base.file(path)?;
        script
            .visit_typed_examples(|row| {
                if !row.passed() && failure.is_none() {
                    // The edit might have changed the input or the assertion
                    // itself. Only a fixed requirement can catch an edit.
                    let f = original.local_function(&row.function)?;
                    let case = f
                        .examples
                        .iter()
                        .find(|e| e.line == row.line)
                        .ok_or("mutations.missing_example")?;
                    let mut vm = Vm::new(original, &[], None);
                    vm.line = case.line;
                    let before = vm.expectation(case)?;
                    if !before.matches(&row) {
                        return Err(format!("mutations.changed_example {}", row.line));
                    }
                    failure = Some((path.to_owned(), row.line));
                }
                Ok(())
            })
            .map_err(|e| format!("{path} {e}"))?;
    }
    Ok(failure)
}
