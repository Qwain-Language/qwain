//! Small, pure loops shared by the tree and slot interpreters.
//! Inspect the body, never the function name. All inputs have been evaluated
//! and zip_rows has checked the range, length and binding costs. Keep the
//! original state intact until every arithmetic and budget check succeeds.
use super::typed::{Action, Instruction, Node};
use super::{Charge, Expr, Statement, Stmt, Value, Vm};
use crate::Operator;

pub(super) enum Operand<'a, K> {
    Local(&'a K),
    Int(i64),
    Str(&'a str),
}

pub(super) struct Update<'a, K> {
    dst: &'a K,
    subtract: bool,
    term: Operand<'a, K>,
    line: usize,
}

pub(super) struct Branch<'a, S: View> {
    lhs: &'a S::Key,
    op: Operator,
    rhs: Operand<'a, S::Key>,
    yes: &'a [S],
    no: &'a [S],
    line: usize,
}

pub(super) trait View: Sized {
    type Key: Eq;
    fn update(&self) -> Option<Update<'_, Self::Key>>;
    fn branch(&self) -> Option<Branch<'_, Self>>;
}

fn operand(expr: &Expr) -> Option<Operand<'_, String>> {
    match expr.ungrouped() {
        Expr::Name(k) => Some(Operand::Local(k)),
        Expr::Int(n) => Some(Operand::Int(*n)),
        Expr::Str(s) if !s.contains(['{', '}']) => Some(Operand::Str(s)),
        _ => None,
    }
}

impl View for Statement {
    type Key = String;
    fn update(&self) -> Option<Update<'_, String>> {
        let Stmt::Assign(Expr::Name(dst), rhs) = &self.kind else {
            return None;
        };
        let Expr::Binary(left, op, right) = rhs.ungrouped() else {
            return None;
        };
        if !matches!(left.ungrouped(), Expr::Name(k) if k == dst)
            || !matches!(op.as_str(), "+" | "-")
        {
            return None;
        }
        Some(Update {
            dst,
            subtract: op == "-",
            term: operand(right)?,
            line: self.line,
        })
    }
    fn branch(&self) -> Option<Branch<'_, Self>> {
        let Stmt::If(test, yes, no) = &self.kind else {
            return None;
        };
        let Expr::Compare(first, tail) = test.ungrouped() else {
            return None;
        };
        let (Expr::Name(lhs), [(op, right)]) = (first.ungrouped(), tail.as_slice()) else {
            return None;
        };
        Some(Branch {
            lhs,
            op: Operator::parse(op)?,
            rhs: operand(right)?,
            yes,
            no,
            line: self.line,
        })
    }
}

fn typed_operand(node: &Node) -> Option<Operand<'_, usize>> {
    match node {
        Node::Load(k) => Some(Operand::Local(k)),
        Node::Constant(Value::Int(n)) => Some(Operand::Int(*n)),
        Node::Constant(Value::Str(s)) => Some(Operand::Str(s)),
        _ => None,
    }
}

impl View for Instruction {
    type Key = usize;
    fn update(&self) -> Option<Update<'_, usize>> {
        let Action::Store(dst, rhs) = &self.kind else {
            return None;
        };
        let (left, right, subtract) = match &rhs.kind {
            Node::Add(a, b) => (a, b, false),
            Node::Subtract(a, b) => (a, b, true),
            _ => return None,
        };
        if !matches!(&left.kind, Node::Load(k) if k == dst) {
            return None;
        }
        Some(Update {
            dst,
            subtract,
            term: typed_operand(&right.kind)?,
            line: self.line,
        })
    }
    fn branch(&self) -> Option<Branch<'_, Self>> {
        let Action::If(test, yes, no) = &self.kind else {
            return None;
        };
        let Node::Compare(first, tail) = &test.kind else {
            return None;
        };
        let (Node::Load(lhs), [(op, right)]) = (&first.kind, tail.as_slice()) else {
            return None;
        };
        Some(Branch {
            lhs,
            op: *op,
            rhs: typed_operand(&right.kind)?,
            yes,
            no,
            line: self.line,
        })
    }
}

// One statement plus a binary expression costs four steps. The left input
// is a read. A local right input is a read too, a literal is a new value.
// A string append pays for the suffix on input and again on output.
struct Cost {
    line: usize,
    count: usize,
    local: bool,
    bytes: usize,
}

impl Cost {
    fn new(line: usize, count: usize, local: bool) -> Self {
        Self {
            line,
            count,
            local,
            bytes: 0,
        }
    }
}

