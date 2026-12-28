//! An explanation keeps counts and a few small observations, never a second
//! copy of every matrix, record or argument vector in the example suite.
use super::{preview, ExampleResult, RepairTrace, Result, Value};

#[derive(Clone, Copy, Debug)]
pub struct RepairProposal<'a> {
    pub path: &'a str,
    pub target: &'a str,
    pub replacement: &'a str,
}

#[derive(Debug)]
pub struct RepairTrial {
    pub path: String,
    pub target: String,
    pub replacement: String,
    /// Errors invalidate the entire trial. Never report partial counts.
    pub outcome: Result<RepairImpact>,
}

#[derive(Default, Debug)]
pub struct RepairImpact {
    pub fixed: usize,
    pub regressed: usize,
    pub remaining: usize,
    /// The original failing example and the first example broken by this edit.
    pub selected: Option<RepairObservation>,
    pub regression: Option<RepairObservation>,
    /// First other example still failing after this change.
    pub unresolved: Option<RepairObservation>,
    /// Available for a verified edit if the new trace fits.
    pub trace: Option<RepairTrace>,
}

#[derive(Debug)]
pub struct RepairObservation {
    pub path: String,
    pub line: usize,
    pub function: String,
    pub inputs: Option<Vec<Value>>,
    pub passed: bool,
    /// None denotes the return value. Otherwise this names a receiver field.
    pub field: Option<String>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub expected: Option<Value>,
}

impl RepairObservation {
    /// Include e.g. Err(NegativeDistance), but never arbitrary payloads.
    pub fn preview(value: &Value) -> Option<Value> {
        fn bounded(value: &Value, levels: u8) -> Option<Value> {
            match value {
                Value::Variant(tag, items)
                    if levels > 0 && tag.len() <= 128 && items.len() <= 1 =>
                {
                    Some(Value::Variant(
                        tag.clone(),
                        items
                            .iter()
                            .map(|v| bounded(v, levels - 1))
                            .collect::<Option<_>>()?,
                    ))
                }
                _ => preview(value),
            }
        }
        bounded(value, 2)
    }

    fn new(path: &str, old: &ExampleResult, row: &ExampleResult) -> Self {
        // Prefer a mismatch that remains. On a successful repair show the
        // previously wrong component, even if the return value never changed.
        let passed = row.passed();
        let focus = if passed { old } else { row };
        let mut values = (None, &old.actual, &row.actual, &row.expected);
        if focus.actual == focus.expected {
            if let (
                Some(Value::Record(_, before)),
                Some(Value::Record(_, after)),
                Some(Value::Record(_, expected)),
            ) = (
                &old.actual_receiver,
                &row.actual_receiver,
                &row.expected_receiver,
            ) {
                for (((name, a), (_, b)), (_, want)) in before.iter().zip(after).zip(expected) {
                    let observed = if passed { a } else { b };
                    if observed != want {
                        values = (Some(name.clone()), a, b, want);
                        break;
                    }
                }
            }
        }
        let (field, before, after, expected) = values;
        Self {
            path: path.into(),
            line: row.line,
            function: row.function.clone(),
            inputs: if row.inputs.len() <= 4 {
                row.inputs.iter().map(Self::preview).collect()
            } else {
                None
            },
            passed,
            field,
            before: Self::preview(before),
            after: Self::preview(after),
            expected: Self::preview(expected),
        }
    }
}

impl RepairImpact {
    pub fn verified(&self) -> bool {
        self.regressed == 0 && self.remaining == 0 && self.fixed > 0
    }

    pub(super) fn observe(
        &mut self,
        path: &str,
        selected: bool,
        old: &ExampleResult,
        row: &ExampleResult,
    ) {
        let observation = || RepairObservation::new(path, old, row);
        match (old.passed(), row.passed()) {
            (true, true) => return,
            (false, true) => self.fixed += 1,
            (true, false) => {
                self.regressed += 1;
                self.regression.get_or_insert_with(observation);
            }
            (false, false) => {
                self.remaining += 1;
                if !selected {
                    self.unresolved.get_or_insert_with(observation);
                }
            }
        }
        if selected {
            self.selected = Some(observation());
        }
    }
}
