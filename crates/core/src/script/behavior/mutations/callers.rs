//! Follow a verified edit back to a function whose examples actually called
//! the edited declaration. Never infer the final answer from an inner value.
use super::*;
use crate::script::behavior::gaps::Slot;

const MAX_CALLERS: usize = 4;

pub(super) struct Root<'a> {
    path: &'a str,
    pub module: &'a str,
    pub name: &'a str,
    rank: u8,
    pub seeds: probes::Seeds,
}

impl<'a> Root<'a> {
    pub fn new(base: &Snapshot, path: &'a str, script: &'a Script, f: &'a Function) -> Self {
        Self {
            path,
            module: script.module_name(),
            name: &f.name,
            rank: if f.exported {
                0
            } else if path == base.entry() {
                1
            } else {
                2
            },
            seeds: probes::Seeds::default(),
        }
    }

    pub fn location(&self, line: usize) -> MutationCaller {
        MutationCaller {
            path: self.path.into(),
            function: self.name.into(),
            line,
        }
    }
}

struct Link {
    rank: u8,
    index: usize,
    line: usize,
    // A numeric value actually passed to the helper. It can suggest an
    // offset or a scaling factor, never a proof of either relationship.
    observed: Option<i64>,
}

#[derive(Default)]
pub(super) struct Links(Vec<Link>);

impl Links {
    pub fn remember(
        &mut self,
        root: &Root<'_>,
        index: usize,
        line: usize,
        f: &Function,
        env: &Env,
    ) {
        if self.0.iter().any(|link| link.index == index) {
            return;
        }
        let pos = self.0.partition_point(|link| link.rank <= root.rank);
        if pos == MAX_CALLERS {
            return;
        }
        let observed = match f.params.as_slice() {
            [p] => match env.vars.get(&p.name) {
                Some(Value::Int(n)) => Some(*n),
                _ => None,
            },
            _ => None,
        };
        self.0.insert(
            pos,
            Link {
                rank: root.rank,
                index,
                line,
                observed,
            },
        );
        self.0.truncate(MAX_CALLERS);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Focus<'a> {
    module: &'a str,
    name: &'a str,
    inputs: &'a [Value],
    observed: Option<i64>,
}

pub(super) struct Watch<'a> {
    pub focus: Focus<'a>,
    pub matched: bool,
}

impl CallObserver for Watch<'_> {
    fn observe(&mut self, module: &str, f: &Function, env: &Env) {
        if !self.matched && module == self.focus.module && f.name == self.focus.name {
            self.matched = f.params.len() == self.focus.inputs.len()
                && f.params
                    .iter()
                    .zip(self.focus.inputs)
                    .all(|(p, v)| env.vars.get(&p.name) == Some(v));
        }
    }
}

