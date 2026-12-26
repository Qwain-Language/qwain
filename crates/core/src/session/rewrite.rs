//! A failed search is not evidence that the author chose the wrong expression.
//! Permit a wider edit only after ruling out every expansion of one integer slot.
use super::{BoundaryAnswer, Candidate, EditTarget, Expansion, Session};
use crate::syntax::{self, Declaration, Example};
use crate::{Goal, Operator, Result, Site};
use std::collections::HashSet;

#[derive(Debug)]
pub struct RewriteRequest<'a> {
    pub revision: usize,
    pub source: &'a str,
    pub goal: &'a Goal,
    pub expression: &'a str,
    pub at: Site,
    pub examples: Vec<(Vec<i64>, bool)>,
    /// Zero-based example indices. Together these rule out every i64 literal.
    pub literal_conflict: Vec<usize>,
    /// One counterexample per parameter, in signature order.
    pub parameter_conflicts: Vec<usize>,
    /// A rejected proposal is context, never a new source of expected labels.
    pub failure: Option<&'a BoundaryAnswer>,
}

/// Normalize both operand orders to `parameter op ?`. The entire expression
/// must have that form. A subexpression might be masked by a connective.
fn comparison(f: &Declaration<'_>) -> Option<(usize, Operator)> {
    let mut line = f.body.clone();
    let (param, op) = if line.hole().ok()?.is_some() {
        let op = match Operator::read(&mut line)? {
            Operator::Le => Operator::Ge,
            Operator::Ge => Operator::Le,
            Operator::Lt => Operator::Gt,
            Operator::Gt => Operator::Lt,
            op => op,
        };
        (line.name().ok()?, op)
    } else {
        let name = line.name().ok()?;
        let op = Operator::read(&mut line)?;
        line.hole().ok()??;
        (name, op)
    };
    line.finish().ok()?;
    Some((f.params.iter().position(|p| *p == param)?, op))
}

fn literal_conflict(rows: &[Example], slot: usize, op: Operator) -> Option<Vec<usize>> {
    use Operator::*;
    if matches!(op, Eq | Ne) {
        // With only exclusions there is always a free value (at most 1024 rows).
        let i = rows.iter().position(|row| row.expected == (op == Eq))?;
        let required = rows[i].args[slot];
        let j = rows
            .iter()
            .position(|row| op.test(row.args[slot], required) != row.expected)?;
        return Some(vec![i, j]);
    }

    // For x >= t, a positive label means t <= x, a negative one t >= x+1.
    // Normalize < by negation, and > by shifting the inclusive bound by one.
    // i128 also represents impossible bounds just outside the i64 domain.
    let mut low = i128::from(i64::MIN);
    let mut high = i128::from(i64::MAX);
    let (mut lower, mut upper) = (None, None);
    for (i, row) in rows.iter().enumerate() {
        let bound = i128::from(row.args[slot]) - i128::from(matches!(op, Gt | Le));
        if row.expected == matches!(op, Ge | Gt) {
            if bound < high {
                high = bound;
                upper = Some(i);
            }
        } else if bound + 1 > low {
            low = bound + 1;
            lower = Some(i);
        }
    }
    (low > high).then(|| upper.into_iter().chain(lower).collect())
}

// Whitespace between words is significant: x and y can coexist with xandy.
// The parser already excludes comments, tabs and strings from a rewrite.
fn expression_key(expression: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut key = String::with_capacity(expression.len());
    for token in expression.split_ascii_whitespace() {
        if key.ends_with(word) && token.starts_with(word) {
            key.push(' ');
        }
        key.push_str(token);
    }
    key
}

