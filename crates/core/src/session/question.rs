//! Choose one new call for all passing siblings of a draft.
use super::{Session, Snapshot};
use crate::{
    answer::example, compare::probes, run::Evaluation, Program, Result, SearchBudget, Site, Trial,
    DEFAULT_STEPS,
};

#[derive(Debug, Eq, PartialEq)]
pub struct QuestionReport {
    pub eligible: Vec<usize>,
    pub drafts: Vec<usize>,
    pub failed: Vec<usize>,
    /// New inputs evaluated to completion on every eligible branch.
    pub checked: usize,
    pub outcome: QuestionOutcome,
}

#[derive(Debug, Eq, PartialEq)]
pub enum QuestionOutcome {
    Split(Question),
    TooFew,
    NoDifferenceFound,
    InputLimit,
    StepLimit { candidate: usize, at: Site },
}

/// A question is bound to the exact pending set, including edits that did
/// not advance the head. Only a completed search can construct one.
#[derive(Debug, Eq, PartialEq)]
pub struct Question {
    function: String,
    args: Vec<i64>,
    votes: Vec<(usize, bool)>,
    journal: String,
}

impl Question {
    pub fn function(&self) -> &str {
        &self.function
    }

    pub fn args(&self) -> &[i64] {
        &self.args
    }

    pub fn candidates(&self, result: bool) -> impl Iterator<Item = usize> + '_ {
        self.votes
            .iter()
            .filter_map(move |&(id, value)| (value == result).then_some(id))
    }

    pub fn balanced(&self) -> bool {
        self.candidates(true)
            .count()
            .abs_diff(self.candidates(false).count())
            <= 1
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct GroupAnswer {
    pub base: usize,
    pub revision: usize,
    pub function: String,
    pub args: Vec<i64>,
    pub expected: bool,
    /// Original candidate IDs, snapshot sources and results after adding the example.
    pub trials: Vec<(usize, Trial)>,
    /// Includes skipped drafts and previously failing siblings.
    pub rebased: Vec<(usize, usize)>,
    pub(super) journal_offset: usize,
}

impl GroupAnswer {
    pub fn example(&self) -> String {
        example(&self.args, self.expected)
    }

    pub fn excluded(&self) -> impl Iterator<Item = usize> + '_ {
        self.trials
            .iter()
            .filter_map(|(id, t)| (t.actual != self.expected).then_some(*id))
    }

    fn record(&self) -> String {
        let votes = self
            .trials
            .iter()
            .map(|(id, t)| {
                let keep = if t.actual == self.expected { '+' } else { '-' };
                format!("{keep}{id}={}", t.actual)
            })
            .collect::<Vec<_>>()
            .join(",");
        let args = self
            .args
            .iter()
            .map(|n| format!(" {n}"))
            .collect::<String>();
        format!(
            "group {} {} {} {} {votes}{args}\n",
            self.base, self.revision, self.function, self.expected
        )
    }
}

#[derive(Default)]
struct Candidates {
    passing: Vec<(usize, Program)>,
    drafts: Vec<usize>,
    failed: Vec<usize>,
}

impl Session {
    pub(super) fn has_passing_candidate(&self) -> Result<bool> {
        Ok(!self.candidates()?.passing.is_empty())
    }

    pub(super) fn sole_candidate(&self) -> Result<(usize, Program)> {
        let mut passing = self.candidates()?.passing;
        if passing.len() != 1 {
            return Err(Site::START.error("boundary.expected_single"));
        }
        Ok(passing.pop().unwrap())
    }

    fn candidates(&self) -> Result<Candidates> {
        let mut group = Candidates::default();
        for candidate in &self.pending {
            let id = candidate.id;
            let Snapshot::Ready(program) = self.preview(candidate)? else {
                group.drafts.push(id);
                continue;
            };
            // Failure to finish testing is not a negative vote.
            if program.test(DEFAULT_STEPS)?.iter().all(|row| row.passed()) {
                group.passing.push((id, program));
            } else {
                group.failed.push(id);
            }
        }
        Ok(group)
    }

