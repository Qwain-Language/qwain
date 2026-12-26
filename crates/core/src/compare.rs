//! Differential execution of two checked predicates. No expected result is inferred.
pub(crate) use inputs::probes;
mod inputs;

use crate::analysis::Term;
use crate::run::{Evaluation, Event};
use crate::{Operator, Program, Result, Site, DEFAULT_STEPS};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchBudget {
    /// Distinct tuples, including public examples.
    pub inputs: usize,
    /// Separate cumulative step allowance for each candidate.
    pub steps: usize,
}

impl Default for SearchBudget {
    fn default() -> Self {
        Self {
            inputs: 4096,
            steps: DEFAULT_STEPS,
        }
    }
}

impl SearchBudget {
    pub(crate) fn validate(self) -> Result<()> {
        if self.inputs > 65_536 || self.steps > 1_000_000 {
            return Err(Site::START.error("compare.budget"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchReport {
    pub checked: usize,
    pub examples_checked: usize,
    pub outcome: SearchOutcome,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchOutcome {
    Divergence(Counterexample),
    /// The finite probe set was exhausted. This is not a proof of equivalence.
    NoDifferenceFound,
    InputLimit,
    StepLimit {
        side: Side,
        at: Site,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    A,
    B,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Counterexample {
    pub function: String,
    pub args: Vec<i64>,
    pub from_example: bool,
    pub a: Observation,
    pub b: Observation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    pub value: bool,
    pub path: Vec<TraceStep>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceStep {
    pub function: String,
    pub at: Site,
    pub expression: String,
    pub value: bool,
    pub comparison: Option<ComparisonStep>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComparisonStep {
    pub at: Site,
    pub left: i64,
    pub operator: Operator,
    pub right: i64,
}

// Each event is followed by all events in its own call. Skipping them gives
// the sequence of conditions actually evaluated in one function invocation.
fn siblings(trace: &[Event], range: Range<usize>) -> impl Iterator<Item = usize> + '_ {
    let mut i = range.start;
    std::iter::from_fn(move || {
        if i >= range.end {
            return None;
        }
        let current = i;
        i = trace[i].end;
        Some(current)
    })
}

fn step(program: &Program, event: &Event) -> TraceStep {
    let function = &program.functions[event.function];
    let term = &function.terms[event.term];
    let comparison = match (&term.term, event.comparison) {
        (Term::Chain(_, ops), Some((i, left, right))) => Some(ComparisonStep {
            at: ops[i].at,
            left,
            operator: ops[i].op,
            right,
        }),
        _ => None,
    };
    TraceStep {
        function: function.name.clone(),
        at: term.at,
        expression: program.source()[term.at.offset..term.end].trim_end().into(),
        value: event.value,
        comparison,
    }
}

/// Follow terms supporting the observed return values. For different joins,
/// earlier terms can disagree in the opposite direction. If no pair aligns,
/// each side's last reached term explains its own return value.
fn paths(
    a: &Program,
    ta: &[Event],
    b: &Program,
    tb: &[Event],
    results: (bool, bool),
) -> (Vec<TraceStep>, Vec<TraceStep>) {
    let (mut ra, mut rb) = (0..ta.len(), 0..tb.len());
    let (mut pa, mut pb) = (vec![], vec![]);
    while !ra.is_empty() || !rb.is_empty() {
        let pair = siblings(ta, ra.clone())
            .zip(siblings(tb, rb.clone()))
            .find(|&(i, j)| (ta[i].value, tb[j].value) == results);
        let ia = pair
            .map(|p| p.0)
            .or_else(|| siblings(ta, ra.clone()).last());
        let ib = pair
            .map(|p| p.1)
            .or_else(|| siblings(tb, rb.clone()).last());
        if let Some(i) = ia {
            pa.push(step(a, &ta[i]));
            ra = i + 1..ta[i].end;
        }
        if let Some(i) = ib {
            pb.push(step(b, &tb[i]));
            rb = i + 1..tb[i].end;
        }
    }
    (pa, pb)
}

impl Program {
    pub(crate) fn entry(&self, name: &str) -> Result<usize> {
        self.functions
            .iter()
            .position(|f| f.name == name)
            .ok_or(Site::START.error("name.unknown_function"))
    }

    /// Compare the same positional call on two programs. Only the public
    /// inputs and reachable code of the requested entry inform the search.
    pub fn compare(
        &self,
        other: &Self,
        function: &str,
        budget: SearchBudget,
    ) -> Result<SearchReport> {
        let ai = self.entry(function)?;
        let bi = other.entry(function)?;
        if self.functions[ai].arity != other.functions[bi].arity {
            return Err(other.functions[bi].terms[0].at.error("compare.arity"));
        }
        budget.validate()?;
        let mut a = Evaluation::new(budget.steps);
        let mut b = Evaluation::new(budget.steps);
        let mut report = SearchReport {
            checked: 0,
            examples_checked: 0,
            outcome: SearchOutcome::NoDifferenceFound,
        };
        for (args, from_example) in probes(&[(self, ai), (other, bi)]) {
            if report.checked == budget.inputs {
                report.outcome = SearchOutcome::InputLimit;
                break;
            }
            let pair = a
                .probe(self, ai, &args)
                .map_err(|e| (Side::A, e))
                .and_then(|left| {
                    b.probe(other, bi, &args)
                        .map(|right| (left, right))
                        .map_err(|e| (Side::B, e))
                });
            let ((va, ta), (vb, tb)) = match pair {
                Ok(pair) => pair,
                Err((side, e)) if e.code == "limit.steps" => {
                    report.outcome = SearchOutcome::StepLimit { side, at: e.at };
                    break;
                }
                Err((_, e)) => return Err(e),
            };
            report.checked += 1;
            report.examples_checked += usize::from(from_example);
            if va != vb {
                let (pa, pb) = paths(self, ta, other, tb, (va, vb));
                report.outcome = SearchOutcome::Divergence(Counterexample {
                    function: function.into(),
                    args,
                    from_example,
                    a: Observation {
                        value: va,
                        path: pa,
                    },
                    b: Observation {
                        value: vb,
                        path: pb,
                    },
                });
                break;
            }
        }
        Ok(report)
    }
}
