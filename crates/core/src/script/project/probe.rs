//! Compare a caller in two closed projects. Both VMs must agree on every
//! observation. A missing observation stops the search rather than skipping it.
use super::MAX_PROBE_PAIRS;
use super::{FileTests, Result, Script, Snapshot, TestSession};
use crate::script::{expr, question::scalar_literal, with_stack, BehaviorSide, Expr, Value, Vm};
use std::str::FromStr;

pub const MAX_PROBE_ANSWER: usize = 4096;

/// One explicit, finite integer range. The selector is data, never a program.
#[derive(Clone, Debug)]
pub struct ProbeSpec {
    target: String,
    first: i64,
    last: i64,
}

impl FromStr for ProbeSpec {
    type Err = String;

    fn from_str(query: &str) -> Result<Self> {
        if query.len() > 512 || query.contains(['\0', '\n', '\r']) {
            return Err("probe.query".into());
        }
        let (target, range) = query
            .trim()
            .strip_suffix(')')
            .and_then(|q| q.split_once('('))
            .ok_or("probe.query")?;
        let target = target.trim();
        if !target.split('.').all(expr::plain_name) {
            return Err("probe.query".into());
        }
        let (first, last) = with_stack(|| {
            let Expr::Range(start, Some(end), inclusive) =
                expr(range, 1).map_err(|_| "probe.range")?
            else {
                return Err("probe.range".into());
            };
            let (Expr::Int(first), Expr::Int(end)) = (*start, *end) else {
                return Err("probe.range".into());
            };
            let last = if inclusive {
                end
            } else {
                end.checked_sub(1).ok_or("probe.empty")?
            };
            if first > last {
                return Err("probe.empty".into());
            }
            Ok((first, last))
        })?;
        Ok(Self {
            target: target.into(),
            first,
            last,
        })
    }
}

impl ProbeSpec {
    /// Resolve a proposed comparison without evaluating examples or calls.
    /// This is also the first step of the actual search.
    pub fn validate(&self, before: &Snapshot, after: &Snapshot) -> Result<()> {
        self.resolve(before, after).map(|_| ())
    }

    fn resolve<'a>(&'a self, before: &'a Snapshot, after: &Snapshot) -> Result<(&'a str, &'a str)> {
        if before.entry() != after.entry() || !after.changed_examples(before).is_empty() {
            return Err("probe.examples_changed".into());
        }
        let (path, name) = match self.target.rsplit_once('.') {
            None => (before.entry(), self.target.as_str()),
            Some((module, name)) => {
                let (path, _) = before.modules.get(module).ok_or("probe.module")?;
                (path.as_str(), name)
            }
        };
        // A new requirement belongs to the application, never to the package
        // being reviewed or a second pinned dependency.
        let left = before.file(path)?;
        let right = after.file(path)?;
        if path.starts_with("vendor/") || left.source() != right.source() {
            return Err("probe.caller".into());
        }
        for script in [left, right] {
            let f = script.functions.get(name).ok_or("probe.function")?;
            if !script.is_local(f)
                || f.aggregate
                || f.generic_item
                || name == "main"
                || !f.effects.is_empty()
            {
                return Err("probe.pure_function".into());
            }
            let integer = |ty: &str| ty == "int" || ty.starts_with("int in ");
            let result = script.resolve_alias(&f.result);
            if f.params.len() != 1
                || !integer(script.resolve_alias(&f.params[0].ty))
                || !(integer(result) || matches!(result, "str" | "bool"))
            {
                return Err("probe.signature".into());
            }
        }
        Ok((path, name))
    }
}

/// Keep the receipts and the exact graphs they describe together. The second
/// check can reuse successful examples whose dependencies did not change.
pub struct CheckedPair<'a> {
    sides: [&'a Snapshot; 2],
    reports: [Result<Vec<FileTests>>; 2],
}

pub struct ProbeReport<'a> {
    pub checked: usize,
    /// The untested suffix, only when the pair cap stopped a clean run.
    /// Inspecting it requires a new, explicit comparison.
    pub remaining: Option<String>,
    pub outcome: ProbeOutcome<'a>,
}

pub enum ProbeOutcome<'a> {
    Question(Box<ProbeQuestion<'a>>),
    NoDifference,
    Incomplete(String),
}

