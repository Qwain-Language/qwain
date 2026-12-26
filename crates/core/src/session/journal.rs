//! Exact UTF-8 baseline followed by canonical, append-only operations.
use super::{Expansion, Session};
use crate::{ConfirmedExample, Logic, Result, Site};

pub const MAX_JOURNAL: usize = 128 * 1024;
const VERSION: &str = concat!("qwain.session.v1 ", env!("CARGO_PKG_VERSION"), " ");

pub(super) fn initial(source: &str) -> String {
    format!("{VERSION}{}\n{source}\n", source.len())
}

impl Session {
    pub fn journal(&self) -> &str {
        &self.journal
    }

    fn split(data: &str) -> Result<(&str, &str)> {
        if data.len() > MAX_JOURNAL {
            return Err(Site::START.error("limit.journal"));
        }
        let invalid = Site::START.error("session.invalid_journal");
        let (header, rest) = data.split_once('\n').ok_or(invalid)?;
        let size = header
            .strip_prefix(VERSION)
            .ok_or(Site::START.error("session.version"))?
            .parse::<usize>()
            .map_err(|_| invalid)?;
        let (saved, tail) = rest.split_at_checked(size).ok_or(invalid)?;
        let operations = tail.strip_prefix('\n').ok_or(invalid)?;
        Ok((saved, operations))
    }

    /// Return the independent snapshot just before an accepted revision.
    /// Comparing it again explains the choice even after other edits.
    pub fn before_accept(&self, revision: usize) -> Result<Self> {
        let decision = self
            .history
            .iter()
            .find(|step| step.candidate.id == revision)
            .ok_or(Site::START.error("edit.unknown_revision"))?;
        let (source, _) = Self::split(&self.journal)?;
        Self::restore(source, &self.journal[..decision.journal_offset])
    }

    /// The head does not advance on discard. Use the rejected proposal's ID.
    pub fn before_discard(&self, candidate: usize) -> Result<Self> {
        let decision = self
            .discarded_rewrites
            .iter()
            .find(|d| d.candidate.id == candidate)
            .ok_or(Site::START.error("edit.unknown_candidate"))?;
        let (source, _) = Self::split(&self.journal)?;
        Self::restore(source, &self.journal[..decision.journal_offset])
    }

    /// Recover the original branches, including those later excluded.
    pub fn before_answer(&self, revision: usize) -> Result<Self> {
        let offset = self
            .answers
            .iter()
            .find(|step| step.revision == revision)
            .map(|step| step.journal_offset)
            .or_else(|| {
                self.group_answers
                    .iter()
                    .find(|step| step.revision == revision)
                    .map(|step| step.journal_offset)
            })
            .or_else(|| {
                self.boundary_answers
                    .iter()
                    .find(|step| step.revision == revision)
                    .map(|step| step.journal_offset)
            })
            .ok_or(Site::START.error("edit.unknown_revision"))?;
        let (source, _) = Self::split(&self.journal)?;
        Self::restore(source, &self.journal[..offset])
    }

    /// Rebuild the head and all live alternatives through the public edit operations.
    /// No source paths, executable payloads or precomputed scores are loaded.
    pub fn restore(source: &str, data: &str) -> Result<Self> {
        let (saved, operations) = Self::split(data)?;
        if saved != source {
            return Err(Site::START.error("edit.source_changed"));
        }
        let invalid = Site::START.error("session.invalid_journal");
        let mut session = Self::new(source)?;
        if !data.starts_with(session.journal()) {
            return Err(invalid);
        }
        for record in operations.split_inclusive('\n') {
            let line = record.strip_suffix('\n').ok_or(invalid)?;
            let previous = session.journal.len();
            session.replay(line).map_err(|_| invalid)?;
            // Also verify the allocated id, selected byte offset and canonical spelling.
            if &session.journal[previous..] != record {
                return Err(invalid);
            }
        }
        Ok(session)
    }

