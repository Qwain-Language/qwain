//! Relations between written requirements. Neither the function nor any
//! example expression may execute during parsing or editor inspection.
use super::question::scalar_literal;
use super::*;

const MAX_PROPERTIES: usize = 8;
pub(super) const MAX_ROWS: usize = 64;
pub(super) const MAX_PARAMS: usize = 32;

#[derive(Debug)]
pub struct ExampleConflict {
    pub function: String,
    pub property: String,
    pub property_line: usize,
    pub lines: [usize; 2],
    pub examples: [String; 2],
    pub reason: &'static str,
}

impl std::fmt::Display for ExampleConflict {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b] = self.lines;
        let [left, right] = &self.examples;
        write!(
            out,
            "{b} example.conflict {} · {} (L{}) · L{a} {left} vs L{b} {right}. {}",
            self.function, self.property, self.property_line, self.reason
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Rule {
    Symmetric(usize, usize),
    Nondecreasing(usize),
    Nonincreasing(usize),
}

fn integer(ty: &str) -> bool {
    ty == "int" || ty.starts_with("int in ")
}

impl Rule {
    fn parse(s: &Script, f: &Function, e: &Expr) -> Result<Self> {
        let Expr::Call(callee, args) = e.ungrouped() else {
            return Err("example.property_syntax".into());
        };
        let Expr::Name(name) = callee.as_ref() else {
            return Err("example.property_syntax".into());
        };
        let param = |arg: &Arg| -> Result<usize> {
            let Arg::Pos(Expr::Name(key)) = arg else {
                return Err("example.property_parameter".into());
            };
            f.params
                .iter()
                .position(|p| p.name == *key)
                .ok_or_else(|| format!("example.property_parameter {key}"))
        };
        let ty = |i: usize| s.resolve_alias(&f.params[i].ty);
        match (name.as_str(), args.as_slice()) {
            ("symmetric", [a, b]) => {
                let (i, j) = (param(a)?, param(b)?);
                if i == j || ty(i) != ty(j) {
                    return Err("example.property_pair".into());
                }
                Ok(Self::Symmetric(i.min(j), i.max(j)))
            }
            ("nondecreasing" | "nonincreasing", [arg]) => {
                let i = param(arg)?;
                if !integer(ty(i)) || !integer(s.resolve_alias(&f.result)) {
                    return Err("example.property_order".into());
                }
                if name == "nondecreasing" {
                    Ok(Self::Nondecreasing(i))
                } else {
                    Ok(Self::Nonincreasing(i))
                }
            }
            _ => Err(format!("example.property_syntax {name}")),
        }
    }

    pub(super) fn label(self, f: &Function) -> String {
        let name = |i: usize| &f.params[i].name;
        match self {
            Self::Symmetric(i, j) => format!("symmetric({}, {})", name(i), name(j)),
            Self::Nondecreasing(i) => format!("nondecreasing({})", name(i)),
            Self::Nonincreasing(i) => format!("nonincreasing({})", name(i)),
        }
    }

    // Only the named coordinates may vary. Compare directly rather than
    // subtracting two integers that could be at opposite ends of i64.
    pub(super) fn violation(
        self,
        a: &[Value],
        left: &Value,
        b: &[Value],
        right: &Value,
    ) -> Option<&'static str> {
        if left == right {
            return None;
        }
        let fixed = |i, j| {
            a.iter()
                .zip(b)
                .enumerate()
                .all(|(k, (x, y))| k == i || k == j || x == y)
        };
        match self {
            Self::Symmetric(i, j) => (a[i] == b[j] && a[j] == b[i] && fixed(i, j))
                .then_some("Swapping these arguments must preserve the result."),
            Self::Nondecreasing(i) | Self::Nonincreasing(i) => {
                let (Value::Int(x), Value::Int(y), Value::Int(p), Value::Int(q)) =
                    (&a[i], &b[i], left, right)
                else {
                    return None;
                };
                if x == y || !fixed(i, i) {
                    return None;
                }
                let rises = (x < y) == (p < q);
                match self {
                    Self::Nondecreasing(_) if !rises => Some("The result must not fall."),
                    Self::Nonincreasing(_) if rises => Some("The result must not rise."),
                    _ => None,
                }
            }
        }
    }
}

pub(super) fn scalar(s: &Script, ty: &str) -> bool {
    let ty = s.resolve_alias(ty);
    integer(ty) || ty == "bool"
}

/// One coordinate per scalar or scalar field. A record with 33 fields
/// cannot evade the audit width limit by using one parameter.
pub(super) fn input_width(s: &Script, ty: &str) -> Option<usize> {
    if scalar(s, ty) {
        return Some(1);
    }
    let fields = s.records.get(s.resolve_alias(ty))?;
    (!fields.is_empty() && fields.iter().all(|field| scalar(s, &field.ty))).then_some(fields.len())
}

pub(super) fn supported(s: &Script, f: &Function) -> bool {
    !f.params.is_empty() && scalar(s, &f.result) && enumerable_inputs(s, f)
}