impl Session {
    /// Diagnose the draft itself, even when the session has no candidates yet.
    pub fn rewrite_request(&self, base: usize, function: &str) -> Result<RewriteRequest<'_>> {
        self.require_head(base)?;
        let unavailable = Site::START.error("rewrite.not_required");
        let [goal] = self.inspect() else {
            return Err(unavailable);
        };
        if goal.expected != "int" || goal.function != function {
            return Err(unavailable);
        }
        let source = self.source();
        let f = syntax::parse(source)?
            .into_iter()
            .find(|f| f.name == function)
            .ok_or(unavailable)?;
        let (slot, op) = comparison(&f).ok_or(unavailable)?;
        let literal_conflict = literal_conflict(&f.examples, slot, op).ok_or(unavailable)?;
        // A variable threshold can still succeed when every constant fails.
        let parameter_conflicts = (0..f.params.len())
            .map(|param| {
                f.examples
                    .iter()
                    .position(|row| op.test(row.args[slot], row.args[param]) != row.expected)
                    .ok_or(unavailable)
            })
            .collect::<Result<Vec<_>>>()?;
        let at = f.body.site();
        Ok(RewriteRequest {
            revision: base,
            source,
            goal,
            at,
            expression: &source[at.offset..f.body.end().offset],
            examples: f
                .examples
                .into_iter()
                .map(|row| (row.args, row.expected))
                .collect(),
            literal_conflict,
            parameter_conflicts,
            failure: self
                .boundary_answers
                .last()
                .filter(|a| a.revision == base && a.rejected()),
        })
    }

    /// The caller can supply one predicate, never the source range or a new file.
    pub fn propose_rewrite(
        &mut self,
        base: usize,
        function: &str,
        expression: &str,
    ) -> Result<usize> {
        self.require_space(base, 1)?;
        let request = self.rewrite_request(base, function)?;
        let (candidate, record) = self.plan_rewrite(&request, self.next_id, expression)?;
        self.record(candidate, record)
    }

    /// Stage distinct alternatives against the same snapshot. On success the
    /// journal is identical to individual rewrites in the supplied order.
    pub fn propose_rewrites(
        &mut self,
        base: usize,
        function: &str,
        expressions: &[String],
    ) -> Result<Vec<usize>> {
        self.require_space(base, expressions.len())?;
        if expressions.is_empty() {
            return Err(Site::START.error("rewrite.empty"));
        }
        let request = self.rewrite_request(base, function)?;
        let mut seen: HashSet<_> = self
            .pending
            .iter()
            .filter(|c| c.at == request.at && matches!(c.target, EditTarget::Rewrite { .. }))
            .map(|c| expression_key(&c.text))
            .collect();
        let mut staged = Vec::with_capacity(expressions.len());
        let mut records = String::new();
        let first = self.next_id;
        for (id, expression) in (first..).zip(expressions) {
            let (candidate, record) = self.plan_rewrite(&request, id, expression)?;
            if !seen.insert(expression_key(expression)) {
                return Err(request.at.error("rewrite.duplicate"));
            }
            staged.push(candidate);
            records.push_str(&record);
        }
        self.check_record(&records)?;
        self.journal.push_str(&records);
        self.next_id += staged.len();
        self.pending.extend(staged);
        Ok((first..self.next_id).collect())
    }

    fn plan_rewrite(
        &self,
        request: &RewriteRequest<'_>,
        id: usize,
        expression: &str,
    ) -> Result<(Candidate, String)> {
        let base = request.revision;
        let function = &request.goal.function;
        let at = request.at;
        if expression.is_empty()
            || expression.len() > 1024
            || expression.trim() != expression
            || expression.contains(['#', '?'])
            || expression.chars().any(char::is_control)
        {
            return Err(at.error("rewrite.invalid_expression"));
        }
        let candidate = Candidate {
            id,
            base,
            target: EditTarget::Rewrite {
                goal: 1,
                original: request.expression.into(),
            },
            value: Expansion::Predicate(expression.into()),
            text: expression.into(),
            at,
            replaced: request.expression.len(),
        };
        self.preview(&candidate)?
            .check_replacement("rewrite.mismatch")?;
        let record = format!(
            "rewrite {base} {} {function} {} {expression}\n",
            candidate.id, at.offset
        );
        Ok((candidate, record))
    }
}
