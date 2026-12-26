//! Replayable, single-file editing sessions. Only a client can move the head.
use crate::{
    analyze, Analysis, Goal, Logic, Outcome, Program, Result, SearchBudget, SearchReport, Site,
};

mod answer;
mod boundary;
mod expansion;
mod journal;
mod question;
mod rewrite;
pub use answer::Answer;
pub use boundary::{
    Boundary, BoundaryAnswer, BoundaryOutcome, BoundaryQuestion, BoundaryReport, RepairRequest,
};
pub use expansion::{Expansion, ExpansionKind, Literal};
pub use journal::MAX_JOURNAL;
pub use question::{GroupAnswer, Question, QuestionOutcome, QuestionReport};
pub use rewrite::RewriteRequest;

const MAX_PENDING: usize = 32;
const MAX_CANDIDATES: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditTarget {
    Goal(usize),
    Body(String),
    Rewrite { goal: usize, original: String },
}

/// A candidate is a delta from the current revision. IDs are local to the journal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    pub id: usize,
    pub base: usize,
    pub target: EditTarget,
    pub value: Expansion,
    /// Generated Qwain tokens and their exact site in the parent revision.
    pub text: String,
    pub at: Site,
    replaced: usize,
}

/// One resolved edit and its original goal.
#[derive(Debug)]
pub struct Decision {
    pub candidate: Candidate,
    pub target: Goal,
    journal_offset: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Checks {
    Draft { remaining: usize },
    NoExamples,
    Tested(Vec<Outcome>),
}

enum Snapshot {
    Draft { source: String, goals: Vec<Goal> },
    Ready(Program),
}

impl Snapshot {
    fn parse(source: &str) -> Result<Self> {
        match analyze(source)? {
            Analysis::Ready(program) => Ok(Self::Ready(program)),
            Analysis::Draft(goals) => Ok(Self::Draft {
                source: source.into(),
                goals,
            }),
        }
    }

    fn goals(&self) -> &[Goal] {
        match self {
            Self::Draft { goals, .. } => goals,
            Self::Ready(_) => &[],
        }
    }

    fn program(&self) -> Result<&Program> {
        match self {
            Self::Ready(program) => Ok(program),
            Self::Draft { goals, .. } => Err(goals[0].at.error("edit.incomplete")),
        }
    }

    fn check_replacement(&self, mismatch: &'static str) -> Result<()> {
        for row in self.program()?.test(crate::DEFAULT_STEPS)? {
            if !row.passed() {
                return Err(row.at.error(mismatch));
            }
        }
        Ok(())
    }

    fn checks(&self, steps: usize) -> Result<Checks> {
        match self {
            Self::Draft { goals, .. } => Ok(Checks::Draft {
                remaining: goals.len(),
            }),
            Self::Ready(program) => {
                let rows = program.test(steps)?;
                if rows.is_empty() {
                    Ok(Checks::NoExamples)
                } else {
                    Ok(Checks::Tested(rows))
                }
            }
        }
    }
}

pub struct Session {
    head: Snapshot,
    history: Vec<Decision>,
    discarded_rewrites: Vec<Decision>,
    answers: Vec<Answer>,
    group_answers: Vec<GroupAnswer>,
    boundary_answers: Vec<BoundaryAnswer>,
    next_id: usize,
    pending: Vec<Candidate>,
    journal: String,
}

impl Session {
    pub fn new(source: &str) -> Result<Self> {
        let head = Snapshot::parse(source)?;
        Ok(Self {
            head,
            history: vec![],
            discarded_rewrites: vec![],
            answers: vec![],
            group_answers: vec![],
            boundary_answers: vec![],
            next_id: 1,
            pending: vec![],
            journal: journal::initial(source),
        })
    }

    pub fn revision(&self) -> usize {
        let accepted = self.history.last().map_or(0, |step| step.candidate.id);
        accepted
            .max(self.answers.last().map_or(0, |step| step.revision))
            .max(self.group_answers.last().map_or(0, |step| step.revision))
            .max(self.boundary_answers.last().map_or(0, |step| step.revision))
    }

    pub fn history(&self) -> &[Decision] {
        &self.history
    }

    /// Explicit discards, distinct from a refutation by a new example.
    pub fn discarded_rewrites(&self) -> &[Decision] {
        &self.discarded_rewrites
    }

    pub fn answers(&self) -> &[Answer] {
        &self.answers
    }