pub(super) fn enumerable_inputs(s: &Script, f: &Function) -> bool {
    !f.aggregate
        && !f.name.contains('.')
        && f.name != "main"
        && f.effects.is_empty()
        && !f.generic_item
        && f.params.len() <= MAX_PARAMS
        && f.params.iter().all(|p| p.default.is_none())
        && f.params
            .iter()
            .try_fold(0usize, |n, p| n.checked_add(input_width(s, &p.ty)?))
            .is_some_and(|width| width <= MAX_PARAMS)
}

pub(super) fn rules(s: &Script, f: &Function) -> Result<Vec<Rule>> {
    let Some(header) = &f.example_where else {
        return Ok(vec![]);
    };
    if !supported(s, f) {
        return Err("example.property_signature".into());
    }
    let items = match header.expr.ungrouped() {
        Expr::Tuple(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    if !(1..=MAX_PROPERTIES).contains(&items.len()) || f.examples.len() > MAX_ROWS {
        return Err("example.property_limit".into());
    }
    let mut rules = Vec::new();
    for item in items {
        let rule = Rule::parse(s, f, item)?;
        if rules.contains(&rule) {
            return Err("example.property_duplicate".into());
        }
        rules.push(rule);
    }
    Ok(rules)
}

pub(super) struct Row {
    pub line: usize,
    pub args: Vec<Value>,
    pub expected: Value,
}

impl Row {
    pub(super) fn read(s: &Script, f: &Function, case: &Example) -> Result<Self> {
        let literal = |e: &Expr, ty: &str| -> Result<Value> {
            let v = match e.ungrouped() {
                Expr::Int(n) => Value::Int(*n),
                Expr::Bool(b) => Value::Bool(*b),
                _ => return Err("example.property_literal".into()),
            };
            s.ensure(ty, &v)?;
            Ok(v)
        };
        let args = match case.args.ungrouped() {
            Expr::Tuple(items) => items.as_slice(),
            one => std::slice::from_ref(one),
        };
        // Scope::example already checked arity. Defaults are not allowed here.
        if args.len() != f.params.len() {
            return Err("call.arity".into());
        }
        let args = args
            .iter()
            .zip(&f.params)
            .map(|(arg, p)| {
                let ty = s.resolve_alias(&p.ty);
                let Some(fields) = s.records.get(ty) else {
                    return literal(arg, &p.ty);
                };
                // Do not call a constructor during static inspection. Every field
                // must have an explicit positional scalar literal.
                let Expr::Call(callee, values) = arg.ungrouped() else {
                    return Err("example.property_literal".into());
                };
                if !matches!(callee.as_ref(),Expr::Name(n) if n==ty) || values.len() != fields.len()
                {
                    return Err("example.property_literal".into());
                }
                let entries = fields
                    .iter()
                    .zip(values)
                    .map(|(field, value)| {
                        let Arg::Pos(expr) = value else {
                            return Err("example.property_literal".to_owned());
                        };
                        Ok((field.name.clone(), literal(expr, &field.ty)?))
                    })
                    .collect::<Result<_>>()?;
                let record = Value::Record(ty.into(), entries);
                s.ensure(&p.ty, &record)?;
                Ok(record)
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            line: case.line,
            args,
            expected: literal(&case.expected, &f.result)?,
        })
    }

    fn text(&self) -> String {
        let inputs = self
            .args
            .iter()
            .map(question::input_literal)
            .collect::<Vec<_>>();
        let output = scalar_literal(&self.expected);
        match inputs.as_slice() {
            [one] => format!("{one} => {output}"),
            _ => format!("({}) => {output}", inputs.join(", ")),
        }
    }
}

pub(super) fn check(s: &Script, conflict: &mut Option<ExampleConflict>) -> Result<()> {
    for f in s.local_functions() {
        let Some(header) = &f.example_where else {
            continue;
        };
        let rules = rules(s, f).map_err(|e| format!("{} {e}", header.line))?;
        let mut rows = Vec::<Row>::new();
        for case in &f.examples {
            let row = Row::read(s, f, case).map_err(|e| format!("{} {e}", case.line))?;
            for prior in &rows {
                let same = prior.args == row.args;
                let (property, reason) = if same && prior.expected != row.expected {
                    ("same_input".into(), "One input must have one result.")
                } else if let Some(pair) = rules.iter().find_map(|rule| {
                    rule.violation(&prior.args, &prior.expected, &row.args, &row.expected)
                        .map(|reason| (rule.label(f), reason))
                }) {
                    pair
                } else {
                    continue;
                };
                let problem = ExampleConflict {
                    function: f.name.clone(),
                    property,
                    property_line: header.line,
                    lines: [prior.line, row.line],
                    examples: [prior.text(), row.text()],
                    reason,
                };
                let message = problem.to_string();
                *conflict = Some(problem);
                return Err(message);
            }
            rows.push(row);
        }
    }
    Ok(())
}
