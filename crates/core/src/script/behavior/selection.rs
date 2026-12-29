//! Ask about one observable value at a time. Every request starts with the
//! original failing snapshot and replays the questions the user actually saw.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_REPAIRS: usize = 8;

#[derive(Debug)]
pub struct RepairSelection {
    /// Zero-based positions in the original proposal list, in submission order.
    pub remaining: Vec<usize>,
    pub examples: Vec<String>,
    pub question: Option<String>,
    /// The caller with all answered examples. Only present for a unique winner.
    pub source: Option<String>,
    pub total: usize,
}

impl Script {
    pub fn narrow_repairs(
        &self,
        line: usize,
        name: &str,
        proposals: &[RepairMode<'_>],
        answers: &[(&str, i64)],
    ) -> Result<RepairSelection> {
        with_stack(|| Base::Single(self).select("", line, name, proposals, answers))
    }

    pub fn narrow_with_answers(
        &self,
        line: usize,
        name: &str,
        proposals: &[RepairMode<'_>],
        answers: &[(&str, BehaviorAnswer)],
    ) -> Result<RepairSelection> {
        with_stack(|| Base::Single(self).select("", line, name, proposals, answers))
    }
}

impl Snapshot {
    pub fn narrow_repairs(
        &self,
        path: &str,
        line: usize,
        name: &str,
        proposals: &[RepairMode<'_>],
        answers: &[(&str, i64)],
    ) -> Result<RepairSelection> {
        with_stack(|| Base::Project(self).select(path, line, name, proposals, answers))
    }

    pub fn narrow_with_answers(
        &self,
        path: &str,
        line: usize,
        name: &str,
        proposals: &[RepairMode<'_>],
        answers: &[(&str, BehaviorAnswer)],
    ) -> Result<RepairSelection> {
        with_stack(|| Base::Project(self).select(path, line, name, proposals, answers))
    }
}

enum Base<'a> {
    Single(&'a Script),
    Project(&'a Snapshot),
}

enum Trial {
    Single(Box<Script>),
    Project(Snapshot),
}

impl Trial {
    fn file(&self, path: &str) -> Result<&Script> {
        match self {
            Self::Single(s) => Ok(s),
            Self::Project(p) => p.file(path),
        }
    }

    fn check(&self, path: &str, source: &str, total: usize) -> Result<Vec<ExampleResult>> {
        match self {
            Self::Single(_) => {
                let rows = Script::parse(source)?.test_typed_all()?;
                if rows.len() != total {
                    return Err("question.survivors_changed".into());
                }
                Ok(rows)
            }
            Self::Project(p) => p.check_caller(path, source, total),
        }
    }
}

impl Base<'_> {
    fn select(
        &self,
        path: &str,
        line: usize,
        name: &str,
        proposals: &[RepairMode<'_>],
        answers: &[(&str, impl Copy + Into<BehaviorAnswer>)],
    ) -> Result<RepairSelection> {
        if !(2..=MAX_REPAIRS).contains(&proposals.len()) || answers.len() >= proposals.len() {
            return Err("behavior.group_size".into());
        }
        let mut guards = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut trials = Vec::new();
        let mut total = 0;
        for &mode in proposals {
            let RepairMode::Check {
                path: file,
                target,
                replacement,
            } = mode
            else {
                return Err("repair.proposal_required".into());
            };
            if !seen.insert((file, target, replacement)) {
                return Err("behavior.duplicate_repair".into());
            }
            let (report, trial) = match self {
                Self::Single(s) => (
                    s.repair(line, mode)?,
                    Trial::Single(Box::new(
                        s.expression_targets()?
                            .replace_checked(target, replacement)?,
                    )),
                ),
                Self::Project(p) => (
                    p.repair(path, line, mode)?,
                    Trial::Project(p.replace_expression(file, target, replacement)?),
                ),
            };
            total = report.total;
            let site = report
                .sites
                .iter()
                .find(|s| s.replacement.is_some())
                .ok_or("repair.outside_slice")?;
            let edited = trial
                .file(file)?
                .functions
                .get(&site.function)
                .ok_or("question.function")?;
            let caller = trial.file(path)?.behavior_function(name)?;
            // Collect separately so proposal order cannot decide which guards fit.
            for f in [edited, caller] {
                let mut values = Vec::new();
                guard_literals(&f.body, &mut values);
                guards.extend(values);
            }
            trials.push(trial);
        }
        let callers = trials
            .iter()
            .map(|t| t.file(path))
            .collect::<Result<Vec<_>>>()?;
        let probes = observe(&callers, name, guards)?;
        let mut state = RepairSelection {
            remaining: (0..trials.len()).collect(),
            examples: Vec::new(),
            question: None,
            source: None,
            total,
        };
        let mut history = answers.iter();
        while state.remaining.len() > 1 {
            let Some(split) = probes
                .iter()
                .filter_map(|p| p.split(&state.remaining))
                .min_by_key(|s| s.cost)
            else {
                break;
            };
            let question = split.input.render(split.first, split.field.as_deref());
            let Some(&(shown, answer)) = history.next() else {
                state.question = Some(question);
                break;
            };
            if question != shown {
                return Err("question.stale_revision".into());
            }
            let answer = answer.into();
            callers[0].ensure_answer(name, split.field.as_deref(), answer)?;
            state
                .examples
                .push(question.replace('?', &answer.to_string()));
            state.total += 1;
            let text = state.examples.join("\n");
            let mut remaining = Vec::new();
            let mut candidate = None;
            for (&i, vote) in state.remaining.iter().zip(split.votes) {
                let source = callers[i].insert_example(name, &text)?;
                let rows = trials[i].check(path, &source, state.total)?;
                let added = rows
                    .iter()
                    .rfind(|r| r.function == name)
                    .ok_or("behavior.missing_example")?;
                if added.inputs != split.input.args
                    || added.receiver != split.input.receiver
                    || added.passed() != (answer == vote)
                    || rows.iter().any(|r| !r.passed() && r.line != added.line)
                {
                    return Err("question.survivors_changed".into());
                }
                if added.passed() {
                    remaining.push(i);
                    candidate = Some(source);
                }
            }
            if remaining.len() == 1 {
                state.source = candidate;
            }
            state.remaining = remaining;
        }
        if history.next().is_some() {
            return Err("question.stale_revision".into());
        }
        Ok(state)
    }
}

struct Probe {
    input: Input,
    outcomes: Vec<Option<Observation>>,
}

fn observe(callers: &[&Script], name: &str, guards: BTreeSet<i64>) -> Result<Vec<Probe>> {
    let seeds: Vec<_> = callers[0]
        .test()?
        .into_iter()
        .filter(|r| r.function == name)
        .map(|r| Input {
            args: r.inputs,
            receiver: r.receiver,
        })
        .collect();
    let mut budgets: Vec<_> = callers.iter().map(|s| Budget::new(s)).collect();
    let mut retained = Vm::new(callers[0], &[], None);
    let mut probes: Vec<Probe> = Vec::new();
    let guards: Vec<_> = guards.into_iter().take(WIDTH_LIMIT).collect();
    for input in probe_inputs(callers[0], &callers[0].functions[name], &seeds, &guards) {
        if probes.len() == PROBE_LIMIT {
            break;
        }
        if seeds.contains(&input) || probes.iter().any(|p| p.input == input) {
            continue;
        }
        let outcomes = budgets
            .iter_mut()
            .map(|b| b.run(name, &input))
            .collect::<Result<Vec<_>>>()?;
        for v in input.args.iter().chain(&input.receiver) {
            retained.charge(v)?;
        }
        for outcome in outcomes.iter().flatten() {
            retained.charge(&outcome.result)?;
            if let Some(v) = &outcome.receiver {
                retained.charge(v)?;
            }
        }
        probes.push(Probe { input, outcomes });
    }
    Ok(probes)
}

struct Split<'a> {
    input: &'a Input,
    first: &'a Observation,
    field: Option<String>,
    votes: Vec<BehaviorAnswer>,
    cost: (usize, usize),
}

impl Probe {
    fn split(&self, remaining: &[usize]) -> Option<Split<'_>> {
        // A runtime error never counts as a vote. Reconsider the input on
        // later rounds if the offending proposal has since been ruled out.
        let first = self.outcomes[remaining[0]].as_ref()?;
        let mut difference = None;
        let mut votes = vec![None; remaining.len()];
        for (vote, &i) in votes.iter_mut().zip(remaining) {
            let other = self.outcomes[i].as_ref()?;
            if first.result == other.result && first.receiver == other.receiver {
                continue;
            }
            let (field, [a, b]) = single_difference(first, other)?;
            if *difference.get_or_insert((field.clone(), a)) != (field, a) {
                return None;
            }
            *vote = Some(b);
        }
        let (field, same) = difference?;
        let votes: Vec<_> = votes.into_iter().map(|v| v.unwrap_or(same)).collect();
        let mut counts = BTreeMap::new();
        for v in &votes {
            *counts.entry(v).or_insert(0usize) += 1;
        }
        // Minimize worst-case survivors, then expected survivors under
        // equal weights. Keep the earliest input for a deterministic tie.
        let cost = (
            *counts.values().max()?,
            counts.values().map(|n| n * n).sum(),
        );
        Some(Split {
            input: &self.input,
            first,
            field,
            votes,
            cost,
        })
    }
}