fn commit(vm: &mut Vm<'_>, costs: &[Cost]) -> Option<()> {
    let count: usize = costs.iter().map(|c| c.count).sum();
    let unit = size_of::<Value>();
    let bytes: usize = costs.iter().map(|c| c.bytes).sum();
    // At most three operations per row, 65,536 rows and 1 MiB of text.
    if vm.steps < 4 * count || vm.bytes_left < unit * 3 * count + 2 * bytes {
        return None;
    }
    vm.steps -= 4 * count;
    for cost in costs.iter().filter(|c| c.count > 0) {
        let reads = if cost.local {
            2 * cost.count
        } else {
            cost.count
        };
        let values = 3 * cost.count - reads;
        let payload = if cost.local { cost.bytes } else { 0 };
        vm.line = cost.line;
        vm.debit(unit * reads + payload, Charge::Read, reads);
        vm.debit(
            unit * values + 2 * cost.bytes - payload,
            Charge::Value,
            values,
        );
    }
    Some(())
}

pub(super) enum Change {
    Set(i64),
    Append(String),
}

impl Change {
    pub(super) fn apply(self, target: &mut Value) {
        match (self, target) {
            (Self::Set(n), Value::Int(dst)) => *dst = n,
            (Self::Append(s), Value::Str(dst)) if dst.is_empty() => *dst = s,
            (Self::Append(s), Value::Str(dst)) => dst.push_str(&s),
            _ => unreachable!("checked accumulator"),
        }
    }
}

struct Arm {
    subtract: bool,
    fixed: Option<i64>,
    cost: Cost,
}

impl Arm {
    fn from<'v, K: Eq>(
        u: &Update<'_, K>,
        item: &K,
        lookup: &impl Fn(&K) -> Option<&'v Value>,
    ) -> Option<Self> {
        let fixed = match u.term {
            Operand::Int(n) => Some(n),
            Operand::Local(k) if k == item => None,
            Operand::Local(k) if k != u.dst => Some(integer(lookup(k)?)?),
            _ => return None,
        };
        Some(Self {
            subtract: u.subtract,
            fixed,
            cost: Cost::new(u.line, 0, matches!(u.term, Operand::Local(_))),
        })
    }
}

fn integer(v: &Value) -> Option<i64> {
    if let Value::Int(n) = v {
        Some(*n)
    } else {
        None
    }
}

// For arbitrary branch bodies only the comparison can be simplified.
// The dispatcher already charged the statement and still runs the chosen
// branch in its own lexical scope, including any calls or early returns.
pub(super) fn condition<'v, S: View>(
    vm: &mut Vm<'_>,
    stmt: &S,
    lookup: impl Fn(&S::Key) -> Option<&'v Value>,
) -> Option<bool> {
    let b = stmt.branch()?;
    let unit = size_of::<Value>();
    if vm.trace.is_some() || vm.eval_depth >= 127 || vm.steps < 3 || vm.bytes_left < unit * 3 {
        return None;
    }
    let left = integer(lookup(b.lhs)?)?;
    let (right, reads) = match b.rhs {
        Operand::Local(k) => (integer(lookup(k)?)?, 2),
        Operand::Int(n) => (n, 1),
        _ => return None,
    };
    vm.steps -= 3;
    vm.debit(unit * reads, Charge::Read, reads);
    vm.debit(unit * (3 - reads), Charge::Value, 3 - reads);
    Some(b.op.test(left, right))
}

fn fixed<'a, 'v: 'a, K: Eq>(
    term: Operand<'a, K>,
    dst: &K,
    keys: &[K],
    lookup: &impl Fn(&K) -> Option<&'v Value>,
) -> Option<(&'a str, bool)> {
    match term {
        Operand::Local(k) if k != dst && !keys.contains(k) => match lookup(k)? {
            Value::Str(s) => Some((s.as_str(), true)),
            _ => None,
        },
        Operand::Str(s) => Some((s, false)),
        _ => None,
    }
}

