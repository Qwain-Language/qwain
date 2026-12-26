//! Comparison edits on an immutable, checked program. No filesystem writes.
use crate::analysis::{callers, Term};
use crate::{analyze, Analysis, Diagnostic, Operator, Outcome, Program, Result, Site};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Target {
    revision: Arc<()>,
    owner: usize,
    at: Site,
    old: Operator,
}

impl Target {
    pub fn site(&self) -> Site {
        self.at
    }
    pub fn operator(&self) -> Operator {
        self.old
    }
}

#[derive(Debug)]
pub struct Change {
    pub before: Outcome,
    pub after: bool,
    /// Example, call sites and edited operator in the original snapshot.
    pub path: Vec<Site>,
}

#[derive(Debug)]
pub struct Impact {
    pub candidate: Program,
    pub affected: Vec<String>,
    pub checked_examples: usize,
    pub changes: Vec<Change>,
}

impl Program {
    /// Select a comparison by its one-based ordinal in the function body.
    pub fn comparison(&self, name: &str, ordinal: usize) -> Result<Target> {
        let owner = self
            .functions
            .iter()
            .position(|f| f.name == name)
            .ok_or(Site::START.error("name.unknown_function"))?;
        let mut operators = self.functions[owner]
            .terms
            .iter()
            .flat_map(|term| match &term.term {
                Term::Chain(_, rest) => rest.as_slice(),
                _ => &[],
            });
        let op = ordinal
            .checked_sub(1)
            .and_then(|i| operators.nth(i))
            .ok_or(Site::START.error("edit.no_comparison"))?;
        Ok(Target {
            revision: self.revision.clone(),
            owner,
            at: op.at,
            old: op.op,
        })
    }

    /// Recheck the candidate, then run the same examples on each side under
    /// equal budgets. Only the operator's token can be replaced by this API.
    pub fn preview(&self, target: &Target, new: Operator, steps: usize) -> Result<Impact> {
        let Target {
            revision,
            owner,
            at,
            old,
        } = target;
        if !Arc::ptr_eq(revision, &self.revision) {
            return Err(at.error("edit.stale_revision"));
        }
        let range = at.offset..at.offset + old.spelling().len();
        if self.source.get(range.clone()) != Some(old.spelling()) {
            return Err(at.error("edit.unexpected_operator"));
        }
        let mut next = self.source.clone();
        next.replace_range(range, new.spelling());
        let Analysis::Ready(candidate) = analyze(&next)? else {
            return Err(at.error("edit.incomplete"));
        };
        let affected = callers(&self.functions, *owner);
        let include = |id: usize| affected[id];
        let mut before = Vec::new();
        let mut after = Vec::new();
        self.evaluate(steps, include, Some((*at, new)), |row, path| {
            before.push((row, path.to_vec()))
        })?;
        candidate.evaluate(steps, include, None, |row, _| after.push(row))?;
        let invalid = || Diagnostic {
            code: "edit.example_changed",
            at: *at,
        };
        if before.len() != after.len() {
            return Err(invalid());
        }
        let checked_examples = before.len();
        let mut changes = vec![];
        for ((row, path), other) in before.into_iter().zip(after) {
            if row.function != other.function
                || row.args != other.args
                || row.expected != other.expected
            {
                return Err(invalid());
            }
            if row.actual != other.actual {
                changes.push(Change {
                    before: row,
                    after: other.actual,
                    path,
                });
            }
        }
        let affected = self
            .functions
            .iter()
            .enumerate()
            .filter(|(i, _)| include(*i))
            .map(|(_, f)| f.name.clone())
            .collect();
        Ok(Impact {
            candidate,
            affected,
            checked_examples,
            changes,
        })
    }
}