    /// Minimize the largest possible remaining group. Ties keep the first
    /// generated input. A floor(n / 2) minority is a global optimum.
    pub fn question(
        &self,
        base: usize,
        function: &str,
        budget: SearchBudget,
    ) -> Result<QuestionReport> {
        self.require_head(base)?;
        budget.validate()?;
        if !crate::syntax::parse(self.source())?
            .iter()
            .any(|f| f.name == function)
        {
            return Err(Site::START.error("name.unknown_function"));
        }
        let Candidates {
            passing,
            drafts,
            failed,
        } = self.candidates()?;
        let mut report = QuestionReport {
            eligible: passing.iter().map(|(id, _)| *id).collect(),
            drafts,
            failed,
            checked: 0,
            outcome: QuestionOutcome::TooFew,
        };
        let n = passing.len();
        if n < 2 {
            return Ok(report);
        }

        // All edits in a session preserve signatures and example blocks.
        let entries = passing
            .iter()
            .map(|(_, p)| Ok((p, p.entry(function)?)))
            .collect::<Result<Vec<_>>>()?;
        let mut runs: Vec<_> = (0..n).map(|_| Evaluation::new(budget.steps)).collect();
        let mut best = None;
        let mut score = 0;
        let mut votes = Vec::with_capacity(n);
        for (args, public) in probes(&entries) {
            if public {
                continue;
            }
            if report.checked == budget.inputs {
                report.outcome = QuestionOutcome::InputLimit;
                return Ok(report);
            }
            votes.clear();
            let mut yes = 0;
            for (i, &(program, entry)) in entries.iter().enumerate() {
                let candidate = report.eligible[i];
                let value = match runs[i].call(program, entry, &args) {
                    Ok(value) => value,
                    Err(e) if e.code == "limit.steps" => {
                        report.outcome = QuestionOutcome::StepLimit {
                            candidate,
                            at: e.at,
                        };
                        return Ok(report);
                    }
                    Err(e) => return Err(e),
                };
                votes.push((candidate, value));
                yes += usize::from(value);
            }
            report.checked += 1;
            let minority = yes.min(n - yes);
            if minority > score {
                score = minority;
                best = Some((args, votes.clone()));
                if score == n / 2 {
                    break;
                }
            }
        }
        report.outcome = match best {
            None => QuestionOutcome::NoDifferenceFound,
            Some((args, votes)) => QuestionOutcome::Split(Question {
                function: function.into(),
                args,
                votes,
                journal: self.journal.clone(),
            }),
        };
        Ok(report)
    }

    /// Recheck every participant before excluding any of them. No implicit accept.
    pub fn answer_question(&mut self, question: &Question, expected: bool) -> Result<&GroupAnswer> {
        if question.journal != self.journal {
            return Err(Site::START.error("edit.stale_revision"));
        }
        self.commit_group(
            &question.function,
            &question.args,
            expected,
            Some(&question.votes),
        )
    }

    /// During replay the canonical record is checked against the recomputed
    /// votes. The generator and its choice of tie-breaks are not part of replay.
    pub(super) fn commit_group(
        &mut self,
        function: &str,
        args: &[i64],
        expected: bool,
        votes: Option<&[(usize, bool)]>,
    ) -> Result<&GroupAnswer> {
        let mut trials = Vec::new();
        for (id, program) in self.candidates()?.passing {
            trials.push((id, program.recheck(function, args, expected)?));
        }
        if let Some(votes) = votes {
            if trials
                .iter()
                .map(|(id, t)| (*id, t.actual))
                .ne(votes.iter().copied())
            {
                return Err(Site::START.error("example.stale_observation"));
            }
        }
        let mut answer = GroupAnswer {
            base: self.revision(),
            revision: self.next_id,
            function: function.into(),
            args: args.to_owned(),
            expected,
            trials,
            rebased: vec![],
            journal_offset: self.journal.len(),
        };
        let excluded: Vec<_> = answer.excluded().collect();
        if excluded.is_empty() || excluded.len() == answer.trials.len() {
            return Err(Site::START.error("example.no_divergence"));
        }
        answer.rebased =
            self.apply_example(function, args, expected, &excluded, &answer.record())?;
        self.group_answers.push(answer);
        Ok(self.group_answers.last().unwrap())
    }
}
