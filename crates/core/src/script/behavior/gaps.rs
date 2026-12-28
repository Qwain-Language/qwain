//! Ask for a missing requirement using one implementation. Only differences
//! are evidence. The function's own answer is never a proposed requirement.
use super::*;
use crate::script::properties::{self, Rule as Property};
use crate::script::typed::TypedFunction;

const MAX_RULES: usize = 32;
// Count cache hits too. Many overlapping rules can revisit the same four inputs.
const MAX_LOOKUPS: usize = 4096;
const MAX_QUESTIONS: usize = 6;

#[derive(Debug)]
pub struct Gap {
    pub kind: &'static str,
    pub line: usize,
    pub inputs: Vec<Value>,
    pub example: String,
    pub reason: String,
}

#[derive(Default, Debug)]
pub struct GapReport {
    pub examples: usize,
    pub probes: usize,
    pub skipped: usize,
    pub limited: bool,
    pub no_strategy: bool,
    pub questions: Vec<Gap>,
}

impl Script {
    pub(super) fn gap_function(&self, name: &str) -> Result<&Function> {
        let f = self.local_function(name)?;
        // Property rules still require scalar parameters. Gap search can also
        // change a single scalar field, keeping the rest of the example intact.
        if f.aggregate
            || f.name.contains('.')
            || f.name == "main"
            || !f.effects.is_empty()
            || !properties::scalar(self, &f.result)
            || f.params.is_empty()
        {
            return Err("gaps.unsupported".into());
        }
        let mut width = 0;
        for param in &f.params {
            let unsupported = || format!("gaps.unsupported {} {}", param.name, param.ty);
            if param.default.is_some() {
                return Err(unsupported());
            }
            if properties::scalar(self, &param.ty) {
                width += 1;
            } else {
                let fields = self
                    .records
                    .get(self.resolve_alias(&param.ty))
                    .ok_or_else(unsupported)?;
                if fields.is_empty()
                    || fields
                        .iter()
                        .any(|field| !properties::scalar(self, &field.ty))
                {
                    return Err(unsupported());
                }
                width += fields.len();
            }
            if width > properties::MAX_PARAMS {
                return Err("gaps.width".into());
            }
        }
        match f.examples.len() {
            0 => Err("example.none".into()),
            n if n > properties::MAX_ROWS => Err("gaps.example_limit".into()),
            _ => Ok(f),
        }
    }

    /// Eligibility only. Inspecting a document must never run its examples.
    pub fn can_find_gaps(&self, name: &str) -> bool {
        self.gap_function(name).is_ok()
    }

    pub(super) fn passing_examples(&self, name: &str) -> Result<Vec<ExampleResult>> {
        let rows = self.test_typed(name)?;
        if let Some(row) = rows.iter().find(|r| !r.passed()) {
            return Err(format!("{} gaps.failing_example", row.line));
        }
        Ok(rows)
    }

    pub fn gaps(&self, name: &str) -> Result<GapReport> {
        let f = self.gap_function(name)?;
        let rows = self.passing_examples(name)?;
        with_stack(|| {
            let mut rules = Rules::default();
            let inputs = Inputs { f, script: self };
            rules.block(&inputs, &f.body);
            let mut search = Search {
                f,
                seeds: &rows,
                cache: Vec::new(),
                lookups: 0,
                source: Budget::new(self),
                typed: self.compile_local(name)?,
                vm: Vm::new(self, &[], None),
                report: GapReport {
                    examples: rows.len(),
                    limited: rules.limited,
                    no_strategy: rules.items.is_empty() && f.example_where.is_none(),
                    ..GapReport::default()
                },
            };
            if let Some(header) = &f.example_where {
                for property in properties::rules(self, f)? {
                    search.property(header.line, property)?;
                }
            }
            for rule in &rules.items {
                search.reversals(rule)?;
            }
            // Give each condition a chance before moving to the next seed.
            'search: for row in &rows {
                for rule in &rules.items {
                    if search.lookups == MAX_LOOKUPS {
                        search.report.limited = true;
                        break 'search;
                    }
                    search.around(rule, &row.inputs)?;
                }
            }
            Ok(search.report)
        })
    }
}

