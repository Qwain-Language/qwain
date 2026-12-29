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

    fn literal(&mut self, f: &Function, e: &Expr) -> Proof<Value> {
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
            Expr::Name(tag) if !f.params.iter().any(|p| &p.name == tag) => self
                .values
                .iter()
                .find(|v| matches!(v, Value::Variant(t, _) if t == tag))
                .cloned()
                .ok_or(UNSUPPORTED),
            _ => Err(UNSUPPORTED),
        }
    }
}

pub(super) enum Predicate<'a> {
    Constant(bool),
    Atom(usize, &'a str, Value),
    Not(Box<Self>),
    All(Vec<Self>),
    Any(Vec<Self>),
}

impl<'a> Predicate<'a> {
    pub(super) fn compile(
        axes: &mut [Axis],
        f: &'a Function,
        root: &str,
        size: &mut usize,
    ) -> Proof<Self> {
        let tests = f
            .contracts
            .iter()
            .map(|e| Self::read(axes, f, root, e, size))
            .collect::<Proof<_>>()?;
        Ok(Self::All(tests))
    }

    fn read(
        axes: &mut [Axis],
        f: &'a Function,
        root: &str,
        e: &'a Expr,
        size: &mut usize,
    ) -> Proof<Self> {
        *size += 1;
        if *size > 512 {
            return Err(LIMIT);
        }
        match e.ungrouped() {
            Expr::Bool(v) => Ok(Self::Constant(*v)),
            Expr::Unary(op, inner) if op == "not" => {
                Ok(Self::Not(Box::new(Self::read(axes, f, root, inner, size)?)))
            }
            Expr::Binary(x, op, y) if op == "and" || op == "or" => {
                let tests = vec![
                    Self::read(axes, f, root, x, size)?,
                    Self::read(axes, f, root, y, size)?,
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
                    let value = axes[i].literal(f, literal)?;
                    let valid = match value {
                        Value::Range(..) => matches!(op, "in" | "not in"),
                        Value::Int(_) => matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">="),
                        _ => matches!(op, "==" | "!="),
                    };
                    if !valid {
                        return Err(UNSUPPORTED);
                    }
                    tests.push(Self::Atom(i, op, value));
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
                Ok(Self::Atom(i, "==", Value::Bool(true)))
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
