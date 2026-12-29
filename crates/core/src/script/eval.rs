//! Evaluate expressions in source order. The receiver of a mutating call is
//! a private value until the call and its contract checks have succeeded.
use super::execute::truth;
use super::*;
use std::cmp::Ordering;
use std::mem::size_of_val;

pub(super) const MAX_TEXT: usize = 1024 * 1024;
pub(super) const MAX_ITEMS: usize = 65_536;

pub(super) fn success(value: Value) -> Value {
    Value::Variant("Ok".into(), vec![value])
}

pub(super) fn failure(reason: &str) -> Value {
    Value::Variant("Err".into(), vec![Value::Variant(reason.into(), vec![])])
}

pub(super) fn as_int(value: Value) -> Result<i64> {
    if let Value::Int(n) = value {
        Ok(n)
    } else {
        Err("type.expected_int".into())
    }
}

pub(super) fn decimal(raw: &str) -> std::result::Result<i64, &'static str> {
    if raw.len() > 20 {
        return Err("TooLong");
    }
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.starts_with('0') && raw != "0")
    {
        return Err("InvalidInteger");
    }
    raw.parse::<i64>().map_err(|_| "OutOfRange")
}

// A known non-scalar is distinct from a missing type in the checker.
#[derive(Clone, Copy)]
pub(super) enum ScalarInput {
    Int,
    Str,
    Bool,
    Bytes,
    Other,
}

impl ScalarInput {
    pub(super) fn name(self) -> Option<&'static str> {
        match self {
            Self::Int => Some("int"),
            Self::Str => Some("str"),
            Self::Bool => Some("bool"),
            Self::Bytes => Some("Bytes"),
            Self::Other => None,
        }
    }

    pub(super) fn text(self) -> Result<()> {
        match self {
            Self::Int | Self::Str | Self::Bool => Ok(()),
            _ => Err("type.expected_scalar".into()),
        }
    }

    pub(super) fn cast(self, target: &str) -> Result<()> {
        match (self, target) {
            (Self::Bytes, _) => Err(format!("type.cast Bytes -> {target}")),
            (value, "str") => value.text(),
            (Self::Int | Self::Str, "int") => Ok(()),
            (Self::Bool, "int") => Err("type.cast bool -> int".into()),
            _ => Err("type.cast".into()),
        }
    }
}

type Term<'a> = (&'a Expr, Vec<&'a Expr>);

/// Split an outer conversion once. Each '+' starts a new summand, each
/// '-' stays numeric inside its summand. Parentheses are ordinary operands.
pub(super) fn cast_terms<'a>(mut expr: &'a Expr, target: &str) -> Result<Vec<Term<'a>>> {
    if !matches!(target, "int" | "str") || matches!(expr, Expr::Cast(..)) {
        return Err("type.cast".into());
    }
    let mut terms = Vec::new();
    let mut subtract = Vec::new();
    while let Expr::Binary(left, op, right) = expr {
        match op.as_str() {
            "-" => subtract.push(right.as_ref()),
            "+" => {
                subtract.reverse();
                terms.push((right.as_ref(), std::mem::take(&mut subtract)));
            }
            _ => break,
        }
        expr = left;
    }
    subtract.reverse();
    terms.push((expr, subtract));
    terms.reverse();
    Ok(terms)
}

// Both execution paths produce terms lazily. A conversion error must prevent
// all later calls, including a potentially failing subtraction or division.
pub(super) fn int_sum(parts: impl Iterator<Item = Result<Value>>) -> Result<Value> {
    let mut sum = 0_i64;
    let mut fallible = false;
    for part in parts {
        let n = match part? {
            Value::Int(n) => n,
            Value::Str(raw) => {
                fallible = true;
                match decimal(&raw) {
                    Ok(n) => n,
                    Err(reason) => return Ok(failure(reason)),
                }
            }
            _ => return Err("type.cast".into()),
        };
        sum = sum.checked_add(n).ok_or("runtime.overflow")?;
    }
    Ok(if fallible {
        success(Value::Int(sum))
    } else {
        Value::Int(sum)
    })
}

pub(super) fn str_sum(parts: impl Iterator<Item = Result<Value>>) -> Result<Value> {
    let mut text = String::new();
    for part in parts {
        append(&mut text, &scalar_text(part?)?)?;
    }
    Ok(Value::Str(text))
}