pub(super) fn check(
    base: &Snapshot,
    targets: &Targets<'_>,
    roots: &[Root<'_>],
    report: &mut MutationReport,
    fuel: &mut probes::Budget,
) -> Result<()> {
    for edit in &mut report.changes {
        let MutationOutcome::Uncovered { witness, .. } = &edit.outcome else {
            continue;
        };
        let script = base.file(&edit.path)?;
        let module = script.module_name();
        let Some(Some(target)) = targets
            .get(module)
            .and_then(|m| m.get(edit.function.as_str()))
        else {
            return Err("mutations.missing_target".into());
        };
        if target.links.0.is_empty() {
            continue;
        }
        let changed = revised(base, edit)?;
        for link in &target.links.0 {
            let root = &roots[link.index];
            let focus = Focus {
                module,
                name: &edit.function,
                inputs: &witness.inputs,
                observed: link.observed,
            };
            let outcome = root
                .seeds
                .search(
                    base,
                    &changed,
                    root.path,
                    root.name,
                    probes::Goal::Caller(focus),
                    fuel,
                )
                .unwrap_or_else(MutationOutcome::Incomplete);
            let done = matches!(outcome, MutationOutcome::Uncovered { .. });
            edit.callers.push(MutationImpact {
                caller: root.location(link.line),
                outcome,
                contrast: None,
            });
            if done {
                break;
            }
        }
    }

    // Only spend the remaining budget after *every* edit has had its first
    // caller search. Keep an existing witness even if a follow-up fails.
    for edit in &mut report.changes {
        let MutationOutcome::Uncovered { witness, .. } = &edit.outcome else {
            continue;
        };
        let (path, name, outcome, focus) = match edit.callers.last() {
            Some(impact) => {
                let focus = Focus {
                    module: base.file(&edit.path)?.module_name(),
                    name: &edit.function,
                    inputs: &witness.inputs,
                    observed: None,
                };
                (
                    &impact.caller.path,
                    &impact.caller.function,
                    &impact.outcome,
                    Some(focus),
                )
            }
            None => (&edit.path, &edit.function, &edit.outcome, None),
        };
        let MutationOutcome::Uncovered {
            search: prior,
            witness: first,
        } = outcome
        else {
            // A local difference alone cannot establish a second caller example.
            continue;
        };
        let Some(root) = roots.iter().find(|r| r.path == path && r.name == name) else {
            continue;
        };
        let goal = probes::Goal::Contrast {
            focus,
            first,
            prior,
        };
        let outcome = revised(base, edit)
            .and_then(|next| root.seeds.search(base, &next, path, name, goal, fuel))
            .unwrap_or_else(MutationOutcome::Incomplete);
        if let Some(impact) = edit.callers.last_mut() {
            impact.contrast = Some(outcome);
        } else {
            edit.contrast = Some(outcome);
        }
    }
    Ok(())
}

// Recreate only this checked edit. Retaining a snapshot for every surviving
// change would keep whole projects alive between the two search passes.
pub(super) fn revised(base: &Snapshot, edit: &Mutation) -> Result<Snapshot> {
    let mut source = base.file(&edit.path)?.source().to_owned();
    let range = edit.offset..edit.offset + edit.before.len();
    if source.get(range.clone()) != Some(&edit.before) {
        return Err("mutations.stale_edit".into());
    }
    source.replace_range(range, &edit.after);
    base.with_source(&edit.path, &source)
}

// Try whole arguments, then individual values, including flat record fields.
// Keep suggestions small and bounded even if every guess violates a type.
impl Focus<'_> {
    pub fn project(self, seeds: &[Vec<Value>], mut push: impl FnMut(Vec<Value>) -> bool) -> bool {
        if push(self.inputs.to_vec()) {
            return true;
        }
        let mut attempts = 0;
        let mut offer = |args: Vec<Value>| {
            attempts += 1;
            if attempts > 256 || push(args.clone()) {
                return true;
            }
            // A membership flag or a coupon can hide the difference on
            // every seed. Keep the candidate amount while toggling one flag.
            for slot in coordinates(&args) {
                if let Value::Bool(v) = slot.get(&args) {
                    let mut alternate = args.clone();
                    slot.set(&mut alternate, &Value::Bool(!v));
                    attempts += 1;
                    if attempts > 256 || push(alternate) {
                        return true;
                    }
                }
            }
            false
        };
        let values = coordinates(self.inputs);
        for seed in seeds {
            let slots = coordinates(seed);
            for &slot in &values {
                let v = slot.get(self.inputs);
                for &at in &slots {
                    if std::mem::discriminant(at.get(seed)) != std::mem::discriminant(v) {
                        continue;
                    }
                    let mut args = seed.clone();
                    at.set(&mut args, v);
                    if offer(args) {
                        return true;
                    }
                }
            }
            for &slot in &values {
                let Value::Int(goal) = *slot.get(self.inputs) else {
                    continue;
                };
                for &at in &slots {
                    let Value::Int(start) = *at.get(seed) else {
                        continue;
                    };
                    // Try neutral values for other factors or summands.
                    for n in [1, 0] {
                        let mut args = seed.clone();
                        for &slot in &slots {
                            if matches!(slot.get(seed), Value::Int(_)) {
                                slot.set(&mut args, &Value::Int(n));
                            }
                        }
                        at.set(&mut args, &Value::Int(goal));
                        if offer(args) {
                            return true;
                        }
                    }
                    if let Some(seen) = self.observed {
                        let (x, y, z) = (i128::from(start), i128::from(seen), i128::from(goal));
                        for guess in [Some(x + z - y), (x * z).checked_div(y)]
                            .into_iter()
                            .flatten()
                        {
                            if let Ok(n) = i64::try_from(guess) {
                                let mut args = seed.clone();
                                at.set(&mut args, &Value::Int(n));
                                if offer(args) {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
        false
    }
}

pub(super) fn coordinates(values: &[Value]) -> Vec<Slot> {
    let mut slots = Vec::new();
    for (index, v) in values.iter().enumerate() {
        slots.push(Slot { index, field: None });
        if let Value::Record(_, fields) = v {
            slots.extend((0..fields.len()).map(|i| Slot {
                index,
                field: Some(i),
            }));
        }
    }
    slots
}
