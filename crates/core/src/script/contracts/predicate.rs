//! A predicate can inspect one slot at a time against constants. Split
//! integer slots wherever an atom can change truth value. Boolean combinations
//! are then constant throughout each Cartesian cell, even across fields.
use super::*;

pub(super) struct Axis<'a> {
    name: &'a str,
    values: Vec<Value>,
    cuts: BTreeSet<i128>,
    used: bool,
}

impl<'a> Axis<'a> {
    pub(super) fn domain(s: &'a Script, ty: &str) -> Proof<Vec<Self>> {
        match s.records.get(ty) {
            Some(fields) if fields.len() > 16 => Err(LIMIT),
            Some(fields) => fields
                .iter()
                .map(|p| Self::new(s, &p.name, &p.ty))
                .collect(),
            None => Ok(vec![Self::new(s, "", ty)?]),
        }
    }

    pub(super) fn partition(self) -> (bool, BTreeSet<i128>) {
        (self.used, self.cuts)
    }

    pub(super) fn merge(&mut self, (used, cuts): &(bool, BTreeSet<i128>)) {
        self.used |= used;
        self.cuts.extend(cuts);
    }

    pub(super) fn new(s: &Script, name: &'a str, ty: &str) -> Proof<Self> {
        let ty = s.resolve_alias(ty);
        let mut cuts = BTreeSet::new();
        let mut values = vec![];
        if ty == "bool" {
            values = vec![Value::Bool(false), Value::Bool(true)];
        } else if ty == "int" || ty.starts_with("int in ") {
            let (lo, hi) = if let Some(range) = ty.strip_prefix("int in ") {
                types::bounds(range).map_err(|_| UNSUPPORTED)?
            } else {
                (i64::MIN, i128::from(i64::MAX) + 1)
            };
            cuts.extend([i128::from(lo), hi]);
        } else {
            for (tag, (owner, fields)) in &s.variants {
                if owner == ty {
                    if !fields.is_empty() || !tag.starts_with(|c: char| c.is_ascii_uppercase()) {
                        return Err("unsupported variant");
                    }
                    values.push(Value::Variant(tag.clone(), vec![]));
                }
            }
            if values.is_empty() {
                return Err("unsupported value type");
            }
        }
        Ok(Self {
            name,
            values,
            cuts,
            used: false,
        })
    }

    pub(super) fn cut(&mut self, n: i128) {
        if self.cuts.first().is_some_and(|lo| n > *lo) && self.cuts.last().is_some_and(|hi| n < *hi)
        {
            self.cuts.insert(n);
        }
    }

    pub(super) fn values(mut self) -> Vec<Value> {
        if self.cuts.is_empty() {
            if !self.used {
                self.values.truncate(1);
            }
            return self.values;
        }
        // Pick the value closest to zero in each nonempty [lo, hi).
        let mut values: Vec<_> = self
            .cuts
            .iter()
            .zip(self.cuts.iter().skip(1))
            .map(|(&lo, &hi)| 0i128.clamp(lo, hi - 1) as i64)
            .collect();
        values.sort_by_key(|n| n.unsigned_abs());
        values.into_iter().map(Value::Int).collect()
    }

