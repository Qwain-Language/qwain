//! Evidence for one-token repairs in full scripts. The script VM, including
//! all examples of other functions, remains the judge of a proposed edit.
use super::{editor, ExampleResult, Observation, Predicate, Result, Script, Value};
use crate::Operator;
use std::collections::BTreeSet;

// Only an ordinary rejection can be skipped during enumeration. A failure
// of the verifier must abort the entire search.
pub(super) enum TrialError {
    Rejected(String),
    Failed(String),
}

impl From<String> for TrialError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for TrialError {
    fn from(message: &str) -> Self {
        Self::Failed(message.to_owned())
    }
}

#[derive(Debug)]
pub struct TracedCase {
    pub line: usize,
    pub args: Vec<i64>,
    pub expected: bool,
    pub actual: bool,
    pub steps: Vec<Observation>,
}

#[derive(Debug)]
pub struct PredicateCases {
    pub function: String,
    pub predicate: Predicate,
    pub cases: Vec<TracedCase>,
}

#[derive(Debug)]
pub struct Diagnosis {
    pub total: usize,
    pub passed: usize,
    /// Successful controls and failing examples of each failing predicate.
    pub predicates: Vec<PredicateCases>,
    /// Unprojectable failures stay visible without inventing a comparison site.
    pub unsupported: Vec<(String, usize, String)>,
}

#[derive(Debug)]
pub struct Preview {
    pub edit: editor::TextEdit,
    pub source: String,
    pub total: usize,
    pub fixed: Vec<usize>,
}