// A comparison supplies two points on opposite sides, one at equality.
// A boolean parameter supplies the points true and false.
#[derive(Clone, Copy, PartialEq)]
enum Pivot {
    Flag,
    Constant(i64),
    Parameter(Slot),
    Quotient { offset: i64, divisor: i64 },
}

#[derive(Clone, Copy, PartialEq)]
struct Slot {
    index: usize,
    field: Option<usize>,
}

impl Slot {
    fn get(self, seed: &[Value]) -> &Value {
        match (&seed[self.index], self.field) {
            (Value::Record(_, fields), Some(i)) => &fields[i].1,
            (v, _) => v,
        }
    }

    fn set(self, args: &mut [Value], value: &Value) {
        let target = &mut args[self.index];
        if let (Value::Record(_, fields), Some(i)) = (&mut *target, self.field) {
            fields[i].1 = value.clone();
        } else {
            *target = value.clone();
        }
    }

    fn label(self, f: &Function, seed: &[Value]) -> String {
        let name = &f.params[self.index].name;
        match (&seed[self.index], self.field) {
            (Value::Record(_, fields), Some(i)) => format!("{name}.{}", fields[i].0),
            _ => name.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Axis {
    slot: Slot,
    pivot: Pivot,
    step: i64,
}

impl Axis {
    fn points(self, seed: &[Value], inputs: &Inputs<'_>) -> Option<[Value; 2]> {
        let n = match self.pivot {
            Pivot::Flag => {
                return matches!(self.slot.get(seed), Value::Bool(_))
                    .then_some([Value::Bool(true), Value::Bool(false)]);
            }
            Pivot::Constant(n) => n,
            Pivot::Parameter(slot) => match slot.get(seed) {
                Value::Int(n) => *n,
                _ => return None,
            },
            Pivot::Quotient { offset, divisor } => {
                let Value::Int(x) = self.slot.get(seed) else {
                    return None;
                };
                // For d > 0 Euclidean division jumps between k*d-1 and k*d,
                // including below zero. Keep both the input and numerator in i64.
                let y = i128::from(x.checked_add(offset)?);
                let d = i128::from(divisor);
                let lower = y - y.rem_euclid(d);
                let upper = lower + d;
                let mut edges = [lower, upper];
                if upper - y < y - lower {
                    edges.reverse();
                }
                let script = inputs.script;
                let ty = inputs.ty(self.slot);
                return edges.into_iter().find_map(|edge| {
                    let point = |v: i128| {
                        i64::try_from(v).ok()?;
                        let input = Value::Int(i64::try_from(v - i128::from(offset)).ok()?);
                        script.ensure(ty, &input).ok()?;
                        Some(input)
                    };
                    Some([point(edge - 1)?, point(edge)?])
                });
            }
        };
        Some([Value::Int(n), Value::Int(n.checked_add(self.step)?)])
    }
}

struct Rule {
    line: usize,
    axes: Vec<Axis>,
}

#[derive(Default)]
struct Rules {
    items: Vec<Rule>,
    count: usize,
    limited: bool,
}

impl Rules {
    fn block(&mut self, f: &Inputs, block: &Block) {
        for s in block {
            let line = s.line;
            match &s.kind {
                Stmt::If(test, yes, no) => {
                    self.guard(f, line, test);
                    self.block(f, yes);
                    self.block(f, no);
                }
                Stmt::While(spec) => {
                    self.guard(f, line, &spec.test);
                    self.block(f, &spec.body);
                    self.block(f, &spec.otherwise);
                }
                Stmt::For(_, _, body) | Stmt::BindBlock(_, _, body) | Stmt::Each(body) => {
                    self.block(f, body)
                }
                Stmt::Return(value, _) | Stmt::Let { value, .. } | Stmt::Assign(_, value) => {
                    self.expression(f, line, value)
                }
                _ => {}
            }
        }
    }

    fn expression(&mut self, f: &Inputs, line: usize, value: &Expr) {
        if let Expr::If(test, yes, no) = value.ungrouped() {
            self.guard(f, line, test);
            self.expression(f, line, yes);
            self.expression(f, line, no);
        } else {
            self.guard(f, line, value);
        }
    }

    fn guard(&mut self, f: &Inputs, line: usize, test: &Expr) {
        let mut rule = Rule {
            line,
            axes: Vec::new(),
        };
        rule.collect(f, test);
        if rule.axes.is_empty() {
            return;
        }
        if self.count + rule.axes.len() > MAX_RULES {
            self.limited = true;
            rule.axes.truncate(MAX_RULES - self.count);
        }
        if !rule.axes.is_empty() {
            self.count += rule.axes.len();
            self.items.push(rule);
        }
    }
}

struct Inputs<'a> {
    f: &'a Function,
    script: &'a Script,
}

impl Inputs<'_> {
    fn ty(&self, slot: Slot) -> &str {
        let ty = self.script.resolve_alias(&self.f.params[slot.index].ty);
        match slot.field {
            None => ty,
            Some(i) => self.script.resolve_alias(&self.script.records[ty][i].ty),
        }
    }

    fn slot(&self, expr: &Expr) -> Option<Slot> {
        let (base, field) = match expr.ungrouped() {
            Expr::Field(base, key) => (base.ungrouped(), Some(key)),
            e => (e, None),
        };
        let Expr::Name(name) = base else { return None };
        let index = self.f.params.iter().position(|p| p.name == *name)?;
        let ty = self.script.resolve_alias(&self.f.params[index].ty);
        let field = match (self.script.records.get(ty), field) {
            (Some(fields), Some(key)) => Some(fields.iter().position(|p| p.name == *key)?),
            (None, None) => None,
            _ => return None,
        };
        Some(Slot { index, field })
    }
}

impl Rule {
    fn axis(&mut self, slot: Slot, pivot: Pivot, step: i64) {
        let axis = Axis { slot, pivot, step };
        if self.axes.len() <= MAX_RULES && !self.axes.contains(&axis) {
            self.axes.push(axis);
        }
    }