    fn literal(&mut self, params: &[Param], e: &Expr) -> Proof<Value> {
        self.used = true;
        if !self.cuts.is_empty() {
            if let Expr::Range(start, end, inclusive) = e.ungrouped() {
                let lo = check::tuple_position(start).ok_or(UNSUPPORTED)?;
                let hi = match end {
                    Some(end) => Some(check::tuple_position(end).ok_or(UNSUPPORTED)?),
                    None => None,
                };
                self.cut(lo.into());
                if let Some(n) = hi {
                    self.cut(i128::from(n) + i128::from(*inclusive));
                }
                return Ok(Value::Range(lo, hi, *inclusive));
            }
            let n = check::tuple_position(e).ok_or(UNSUPPORTED)?;
            self.cut(n.into());
            self.cut(i128::from(n) + 1);
            return Ok(Value::Int(n));
        }
        match e.ungrouped() {
            Expr::Bool(v) if matches!(self.values.first(), Some(Value::Bool(_))) => {
                Ok(Value::Bool(*v))
            }
            Expr::Name(tag) if !params.iter().any(|p| &p.name == tag) => self
                .values
                .iter()
                .find(|v| matches!(v, Value::Variant(t, _) if t == tag))
                .cloned()
                .ok_or(UNSUPPORTED),
            _ => Err(UNSUPPORTED),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Predicate {
    Constant(bool),
    Atom(usize, String, Value),
    Not(Box<Self>),
    All(Vec<Self>),
    Any(Vec<Self>),
}

#[derive(Clone, Copy)]
struct Context<'a> {
    script: &'a Script,
    params: &'a [Param],
    ty: &'a str,
}

impl Predicate {
    pub(super) fn compile(
        s: &Script,
        axes: &mut [Axis],
        f: &Function,
        root: &str,
        ty: &str,
        size: &mut usize,
    ) -> Proof<Self> {
        let ctx = Context {
            script: s,
            params: &f.params,
            ty: s.base_type(ty),
        };
        let mut tests = f
            .contracts
            .iter()
            .map(|e| Self::read(axes, Some(ctx), root, e, size))
            .collect::<Proof<Vec<_>>>()?;
        if let Some((_, rule)) = s.refinement(ty) {
            tests.push(rule.include(axes, size)?);
        }
        Ok(Self::All(tests))
    }

    pub(super) fn clause(axes: &mut [Axis], e: &Expr, size: &mut usize) -> Proof<Self> {
        Self::read(axes, None, "", e, size)
    }

    fn read(
        axes: &mut [Axis],
        ctx: Option<Context>,
        root: &str,
        e: &Expr,
        size: &mut usize,
    ) -> Proof<Self> {
        *size += 1;
        if *size > 512 {
            return Err(LIMIT);
        }
        if let Some(c) = ctx {
            if let Some((name, arg, negate)) = c.script.rule_test(e.ungrouped()) {
                let rule = &c.script.rules[name];
                if rule.target != c.ty || !matches!(arg.ungrouped(), Expr::Name(n) if n == root) {
                    return Err(UNSUPPORTED);
                }
                let test = rule.include(axes, size)?;
                return Ok(if negate {
                    Self::Not(Box::new(test))
                } else {
                    test
                });
            }
        }
        match e.ungrouped() {
            Expr::Bool(v) => Ok(Self::Constant(*v)),
            Expr::Unary(op, inner) if op == "not" => Ok(Self::Not(Box::new(Self::read(
                axes, ctx, root, inner, size,
            )?))),
            Expr::Binary(x, op, y) if op == "and" || op == "or" => {
                let tests = vec![
                    Self::read(axes, ctx, root, x, size)?,
                    Self::read(axes, ctx, root, y, size)?,
                ];
                Ok(if op == "and" {
                    Self::All(tests)
                } else {
                    Self::Any(tests)
                })
            }
            Expr::Compare(first, tail) => {
                *size += tail.len();
                if *size > 512 {
                    return Err(LIMIT);
                }
                let mut tests = vec![];
                let mut left = first.as_ref();
                for (op, right) in tail {
                    let (i, op, literal) = match (slot(axes, root, left), slot(axes, root, right)) {
                        (Some(i), None) => (i, op.as_str(), right),
                        (None, Some(i)) => (i, reverse(op)?, left),
                        _ => return Err(UNSUPPORTED),
                    };
                    let value = axes[i].literal(ctx.map_or(&[], |c| c.params), literal)?;
                    let valid = match value {
                        Value::Range(..) => matches!(op, "in" | "not in"),
                        Value::Int(_) => matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">="),
                        _ => matches!(op, "==" | "!="),
                    };
                    if !valid {
                        return Err(UNSUPPORTED);
                    }
                    tests.push(Self::Atom(i, op.into(), value));
                    left = right;
                }
                Ok(Self::All(tests))
            }
            _ => {
                let i = slot(axes, root, e).ok_or(UNSUPPORTED)?;
                if !matches!(axes[i].values.first(), Some(Value::Bool(_))) {
                    return Err(UNSUPPORTED);
                }
                axes[i].used = true;
                Ok(Self::Atom(i, "==".into(), Value::Bool(true)))
            }
        }
    }

    pub(super) fn test(&self, row: &[&Value]) -> Proof<bool> {
        match self {
            Self::Constant(v) => Ok(*v),
            Self::Atom(i, op, value) => eval::compare(row[*i], op, value).map_err(|_| UNSUPPORTED),
            Self::Not(p) => Ok(!p.test(row)?),
            Self::All(ps) | Self::Any(ps) => {
                let any = matches!(self, Self::Any(_));
                for p in ps {
                    if p.test(row)? == any {
                        return Ok(any);
                    }
                }
                Ok(!any)
            }
        }
    }
}

fn slot(axes: &[Axis], root: &str, e: &Expr) -> Option<usize> {
    let field = match e.ungrouped() {
        Expr::Name(n) if root.is_empty() => n,
        Expr::Name(n) if n == root => "",
        Expr::Field(base, name) if matches!(base.ungrouped(), Expr::Name(n) if n == root) => name,
        _ => return None,
    };
    axes.iter().position(|axis| axis.name == field)
}

fn reverse(op: &str) -> Proof<&str> {
    Ok(match op {
        "==" | "!=" => op,
        "<" => ">",
        ">" => "<",
        "<=" => ">=",
        ">=" => "<=",
        _ => return Err(UNSUPPORTED),
    })
}
