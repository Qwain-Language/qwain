//! Verify an observed change of the final candidate on adjacent integer
//! inputs. Only the author can turn that observation into a labeled example.
use super::{Candidate, EditTarget, Expansion, Session};
use crate::{
    answer::example, compare::probes, run::Evaluation, Goal, Program, Result, SearchBudget, Site,
    Trial, DEFAULT_STEPS,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryReport {
    pub candidate: usize,
    /// Distinct new calls, excluding the already verified examples.
    pub checked: usize,
    /// Distinct transitions already witnessed by two examples.
    pub covered: usize,
    pub outcome: BoundaryOutcome,
}

#[derive(Debug, Eq, PartialEq)]
pub enum BoundaryOutcome {
    Ask(BoundaryQuestion),
    Covered,
    NoTransitionFound,
    InputLimit,
    StepLimit { at: Site },
}

#[derive(Debug, Eq, PartialEq)]
pub struct Boundary {
    pub function: String,
    pub candidate: usize,
    /// The new input and the candidate's prediction, never an inferred label.
    pub args: Vec<i64>,
    pub actual: bool,
    /// The result on this adjacent input is the opposite.
    pub neighbor: Vec<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryQuestion {
    boundary: Boundary,
    journal: String,
}

impl BoundaryQuestion {
    pub fn boundary(&self) -> &Boundary {
        &self.boundary
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundaryAnswer {
    pub base: usize,
    pub revision: usize,
    pub boundary: Boundary,
    pub expected: bool,
    pub trial: Trial,
    pub edit: Candidate,
    pub rebased: Vec<(usize, usize)>,
    pub(super) journal_offset: usize,
}

impl BoundaryAnswer {
    pub fn rejected(&self) -> bool {
        self.expected != self.trial.actual
    }

    pub fn example(&self) -> String {
        example(&self.boundary.args, self.expected)
    }

    fn record(&self) -> String {
        let b = &self.boundary;
        let args = b.args.iter().map(|n| format!(" {n}")).collect::<String>();
        let neighbor = b
            .neighbor
            .iter()
            .map(|n| format!(" {n}"))
            .collect::<String>();
        let status = if self.rejected() { "reject" } else { "keep" };
        format!(
            "boundary {} {} {} {} {} {} {status}{args}{neighbor}\n",
            self.base, self.revision, b.candidate, b.function, self.expected, b.actual
        )
    }
}

/// A repair always refers to the current draft with the new example already
/// present. Clients can propose a typed expansion, never a replacement file.
#[derive(Debug)]
pub struct RepairRequest<'a> {
    pub revision: usize,
    pub source: &'a str,
    pub goal: &'a Goal,
    pub ordinal: usize,
    /// Open examples of the function under review, including the new label.
    pub examples: Vec<(Vec<i64>, bool)>,
    pub failure: &'a BoundaryAnswer,
}

struct Scan<'a> {
    program: &'a Program,
    entry: usize,
    run: Evaluation,
    inputs: usize,
    checked: usize,
    values: BTreeMap<Vec<i64>, bool>,
}

impl Scan<'_> {
    fn value(&mut self, args: &[i64]) -> Result<bool> {
        if let Some(&v) = self.values.get(args) {
            return Ok(v);
        }
        if self.checked == self.inputs {
            return Err(Site::START.error("limit.inputs"));
        }
        let v = self.run.call(self.program, self.entry, args)?;
        self.checked += 1;
        self.values.insert(args.to_vec(), v);
        Ok(v)
    }

    // Public examples come first in probes(). If only one endpoint is known,
    // the question is therefore always about its unlabelled neighbor.
    fn find(
        &mut self,
        candidate: usize,
        covered: &BTreeSet<(usize, i64, bool)>,
    ) -> Result<Option<Boundary>> {
        let function = &self.program.functions[self.entry];
        for (args, public) in probes(&[(self.program, self.entry)]) {
            let value = self.value(&args)?;
            for slot in 0..args.len() {
                for delta in [-1, 1] {
                    let Some(next) = args[slot].checked_add(delta) else {
                        continue;
                    };
                    let key = (
                        slot,
                        args[slot].min(next),
                        if delta == 1 { value } else { !value },
                    );
                    if covered.contains(&key) {
                        continue;
                    }
                    let mut neighbor = args.clone();
                    neighbor[slot] = next;
                    if self.value(&neighbor)? == value {
                        continue;
                    }
                    let (args, neighbor, actual) = if public {
                        (neighbor, args, !value)
                    } else {
                        (args, neighbor, value)
                    };
                    return Ok(Some(Boundary {
                        candidate,
                        function: function.name.clone(),
                        args,
                        neighbor,
                        actual,
                    }));
                }
            }
        }
        Ok(None)
    }
}

impl Session {
    /// Check the sole eligible branch. An edge is characterized by argument
    /// position, the lower endpoint, and the direction of the boolean change.
    pub fn boundary(
        &self,
        base: usize,
        function: &str,
        budget: SearchBudget,
    ) -> Result<BoundaryReport> {
        self.require_head(base)?;
        budget.validate()?;
        let (candidate, program) = self.sole_candidate()?;
        let entry = program.entry(function)?;
        // sole_candidate has already tested every example on this program.
        let values: BTreeMap<_, _> = program.functions[entry]
            .examples
            .iter()
            .map(|case| (case.args.clone(), case.expected))
            .collect();
        let mut covered = BTreeSet::new();
        for (args, &value) in &values {
            let mut other = args.clone();
            for (slot, &x) in args.iter().enumerate() {
                let Some(next) = x.checked_add(1) else {
                    continue;
                };
                other[slot] = next;
                if values.get(&other) == Some(&!value) {
                    covered.insert((slot, x, value));
                }
                other[slot] = x;
            }
        }
        let mut scan = Scan {
            program: &program,
            entry,
            run: Evaluation::new(budget.steps),
            inputs: budget.inputs,
            checked: 0,
            values,
        };
        let outcome = match scan.find(candidate, &covered) {
            Ok(Some(boundary)) => BoundaryOutcome::Ask(BoundaryQuestion {
                boundary,
                journal: self.journal.clone(),
            }),
            Ok(None) if covered.is_empty() => BoundaryOutcome::NoTransitionFound,
            Ok(None) => BoundaryOutcome::Covered,
            Err(e) if e.code == "limit.inputs" => BoundaryOutcome::InputLimit,
            Err(e) if e.code == "limit.steps" => BoundaryOutcome::StepLimit { at: e.at },
            Err(e) => return Err(e),
        };
        Ok(BoundaryReport {
            candidate,
            checked: scan.checked,
            covered: covered.len(),
            outcome,
        })
    }

    pub fn answer_boundary(
        &mut self,
        question: &BoundaryQuestion,
        expected: bool,
    ) -> Result<&BoundaryAnswer> {
        if question.journal != self.journal {
            return Err(Site::START.error("edit.stale_revision"));
        }
        let b = &question.boundary;
        self.commit_boundary(&b.function, &b.args, &b.neighbor, expected, Some(b))
    }

    // Replay the saved adjacent calls. The search order can evolve independently.
    pub(super) fn commit_boundary(
        &mut self,
        function: &str,
        args: &[i64],
        neighbor: &[i64],
        expected: bool,
        observed: Option<&Boundary>,
    ) -> Result<&BoundaryAnswer> {
        let (candidate, program) = self.sole_candidate()?;
        let entry = program.entry(function)?;
        if args.len() != program.functions[entry].arity
            || args.len() != neighbor.len()
            || args
                .iter()
                .zip(neighbor)
                .map(|(x, y)| u128::from(x.abs_diff(*y)))
                .sum::<u128>()
                != 1
        {
            return Err(Site::START.error("boundary.not_adjacent"));
        }
        let trial = program.recheck(function, args, expected)?;
        if Evaluation::new(DEFAULT_STEPS).call(&program, entry, neighbor)? == trial.actual {
            return Err(Site::START.error("boundary.no_change"));
        }
        let boundary = Boundary {
            function: function.into(),
            candidate,
            args: args.to_vec(),
            neighbor: neighbor.to_vec(),
            actual: trial.actual,
        };
        if observed.is_some_and(|b| *b != boundary) {
            return Err(Site::START.error("example.stale_observation"));
        }
        let edit = self.pending[self.lookup(self.revision(), candidate)?].clone();
        let mut answer = BoundaryAnswer {
            base: self.revision(),
            revision: self.next_id,
            boundary,
            expected,
            trial,
            edit,
            rebased: vec![],
            journal_offset: self.journal.len(),
        };
        let excluded = if answer.rejected() {
            std::slice::from_ref(&candidate)
        } else {
            &[]
        };
        answer.rebased =
            self.apply_example(function, args, expected, excluded, &answer.record())?;
        self.boundary_answers.push(answer);
        Ok(self.boundary_answers.last().unwrap())
    }

    pub fn repair_request(&self, base: usize) -> Result<RepairRequest<'_>> {
        self.require_head(base)?;
        let unavailable = Site::START.error("repair.not_required");
        let failure = self
            .boundary_answers
            .last()
            .filter(|a| a.revision == base && a.rejected())
            .ok_or(unavailable)?;
        if self.has_passing_candidate()? {
            return Err(unavailable);
        }
        let EditTarget::Goal(ordinal) = failure.edit.target else {
            return Err(unavailable);
        };
        let goal = self.inspect().get(ordinal - 1).ok_or(unavailable)?;
        if self.rewrite_request(base, &goal.function).is_ok() {
            return Err(goal.at.error("rewrite.required"));
        }
        let examples = crate::syntax::parse(self.source())?
            .into_iter()
            .find(|f| f.name == failure.boundary.function)
            .ok_or(unavailable)?
            .examples
            .into_iter()
            .map(|e| (e.args, e.expected))
            .collect();
        Ok(RepairRequest {
            revision: base,
            source: self.source(),
            goal,
            ordinal,
            examples,
            failure,
        })
    }

    /// Check the response against the entire updated specification before
    /// reserving an ID. Invalid or partial proposals do not consume the request.
    pub fn propose_repair(&mut self, base: usize, value: impl Into<Expansion>) -> Result<usize> {
        let ordinal = self.repair_request(base)?.ordinal;
        let candidate = self.plan_expansion(base, ordinal, value.into())?;
        self.preview(&candidate)?
            .check_replacement("repair.mismatch")?;
        let record = format!(
            "repair {base} {} {ordinal} {} {}\n",
            candidate.id, candidate.at.offset, candidate.value
        );
        self.record(candidate, record)
    }
}