    pub fn group_answers(&self) -> &[GroupAnswer] {
        &self.group_answers
    }

    pub fn boundary_answers(&self) -> &[BoundaryAnswer] {
        &self.boundary_answers
    }

    pub fn source(&self) -> &str {
        match &self.head {
            Snapshot::Draft { source, .. } => source,
            Snapshot::Ready(program) => program.source(),
        }
    }

    /// The one-based ordinal of a goal is meaningful only at this head.
    pub fn inspect(&self) -> &[Goal] {
        self.head.goals()
    }

    pub fn pending(&self) -> &[Candidate] {
        &self.pending
    }

    pub fn checks(&self, steps: usize) -> Result<Checks> {
        self.head.checks(steps)
    }

    /// Borrow the checked head, for example to compare independent journals.
    pub fn program(&self) -> Result<&Program> {
        self.head.program()
    }

    fn require_head(&self, base: usize) -> Result<()> {
        if base != self.revision() {
            return Err(Site::START.error("edit.stale_revision"));
        }
        Ok(())
    }

    fn require_space(&self, base: usize, count: usize) -> Result<()> {
        self.require_head(base)?;
        if count > MAX_PENDING - self.pending.len() || count > MAX_CANDIDATES + 1 - self.next_id {
            return Err(Site::START.error("limit.candidates"));
        }
        Ok(())
    }

    /// Validate one typed EXPAND without changing the head or any sibling.
    pub fn expand(
        &mut self,
        base: usize,
        goal: usize,
        value: impl Into<Expansion>,
    ) -> Result<usize> {
        let candidate = self.plan_expansion(base, goal, value.into())?;
        let record = format!(
            "expand {base} {} {goal} {} {}\n",
            candidate.id, candidate.at.offset, candidate.value
        );
        self.record(candidate, record)
    }

    fn plan_expansion(&self, base: usize, goal: usize, value: Expansion) -> Result<Candidate> {
        self.require_space(base, 1)?;
        let target = goal
            .checked_sub(1)
            .and_then(|i| self.inspect().get(i))
            .ok_or(Site::START.error("edit.unknown_goal"))?;
        let plan = value.plan(target)?;
        let at = target.at;
        let candidate = Candidate {
            id: self.next_id,
            base,
            target: EditTarget::Goal(goal),
            value: value.clone(),
            text: plan.text,
            at,
            replaced: 1 + target.name.len(),
        };
        self.validate_children(&candidate, &target.function, &plan.children)?;
        Ok(candidate)
    }

    /// A whole return expression can grow only where a bool root was filled in this session.
    fn root(&self, function: &str) -> Option<&Goal> {
        self.history
            .iter()
            .map(|d| &d.target)
            .find(|g| g.function == function && g.expected == "bool" && g.logic.is_none())
    }

    /// Preserve the existing predicate and append one condition, even after its
    /// last argument has been filled. Source outside the original slot is immutable.
    pub fn extend(&mut self, base: usize, function: &str, op: Logic) -> Result<usize> {
        self.require_space(base, 1)?;
        self.root(function)
            .ok_or(Site::START.error("edit.no_root"))?;
        let at = crate::syntax::parse(self.source())?
            .into_iter()
            .find(|f| f.name == function)
            .ok_or(Site::START.error("name.unknown_function"))?
            .body
            .end();
        let candidate = Candidate {
            id: self.next_id,
            base,
            target: EditTarget::Body(function.into()),
            value: Expansion::Logic(op),
            text: format!("{} ?", op.spelling()),
            at,
            replaced: 0,
        };
        let record = format!(
            "extend {base} {} {function} {} {}\n",
            candidate.id,
            at.offset,
            op.spelling()
        );
        self.validate_children(&candidate, function, &[("", "bool")])?;
        self.record(candidate, record)
    }

    fn validate_children(
        &self,
        c: &Candidate,
        function: &str,
        children: &[(&str, &str)],
    ) -> Result<()> {
        let snapshot = self.preview(c)?;
        let goals = snapshot.goals();
        let removed = usize::from(c.replaced != 0);
        if goals.len() + removed != self.inspect().len() + children.len() {
            return Err(c.at.error("edit.goal_count"));
        }
        let index = self
            .inspect()
            .partition_point(|g| g.at.offset < c.at.offset);
        for (child, &(name, ty)) in goals[index..].iter().zip(children) {
            if child.expected != ty || child.name != name || child.function != function {
                return Err(c.at.error("edit.unexpected_goal"));
            }
        }
        Ok(())
    }

