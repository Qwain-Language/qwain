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
    pub questions: Vec<Gap>,
}

impl Script {
    fn gap_function(&self, name: &str) -> Result<&Function> {
        let f = self.local_function(name)?;
        if !properties::supported(self, f) {
            return Err("gaps.unsupported".into());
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

    pub fn gaps(&self, name: &str) -> Result<GapReport> {
        let f = self.gap_function(name)?;
        let rows = self.test_typed(name)?;
        if let Some(row) = rows.iter().find(|r| !r.passed()) {
            return Err(format!("{} gaps.failing_example", row.line));
        }
        with_stack(|| {
            let mut rules = Rules::default();
            rules.block(f, &f.body);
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
    Parameter(usize),
}

#[derive(Clone, Copy, PartialEq)]
struct Axis {
    index: usize,
    pivot: Pivot,
    step: i64,
}

impl Axis {
    fn points(self, seed: &[Value]) -> Option<[Value; 2]> {
        let n = match self.pivot {
            Pivot::Flag => {
                return matches!(seed[self.index], Value::Bool(_))
                    .then_some([Value::Bool(true), Value::Bool(false)]);
            }
            Pivot::Constant(n) => n,
            Pivot::Parameter(i) => match seed[i] {
                Value::Int(n) => n,
                _ => return None,
            },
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
    fn block(&mut self, f: &Function, block: &Block) {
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

    fn expression(&mut self, f: &Function, line: usize, value: &Expr) {
        if let Expr::If(test, yes, no) = value.ungrouped() {
            self.guard(f, line, test);
            self.expression(f, line, yes);
            self.expression(f, line, no);
        } else {
            self.guard(f, line, value);
        }
    }

    fn guard(&mut self, f: &Function, line: usize, test: &Expr) {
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

fn parameter(f: &Function, e: &Expr) -> Option<usize> {
    let Expr::Name(name) = e.ungrouped() else {
        return None;
    };
    f.params.iter().position(|p| p.name == *name)
}

impl Rule {
    fn axis(&mut self, index: usize, pivot: Pivot, step: i64) {
        let axis = Axis { index, pivot, step };
        if self.axes.len() <= MAX_RULES && !self.axes.contains(&axis) {
            self.axes.push(axis);
        }
    }

    fn collect(&mut self, f: &Function, test: &Expr) {
        match test.ungrouped() {
            Expr::Binary(a, op, b) if matches!(op.as_str(), "and" | "or") => {
                self.collect(f, a);
                self.collect(f, b);
            }
            Expr::Unary(op, a) if op == "not" => self.collect(f, a),
            Expr::Name(_) => {
                if let Some(i) = parameter(f, test) {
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

    fn comparison(&mut self, f: &Function, a: &Expr, op: &str, b: &Expr) {
        for (lhs, rhs, direction) in [(a, b, 1), (b, a, -1)] {
            let Some(i) = parameter(f, lhs) else {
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
                _ => match parameter(f, rhs) {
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
        let example = match args.as_slice() {
            [one] => format!("{} => ?", literal(one)),
            _ => {
                let values = args.iter().map(literal).collect::<Vec<_>>();
                format!("({}) => ?", values.join(", "))
            }
        };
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
        let uses = |i| rule.axes.iter().any(|a| a.index == i);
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
        for (i, &axis) in rule.axes.iter().enumerate() {
            let Some(points) = axis.points(seed) else {
                continue;
            };
            for &other in &rule.axes[..i] {
                if axis.index == other.index
                    || matches!(axis.pivot, Pivot::Parameter(_))
                    || matches!(other.pivot, Pivot::Parameter(_))
                {
                    continue;
                }
                if let Some(second) = other.points(seed) {
                    self.combination(rule.line, seed, (axis, &points), (other, &second))?;
                }
            }
            let mut args = seed.to_vec();
            args[axis.index] = points[0].clone();
            let Some(at) = self.probe(&args)? else {
                continue;
            };
            let mut neighbor = args.clone();
            neighbor[axis.index] = points[1].clone();
            let Some(next) = self.probe(&neighbor)? else {
                continue;
            };
            if at == next {
                continue;
            }
            let name = &self.f.params[axis.index].name;
            let (kind, reason) = match axis.pivot {
                Pivot::Parameter(j) => {
                    let other = &self.f.params[j].name;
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
                args[x.index] = a.clone();
                args[y.index] = b.clone();
                let Some(v) = self.probe(&args)? else {
                    return Ok(());
                };
                cells.push((args, v));
            }
        }
        let same = |a: usize, b: usize| cells[a].1 == cells[b].1;
        let a = &self.f.params[x.index].name;
        let b = &self.f.params[y.index].name;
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