pub(super) fn run<'a, 'v, S: View>(
    vm: &mut Vm<'_>,
    keys: &[S::Key],
    inputs: &[Value],
    body: &'a [S],
    count: usize,
    lookup: impl Fn(&S::Key) -> Option<&'v Value>,
    accumulator: impl Fn(&S::Key, &str) -> Option<&'v Value>,
) -> Option<(&'a S::Key, Change)> {
    if count == 0 || vm.trace.is_some() || vm.eval_depth >= 127 || vm.steps < 4 * count {
        return None;
    }
    if let ([item], [source], [stmt]) = (keys, inputs, body) {
        if let Some(b) = stmt.branch() {
            return conditional(vm, item, source, b, count, lookup, accumulator);
        }
    }
    // A plain append loop, or a separator before every part except
    // the first. The separator and repeated text must be invariant.
    let (last, guards) = body.split_last()?;
    let update = last.update()?;
    let dst = update.dst;
    if update.subtract || keys.contains(dst) {
        return None;
    }
    let Value::Str(prefix) = accumulator(dst, "str")? else {
        return None;
    };

    let mut test = Cost::new(0, 0, false);
    let mut sep = Cost::new(0, 0, false);
    let (item, source, separator) = match (keys, inputs, guards) {
        ([item], [src], []) => (item, src, ""),
        ([i, item], [Value::Range(0, _, _), src], [guard]) if i != item => {
            let g = guard.branch()?;
            if g.lhs != i
                || !matches!(g.op, Operator::Gt | Operator::Ne)
                || !matches!(g.rhs, Operand::Int(0))
                || !g.no.is_empty()
            {
                return None;
            }
            let [add] = g.yes else { return None };
            let add = add.update()?;
            if add.dst != dst || add.subtract {
                return None;
            }
            let (sep_text, local) = fixed(add.term, dst, keys, &lookup)?;
            test = Cost::new(g.line, count, false);
            sep = Cost::new(add.line, count - 1, local);
            sep.bytes = sep_text.len().checked_mul(count - 1)?;
            (item, src, sep_text)
        }
        _ => return None,
    };
    let max = super::eval::MAX_TEXT.checked_sub(prefix.len())?;
    if sep.bytes > max {
        return None;
    }
    let mut parts = Cost::new(update.line, count, true);
    let output = match (source, update.term) {
        (Value::List(items), Operand::Local(k)) if k == item => {
            for value in items.iter().take(count) {
                let Value::Str(part) = value else { return None };
                parts.bytes = parts.bytes.checked_add(part.len())?;
                if parts.bytes > max - sep.bytes {
                    return None;
                }
            }
            let total = parts.bytes + sep.bytes;
            commit(vm, &[test, sep, parts])?;
            let mut out = String::with_capacity(total);
            for (i, value) in items.iter().take(count).enumerate() {
                let Value::Str(part) = value else {
                    unreachable!()
                };
                if i > 0 {
                    out.push_str(separator);
                }
                out.push_str(part);
            }
            out
        }
        (Value::Range(..) | Value::List(_), term) if guards.is_empty() => {
            let (part, local) = fixed(term, dst, keys, &lookup)?;
            parts.local = local;
            parts.bytes = part.len().checked_mul(count)?;
            if parts.bytes > max {
                return None;
            }
            commit(vm, &[parts])?;
            part.repeat(count)
        }
        _ => return None,
    };

    Some((dst, Change::Append(output)))
}

fn conditional<'a, 'v, S: View>(
    vm: &mut Vm<'_>,
    item: &S::Key,
    source: &Value,
    b: Branch<'a, S>,
    count: usize,
    lookup: impl Fn(&S::Key) -> Option<&'v Value>,
    accumulator: impl Fn(&S::Key, &str) -> Option<&'v Value>,
) -> Option<(&'a S::Key, Change)> {
    if b.lhs != item {
        return None;
    }
    let [yes] = b.yes else { return None };
    let u = yes.update()?;
    let dst = u.dst;
    if dst == item {
        return None;
    }
    let mut total = integer(accumulator(dst, "int")?)?;
    let threshold = match b.rhs {
        Operand::Int(n) => n,
        Operand::Local(k) if k != dst && k != item => integer(lookup(k)?)?,
        _ => return None,
    };
    let mut yes = Arm::from(&u, item, &lookup)?;
    let mut no = match b.no {
        [] => None,
        [stmt] => {
            let u = stmt.update()?;
            if u.dst != dst {
                return None;
            }
            Some(Arm::from(&u, item, &lookup)?)
        }
        _ => return None,
    };
    let mut last = b.line;
    let mut visit = |x: i64| {
        let arm = if b.op.test(x, threshold) {
            &mut yes
        } else if let Some(arm) = &mut no {
            arm
        } else {
            last = b.line;
            return Some(());
        };
        let delta = arm.fixed.unwrap_or(x);
        total = if arm.subtract {
            total.checked_sub(delta)?
        } else {
            total.checked_add(delta)?
        };
        arm.cost.count += 1;
        last = arm.cost.line;
        Some(())
    };
    match source {
        Value::List(items) => {
            for value in items.iter() {
                visit(integer(value)?)?;
            }
        }
        Value::Range(start, _, _) => {
            for i in 0..count {
                visit(start.checked_add(i as i64)?)?;
            }
        }
        _ => return None,
    }
    commit(
        vm,
        &[
            Cost::new(b.line, count, matches!(b.rhs, Operand::Local(_))),
            yes.cost,
            no.map_or(Cost::new(0, 0, false), |a| a.cost),
        ],
    )?;
    vm.line = last;
    Some((dst, Change::Set(total)))
}