/// The interface deliberately has no getters for the two votes. The question
/// borrows the snapshots, so an answer cannot be applied to different graphs.
pub struct ProbeQuestion<'a> {
    sides: [&'a Snapshot; 2],
    path: String,
    function: String,
    input: i64,
    votes: [Value; 2],
}

pub struct ProbeDecision {
    /// The caller is unchanged between the snapshots. This source, including
    /// the new requirement, was checked separately against each library.
    pub source: String,
    pub example: String,
    pub before: ProbeVerdict,
    pub after: ProbeVerdict,
}

impl ProbeDecision {
    /// The left side is the original project. A question never chooses a
    /// side unless precisely one version meets all the requirements.
    pub fn selected(&self) -> Option<BehaviorSide> {
        match (self.before.matches(), self.after.matches()) {
            (true, false) => Some(BehaviorSide::Left),
            (false, true) => Some(BehaviorSide::Right),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct ProbeVerdict {
    pub passed: usize,
    pub total: usize,
}

impl ProbeVerdict {
    pub fn matches(&self) -> bool {
        self.total > 0 && self.passed == self.total
    }
}

impl<'a> CheckedPair<'a> {
    pub fn new(before: &'a Snapshot, after: &'a Snapshot) -> Self {
        let sides = [before, after];
        let mut session = TestSession::default();
        let reports = sides.map(|side| session.check(side));
        Self { sides, reports }
    }

    pub fn reports(&self) -> &[Result<Vec<FileTests>>; 2] {
        &self.reports
    }

    pub fn probe(&self, spec: &ProbeSpec) -> ProbeReport<'a> {
        let mut checked = 0;
        let outcome = self
            .search(spec, &mut checked)
            .unwrap_or_else(ProbeOutcome::Incomplete);
        let remaining = if matches!(&outcome, ProbeOutcome::Incomplete(code) if code == "limit.probe")
        {
            spec.first
                .checked_add(checked as i64)
                .filter(|next| *next <= spec.last)
                .map(|next| format!("{}({next}..={})", spec.target, spec.last))
        } else {
            None
        };
        ProbeReport {
            checked,
            remaining,
            outcome,
        }
    }

    fn search(&self, spec: &ProbeSpec, checked: &mut usize) -> Result<ProbeOutcome<'a>> {
        for report in &self.reports {
            let files = report.as_ref().map_err(Clone::clone)?;
            if files.iter().any(|file| !file.failures.is_empty()) {
                return Err("probe.failing_example".into());
            }
        }
        let [before, after] = self.sides;
        let (path, name) = spec.resolve(before, after)?;
        let left = before.file(path)?;
        let right = after.file(path)?;

        with_stack(|| {
            // An unchanged assertion can call a changed helper on either
            // side of =>. A moving expectation cannot certify an update.
            for (file, script) in before.files() {
                if before.shares(after, file) {
                    continue;
                }
                let other = after.file(file)?;
                for case in script.local_functions().flat_map(|f| &f.examples) {
                    let setup = |s: &Script| {
                        let mut vm = Vm::new(s, &[], None);
                        vm.line = case.line;
                        vm.expectation(case)
                    };
                    if setup(script)? != setup(other)? {
                        return Err("probe.examples_changed".into());
                    }
                }
            }
            let mut a = runner(left, name)?;
            let mut b = runner(right, name)?;
            for input in spec.first..=spec.last {
                if *checked == MAX_PROBE_PAIRS {
                    return Err("limit.probe".into());
                }
                let x = a(input).map_err(|e| format!("before {name}({input}): {e}"))?;
                let y = b(input).map_err(|e| format!("after {name}({input}): {e}"))?;
                *checked += 1;
                if x != y {
                    // Only ask a question if either result could be entered
                    // through the same bounded, single-line answer channel.
                    match (&x, &y) {
                        (Value::Int(_), Value::Int(_)) | (Value::Bool(_), Value::Bool(_)) => {}
                        (Value::Str(a), Value::Str(b)) => {
                            check_text(a)?;
                            check_text(b)?;
                        }
                        _ => return Err("probe.signature".into()),
                    }
                    return Ok(ProbeOutcome::Question(Box::new(ProbeQuestion {
                        sides: self.sides,
                        path: path.into(),
                        function: name.into(),
                        input,
                        votes: [x, y],
                    })));
                }
            }
            Ok(ProbeOutcome::NoDifference)
        })
    }
}

// One lowered plan per side, one step and memory allowance per interpreter
// for the entire range. No host capabilities, inputs or state from main.
fn runner<'a>(script: &'a Script, name: &'a str) -> Result<impl FnMut(i64) -> Result<Value> + 'a> {
    let plan = script.compile_local(name)?;
    let mut source = Vm::new(script, &[], None);
    let mut typed = Vm::new(script, &[], None);
    Ok(move |n| {
        let input = Value::Int(n);
        source.charge(&input)?;
        let value = source.call(name, vec![(None, input.clone())], None)?;
        let lowered = plan.invoke_in(vec![input], None, &mut typed)?;
        if value != lowered {
            return Err(format!("typed.disagreement {name}"));
        }
        Ok(value)
    })
}

fn check_text(text: &str) -> Result<()> {
    if text.len() > MAX_PROBE_ANSWER {
        return Err("limit.probe_answer".into());
    }
    if text.chars().any(|c| c.is_control() && c != '\t') {
        return Err("probe.single_line".into());
    }
    Ok(())
}

impl ProbeQuestion<'_> {
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn function(&self) -> &str {
        &self.function
    }
    pub fn input(&self) -> i64 {
        self.input
    }

