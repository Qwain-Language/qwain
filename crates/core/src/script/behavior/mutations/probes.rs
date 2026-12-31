use super::*;
use crate::script::{behavior::gaps, properties, question::scalar_literal, typed::TypedFunction};

mod contrast;

const MAX_PROBES: usize = 64;
const MAX_LITERAL: usize = 2048;

// The old worst case was 64 edits with 64 samples each. A full
// enumeration may use up to 256 pairs but shares that project ceiling.
const MAX_PAIRS: usize = 4096;

#[derive(Default)]
pub(super) struct Budget {
    pairs: usize,
    source: audit::Fuel,
    typed: audit::Fuel,
}

enum Probe {
    Value(Value),
    Failed,
    Limit,
}

fn limited(result: &Result<Value>) -> bool {
    result
        .as_ref()
        .is_err_and(|e| e.split_whitespace().any(|w| w.starts_with("limit.")))
}

impl Budget {
    fn call<'a>(
        &mut self,
        script: &'a Script,
        name: &str,
        args: &[Value],
        plan: Option<&TypedFunction<'a>>,
    ) -> Result<Probe> {
        let result = self
            .source
            .run(script, |vm| vm.invoke_pure(script, name, args.to_vec()));
        if limited(&result) {
            return Ok(Probe::Limit);
        }
        if let Some(plan) = plan {
            let typed = self
                .typed
                .run(script, |vm| plan.invoke_in(args.to_vec(), None, vm));
            if limited(&typed) {
                return Ok(Probe::Limit);
            }
            if result != typed {
                return Err(format!("typed.disagreement {name}"));
            }
        }
        Ok(match result {
            Ok(value) => Probe::Value(value),
            Err(_) => Probe::Failed,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Goal<'a> {
    Local(Option<i64>),
    Caller(callers::Focus<'a>),
    Contrast {
        focus: Option<callers::Focus<'a>>,
        first: &'a MutationWitness,
        prior: &'a MutationSearch,
    },
}

impl<'a> Goal<'a> {
    fn focus(self) -> Option<callers::Focus<'a>> {
        match self {
            Self::Local(_) => None,
            Self::Caller(focus) => Some(focus),
            Self::Contrast { focus, .. } => focus,
        }
    }
}

#[derive(Default)]
pub(super) struct Seeds {
    rows: Vec<Vec<Value>>,
    call_attempts: usize,
}

// A live VM charges for detaching shared list pages on a later write.
// Copy bounded literal data so observation cannot change those charges.
fn sample_value(v: &Value) -> Value {
    match v {
        Value::List(items) => Value::List(items.iter().map(sample_value).collect()),
        Value::Tuple(items) => Value::Tuple(items.iter().map(sample_value).collect()),
        Value::Record(name, fields) => Value::Record(
            name.clone(),
            fields
                .iter()
                .map(|(k, v)| (k.clone(), sample_value(v)))
                .collect(),
        ),
        Value::Variant(name, fields) => {
            Value::Variant(name.clone(), fields.iter().map(sample_value).collect())
        }
        _ => v.clone(),
    }
}

impl Seeds {
    pub fn remember(&mut self, row: &ExampleResult) {
        if row.receiver.is_none()
            && self.rows.len() < 8
            && arguments(&row.inputs).is_some()
            && !self.rows.contains(&row.inputs)
        {
            self.rows.push(row.inputs.clone());
        }
    }

    // A loop may invoke the same helper thousands of times. Bound both
    // serialization attempts and retained rows, even for repeated inputs.
    pub fn remember_call(&mut self, f: &Function, env: &Env) -> bool {
        if self.rows.len() == 8
            || self.call_attempts == 32
            || f.aggregate
            || f.generic_item
            || f.name.contains('.')
        {
            return false;
        }
        self.call_attempts += 1;
        // Check the literal budget on references before cloning any values.
        let args = f.params.iter().map(|p| &env.vars[&p.name]);
        if sequence(&mut String::new(), "(", args.clone(), ")").is_none()
            || self.rows.iter().any(|row| row.iter().eq(args.clone()))
        {
            return false;
        }
        self.rows.push(args.map(sample_value).collect());
        true
    }

    pub fn search(
        &self,
        base: &Snapshot,
        changed: &Snapshot,
        path: &str,
        name: &str,
        goal: Goal<'_>,
        budget: &mut Budget,
    ) -> Result<MutationOutcome> {
        let original = base.file(path)?;
        let revised = changed.file(path)?;
        let f = original.local_function(name)?;
        if !matches!(goal, Goal::Local(_))
            && (f.aggregate
                || f.generic_item
                || f.name.contains('.')
                || name == "main"
                || !f.effects.is_empty())
        {
            return Ok(MutationOutcome::Unknown {
                search: MutationSearch::default(),
                reason: "unsupported_caller",
            });
        }
        let contrast = matches!(goal, Goal::Contrast { .. });
        let space = (!contrast && properties::enumerable_inputs(original, f))
            .then(|| audit::product(original, f))
            .transpose()?;
        let mut search = MutationSearch {
            domain_size: space.as_ref().and_then(|s| s.size),
            ..Default::default()
        };
        // Enumeration always starts from the declared types. Neither the
        // seed count nor the number of heuristic probes can prove coverage.
        let complete = space.as_ref().and_then(audit::Product::all);
        let exhaustive = complete.is_some();
        let inputs = if let Goal::Contrast { first, prior, .. } = goal {
            let allowance = prior
                .domain_size
                .filter(|&n| n <= super::super::PROBE_LIMIT)
                .unwrap_or(MAX_PROBES)
                .saturating_sub(prior.probes);
            if allowance == 0 {
                return Ok(MutationOutcome::Unknown {
                    search,
                    reason: "probe_limit",
                });
            }
            self.neighbors(original, f, first, allowance.min(16))
        } else if let Some(all) = complete {
            all.collect::<Vec<_>>()
        } else {
            self.candidates(original, f, goal, space.as_ref())
        };
        let mut reason = if contrast {
            "no_contrast"
        } else if inputs.is_empty() && self.rows.is_empty() && f.examples.is_empty() {
            "no_sample"
        } else if space.is_some() {
            "domain_too_large"
        } else {
            "unsupported_domain"
        };
        let mut pending = inputs
            .into_iter()
            .rev()
            .map(|args| (args, !exhaustive && !contrast))
            .collect::<Vec<_>>();
        let mut difference = false;
        let plans = if exhaustive {
            Some((original.compile_local(name)?, revised.compile_local(name)?))
        } else {
            None
        };
        while let Some((args, expand)) = pending.pop() {
            if !exhaustive && search.probes == MAX_PROBES {
                break;
            }
            if budget.pairs == MAX_PAIRS {
                reason = "pair_limit";
                break;
            }
            if exhaustive {
                for (p, arg) in f.params.iter().zip(&args) {
                    original.ensure(&p.ty, arg)?;
                    revised.ensure(&p.ty, arg)?;
                }
            }
            search.probes += 1;
            budget.pairs += 1;
            let a = budget.call(original, name, &args, plans.as_ref().map(|p| &p.0))?;
            let b = budget.call(revised, name, &args, plans.as_ref().map(|p| &p.1))?;
            if matches!(a, Probe::Limit) || matches!(b, Probe::Limit) {
                reason = "execution_limit";
                break;
            }
            if expand && matches!((&a, &b), (Probe::Failed, Probe::Failed)) {
                // Both paths can stop at an empty list before the edit.
                // Try one small, type-checked replacement at a time.
                for (i, v) in args.iter().enumerate() {
                    for extra in populated(v) {
                        if original.ensure(&f.params[i].ty, &extra).is_ok() {
                            let mut next = args.clone();
                            next[i] = extra;
                            pending.push((next, false));
                        }
                    }
                }
            }
            // Even two identical traps leave a hole in the proof. Continue
            // looking for a positive witness on other inputs.
            let (Probe::Value(a), Probe::Value(b)) = (a, b) else {
                reason = "evaluation_failed";
                continue;
            };
            search.compared += 1;
            if a == b {
                continue;
            }
            let (Some(input), Some(expected), Some(changed_result)) =
                (arguments(&args), literal(&a), literal(&b))
            else {
                difference = true;
                continue;
            };
            let (varied, from_result) = if let Goal::Contrast { first, .. } = goal {
                if a == *first.original_result && changed_result == first.changed_result {
                    continue;
                }
                let (label, returned) = contrast::variation(f, first, &args)?;
                (Some(label), returned)
            } else {
                (None, false)
            };
            let example = format!("{input} => {expected}");
            // An observation alone isn't a suggestion. The exact source we
            // print must parse, bind the same inputs and fail on this edit.
            let (left, first) = added_case(base, path, f, &example, goal)?;
            let (right, second) = added_case(changed, path, f, &example, goal)?;
            if left.inputs != args
                || right.inputs != args
                || left.expected != a
                || right.expected != a
                || !left.passed()
                || right.passed()
                || right.actual != b
            {
                return Err("mutations.replay_mismatch".into());
            }
            return Ok(MutationOutcome::Uncovered {
                search,
                witness: MutationWitness {
                    example,
                    changed_result,
                    same_input: goal.focus().map(|_| first && second),
                    original_result: Box::new(sample_value(&a)),
                    from_result,
                    varied,
                    inputs: args,
                },
            });
        }
        if difference {
            reason = "unrenderable_difference";
        } else if exhaustive && search.domain_size == Some(search.compared) {
            return Ok(MutationOutcome::Equivalent {
                inputs: search.compared,
            });
        }
        Ok(MutationOutcome::Unknown { search, reason })
    }

    fn candidates(
        &self,
        script: &Script,
        f: &Function,
        goal: Goal<'_>,
        space: Option<&audit::Product>,
    ) -> Vec<Vec<Value>> {
        // A caller can discard or round away a changed result. Try its
        // actual arguments before searching nearby values. A direct example
        // has already checked its own input during replay.
        let mut out = if f.examples.is_empty() {
            self.rows.clone()
        } else {
            vec![]
        };
        if (self.rows.is_empty() && matches!(goal, Goal::Local(_)))
            || f.aggregate
            || f.generic_item
            || f.name.contains('.')
        {
            return out;
        }
        let mut guards = vec![];
        guard_literals(&f.body, &mut guards);
        let mut points = match goal {
            Goal::Local(point) => Vec::from_iter(point),
            Goal::Caller(_) | Goal::Contrast { .. } => vec![],
        };
        points.extend([0, 1, -1]);
        for &n in &guards {
            points.extend(
                [Some(n), n.checked_sub(1), n.checked_add(1)]
                    .into_iter()
                    .flatten(),
            );
        }
        let boundary = gaps::boundary_inputs(script, f);
        // Share the format of a numeric row across examples for the same
        // parameter. Its companion state can exercise a different branch.
        let mut rows = vec![];
        for (i, _) in f.params.iter().enumerate() {
            if let Some(sep) = self.rows.iter().find_map(|args| match args.get(i) {
                Some(Value::Str(s)) => numeric_separator(s),
                _ => None,
            }) {
                rows.push((i, sep));
            }
        }
        let mut widths: Vec<_> = guards
            .iter()
            .copied()
            .filter(|n| (2..=128).contains(n))
            .collect();
        widths.sort_unstable();
        let mut push = |args: Vec<Value>| {
            if args.len() <= f.params.len()
                && f.params[args.len()..].iter().all(|p| p.default.is_some())
                && !self.rows.contains(&args)
                && !out.contains(&args)
                && f.params
                    .iter()
                    .zip(&args)
                    .all(|(p, v)| script.ensure(&p.ty, v).is_ok())
            {
                out.push(args);
            }
            out.len() == MAX_PROBES
        };
        if let Goal::Caller(focus) = goal {
            if focus.project(&self.rows, &mut push) {
                return out;
            }
        }
        for seed in &self.rows {
            if seed.len() != f.params.len() {
                continue;
            }
            for args in boundary(seed) {
                if push(args) {
                    return out;
                }
            }
            for (i, value) in seed.iter().enumerate() {
                let mut try_value = |value| {
                    let mut args = seed.clone();
                    args[i] = value;
                    push(args)
                };
                match value {
                    Value::Int(_) => {
                        for &n in &points {
                            if try_value(Value::Int(n)) {
                                return out;
                            }
                        }
                    }
                    Value::Bool(v) => {
                        if try_value(Value::Bool(!v)) {
                            return out;
                        }
                    }
                    Value::Str(text) => {
                        if let Some((head, tail)) = text.split_once('\n') {
                            for s in [tail.to_owned(), format!("{head}\n{text}")] {
                                if try_value(Value::Str(s)) {
                                    return out;
                                }
                            }
                        }
                    }
                    Value::List(items) if items.len() == 1 => {
                        if let Some(first) = items.first() {
                            for v in equal_pairs(first) {
                                if try_value(Value::List([v].into())) {
                                    return out;
                                }
                            }
                        }
                    }
                    _ => {
                        for v in equal_pairs(value) {
                            if try_value(v) {
                                return out;
                            }
                        }
                    }
                }
            }
        }
        for n in points {
            for &(i, sep) in &rows {
                for &width in &widths {
                    let row = format!("{}{n}", format!("0{sep}").repeat(width as usize - 1));
                    for seed in &self.rows {
                        if seed.len() != f.params.len() {
                            continue;
                        }
                        let mut args = seed.clone();
                        args[i] = Value::Str(row.clone());
                        if push(args) {
                            return out;
                        }
                    }
                }
            }
        }
        // Spend unused sample slots on bounded axes. Keep all earlier
        // candidates first, including the ones inferred from helper calls.
        if let (Goal::Caller(_), Some(space)) = (goal, space) {
            space.slices(push);
        }
        out
    }
}

// Turn a pair of different observations into a tie. Use only records of
// the same declared type and keep every other field of the example intact.
fn equal_pairs(value: &Value) -> Vec<Value> {
    let Value::Record(name, fields) = value else {
        return vec![];
    };
    let mut out = vec![];
    for (i, (_, a)) in fields.iter().enumerate() {
        let Value::Record(left, _) = a else { continue };
        for (_, b) in fields {
            if matches!(b, Value::Record(right, _) if left == right && a != b) {
                let mut next = fields.clone();
                next[i].1 = b.clone();
                out.push(Value::Record(name.clone(), next));
                if out.len() == 8 {
                    return out;
                }
            }
        }
    }
    out
}

fn populated(value: &Value) -> Vec<Value> {
    let mut out = vec![];
    match value {
        Value::List(items) if items.is_empty() => {
            for v in [Value::Int(0), Value::List([Value::Int(0)].into())] {
                out.push(Value::List([v.clone(), v].into()));
            }
        }
        Value::Record(name, fields) => {
            for (i, (_, v)) in fields.iter().enumerate() {
                for replacement in populated(v) {
                    let mut next = fields.clone();
                    next[i].1 = replacement;
                    out.push(Value::Record(name.clone(), next));
                    if out.len() == 8 {
                        return out;
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn numeric_separator(s: &str) -> Option<char> {
    let sep = s.chars().find(|c| matches!(c, ',' | ';' | '|' | '\t'))?;
    s.split(sep)
        .all(|part| part.parse::<i64>().is_ok())
        .then_some(sep)
}

fn added_case(
    snapshot: &Snapshot,
    path: &str,
    f: &Function,
    example: &str,
    goal: Goal<'_>,
) -> Result<(ExampleResult, bool)> {
    let source = snapshot.file(path)?.insert_example(&f.name, example)?;
    let next = snapshot.with_source(path, &source)?;
    let script = next.file(path)?;
    let revised = script.local_function(&f.name)?;
    if revised.examples.len() != f.examples.len() + 1 {
        return Err("mutations.example_count".into());
    }
    let case = &revised.examples[f.examples.len()];
    let plan = script.example_plan(&f.name)?;
    let mut vm = Vm::new(script, &[], None);
    let mut watch;
    if let Some(focus) = goal.focus() {
        watch = callers::Watch {
            focus,
            matched: false,
        };
        vm.call_observer = Some(&mut watch);
        let row = script.check_case_in(revised, case, Some(&plan), &mut vm)?.0;
        return Ok((row, watch.matched));
    }
    Ok((
        script.check_case_in(revised, case, Some(&plan), &mut vm)?.0,
        false,
    ))
}

pub(super) fn arguments(args: &[Value]) -> Option<String> {
    if let [v] = args {
        return literal(v);
    }
    let mut out = String::new();
    sequence(&mut out, "(", args, ")")?;
    Some(out)
}

pub(super) fn literal(v: &Value) -> Option<String> {
    let mut out = String::new();
    write_value(&mut out, v)?;
    Some(out)
}

fn sequence<'a>(
    out: &mut String,
    open: &str,
    values: impl IntoIterator<Item = &'a Value>,
    close: &str,
) -> Option<()> {
    out.push_str(open);
    for (i, v) in values.into_iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_value(out, v)?;
    }
    out.push_str(close);
    (out.len() <= MAX_LITERAL).then_some(())
}

fn write_value(out: &mut String, value: &Value) -> Option<()> {
    match value {
        Value::Unit => out.push_str("()"),
        Value::Str(s)
            if s.len() > MAX_LITERAL
                || s.chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\0')) =>
        {
            return None
        }
        Value::Bool(_) | Value::Int(_) | Value::Str(_) => out.push_str(&scalar_literal(value)),
        Value::List(items) => sequence(out, "[", items, "]")?,
        Value::Tuple(items) => sequence(out, "(", items, ")")?,
        Value::Record(name, fields) => {
            out.push_str(name);
            out.push('(');
            for (i, (key, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(key);
                out.push_str(": ");
                write_value(out, v)?;
            }
            out.push(')');
        }
        Value::Variant(name, items) => {
            out.push_str(name);
            if !items.is_empty() {
                sequence(out, "(", items, ")")?;
            }
        }
        _ => return None,
    }
    (out.len() <= MAX_LITERAL).then_some(())
}
