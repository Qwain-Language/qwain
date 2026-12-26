use super::{EditTarget, Session, MAX_CANDIDATES};
use crate::{answer::insert, syntax, ConfirmedExample, Counterexample, Result, Side, Site};

/// An authored example changes the specification, not the implementation.
/// Each surviving edit has a new ID at the new revision.
#[derive(Debug, Eq, PartialEq)]
pub struct Answer {
    pub base: usize,
    pub revision: usize,
    pub a: usize,
    pub b: usize,
    pub result: ConfirmedExample,
    pub rebased: Vec<(usize, usize)>,
    pub(super) journal_offset: usize,
}

impl Answer {
    pub fn excluded(&self) -> usize {
        match self.result.selected() {
            Side::A => self.b,
            Side::B => self.a,
        }
    }

    fn record(&self) -> String {
        let args = self
            .result
            .args
            .iter()
            .map(|n| format!(" {n}"))
            .collect::<String>();
        format!(
            "answer {} {} {} {} {} {} {}{args}\n",
            self.base,
            self.revision,
            self.a,
            self.b,
            self.result.function,
            self.result.expected,
            self.excluded(),
        )
    }
}

impl Session {
    /// Confirm only a fresh disagreement. The caller must receive the author's
    /// answer before invoking this operation. Cancellation requires no edit.
    pub fn answer(
        &mut self,
        base: usize,
        a: usize,
        b: usize,
        case: &Counterexample,
        expected: bool,
    ) -> Result<&Answer> {
        let left = self.candidate_program(base, a)?;
        let right = self.candidate_program(base, b)?;
        let result = left.confirm(&right, case, expected)?;
        self.commit_answer(a, b, result)
    }

    pub(super) fn commit_answer(
        &mut self,
        a: usize,
        b: usize,
        result: ConfirmedExample,
    ) -> Result<&Answer> {
        let mut answer = Answer {
            base: self.revision(),
            revision: self.next_id,
            a,
            b,
            result,
            rebased: Vec::new(),
            journal_offset: self.journal.len(),
        };
        answer.rebased = self.apply_example(
            &answer.result.function,
            &answer.result.args,
            answer.result.expected,
            &[answer.excluded()],
            &answer.record(),
        )?;
        self.answers.push(answer);
        Ok(self.answers.last().unwrap())
    }

    /// Stage the new specification and every retained edit before committing
    /// a single journal operation. Shared by pair and group answers.
    pub(super) fn apply_example(
        &mut self,
        function: &str,
        args: &[i64],
        expected: bool,
        excluded: &[usize],
        record: &str,
    ) -> Result<Vec<(usize, usize)>> {
        let revision = self.next_id;
        if revision + self.pending.len() - excluded.len() > MAX_CANDIDATES {
            return Err(Site::START.error("limit.candidates"));
        }
        self.check_record(record)?;
        let source = insert(self.source(), function, args, expected)?;
        let staged = Session::new(&source)?;
        let declarations = syntax::parse(&source)?;
        let mut pending = Vec::new();
        let mut rebased = Vec::new();
        for old in &self.pending {
            if excluded.contains(&old.id) {
                continue;
            }
            // Inserting an example preserves goal order, but changes byte offsets.
            let mut candidate = old.clone();
            candidate.base = revision;
            candidate.id = revision + 1 + pending.len();
            candidate.at = match &candidate.target {
                EditTarget::Goal(n) => staged.inspect()[n - 1].at,
                EditTarget::Rewrite { goal, .. } => declarations
                    .iter()
                    .find(|f| f.name == staged.inspect()[goal - 1].function)
                    .ok_or(old.at.error("name.unknown_function"))?
                    .body
                    .site(),
                EditTarget::Body(name) => declarations
                    .iter()
                    .find(|f| f.name == name)
                    .ok_or(old.at.error("name.unknown_function"))?
                    .body
                    .end(),
            };
            staged.preview(&candidate)?;
            rebased.push((old.id, candidate.id));
            pending.push(candidate);
        }
        self.head = staged.head;
        self.pending = pending;
        self.next_id = revision + 1 + self.pending.len();
        self.journal.push_str(record);
        Ok(rebased)
    }
}