pub(super) enum Fragment<'a> {
    Text(&'a str),
    Local(&'a str),
    Field(String, Expr),
}

// Both executors use the same path-only grammar. Values substituted into
// a template never become part of the text scanned for further expressions.
pub(super) fn template(
    mut text: &str,
    line: usize,
    mut visit: impl FnMut(Fragment<'_>) -> Result<()>,
) -> Result<()> {
    // Both delimiters are ASCII. A match always starts a UTF-8 character.
    while let Some(i) = text.bytes().position(|b| matches!(b, b'{' | b'}')) {
        if i > 0 {
            visit(Fragment::Text(&text[..i]))?;
        }
        text = &text[i..];
        if text.starts_with("{{") || text.starts_with("}}") {
            visit(Fragment::Text(&text[..1]))?;
            text = &text[2..];
        } else {
            let field = text.strip_prefix('{').ok_or("syntax.interpolation")?;
            let (source, rest) = field.split_once('}').ok_or("syntax.interpolation")?;
            if expr::plain_name(source) {
                visit(Fragment::Local(source))?;
                text = rest;
                continue;
            }
            let path = expr(source, line)?;
            let mut root = &path;
            while let Expr::Field(base, _) = root {
                root = base;
            }
            let Expr::Name(name) = root else {
                return Err("syntax.interpolation".into());
            };
            visit(Fragment::Field(name.clone(), path))?;
            text = rest;
        }
    }
    if !text.is_empty() {
        visit(Fragment::Text(text))?;
    }
    Ok(())
}

pub(super) fn scalar_text(value: Value) -> Result<String> {
    match value {
        Value::Str(text) => Ok(text),
        Value::Int(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err("type.expected_scalar".into()),
    }
}

pub(super) fn append(text: &mut String, more: &str) -> Result<()> {
    if text.len().saturating_add(more.len()) > MAX_TEXT {
        return Err("limit.text".into());
    }
    text.push_str(more);
    Ok(())
}

// Template fields are reads. Format into the destination without cloning
// a string or allocating a decimal buffer for every placeholder.
pub(super) fn append_scalar(text: &mut String, value: &Value) -> Result<()> {
    use std::fmt::Write;
    match value {
        Value::Str(s) => append(text, s),
        Value::Bool(b) => append(text, if *b { "true" } else { "false" }),
        Value::Int(n) if text.len() <= MAX_TEXT - 20 => {
            write!(text, "{n}").expect("writing to a String cannot fail");
            Ok(())
        }
        Value::Int(n) => append(text, &n.to_string()),
        _ => Err("type.expected_scalar".into()),
    }
}

pub(super) fn numeric(a: i64, op: &str, b: i64) -> Result<Value> {
    let n = match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "//" | "%" if b == 0 => return Err("runtime.division_by_zero".into()),
        "/" => return Err(super::check::INTEGER_DIVISION.into()),
        "//" => a.checked_div_euclid(b),
        "%" if b == -1 => Some(0),
        "%" => a.checked_rem_euclid(b),
        _ => return Err(format!("operator.unsupported {op}")),
    };
    n.map(Value::Int).ok_or_else(|| "runtime.overflow".into())
}

pub(super) fn compare(a: &Value, op: &str, b: &Value) -> Result<bool> {
    use Value::*;
    match op {
        "in" | "not in" => {
            let found = match (a, b) {
                (Int(x), Range(start, end, inclusive)) => {
                    x >= start && end.is_none_or(|stop| *x < stop || (*inclusive && *x == stop))
                }
                (Int(n), Bytes(bytes)) => {
                    u8::try_from(*n).is_ok_and(|v| bytes.as_slice().contains(&v))
                }
                (Str(key), Dict(entries)) => entries.position(key).is_some(),
                (_, List(items)) => items.iter().any(|item| item == a),
                _ => return Err("type.membership".into()),
            };
            return Ok(found == (op == "in"));
        }
        "==" | "!=" => {
            if std::mem::discriminant(a) != std::mem::discriminant(b) {
                return Err("type.comparison".into());
            }
            return Ok((a == b) == (op == "=="));
        }
        _ => {}
    }
    let order = match (a, b) {
        (Int(x), Int(y)) => x.cmp(y),
        (Str(x), Str(y)) => x.cmp(y),
        _ => return Err("type.comparison".into()),
    };
    match op {
        "<" => Ok(order == Ordering::Less),
        ">" => Ok(order == Ordering::Greater),
        "<=" => Ok(order != Ordering::Greater),
        ">=" => Ok(order != Ordering::Less),
        _ => Err(format!("operator.unsupported {op}")),
    }
}

pub(super) fn lookup(collection: &Value, key: &Value) -> Result<Option<Value>> {
    match (collection, key) {
        (Value::List(items), Value::Int(i)) => {
            Ok(usize::try_from(*i).ok().and_then(|i| items.get(i)).cloned())
        }
        (Value::Tuple(items), Value::Int(i)) => {
            Ok(usize::try_from(*i).ok().and_then(|i| items.get(i)).cloned())
        }
        (Value::List(items), Value::Range(from, to, inclusive)) => Ok(items
            .slice_range(*from, *to, *inclusive)
            .map(|range| Value::List(range.map(|i| items[i].clone()).collect()))),
        (Value::Bytes(bytes), Value::Int(i)) => Ok(usize::try_from(*i)
            .ok()
            .and_then(|i| bytes.as_slice().get(i))
            .map(|&v| Value::Int(i64::from(v)))),
        (Value::Bytes(bytes), Value::Range(from, to, inclusive)) => {
            Ok(bytes.slice(*from, *to, *inclusive).map(Value::Bytes))
        }
        (Value::Dict(entries), Value::Str(key)) => {
            Ok(entries.position(key).map(|i| entries[i].1.clone()))
        }
        _ => Err("type.index".into()),
    }
}

fn positional(args: Args) -> Result<Vec<Value>> {
    args.into_iter()
        .map(|(label, value)| {
            if label.is_some() {
                Err("call.unexpected_label".into())
            } else {
                Ok(value)
            }
        })
        .collect()
}

pub(super) fn split_text(args: Args) -> Result<Value> {
    let args = positional(args)?;
    let [Value::Str(raw), Value::Str(separator)] = args.as_slice() else {
        return Err("call.split".into());
    };
    if separator.is_empty() {
        return Ok(failure("EmptySeparator"));
    }
    // Let the list build its pages directly. Stop before allocating a
    // string for the first field over the limit, including a trailing "".
    fn collect_fields<'a>(mut fields: impl Iterator<Item = &'a str>) -> Result<Value> {
        let items = fields
            .by_ref()
            .take(MAX_ITEMS)
            .map(|s| Value::Str(s.into()))
            .collect();
        if fields.next().is_some() {
            return Err("limit.collection".into());
        }
        Ok(success(Value::List(items)))
    }
    match separator.as_bytes() {
        [byte] => collect_fields(raw.split(char::from(*byte))),
        _ => collect_fields(raw.split(separator)),
    }
}

// Only a mutating call in an argument or index can replace a local.
// Ordinary calls and read-only methods use values in their own frame.
pub(super) fn stable_argument(expr: &Expr) -> bool {
    use Expr::*;
    match expr {
        Int(_) | Bool(_) | Str(_) | Name(_) | Dict => true,
        Group(x) | Unary(_, x) | Cast(x, _) | Field(x, _) => stable_argument(x),
        Binary(a, _, b) | Index(a, b) => stable_argument(a) && stable_argument(b),
        Compare(first, rest) => {
            stable_argument(first) && rest.iter().all(|(_, arg)| stable_argument(arg))
        }
        Range(first, end, _) => {
            stable_argument(first) && end.as_deref().is_none_or(stable_argument)
        }
        If(test, yes, no) => stable_argument(test) && stable_argument(yes) && stable_argument(no),
        List(xs) | Tuple(xs) => xs.iter().all(stable_argument),
        Call(callee, args) => {
            let stable = match &**callee {
                Name(_) => true,
                Field(base, method) => !method.ends_with('!') && stable_argument(base),
                _ => false,
            };
            stable && args.iter().all(|arg| stable_argument(arg.value()))
        }
        _ => false,
    }
}

fn local_name(expr: &Expr) -> Option<&str> {
    if let Expr::Name(name) = expr.ungrouped() {
        Some(name)
    } else {
        None
    }
}

impl Vm<'_> {
    // s = s + part extends an owned buffer. The prefix stays in place.
    // Charge its handle, the complete suffix and the newly written bytes
    // in evaluation order. A copy (including the RHS in s = s + s) still
    // pays for every byte. Never fall back after a partial debit.
    pub(super) fn append_suffix(
        &mut self,
        prefix: &str,
        suffix: &str,
        operation: Charge,
    ) -> Result<String> {
        let unit = size_of::<Value>();
        // Debit a complete append at once when all checks pass. On a
        // tight budget the slow path identifies the exact failing step.
        if self.trace.is_none()
            && self.eval_depth < 127
            && self.steps >= 3
            && prefix.len().saturating_add(suffix.len()) <= MAX_TEXT
            && self.bytes_left >= unit * 3 + suffix.len() * 2
        {
            self.steps -= 3;
            self.debit(unit, Charge::Read, 1);
            self.debit(unit + suffix.len(), operation, 1);
            self.debit(unit + suffix.len(), Charge::Value, 1);
            return Ok(suffix.to_owned());
        }
        self.expression_step()?;
        self.expression_frame(false, |vm| {
            vm.expression_step()?;
            vm.take_bytes(unit, Charge::Read, || "str")?;
            vm.expression_step()?;
            if suffix.len() > MAX_TEXT {
                return Err("limit.text".into());
            }
            vm.take_bytes(unit + suffix.len(), operation, || "str")
        })?;
        if prefix.len() > MAX_TEXT - suffix.len() {
            return Err("limit.text".into());
        }
        self.take_bytes(unit + suffix.len(), Charge::Value, || "str")?;
        Ok(suffix.to_owned())
    }

    pub(super) fn list_method(
        &mut self,
        items: &mut Vec<Value>,
        method: &str,
        args: Args,
    ) -> Result<Value> {
        let mut args = positional(args)?;
        match (method, args.as_slice()) {
            ("sort", []) | ("sort!", []) => {
                let numbers = items.iter().all(|v| matches!(v, Value::Int(_)));
                if !numbers && !items.iter().all(|v| matches!(v, Value::Str(_))) {
                    return Err("type.sort".into());
                }
                items.sort_by(|x, y| match (x, y) {
                    (Value::Int(a), Value::Int(b)) => a.cmp(b),
                    (Value::Str(a), Value::Str(b)) => a.cmp(b),
                    _ => Ordering::Equal,
                });
                if method == "sort" {
                    return Ok(Value::List(std::mem::take(items).into()));
                }
            }
            ("push!", [_]) | ("insert!", [_, _]) => {
                if items.len() >= MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                let at = match args.first() {
                    Some(Value::Int(index)) if method == "insert!" => usize::try_from(*index)
                        .ok()
                        .filter(|i| *i <= items.len())
                        .ok_or("bounds.index")?,
                    _ if method == "push!" => items.len(),
                    _ => return Err("type.expected_int".into()),
                };
                let item = args.pop().ok_or("call.arity")?;
                self.charge_materialized(&item)?;
                items.insert(at, item);
            }
            _ => return Err(format!("call.list_method {method}")),
        }
        Ok(Value::Unit)
    }

    /// Budget the cumulative size of values evaluated during this run. Counting
    /// nested data prevents shallow copies like `xs = [xs, xs]` from escaping
    /// the item limit. This is a work budget, not an allocator's peak usage.
    pub(super) fn charge(&mut self, value: &Value) -> Result<()> {
        self.charge_for(value, Charge::Value)
    }

    #[inline]
    pub(super) fn charge_for(&mut self, value: &Value, operation: Charge) -> Result<()> {
        // Most expression results are scalars. Only a root can skip the
        // depth check. Nested values always go through the recursive walk.
        match value {
            Value::Int(_) => self.take_bytes(size_of_val(value), operation, || "int"),
            Value::Bool(_) => self.take_bytes(size_of_val(value), operation, || "bool"),
            Value::Unit => self.take_bytes(size_of_val(value), operation, || "unit"),
            _ => self.charge_at(value, 0, operation),
        }
    }

    // get(range) wraps the same shared view as indexing in an Option.
    pub(super) fn charge_lookup(&mut self, value: &Value) -> Result<()> {
        if let Value::Variant(name, fields) = value {
            if let [v @ Value::Bytes(_)] = fields.as_slice() {
                self.take_bytes(size_of_val(value) + name.len(), Charge::Value, || "variant")?;
                return self.charge_read(v);
            }
        }
        self.charge(value)
    }

    fn charge_at(&mut self, value: &Value, depth: usize, operation: Charge) -> Result<()> {
        if depth >= 64 {
            return Err("limit.value_depth".into());
        }
        let text = match value {
            Value::Bytes(bytes) => bytes.as_slice().len(),
            Value::Str(s) | Value::Record(s, _) | Value::Variant(s, _) => s.len(),
            _ => 0,
        };
        if text > MAX_TEXT {
            return Err("limit.text".into());
        }
        self.take_bytes(size_of_val(value) + text, operation, || match value {
            Value::Unit => "unit",
            Value::Int(_) => "int",
            Value::Bool(_) => "bool",
            Value::Str(_) => "str",
            Value::Bytes(_) => "bytes",
            Value::List(_) => "list",
            Value::Tuple(_) => "tuple",
            Value::Variant(..) => "variant",
            Value::Record(..) => "record",
            Value::Dict(_) => "dict",
            Value::Range(..) => "range",
        })?;
        match value {
            Value::List(items) => {
                if items.len() > MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                if items.integers() && !items.is_empty() {
                    if depth + 1 >= 64 {
                        return Err("limit.value_depth".into());
                    }
                    // The cached shape proves that each element is a scalar
                    // of exactly the same cost. Preserve partial charges on error.
                    let paid = items.len().min(self.bytes_left / size_of::<Value>());
                    self.debit(paid * size_of::<Value>(), operation, paid);
                    if paid < items.len() {
                        // Report the same first unpaid element as a scalar walk.
                        return Err(self.refused_charge(
                            size_of::<Value>() as u64,
                            operation,
                            "int",
                        ));
                    }
                    return Ok(());
                }
                // Every row header and integer costs one Value. Only batch
                // when the entire matrix fits. Otherwise the normal walk
                // preserves the exact first refusal and partial debits.
                if depth + 2 < 64 {
                    if let Some(count) = items.matrix_entries() {
                        if count <= self.bytes_left / size_of::<Value>() {
                            self.debit(count * size_of::<Value>(), operation, count);
                            return Ok(());
                        }
                    }
                }
                for item in items.iter() {
                    self.charge_at(item, depth + 1, operation)?;
                }
            }
            Value::Tuple(items) | Value::Variant(_, items) => {
                if items.len() > MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                for item in items {
                    self.charge_at(item, depth + 1, operation)?;
                }
            }
            Value::Record(..) | Value::Dict(_) => {
                let (fields, indexed): (&[(String, Value)], bool) = match value {
                    Value::Record(_, fields) => (fields, false),
                    Value::Dict(entries) => (entries, entries.has_index()),
                    _ => unreachable!(),
                };
                if fields.len() > MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                for (key, item) in fields {
                    if key.len() > MAX_TEXT {
                        return Err("limit.text".into());
                    }
                    self.take_bytes(size_of_val(key) + key.len(), operation, || "key")?;
                    if indexed {
                        self.charge_index_key(key, operation)?;
                    }
                    self.charge_at(item, depth + 1, operation)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[inline]
    pub(super) fn expression_step(&mut self) -> Result<()> {
        self.tick()?;
        if self.eval_depth >= 128 {
            return Err("limit.expression_depth".into());
        }
        Ok(())
    }

    pub(super) fn trace_local(&mut self, env: &Env, name: &str) {
        if let Some(g) = self.graph() {
            g.begin(false);
            if let Some(source) = env.origins.get(name) {
                g.replace(source.clone());
            }
            g.end(true);
        }
    }

    pub(super) fn eval_at(&mut self, line: usize, e: &Expr, env: &mut Env) -> Result<Value> {
        let parent = self.line;
        self.line = line;
        let value = self.eval(e, env)?;
        self.line = parent;
        Ok(value)
    }

    pub(super) fn eval(&mut self, mut e: &Expr, env: &mut Env) -> Result<Value> {
        // Grouping fixes precedence (and stops a conversion chain) but doesn't
        // create a second runtime value. The typed plan erases it here too.
        while let Expr::Group(inner) = e {
            e = inner;
        }
        self.expression_step()?;
        if let Some((name, arg, negate)) = self.program.rule_test(e) {
            let input = self.expression_frame(false, |vm| vm.eval(arg, env))?;
            let value = Value::Bool(self.program.rule_matches(name, &input)? ^ negate);
            self.charge(&value)?;
            return Ok(value);
        }
        if let Expr::Name(name) = e {
            if let Some(value) = env.vars.get(name) {
                self.charge_read(value)?;
                self.trace_local(env, name);
                return Ok(value.clone());
            }
        }
        let value = self.expression_frame(matches!(e, Expr::Call(..)), |vm| {
            let result = vm.evaluate(e, env)?;
            if let (Expr::Field(_, field), Some(g)) = (e, vm.graph()) {
                let source = g.current().field(field);
                g.replace(source);
            }
            Ok(result)
        })?;
        // Only dispatch knows if .sort() is a list primitive or a user method.
        if matches!(e, Expr::Call(..)) {
            return Ok(value);
        }
        if matches!(e, Expr::Index(..) | Expr::If(..))
            || (matches!(e, Expr::Field(..)) && !e.is_runtime_args())
        {
            self.charge_read(&value)?;
        } else {
            self.charge(&value)?;
        }
        Ok(value)
    }

    pub(super) fn expression_frame<T>(
        &mut self,
        call: bool,
        evaluate: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.eval_depth += 1;
        if let Some(g) = self.graph() {
            g.begin(call);
        }
        let result = evaluate(self);
        if let Some(g) = self.graph() {
            g.end(true);
        }
        self.eval_depth -= 1;
        result
    }

    fn evaluate(&mut self, e: &Expr, env: &mut Env) -> Result<Value> {
        use Expr::*;
        match e {
            Group(_) => unreachable!("groups are stripped before evaluation"),
            Int(x) => Ok(Value::Int(*x)),
            Bool(x) => Ok(Value::Bool(*x)),
            Str(text) => self.interpolate(text, env),
            Name(name) if name.starts_with(|c: char| c.is_ascii_uppercase()) => {
                self.call(name, vec![], None)
            }
            Name(name) => Err(format!("name.unknown_variable {name}")),
            Tuple(items) if items.is_empty() => Ok(Value::Unit),
            List(items) | Tuple(items) => {
                if items.len() > MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                let values = items
                    .iter()
                    .map(|item| self.eval(item, env))
                    .collect::<Result<Vec<_>>>()?;
                Ok(if matches!(e, List(_)) {
                    Value::List(values.into())
                } else {
                    Value::Tuple(values)
                })
            }
            Dict => Ok(Value::Dict(Default::default())),
            Field(base, field) => {
                if e.is_runtime_args() {
                    return self.runtime("runtime.args", vec![]);
                }
                if let Some(name) = local_name(base) {
                    if let Some(Value::Record(_, fields)) = env.vars.get(name) {
                        self.expression_step()?;
                        self.trace_local(env, name);
                        return fields
                            .iter()
                            .find(|(k, _)| k == field)
                            .map(|(_, v)| v.clone())
                            .ok_or_else(|| format!("name.unknown_field {field}"));
                    }
                }
                let Value::Record(_, fields) = self.eval(base, env)? else {
                    return Err("type.expected_record".into());
                };
                fields
                    .into_iter()
                    .find(|(k, _)| k == field)
                    .map(|(_, v)| v)
                    .ok_or_else(|| format!("name.unknown_field {field}"))
            }
            Index(base, key) => {
                // Read the local first, then evaluate the key exactly once.
                // When the key cannot mutate the collection, only copy the result.
                if let Some(name) = local_name(base) {
                    if matches!(
                        env.vars.get(name),
                        Some(Value::List(_) | Value::Dict(_) | Value::Bytes(_))
                    ) && stable_argument(key)
                    {
                        self.expression_step()?;
                        self.trace_local(env, name);
                        let key = self.eval(key, env)?;
                        return self.index_value(&env.vars[name], &key);
                    }
                }
                let collection = self.eval(base, env)?;
                let key = self.eval(key, env)?;
                self.index_value(&collection, &key)
            }
            Call(callee, args) => self.invoke(callee, args, env),
            Unary(op, value) => {
                let value = self.eval(value, env)?;
                match op.as_str() {
                    "not" => Ok(Value::Bool(!truth(&value)?)),
                    "-" => numeric(0, "-", as_int(value)?),
                    _ => Err(format!("operator.unsupported {op}")),
                }
            }
            Binary(left, op, right) => {
                let left = self.eval(left, env)?;
                if op == "and" || op == "or" {
                    let flag = truth(&left)?;
                    if flag == (op == "or") {
                        self.observe(|| WhyAction::SkipRight(op.clone()), &left, None);
                        return Ok(Value::Bool(flag));
                    }
                    return Ok(Value::Bool(truth(&self.eval(right, env)?)?));
                }
                let right = self.eval(right, env)?;
                match (left, op.as_str(), right) {
                    (Value::Str(mut s), "+", Value::Str(t)) => {
                        append(&mut s, &t)?;
                        Ok(Value::Str(s))
                    }
                    (Value::Int(a), op, Value::Int(b)) => {
                        let value = numeric(a, op, b)?;
                        self.observe(
                            || WhyAction::Compute,
                            &value,
                            Some((&Value::Int(a), op, &Value::Int(b))),
                        );
                        Ok(value)
                    }
                    _ => Err("type.arithmetic".into()),
                }
            }
            Compare(first, rest) => {
                let mut left = self.eval(first, env)?;
                if let [(op, right)] = rest.as_slice() {
                    if let Some((name, map @ Value::Dict(entries))) = local_name(right)
                        .filter(|_| matches!(op.as_str(), "in" | "not in"))
                        .and_then(|n| Some((n, env.vars.get(n)?)))
                    {
                        self.expression_step()?;
                        self.trace_local(env, name);
                        let found = self.dict_contains(entries, &left, op == "not in")?;
                        self.observe(
                            || WhyAction::Compute,
                            &Value::Bool(found),
                            Some((&left, op, map)),
                        );
                        return Ok(Value::Bool(found));
                    }
                }
                for (op, other) in rest {
                    let right = self.eval(other, env)?;
                    let result = self.compare_values(&left, op, &right)?;
                    self.observe(
                        || WhyAction::Compute,
                        &Value::Bool(result),
                        Some((&left, op, &right)),
                    );
                    if !result {
                        return Ok(Value::Bool(false));
                    }
                    left = right;
                }
                Ok(Value::Bool(true))
            }
            Range(first, end, inclusive) => {
                let start = as_int(self.eval(first, env)?)?;
                let stop = end
                    .as_ref()
                    .map(|e| as_int(self.eval(e, env)?))
                    .transpose()?;
                Ok(Value::Range(start, stop, *inclusive))
            }
            Cast(inner, target) => self.cast(inner, target, env),
            Each(name, source) => self.each(name, source, env, false),
            If(test, yes, no) => {
                let flag = truth(&self.eval(test, env)?)?;
                self.observe_root(|| WhyAction::Select, test, &Value::Bool(flag));
                // Every selected field depends on the decision. Sibling
                // fields of the chosen record remain independent.
                let guard = self.graph().map(|g| g.take_decision());
                let value = self.eval(if flag { yes } else { no }, env)?;
                if let (Some(guard), Some(g)) = (guard, self.graph()) {
                    g.include_decision(guard);
                }
                Ok(value)
            }
            DictFor(names, sources, key, value) => {
                self.collect_dict(names, sources, key, value, env)
            }
        }
    }

    fn cast(&mut self, first: &Expr, target: &str, env: &mut Env) -> Result<Value> {
        let terms = cast_terms(first, target)?;
        for _ in 1..terms.len() {
            self.tick()?;
        }
        let values = terms.into_iter().map(|(head, subtract)| {
            for _ in &subtract {
                self.tick()?;
            }
            let mut value = self.eval(head, env)?;
            for right in subtract {
                value = numeric(as_int(value)?, "-", as_int(self.eval(right, env)?)?)?;
                self.charge(&value)?;
            }
            Ok(value)
        });
        if target == "str" {
            str_sum(values)
        } else {
            int_sum(values)
        }
    }

    // The first placeholder in s = "{s}..." borrows the destination.
    // All remaining fields, including another {s}, are ordinary reads.
    pub(super) fn template_prefix(&mut self) -> Result<()> {
        self.expression_step()?;
        self.take_bytes(size_of::<Value>(), Charge::Read, || "str")
    }

    pub(super) fn interpolate(&mut self, text: &str, env: &mut Env) -> Result<Value> {
        // A short template usually has about as many bytes as its result.
        // Bound the initial reservation for long or mostly empty fields.
        let mut out = String::with_capacity(text.len().min(256));
        template(text, self.line, |part| match part {
            Fragment::Text(s) => append(&mut out, s),
            Fragment::Local(name) => {
                let value = env
                    .vars
                    .get(name)
                    .ok_or_else(|| format!("name.unknown_variable {name}"))?;
                self.expression_step()?;
                self.charge_read(value)?;
                self.trace_local(env, name);
                append_scalar(&mut out, value)
            }
            Fragment::Field(root, path) => {
                if !env.vars.contains_key(&root) {
                    return Err(format!("name.unknown_variable {root}"));
                }
                append_scalar(&mut out, &self.eval(&path, env)?)
            }
        })?;
        Ok(Value::Str(out))
    }

    pub(super) fn arguments(
        &mut self,
        args: &[Arg],
        target: Option<&str>,
        env: &mut Env,
    ) -> Result<Args> {
        let argument = |vm: &mut Self, expr: &Expr, env: &mut Env| -> Result<Value> {
            if let (Some(target), Expr::Name(name)) = (target, expr.ungrouped()) {
                if let Some(value @ Value::List(items)) = env.vars.get(name) {
                    if matches!(items.first(), Some(Value::Record(..)))
                        && vm
                            .program
                            .owner(target)
                            .functions
                            .get(target)
                            .is_some_and(|f| !f.aggregate)
                    {
                        vm.expression_step()?;
                        vm.charge_argument(value)?;
                        vm.trace_local(env, name);
                        return Ok(value.clone());
                    }
                }
            }
            vm.eval(expr, env)
        };
        let mut out = Args::new();
        for (i, arg) in args.iter().enumerate() {
            match arg {
                Arg::Pos(e) => out.push((None, argument(self, e, env)?)),
                Arg::Named {
                    key, value, line, ..
                } => {
                    let parent = self.line;
                    self.line = line.unwrap_or(parent);
                    let v = argument(self, value, env)?;
                    self.line = parent;
                    out.push((Some(key.clone()), v))
                }
                Arg::Spread(e) => {
                    let target = target.ok_or("call.spread_target")?;
                    if i != 0 {
                        return Err("call.spread_order".into());
                    }
                    let Value::Record(source, fields) = self.eval(e, env)? else {
                        return Err("type.expected_record".into());
                    };
                    self.program.validate_spread(&source, target, &args[1..])?;
                    for (field, value) in fields {
                        // Only an ordinary field in a same-type copy may replace a value.
                        if !args.iter().any(
                            |arg| matches!(arg, Arg::Named{key, add: false, ..} if key == &field),
                        ) {
                            out.push((Some(field), value));
                        }
                    }
                    if let Some(g) = self.graph() {
                        g.spread(&out);
                    }
                }
            }
        }
        Ok(out)
    }

    fn invoke(&mut self, callee: &Expr, args: &[Arg], env: &mut Env) -> Result<Value> {
        if let Expr::Name(name) = callee {
            let args = self.arguments(args, Some(name), env)?;
            let result = if name == "split" {
                split_text(args)?
            } else {
                self.call(name, args, None)?
            };
            // The typed plan treats record and variant construction (including
            // Some and Ok) as values. Only functions have a return boundary.
            if name == "split"
                || matches!(&result, Value::Record(tag, _) | Value::Variant(tag, _) if tag == name)
            {
                self.charge(&result)?;
            } else {
                self.charge_return(&result)?;
            }
            return Ok(result);
        }

        let Expr::Field(base, method) = callee else {
            return Err("type.callee".into());
        };
        if let Some(op) = ByteOp::constructor(base, method, |n| env.vars.contains_key(n)) {
            let [Arg::Pos(input)] = args else {
                return Err("call.arity".into());
            };
            let input = self.eval(input, env)?;
            let result = self.byte_operation(op, input)?;
            self.charge(&result)?;
            return Ok(result);
        }
        if let Some(name) = base.json_receiver(method, |n| env.vars.contains_key(n)) {
            let [Arg::Pos(raw)] = args else {
                return Err("call.arity".into());
            };
            let raw = self.eval(raw, env)?;
            let result = self.decode_json(name, raw)?;
            self.charge(&result)?;
            return Ok(result);
        }
        if let Expr::Field(root, service) = &**base {
            if matches!(&**root, Expr::Name(name) if name == "runtime") && service != "args" {
                let result = if let Some(input) = stream::Input::method(service, method) {
                    let [Arg::Pos(path), Arg::Pos(seed), Arg::Pos(Expr::Name(step))] = args else {
                        return Err("stream.reducer".into());
                    };
                    let path = self.eval(path, env)?;
                    let seed = self.eval(seed, env)?;
                    self.fold_file(input, path, seed, step, |vm, state, line| {
                        vm.call(step, vec![(None, state), (None, line)], None)
                    })?
                } else {
                    let args = self.arguments(args, None, env)?;
                    self.runtime(&format!("runtime.{service}.{method}"), args)?
                };
                self.charge(&result)?;
                return Ok(result);
            }
        }

        if let (Some(name), "get", [Arg::Pos(arg)]) = (local_name(base), method.as_str(), args) {
            if matches!(env.vars.get(name), Some(Value::Dict(_))) && stable_argument(arg) {
                self.expression_step()?;
                self.trace_local(env, name);
                let key = self.eval(arg, env)?;
                let Value::Dict(entries) = &env.vars[name] else {
                    unreachable!()
                };
                let result = option_value(self.dict_get(entries, &key)?);
                self.charge(&result)?;
                return Ok(result);
            }
        }
        let owner = if method.ends_with('!') {
            match &**base {
                Expr::Name(name) if env.mutable.contains(name) => Some(name.as_str()),
                _ => return Err("edit.immutable".into()),
            }
        } else {
            None
        };
        if let (Some(name), "push!", [Arg::Pos(arg)]) = (owner, method.as_str(), args) {
            if matches!(env.vars.get(name), Some(Value::List(_))) && stable_argument(arg) {
                self.expression_step()?;
                self.trace_local(env, name);
                let item = self.eval(arg, env)?;
                let list = env.vars.get_mut(name).ok_or("name.unknown_variable")?;
                let result = self.push_item(list, item, env.types.get(name).map(String::as_str))?;
                self.trace_update(env, name);
                self.charge(&result)?;
                return Ok(result);
            }
        }
        let mut value = self.eval(base, env)?;
        let owner_type = match &value {
            Value::Bytes(_) => "Bytes",
            Value::Str(_) => "str",
            _ => "",
        };
        if let Some(op) = ByteOp::method(owner_type, method) {
            if !args.is_empty() {
                return Err("call.arity".into());
            }
            let result = self.byte_operation(op, value)?;
            self.charge(&result)?;
            return Ok(result);
        }
        if method == "to_json"
            && args.is_empty()
            && !matches!(&value, Value::Record(name, _) if self.program.custom_to_json(name))
        {
            let result = self.encode_json(&value)?;
            self.charge(&result)?;
            return Ok(result);
        }
        if method != "get" {
            self.charge_materialized(&value)?;
        }
        let args = self.arguments(args, None, env)?;
        let result = match &mut value {
            Value::List(_) | Value::Tuple(_) | Value::Dict(_) | Value::Bytes(_)
                if method == "get" =>
            {
                let args = positional(args)?;
                let [key] = args.as_slice() else {
                    return Err("call.arity".into());
                };
                match lookup(&value, key)? {
                    Some(v) => Value::Variant("Some".into(), vec![v]),
                    None => Value::Variant("None".into(), vec![]),
                }
            }
            Value::List(items) => {
                let mut values: Vec<_> = std::mem::take(items).into();
                let result = self.list_method(&mut values, method, args)?;
                *items = values.into();
                result
            }
            Value::Record(name, _) => {
                let qualified = format!("{name}.{method}");
                self.call(&qualified, args, Some(&mut value))?
            }
            _ => return Err(format!("name.unknown_method {method}")),
        };
        let record = matches!(value, Value::Record(..));
        if let Some(name) = owner {
            self.set(name, value, env)?;
            if record {
                if let Some(g) = self.graph() {
                    env.origins.insert(name.into(), g.mutation());
                }
            } else {
                self.trace_update(env, name);
            }
        }
        if record {
            self.charge_return(&result)?;
        } else if method == "get" {
            self.charge_lookup(&result)?;
        } else {
            self.charge(&result)?;
        }
        Ok(result)
    }

    /// Without an else clause, keep each value as-is, including Err variants.
    /// With propagation, stop immediately and never publish a partial list.
    pub(super) fn each(
        &mut self,
        name: &str,
        source: &Expr,
        env: &mut Env,
        unwrap: bool,
    ) -> Result<Value> {
        let Value::List(items) = self.eval(source, env)? else {
            return Err("type.expected_list".into());
        };
        if items.len() > MAX_ITEMS {
            return Err("limit.collection".into());
        }
        let propagate = unwrap && self.returns_result(name, env);
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            self.tick()?;
            let value = self.call(name, vec![(None, item)], None)?;
            if propagate {
                match value {
                    Value::Variant(ref tag, _) if tag == "Err" => return Ok(value),
                    Value::Variant(tag, fields) if tag == "Ok" && fields.len() == 1 => {
                        out.extend(fields)
                    }
                    _ => return Err("type.expected_result".into()),
                }
            } else {
                out.push(value);
            }
        }
        let list = Value::List(out.into());
        Ok(if propagate { success(list) } else { list })
    }

    fn collect_dict(
        &mut self,
        names: &[String],
        sources: &[Expr],
        key: &Expr,
        value: &Expr,
        env: &mut Env,
    ) -> Result<Value> {
        let inputs = self.loop_inputs(names, sources, env)?;
        let rows = self.zip_rows(&inputs)?;
        if rows.len() > MAX_ITEMS {
            return Err("limit.collection".into());
        }
        let origin = self.graph().map(|g| g.current());
        let mut indices = BTreeMap::<String, usize>::new();
        let mut entries = Fields::new();
        for row in rows {
            self.tick()?;
            let (k, v) = env.with_row(names, row, origin.as_ref(), |scope| {
                let Value::Str(k) = self.eval(key, scope)? else {
                    return Err("type.expected_str".into());
                };
                Ok((k, self.eval(value, scope)?))
            })?;
            // last keeps the first insertion position of a key.
            if let Some(&i) = indices.get(&k) {
                entries[i].1 = v;
            } else {
                indices.insert(k.clone(), entries.len());
                entries.push((k, v));
            }
        }
        Ok(Value::Dict(Entries::indexed(entries, indices)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::*;

    fn evaluate(text: &str, env: &mut Env) -> Result<Value> {
        let script = Script::default();
        Vm::new(&script, &[], None).eval(&expr(text, 1)?, env)
    }

    #[test]
    fn decimal_conversion_accepts_only_canonical_in_range_integers() {
        for n in [i64::MIN, -1, 0, 7, i64::MAX] {
            assert_eq!(decimal(&n.to_string()), Ok(n));
        }
        for raw in ["", "+1", " 1", "1 ", "١", "-0", "00", "01", "1_0", "-"] {
            assert_eq!(decimal(raw), Err("InvalidInteger"), "{raw}");
        }
        assert_eq!(decimal("9223372036854775808"), Err("OutOfRange"));
        assert_eq!(decimal("-9223372036854775809"), Err("OutOfRange"));
        assert_eq!(decimal("123456789012345678901"), Err("TooLong"));
    }

    #[test]
    fn conversion_segments_obey_parentheses_and_stop_on_first_failure() {
        let mut env = Env::default();
        for (source, expected) in [
            ("1 + 2 -> str", Str("12".into())),
            ("(1 + 2) -> str", Str("3".into())),
            ("10 + 5 - 2 -> str", Str("103".into())),
            ("42 + 'abc' -> str", Str("42abc".into())),
            ("10 + '20' + (10 + 30 -> str) -> int", success(Int(1060))),
            ("10 + '20' + ((10 + 30) -> str) -> int", success(Int(70))),
            ("('10' + '20') -> int", success(Int(1020))),
            ("10 + 20 -> int", Int(30)),
            ("'bad' + missing -> int", failure("InvalidInteger")),
        ] {
            assert_eq!(evaluate(source, &mut env).unwrap(), expected, "{source}");
        }
        assert!(evaluate("(42 + 'abc') -> str", &mut env).is_err());
        assert!(evaluate("('10' -> int) + 1 -> int", &mut env).is_err());
        assert!(evaluate("1 -> int -> str", &mut env).is_err());
        assert_eq!(
            evaluate("'9223372036854775807' + '1' -> int", &mut env).unwrap_err(),
            "runtime.overflow"
        );
    }

    #[test]
    fn integer_math_is_checked_and_remainder_is_euclidean() {
        for (lhs, op, rhs) in [
            (i64::MAX, "+", 1),
            (i64::MIN, "-", 1),
            (i64::MAX, "*", 2),
            (i64::MIN, "//", -1),
        ] {
            assert_eq!(numeric(lhs, op, rhs).unwrap_err(), "runtime.overflow");
        }
        assert_eq!(numeric(i64::MIN, "%", -1).unwrap(), Int(0));
        assert_eq!(numeric(-7, "//", 3).unwrap(), Int(-3));
        assert_eq!(numeric(-7, "%", 3).unwrap(), Int(2));
        assert_eq!(numeric(1, "//", 0).unwrap_err(), "runtime.division_by_zero");
    }

    #[test]
    fn each_with_else_propagates_the_first_failure_without_evaluating_the_rest() {
        let script = Script::parse(
            "fn parse(n: int) -> Result[int, int]:\n\
             \tif n == 0:\n\
             \t\treturn Err(0)\n\
             \treturn Ok(10 // (n - 1))\n",
        )
        .unwrap();
        let mut vm = Vm::new(&script, &[], None);
        let mut env = Env::default();
        let fail = Variant("Err".into(), vec![Int(0)]);
        for (src, propagate, expected) in [
            ("[]", true, success(List(vec![].into()))),
            ("[3, 0, 1]", true, fail.clone()),
            ("[3, 0]", false, List(vec![success(Int(5)), fail].into())),
            ("[3, 6]", true, success(List(vec![Int(5), Int(2)].into()))),
        ] {
            assert_eq!(
                vm.each("parse", &expr(src, 1).unwrap(), &mut env, propagate)
                    .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn last_in_dictionary_preserves_first_key_order_and_outer_scope() {
        let mut env = Env::default();
        env.vars.insert("k".into(), Int(-1));
        let values = evaluate("{for n, k in 1.., ['b', 'a', 'b']: last k => n}", &mut env).unwrap();
        assert_eq!(
            values,
            Dict(vec![("b".into(), Int(3)), ("a".into(), Int(2))].into())
        );
        assert_eq!(env.vars["k"], Int(-1));
        assert!(!env.vars.contains_key("n"));
    }

    #[test]
    fn conditional_logic_and_chains_skip_unreachable_operands() {
        let mut env = Env::default();
        for (source, expected) in [
            ("true or unknown", Bool(true)),
            ("false and unknown", Bool(false)),
            ("4 < 3 < unknown", Bool(false)),
            ("4 not in 0..4", Bool(true)),
            ("-2 in -2..=0", Bool(true)),
            ("if true: 1 else: unknown", Int(1)),
        ] {
            assert_eq!(evaluate(source, &mut env).unwrap(), expected);
        }
        for source in ["true and 1", "1 == true", "1 + 'a'", "4 in 3"] {
            assert!(evaluate(source, &mut env).is_err());
        }
    }

    #[test]
    fn strict_and_optional_indices_handle_negative_and_empty_slices() {
        let mut env = Env::default();
        assert_eq!(
            evaluate("[3, 5].get(-1)", &mut env).unwrap(),
            Variant("None".into(), vec![])
        );
        assert_eq!(
            evaluate("[3, 5][-1]", &mut env).unwrap_err(),
            "bounds.index"
        );
        assert_eq!(
            evaluate("[3, 5][1..=1]", &mut env).unwrap(),
            List(vec![Int(5)].into())
        );
        assert_eq!(
            evaluate("[3, 5][2..1]", &mut env).unwrap(),
            List(vec![].into())
        );
        assert!(evaluate("[3, 5][3..1]", &mut env).is_err());
        assert!(evaluate("[3, 5][1..=9223372036854775807]", &mut env).is_err());
    }

    #[test]
    fn split_preserves_utf8_separators_empty_fields_and_the_last_paid_field() {
        let split = |raw: &str, sep: &str| {
            split_text(vec![
                (None, Value::Str(raw.into())),
                (None, Value::Str(sep.into())),
            ])
        };
        for sep in ["|", "🙂", "::"] {
            let raw = format!("{sep}Я{sep}{sep}");
            let fields = ["", "Я", "", ""].map(|s| Value::Str(s.into()));
            assert_eq!(
                split(&raw, sep).unwrap(),
                success(Value::List(fields.into()))
            );
        }
        assert_eq!(split("x", "").unwrap(), failure("EmptySeparator"));
        assert!(split(&"|".repeat(MAX_ITEMS - 1), "|").is_ok());
        assert_eq!(
            split(&"|".repeat(MAX_ITEMS), "|").unwrap_err(),
            "limit.collection"
        );
    }

    #[test]
    fn split_preserves_empty_fields_and_interpolation_never_executes_data() {
        let mut env = Env::default();
        env.vars.insert("input".into(), Str("{unknown}".into()));
        assert_eq!(
            evaluate(r#""π{{{input}}}""#, &mut env).unwrap(),
            Str("π{{unknown}}".into())
        );
        env.mutable.insert("xs".into());
        env.vars.insert("xs".into(), List(vec![].into()));
        assert_eq!(
            evaluate(r#""{xs.push!(1)}""#, &mut env).unwrap_err(),
            "syntax.interpolation"
        );
        assert_eq!(env.vars["xs"], List(vec![].into()));
        assert_eq!(
            evaluate(r#"split(",a,,", ",")"#, &mut env).unwrap(),
            success(List(
                vec![
                    Str("".into()),
                    Str("a".into()),
                    Str("".into()),
                    Str("".into())
                ]
                .into()
            ))
        );
        assert_eq!(
            evaluate(r#"split("a", "")"#, &mut env).unwrap(),
            failure("EmptySeparator")
        );
    }

    #[test]
    fn pushing_checks_the_limit_and_the_item_before_changing_a_list() {
        let mut env = Env::default();
        env.mutable.insert("xs".into());
        env.vars.insert("xs".into(), List(vec![Int(0)].into()));
        env.types.insert("xs".into(), "List[int in 0..2]".into());
        assert!(evaluate("xs.push!(2)", &mut env).is_err());
        assert!(evaluate("xs.push!(1 // 0)", &mut env).is_err());
        assert_eq!(env.vars["xs"], List(vec![Int(0)].into()));
        let mut full = List(vec![Int(0); MAX_ITEMS].into());
        assert_eq!(
            Vm::new(&Script::default(), &[], None)
                .push_item(&mut full, Int(1), None)
                .unwrap_err(),
            "limit.collection"
        );
        assert!(matches!(full, List(xs) if xs.len() == MAX_ITEMS));
    }

    #[test]
    fn list_methods_validate_before_committing_the_update() {
        let mut env = Env::default();
        let initial = List(vec![Int(3), Int(1)].into());
        env.vars.insert("xs".into(), initial.clone());
        assert_eq!(
            evaluate("xs.sort()", &mut env).unwrap(),
            List(vec![Int(1), Int(3)].into())
        );
        assert!(evaluate("xs.push!(2)", &mut env).is_err());
        env.mutable.insert("xs".into());
        assert!(evaluate("xs.insert!(3, 2)", &mut env).is_err());
        assert_eq!(env.vars["xs"], initial);
        assert_eq!(evaluate("xs.insert!(1, 2)", &mut env).unwrap(), Unit);
        assert_eq!(evaluate("xs.push!(0)", &mut env).unwrap(), Unit);
        assert_eq!(
            env.vars["xs"],
            List(vec![Int(3), Int(2), Int(1), Int(0)].into())
        );
    }

    #[test]
    fn cast_charges_intermediate_subtractions() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        for target in ["int", "str"] {
            let e = expr(&format!("1 + 2 - 3 - 4 -> {target}"), 1).unwrap();
            // Four literals and two differences leave no room for the cast.
            vm.bytes_left = 6 * size_of_val(&Unit);
            assert_eq!(
                vm.eval(&e, &mut Env::default()).unwrap_err(),
                "limit.memory"
            );
        }
    }

    #[test]
    fn value_budget_includes_nested_values_and_repeated_constants() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let mut env = Env::default();
        let text = Str("x".repeat(128));
        vm.bytes_left = size_of_val(&text) + 128;
        env.vars.insert("xs".into(), List(vec![text].into()));
        assert_eq!(
            vm.eval(&Expr::Name("xs".into()), &mut env).unwrap_err(),
            "limit.memory"
        );

        vm.bytes_left = 4 * (size_of_val(&Unit) + 128);
        let literal = Expr::Str("x".repeat(128));
        for _ in 0..4 {
            vm.eval(&literal, &mut env).unwrap();
        }
        assert_eq!(vm.eval(&literal, &mut env).unwrap_err(), "limit.memory");

        vm.bytes_left = 1 << 20;
        let nested = (0..64).fold(Int(1), |v, _| List(vec![v].into()));
        assert_eq!(vm.charge(&nested).unwrap_err(), "limit.value_depth");
    }

    #[test]
    fn append_reports_the_first_unpaid_operand_or_result() {
        let script = Script::default();
        let unit = size_of::<Value>();
        let part = "🙂";
        let field = unit + part.len();
        let cost = unit + 2 * field;
        for (paid, request, op) in [
            (0, unit, "read"),
            (unit, field, "read"),
            (unit + field, field, "value"),
        ] {
            let mut vm = Vm::new(&script, &[], None);
            vm.bytes_left = paid + request - 1;
            let err = vm.append_suffix("π", part, Charge::Read).unwrap_err();
            assert_eq!(err, "limit.memory");
            let failure = vm.memory_failure.unwrap();
            assert_eq!(failure.operation, op);
            assert_eq!(failure.requested_bytes, request as u64);
            assert_eq!(vm.bytes_left, request - 1);
            assert_eq!(vm.eval_depth, 0);
        }
        let mut vm = Vm::new(&script, &[], None);
        vm.steps = 2;
        vm.bytes_left = cost;
        let err = vm.append_suffix("π", part, Charge::Read).unwrap_err();
        assert_eq!(err, "limit.steps");
        assert_eq!(
            (vm.steps, vm.bytes_left, vm.eval_depth),
            (0, cost - unit, 0)
        );
        vm.steps = 3;
        vm.bytes_left = cost;
        assert_eq!(vm.append_suffix("π", part, Charge::Read).unwrap(), part);
        assert_eq!((vm.steps, vm.bytes_left, vm.eval_depth), (0, 0, 0));
    }
}