    fn collect(&mut self, f: &Inputs, test: &Expr) {
        match test.ungrouped() {
            Expr::Binary(a, op, b) if matches!(op.as_str(), "and" | "or") => {
                self.collect(f, a);
                self.collect(f, b);
            }
            Expr::Unary(op, a) if op == "not" => self.collect(f, a),
            Expr::Binary(a, op, b) if op == "//" => {
                let Expr::Int(divisor) = b.ungrouped() else {
                    return;
                };
                if *divisor <= 0 {
                    return;
                }
                let (input, offset) = match a.ungrouped() {
                    Expr::Binary(x, op, c) if op == "+" => {
                        let Expr::Int(c) = c.ungrouped() else { return };
                        (x.as_ref(), *c)
                    }
                    x => (x, 0),
                };
                if let Some(slot) = f.slot(input) {
                    self.axis(
                        slot,
                        Pivot::Quotient {
                            offset,
                            divisor: *divisor,
                        },
                        0,
                    );
                }
            }
            Expr::Name(_) | Expr::Field(..) => {
                if let Some(i) = f.slot(test).filter(|s| f.ty(*s) == "bool") {
                    self.axis(i, Pivot::Flag, 0);
                }
            }
            Expr::Compare(first, rest) => {
                let mut left = first.as_ref();
                for (op, right) in rest {
                    self.comparison(f, left, op, right);
                    left = right;
                }
            }
            _ => {}
        }
    }

    fn comparison(&mut self, f: &Inputs, a: &Expr, op: &str, b: &Expr) {
        for (lhs, rhs, direction) in [(a, b, 1), (b, a, -1)] {
            let Some(i) = f.slot(lhs) else {
                continue;
            };
            let pivot = match rhs.ungrouped() {
                Expr::Int(n) => Pivot::Constant(*n),
                Expr::Bool(_) => {
                    self.axis(i, Pivot::Flag, 0);
                    continue;
                }
                Expr::Range(lo, hi, inclusive) => {
                    if let Expr::Int(n) = lo.ungrouped() {
                        self.axis(i, Pivot::Constant(*n), -1);
                    }
                    if let Some(Expr::Int(n)) = hi.as_deref().map(Expr::ungrouped) {
                        self.axis(i, Pivot::Constant(*n), if *inclusive { 1 } else { -1 });
                    }
                    continue;
                }
                _ => match f.slot(rhs) {
                    Some(j) if i != j => Pivot::Parameter(j),
                    _ => continue,
                },
            };
            match op {
                "<" | ">=" => self.axis(i, pivot, -direction),
                ">" | "<=" => self.axis(i, pivot, direction),
                "==" | "!=" => {
                    self.axis(i, pivot, -1);
                    self.axis(i, pivot, 1);
                }
                _ => {}
            }
        }
    }
}

// Audit and gaps inspect the same parsed conditions and division steps.
// The auditor compares complete observed calls against explicit properties.
pub(super) fn boundary_inputs<'a>(
    script: &'a Script,
    f: &'a Function,
) -> impl Fn(&[Value]) -> Vec<Vec<Value>> + 'a {
    let inputs = Inputs { f, script };
    let mut rules = Rules::default();
    rules.block(&inputs, &f.body);
    for contract in &f.contracts {
        rules.guard(&inputs, f.line, contract);
    }
    move |seed| {
        let mut out = vec![];
        for axis in rules.items.iter().flat_map(|r| &r.axes) {
            if let Some(points) = axis.points(seed, &inputs) {
                for point in points {
                    let mut args = seed.to_vec();
                    axis.slot.set(&mut args, &point);
                    out.push(args);
                }
            }
        }
        out
    }
}

