use crate::analysis::{Int, Operator, Term};
use crate::{Program, Result, Site};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub function: String,
    pub args: Vec<i64>,
    pub at: Site,
    pub expected: bool,
    pub actual: bool,
}

impl Outcome {
    pub fn passed(&self) -> bool {
        self.actual == self.expected
    }
}

impl Int {
    fn value(self, args: &[i64]) -> i64 {
        match self {
            Self::Literal(v) => v,
            Self::Parameter(slot) => args[slot],
        }
    }
}

/// Events are in entry order. The nested calls of one term end at `end`
/// (exclusive). Short-circuited terms never enter the trace.
pub(crate) struct Event {
    pub function: usize,
    pub term: usize,
    pub end: usize,
    pub value: bool,
    /// Last comparison actually evaluated in a chain, with concrete operands.
    pub comparison: Option<(usize, i64, i64)>,
}

pub(crate) struct Evaluation {
    remaining: usize,
    watch: Option<(Site, Operator)>,
    stack: Vec<Site>,
    witness: Vec<Site>,
    trace: Option<Vec<Event>>,
}

impl Evaluation {
    pub(crate) fn new(steps: usize) -> Self {
        Self {
            remaining: steps,
            watch: None,
            stack: vec![],
            witness: vec![],
            trace: None,
        }
    }

    /// Reuse one evaluator and its remaining budget for the entire search.
    pub(crate) fn probe(
        &mut self,
        program: &Program,
        id: usize,
        args: &[i64],
    ) -> Result<(bool, &[Event])> {
        self.trace.get_or_insert_with(Vec::new).clear();
        let value = self.call(program, id, args)?;
        Ok((value, self.trace.as_deref().unwrap()))
    }

    fn step(&mut self, at: Site) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(at.error("limit.steps"))?;
        Ok(())
    }

    pub(crate) fn call(&mut self, program: &Program, id: usize, args: &[i64]) -> Result<bool> {
        let function = &program.functions[id];
        for (index, located) in function.terms.iter().enumerate() {
            let at = located.at;
            let position = self.trace.as_mut().map(|trace| {
                trace.push(Event {
                    function: id,
                    term: index,
                    end: 0,
                    value: false,
                    comparison: None,
                });
                trace.len() - 1
            });
            let mut last = None;
            let value = match &located.term {
                Term::Constant(value) => {
                    self.step(at)?;
                    *value
                }
                Term::Call {
                    callee,
                    args: inputs,
                } => {
                    self.step(at)?;
                    let values: Vec<_> = inputs.iter().map(|arg| arg.value(args)).collect();
                    self.stack.push(at);
                    let value = self.call(program, *callee, &values)?;
                    self.stack.pop();
                    value
                }
                Term::Chain(first, rest) => {
                    let mut left = first.value(args);
                    let mut passed = true;
                    for (i, comparison) in rest.iter().enumerate() {
                        self.step(comparison.at)?;
                        let right = comparison.right.value(args);
                        last = Some((i, left, right));
                        passed = comparison.op.test(left, right);
                        if let Some((site, alternative)) = self.watch {
                            if site == comparison.at && alternative.test(left, right) != passed {
                                // Keep only the first divergence. The stack starts at the example.
                                self.witness.clone_from(&self.stack);
                                self.witness.push(site);
                                self.watch = None;
                            }
                        }
                        if !passed {
                            break;
                        }
                        left = right;
                    }
                    passed
                }
            };
            if let (Some(trace), Some(pos)) = (&mut self.trace, position) {
                trace[pos].end = trace.len();
                trace[pos].value = value;
                trace[pos].comparison = last;
            }
            if value != function.conjunction {
                return Ok(value);
            }
        }
        Ok(function.conjunction)
    }
}

impl Program {
    pub fn test(&self, steps: usize) -> Result<Vec<Outcome>> {
        let mut results = Vec::new();
        self.evaluate(steps, |_| true, None, |row, _| results.push(row))?;
        Ok(results)
    }

    /// The budget covers the whole request, not each of its examples separately.
    pub(crate) fn evaluate(
        &self,
        steps: usize,
        include: impl Fn(usize) -> bool,
        watch: Option<(Site, Operator)>,
        mut emit: impl FnMut(Outcome, &[Site]),
    ) -> Result<()> {
        let mut run = Evaluation::new(steps);
        for (id, function) in self.functions.iter().enumerate() {
            if !include(id) {
                continue;
            }
            for case in &function.examples {
                run.watch = watch;
                run.witness.clear();
                run.stack.push(case.at);
                let actual = run.call(self, id, &case.args)?;
                run.stack.pop();
                emit(
                    Outcome {
                        function: function.name.clone(),
                        args: case.args.clone(),
                        at: case.at,
                        expected: case.expected,
                        actual,
                    },
                    &run.witness,
                );
            }
        }
        Ok(())
    }
}