    fn check_record(&self, record: &str) -> Result<()> {
        if self.journal.len() + record.len() > MAX_JOURNAL {
            return Err(Site::START.error("limit.journal"));
        }
        Ok(())
    }

    fn record(&mut self, candidate: Candidate, record: String) -> Result<usize> {
        self.check_record(&record)?;
        let id = candidate.id;
        self.journal.push_str(&record);
        self.pending.push(candidate);
        self.next_id += 1;
        Ok(id)
    }

    fn preview(&self, c: &Candidate) -> Result<Snapshot> {
        let start = c.at.offset;
        let mut text = self.source().to_owned();
        // Keep the new tokens distinct even in "return?answer" and "and?next".
        let space = c.replaced == 0
            || text[..start].ends_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_');
        text.replace_range(start..start + c.replaced, &c.text);
        if space {
            text.insert(start, ' ');
        }
        Snapshot::parse(&text)
    }

    /// Inspect a pending branch without moving the head or executing examples.
    pub fn inspect_candidate(&self, base: usize, id: usize) -> Result<Vec<Goal>> {
        let index = self.lookup(base, id)?;
        match self.preview(&self.pending[index])? {
            Snapshot::Draft { goals, .. } => Ok(goals),
            Snapshot::Ready(_) => Ok(vec![]),
        }
    }

    /// Each candidate gets a fresh budget. Failure of one leaves the others evaluable.
    pub fn compare(&self, steps: usize) -> impl Iterator<Item = (Candidate, Result<Checks>)> + '_ {
        self.pending.iter().map(move |c| {
            let checks = self.preview(c).and_then(|snapshot| snapshot.checks(steps));
            (c.clone(), checks)
        })
    }

    /// Search two pending branches without accepting either of them.
    pub fn compare_candidates(
        &self,
        base: usize,
        a: usize,
        b: usize,
        function: &str,
        budget: SearchBudget,
    ) -> Result<SearchReport> {
        let left = self.candidate_program(base, a)?;
        let right = self.candidate_program(base, b)?;
        left.compare(&right, function, budget)
    }

    pub fn candidate_program(&self, base: usize, id: usize) -> Result<Program> {
        let index = self.lookup(base, id)?;
        match self.preview(&self.pending[index])? {
            Snapshot::Ready(program) => Ok(program),
            Snapshot::Draft { goals, .. } => Err(goals[0].at.error("edit.incomplete")),
        }
    }

    fn lookup(&self, base: usize, id: usize) -> Result<usize> {
        self.require_head(base)?;
        self.pending
            .iter()
            .position(|c| c.id == id)
            .ok_or(Site::START.error("edit.unknown_candidate"))
    }

    /// Commit an editing step. This may leave more holes or failing examples.
    pub fn accept(&mut self, base: usize, id: usize) -> Result<()> {
        let index = self.lookup(base, id)?;
        let record = format!("accept {base} {id}\n");
        self.check_record(&record)?;
        let head = self.preview(&self.pending[index])?;
        let target = match &self.pending[index].target {
            EditTarget::Goal(n) => &self.inspect()[n - 1],
            EditTarget::Rewrite { goal, .. } => {
                // A branch kept through a subsequent answer has a new specification.
                head.check_replacement("rewrite.mismatch")?;
                &self.inspect()[goal - 1]
            }
            EditTarget::Body(name) => self.root(name).ok_or(Site::START.error("edit.no_root"))?,
        }
        .clone();
        let candidate = self.pending.swap_remove(index);
        self.history.push(Decision {
            target,
            candidate,
            journal_offset: self.journal.len(),
        });
        self.head = head;
        self.pending.clear();
        self.journal.push_str(&record);
        Ok(())
    }

    pub fn discard(&mut self, base: usize, id: usize) -> Result<()> {
        let index = self.lookup(base, id)?;
        let record = format!("discard {base} {id}\n");
        self.check_record(&record)?;
        let candidate = self.pending.remove(index);
        if let EditTarget::Rewrite { goal, .. } = candidate.target {
            self.discarded_rewrites.push(Decision {
                target: self.inspect()[goal - 1].clone(),
                candidate,
                journal_offset: self.journal.len(),
            });
        }
        self.journal.push_str(&record);
        Ok(())
    }
}