struct Search<'a> {
    f: &'a Function,
    seeds: &'a [ExampleResult],
    lookups: usize,
    cache: Vec<(Vec<Value>, Option<Value>)>,
    source: Budget<'a>,
    typed: TypedFunction<'a>,
    vm: Vm<'a>,
    report: GapReport,
}

impl Search<'_> {
    fn known(&self, args: &[Value]) -> Option<&Value> {
        self.seeds
            .iter()
            .find(|r| r.inputs == args)
            .map(|r| &r.actual)
    }

    fn probe(&mut self, args: &[Value]) -> Result<Option<Value>> {
        if self.lookups == MAX_LOOKUPS {
            self.report.limited = true;
            return Ok(None);
        }
        self.lookups += 1;
        if let Some(v) = self.known(args) {
            return Ok(Some(v.clone()));
        }
        if let Some((_, answer)) = self.cache.iter().find(|(k, _)| k.as_slice() == args) {
            return Ok(answer.clone());
        }
        if self.cache.len() == PROBE_LIMIT {
            self.report.limited = true;
            return Ok(None);
        }
        let input = Input {
            args: args.to_vec(),
            receiver: None,
        };
        self.report.probes += 1;
        let result = if let Some(v) = self.source.run(&self.f.name, &input)? {
            let typed = self.typed.invoke_in(args.to_vec(), None, &mut self.vm)?;
            if typed != v.result {
                return Err("typed.disagreement".into());
            }
            Some(v.result)
        } else {
            self.report.skipped += 1;
            None
        };
        self.cache.push((input.args, result.clone()));
        Ok(result)
    }

    fn ask(&mut self, kind: &'static str, line: usize, args: Vec<Value>, reason: String) {
        if self.known(&args).is_some() {
            return;
        }
        if let Some(q) = self.report.questions.iter_mut().find(|q| q.inputs == args) {
            if kind == "combination" && q.kind == "boundary" {
                q.kind = kind;
                q.line = line;
                q.reason = reason;
            }
            return;
        }
        if self.report.questions.len() == MAX_QUESTIONS {
            self.report.limited = true;
            return;
        }
        let example = requirement::question_text(&args);
        self.report.questions.push(Gap {
            kind,
            line,
            inputs: args,
            example,
            reason,
        });
    }

    // A missing second row is a question, never a conflicting requirement.
    fn property(&mut self, line: usize, rule: Property) -> Result<()> {
        for row in self.seeds {
            let mut candidates = Vec::new();
            match rule {
                Property::Symmetric(i, j) => {
                    let mut args = row.inputs.clone();
                    args.swap(i, j);
                    candidates.push(args);
                }
                Property::Nondecreasing(i) | Property::Nonincreasing(i) => {
                    let Value::Int(n) = row.inputs[i] else {
                        return Err("example.property_order".into());
                    };
                    for x in [n.checked_sub(1), n.checked_add(1)].into_iter().flatten() {
                        let mut args = row.inputs.clone();
                        args[i] = Value::Int(x);
                        candidates.push(args);
                    }
                }
            }
            for args in candidates {
                let Some(v) = self.probe(&args)? else {
                    continue;
                };
                if let Some(reason) = rule.violation(&row.inputs, &row.expected, &args, &v) {
                    let label = rule.label(self.f);
                    let prior = row.line;
                    let message = format!("Against L{prior}, this call breaks {label}. {reason}");
                    self.ask("property", line, args, message);
                }
            }
        }
        Ok(())
    }

    fn reversals(&mut self, rule: &Rule) -> Result<()> {
        let uses = |i| rule.axes.iter().any(|a| a.slot.index == i);
        if self.f.params.len() != 2 || !uses(0) || !uses(1) {
            return Ok(());
        }
        for row in self.seeds {
            let Some((a, b)) = int_pair(&row.inputs) else {
                continue;
            };
            let args = vec![Value::Int(b), Value::Int(a)];
            if self.known(&args).is_some() {
                continue;
            }
            if self.probe(&args)?.is_some_and(|v| v != row.actual) {
                let reason = format!(
                    "Swapping the arguments from example L{} changes the result.",
                    row.line
                );
                self.ask("argument_order", rule.line, args, reason);
                break;
            }
        }
        Ok(())
    }

    fn around(&mut self, rule: &Rule, seed: &[Value]) -> Result<()> {
        let inputs = Inputs {
            f: self.f,
            script: self.source.script,
        };
        for (i, &axis) in rule.axes.iter().enumerate() {
            let Some(points) = axis.points(seed, &inputs) else {
                continue;
            };
            for &other in &rule.axes[..i] {
                if axis.slot == other.slot
                    || matches!(axis.pivot, Pivot::Parameter(_))
                    || matches!(other.pivot, Pivot::Parameter(_))
                {
                    continue;
                }
                if let Some(second) = other.points(seed, &inputs) {
                    self.combination(rule.line, seed, (axis, &points), (other, &second))?;
                }
            }
            let mut args = seed.to_vec();
            axis.slot.set(&mut args, &points[0]);
            let Some(at) = self.probe(&args)? else {
                continue;
            };
            let mut neighbor = args.clone();
            axis.slot.set(&mut neighbor, &points[1]);
            let Some(next) = self.probe(&neighbor)? else {
                continue;
            };
            if at == next {
                continue;
            }
            let name = axis.slot.label(self.f, seed);
            let (kind, reason) = match axis.pivot {
                Pivot::Parameter(j) => {
                    let other = j.label(self.f, seed);
                    let message = format!(
                        "The result changes between {name} = {other} and {name} = {}.",
                        literal(&points[1])
                    );
                    ("equality", message)
                }
                _ => {
                    let from = literal(&points[0]);
                    let to = literal(&points[1]);
                    let message = format!("The result changes as {name} goes from {from} to {to}.");
                    ("boundary", message)
                }
            };
            if self.known(&args).is_some() {
                args = neighbor;
            }
            self.ask(kind, rule.line, args, reason);
        }
        Ok(())
    }

    fn combination(
        &mut self,
        line: usize,
        seed: &[Value],
        (x, xs): (Axis, &[Value; 2]),
        (y, ys): (Axis, &[Value; 2]),
    ) -> Result<()> {
        let mut cells = Vec::new();
        for a in xs {
            for b in ys {
                let mut args = seed.to_vec();
                x.slot.set(&mut args, a);
                y.slot.set(&mut args, b);
                let Some(v) = self.probe(&args)? else {
                    return Ok(());
                };
                cells.push((args, v));
            }
        }
        let same = |a: usize, b: usize| cells[a].1 == cells[b].1;
        let a = &x.slot.label(self.f, seed);
        let b = &y.slot.label(self.f, seed);
        let reason = if same(0, 2) != same(1, 3) {
            interaction(a, b, ys, same(0, 2))
        } else if same(0, 1) != same(2, 3) {
            interaction(b, a, xs, same(0, 1))
        } else if same(0, 3) && same(1, 2) && !same(0, 1) {
            format!("Changing {a} swaps the two results for {b}.")
        } else {
            return Ok(());
        };
        for j in [1, 2, 0, 3] {
            if self.known(&cells[j].0).is_none() {
                self.ask("combination", line, cells[j].0.clone(), reason);
                break;
            }
        }
        Ok(())
    }
}

fn interaction(a: &str, b: &str, values: &[Value; 2], first_same: bool) -> String {
    let changes = literal(&values[first_same as usize]);
    let same = literal(&values[(!first_same) as usize]);
    format!("Changing {a} matters at {b} = {changes}. At {b} = {same} the result stays the same.")
}