fn traced(predicate: &Predicate, row: &ExampleResult) -> Result<TracedCase> {
    let (Value::Bool(expected), Value::Bool(actual)) = (&row.expected, &row.actual) else {
        return Err("diagnose.boolean_example".into());
    };
    let args = row
        .inputs
        .iter()
        .map(|value| match value {
            Value::Int(n) => Ok(*n),
            _ => Err("diagnose.integer_input"),
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (observed, steps) = predicate.trace(&args)?;
    if observed != *actual {
        return Err(format!("{} diagnose.trace_mismatch", row.line));
    }
    Ok(TracedCase {
        line: row.line,
        args,
        expected: *expected,
        actual: *actual,
        steps,
    })
}

impl Script {
    /// A comparison appearing in a failed trace is evidence, not proof of cause.
    pub fn diagnose(&self) -> Result<Diagnosis> {
        self.diagnose_rows(&self.test()?)
    }

    pub(super) fn diagnose_rows(&self, rows: &[ExampleResult]) -> Result<Diagnosis> {
        if rows.is_empty() {
            return Err("example.none".into());
        }
        let mut report = Diagnosis {
            total: rows.len(),
            passed: rows.iter().filter(|row| row.passed()).count(),
            predicates: vec![],
            unsupported: vec![],
        };
        let mut seen = BTreeSet::new();
        for row in rows.iter().filter(|row| !row.passed()) {
            let name = &row.function;
            if !seen.insert(name) {
                continue;
            }
            let relevant = rows.iter().filter(|e| e.function == *name);
            let predicate = match self.predicate(name) {
                Ok(predicate) => predicate,
                Err(reason) => {
                    for case in relevant.filter(|case| !case.passed()) {
                        report
                            .unsupported
                            .push((name.clone(), case.line, reason.clone()));
                    }
                    continue;
                }
            };
            let cases = relevant
                .map(|e| traced(&predicate, e))
                .collect::<Result<_>>()?;
            report.predicates.push(PredicateCases {
                function: name.clone(),
                predicate,
                cases,
            });
        }
        Ok(report)
    }

    /// The caller can only select a comparison executed on a failing example.
    /// Ordinals count comparison tokens from one, in source order.
    pub fn preview_comparison(
        &self,
        name: &str,
        ordinal: usize,
        old: Operator,
        new: Operator,
    ) -> Result<Preview> {
        let original = self.test()?;
        let report = self.diagnose_rows(&original)?;
        let evidence = report
            .predicates
            .iter()
            .find(|p| p.function == name)
            .ok_or("preview.no_failing_predicate")?;
        self.trial(&original, evidence, ordinal, old, new)
            .map(|(preview, _)| preview)
            .map_err(|e| match e {
                TrialError::Rejected(message) | TrialError::Failed(message) => message,
            })
    }

    pub(super) fn trial(
        &self,
        original: &[ExampleResult],
        evidence: &PredicateCases,
        ordinal: usize,
        old: Operator,
        new: Operator,
    ) -> std::result::Result<(Preview, Predicate), TrialError> {
        use TrialError::Rejected;
        let name = &evidence.function;
        let index = ordinal.checked_sub(1).ok_or("preview.ordinal")?;
        let site = evidence
            .predicate
            .sites
            .get(index)
            .ok_or("preview.ordinal")?;
        if site.op != old {
            return Err("preview.operator_mismatch".into());
        }
        if old == new {
            return Err("preview.unchanged".into());
        }
        // A pure single-return predicate cannot change its answer on a path
        // that skips this comparison, or if the comparison still says the same.
        for case in evidence
            .cases
            .iter()
            .filter(|case| case.expected != case.actual)
        {
            let step = case
                .steps
                .iter()
                .find(|step| step.index == index)
                .ok_or_else(|| Rejected(format!("{} preview.unobserved #{ordinal}", case.line)))?;
            if new.test(step.left, step.right) == step.result {
                return Err(Rejected(format!(
                    "{} preview.no_effect #{ordinal}: {} {} {} and {} {} {} both return {}",
                    case.line,
                    step.left,
                    old.spelling(),
                    step.right,
                    step.left,
                    new.spelling(),
                    step.right,
                    step.result
                )));
            }
        }
        let edit = editor::replace_operator(&self.source, site.at, old, new)?;
        let source = edit.apply(&self.source)?;
        let candidate = Script::parse(&source)?;
        let after = candidate.predicate(name)?;
        if after.sites.len() != evidence.predicate.sites.len()
            || after.sites[index].op != new
            || after.sites[index].at != site.at
        {
            return Err("preview.site_changed".into());
        }
        let rows = candidate.test()?;
        if rows.len() != original.len()
            || rows.iter().zip(original).any(|(a, b)| {
                a.line != b.line
                    || a.function != b.function
                    || a.inputs != b.inputs
                    || a.receiver != b.receiver
                    || a.expected != b.expected
                    || a.expected_receiver != b.expected_receiver
            })
        {
            return Err(Rejected("preview.examples_changed".into()));
        }
        if let Some(bad) = rows.iter().find(|row| !row.passed()) {
            return Err(Rejected(format!(
                "{} preview.example_failed {}",
                bad.line, bad.function
            )));
        }
        let fixed = original
            .iter()
            .filter(|r| !r.passed())
            .map(|r| r.line)
            .collect();
        Ok((
            Preview {
                edit,
                source,
                total: original.len(),
                fixed,
            },
            after,
        ))
    }

    /// Minimal formatting of the comparison tokens in a verified return line.
    pub fn format_comparisons(&self, name: &str) -> Result<String> {
        let predicate = self.predicate(name)?;
        let mut source = self.source.clone();
        // Editing in reverse leaves all earlier byte offsets valid.
        for site in predicate.sites.iter().rev() {
            if let Some(edit) = editor::format_comparison(&source, site.at, site.op)? {
                source = edit.apply(&source)?;
            }
        }
        if source != self.source {
            let after = Script::parse(&source)?.predicate(name)?;
            if !after
                .sites
                .iter()
                .map(|s| s.op)
                .eq(predicate.sites.iter().map(|s| s.op))
            {
                return Err("format.operators_changed".into());
            }
        }
        Ok(source)
    }
}