    pub fn answer_type(&self) -> &'static str {
        match self.votes[0] {
            Value::Int(_) => "int",
            Value::Bool(_) => "bool",
            Value::Str(_) => "str",
            _ => unreachable!("checked probe signature"),
        }
    }

    /// The answer is a value, not Qwain source. In particular, braces in
    /// text must survive both string parsing and template expansion.
    pub fn confirm(&self, text: &str) -> Result<ProbeDecision> {
        check_text(text)?;
        let answer = match self.votes[0] {
            Value::Int(_) => Value::Int(text.parse().map_err(|_| "probe.expected_int")?),
            Value::Bool(_) => Value::Bool(text.parse().map_err(|_| "probe.expected_bool")?),
            Value::Str(_) => Value::Str(text.into()),
            _ => unreachable!("checked probe signature"),
        };
        let literal = scalar_literal(&answer);
        let script = self.sides[0].file(self.path())?;
        script.ensure(&script.functions[self.function()].result, &answer)?;
        let example = format!("{} => {literal}", self.input);
        let source = script.insert_example(self.function(), &example)?;
        let before = self.verify(0, &source, &answer)?;
        let after = self.verify(1, &source, &answer)?;
        Ok(ProbeDecision {
            source,
            example,
            before,
            after,
        })
    }

    fn verify(&self, side: usize, source: &str, answer: &Value) -> Result<ProbeVerdict> {
        let original = self.sides[side];
        let files: Vec<_> = original
            .files()
            .map(|(p, s)| (p, if p == self.path() { source } else { s.source() }))
            .collect();
        let revised = Snapshot::refresh(Some(original), original.entry(), &files)?;
        let function = self.function();
        let cases = &revised.file(self.path())?.functions[function].examples;
        if cases.len()
            != original.file(self.path())?.functions[function]
                .examples
                .len()
                + 1
        {
            return Err("question.survivors_changed".into());
        }
        let line = cases.last().ok_or("behavior.missing_example")?.line;
        let mut result = ProbeVerdict {
            passed: 0,
            total: 0,
        };
        let mut found = false;
        with_stack(|| {
            for (file, script) in revised.files() {
                script.visit_typed_examples(|row| {
                    result.total += 1;
                    result.passed += usize::from(row.passed());
                    let caller = file == self.path() && row.function == function;
                    if caller && row.line == line {
                        if found
                            || row.inputs != [Value::Int(self.input)]
                            || &row.expected != answer
                            || row.actual != self.votes[side]
                        {
                            return Err("question.survivors_changed".into());
                        }
                        found = true;
                    } else if caller && row.inputs == [Value::Int(self.input)] {
                        return Err("probe.already_covered".into());
                    } else if !row.passed() {
                        return Err("question.survivors_changed".into());
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        if !found {
            return Err("behavior.missing_example".into());
        }
        Ok(result)
    }
}