    fn replay(&mut self, line: &str) -> Result<()> {
        let invalid = Site::START.error("session.invalid_journal");
        let number = |s: &str| s.parse::<usize>().map_err(|_| invalid);
        // The sixth field is a complete, canonically printed expansion.
        let mut fields = line.splitn(6, ' ');
        let action = fields.next().ok_or(invalid)?;
        let base = number(fields.next().ok_or(invalid)?)?;
        let id = number(fields.next().ok_or(invalid)?)?;
        match action {
            "rewrite" => {
                let function = fields.next().ok_or(invalid)?;
                let _offset = fields.next().ok_or(invalid)?;
                let expression = fields.next().ok_or(invalid)?;
                self.propose_rewrite(base, function, expression)?;
            }
            "expand" | "repair" => {
                let goal = number(fields.next().ok_or(invalid)?)?;
                let _offset = fields.next().ok_or(invalid)?;
                let value = fields.next().ok_or(invalid)?.parse::<Expansion>()?;
                if action == "repair" {
                    self.propose_repair(base, value)?;
                } else {
                    self.expand(base, goal, value)?;
                }
            }
            "extend" => {
                let function = fields.next().ok_or(invalid)?;
                let _offset = fields.next().ok_or(invalid)?;
                let op = Logic::parse(fields.next().ok_or(invalid)?).ok_or(invalid)?;
                self.extend(base, function, op)?;
            }
            "boundary" => {
                self.require_head(base)?;
                let _candidate = number(fields.next().ok_or(invalid)?)?;
                let function = fields.next().ok_or(invalid)?;
                let mut tail = fields.next().ok_or(invalid)?.split(' ');
                let expected = tail
                    .next()
                    .ok_or(invalid)?
                    .parse::<bool>()
                    .map_err(|_| invalid)?;
                let _actual = tail.next().ok_or(invalid)?;
                let _status = tail.next().ok_or(invalid)?;
                let inputs = tail
                    .take(33)
                    .map(|s| s.parse::<i64>().map_err(|_| invalid))
                    .collect::<Result<Vec<_>>>()?;
                let (args, neighbor) = inputs.split_at(inputs.len() / 2);
                self.commit_boundary(function, args, neighbor, expected, None)?;
            }
            "group" => {
                self.require_head(base)?;
                let function = fields.next().ok_or(invalid)?;
                let expected = fields
                    .next()
                    .ok_or(invalid)?
                    .parse::<bool>()
                    .map_err(|_| invalid)?;
                let mut tail = fields.next().ok_or(invalid)?.split(' ');
                let _votes = tail.next().ok_or(invalid)?;
                let args = tail
                    .take(17)
                    .map(|s| s.parse::<i64>().map_err(|_| invalid))
                    .collect::<Result<Vec<_>>>()?;
                self.commit_group(function, &args, expected, None)?;
            }
            "answer" => {
                let a = number(fields.next().ok_or(invalid)?)?;
                let b = number(fields.next().ok_or(invalid)?)?;
                let mut tail = fields.next().ok_or(invalid)?.split(' ');
                let name = tail.next().ok_or(invalid)?;
                let expected = tail
                    .next()
                    .ok_or(invalid)?
                    .parse::<bool>()
                    .map_err(|_| invalid)?;
                let _excluded = number(tail.next().ok_or(invalid)?)?;
                let args = tail
                    .take(17)
                    .map(|s| s.parse::<i64>().map_err(|_| invalid))
                    .collect::<Result<Vec<_>>>()?;
                let left = self.candidate_program(base, a)?;
                let right = self.candidate_program(base, b)?;
                let result = ConfirmedExample::evaluate(&left, &right, name, &args, expected)?;
                self.commit_answer(a, b, result)?;
            }
            "accept" => self.accept(base, id)?,
            "discard" => self.discard(base, id)?,
            _ => return Err(invalid),
        }
        Ok(())
    }
}
