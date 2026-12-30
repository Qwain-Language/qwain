//! Lexical scopes and control flow. Return carries a tentative receiver patch,
//! which the caller publishes only after checking the method's contract.
use super::*;

pub(super) enum Flow {
    // An assignment produces no element. An expression returning () produces
    // one Unit, even when its declared type is a generic parameter.
    Next(Option<Value>),
    Return(Value, Fields),
    Continue,
    Break(Option<Value>),
}

// Borrow the loop's original snapshots. Clone only the binding being
// consumed, without allocating a row for every pair in a zip.
pub(super) struct Row<'s> {
    sources: std::slice::Iter<'s, Value>,
    index: usize,
    pending: Option<&'s Value>,
    remaining: usize,
}

impl Iterator for Row<'_> {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        let value = if let Some(value) = self.pending.take() {
            value.clone()
        } else {
            match self.sources.next()? {
                Value::List(items) => items[self.index].clone(),
                Value::Bytes(bytes) => Value::Int(i64::from(bytes.as_slice()[self.index])),
                Value::Dict(fields) => {
                    let (key, value) = &fields[self.index];
                    self.pending = Some(value);
                    Value::Str(key.clone())
                }
                Value::Range(start, _, _) => Value::Int(start + self.index as i64),
                _ => unreachable!(),
            }
        };
        self.remaining -= 1;
        Some(value)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for Row<'_> {}

pub(super) fn loop_limit(value: Option<Value>) -> Result<usize> {
    match value {
        None => Ok(usize::MAX),
        Some(Value::Int(n)) if n >= 0 => Ok(usize::try_from(n).unwrap_or(usize::MAX)),
        _ => Err("type.expected int in 0..".into()),
    }
}

pub(super) fn truth(v: &Value) -> Result<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        _ => Err("type.expected_bool".into()),
    }
}

impl Env {
    // Both forms of for introduce lexical bindings. In particular a dictionary
    // comprehension can shadow a name without copying every other local.
    pub(super) fn with_row<T>(
        &mut self,
        names: &[String],
        row: Row<'_>,
        origin: Option<&why::graph::Origin>,
        body: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if names.len() != row.len() {
            return Err("pattern.arity".into());
        }
        self.push();
        let bindings = names.iter().zip(row).try_for_each(|(key, value)| {
            self.define(key, value, false, None)?;
            if let Some(source) = origin {
                if key != "_" {
                    self.origins.insert(key.clone(), source.clone());
                }
            }
            Ok(())
        });
        let result = bindings.and_then(|()| body(self));
        self.pop();
        result
    }

    fn push(&mut self) {
        self.scopes.push(None);
    }
    fn define(&mut self, key: &str, v: Value, mutable: bool, ty: Option<&str>) -> Result<()> {
        if key == "_" {
            return Ok(());
        }
        if let Some(scope) = self.scopes.last_mut() {
            let scope = scope.get_or_insert_default();
            if scope.fresh.as_deref() == Some(key) || scope.others.contains_key(key) {
                return Err(format!("name.duplicate_variable {key}"));
            }
            let prior = self.vars.insert(key.into(), v).map(|v| {
                Binding(
                    v,
                    self.mutable.remove(key),
                    self.types.remove(key),
                    self.origins.remove(key),
                )
            });
            if prior.is_none() && scope.fresh.is_none() {
                scope.fresh = Some(key.into());
            } else {
                scope.others.insert(key.into(), prior);
            }
        } else {
            if self.vars.contains_key(key) {
                return Err(format!("name.duplicate_variable {key}"));
            }
            self.vars.insert(key.into(), v);
        }
        if mutable {
            self.mutable.insert(key.into());
        }
        if let Some(t) = ty {
            self.types.insert(key.into(), t.into());
        }
        Ok(())
    }
    fn pop(&mut self) {
        let Some(scope) = self.scopes.pop().expect("paired lexical scope") else {
            return;
        };
        for (key, prior) in scope
            .fresh
            .map(|key| (key, None))
            .into_iter()
            .chain(scope.others)
        {
            self.mutable.remove(&key);
            self.types.remove(&key);
            self.origins.remove(&key);
            if let Some(Binding(v, m, t, origin)) = prior {
                if let Some(source) = origin {
                    self.origins.insert(key.clone(), source);
                }
                if m {
                    self.mutable.insert(key.clone());
                }
                if let Some(t) = t {
                    self.types.insert(key.clone(), t);
                }
                self.vars.insert(key, v);
            } else {
                self.vars.remove(&key);
            }
        }
    }
}

pub(super) enum Guarded {
    Bound(Vec<Value>),
    Recover,
    Propagate(Value),
}

impl Vm<'_> {
    // Drop the input before a fallback can mutate an aliased list. Only
    // Err and None can propagate. A short successful payload has no error
    // to return, even if the source interpreter never lowered this function.
    pub(super) fn guard_values(
        &mut self,
        size: usize,
        rest: Option<usize>,
        raw: Value,
        propagate: bool,
    ) -> Result<Guarded> {
        let value = match raw {
            Value::Variant(tag, mut args) if matches!(tag.as_str(), "Ok" | "Some") => {
                args.pop().ok_or("type.expected_result")?
            }
            Value::Variant(tag, args) if matches!(tag.as_str(), "Err" | "None") => {
                return Ok(if propagate {
                    Guarded::Propagate(Value::Variant(tag, args))
                } else {
                    Guarded::Recover
                });
            }
            value => value,
        };
        match self.separate(size, rest, value)? {
            Some(parts) => Ok(Guarded::Bound(parts)),
            None if propagate => Err("pattern.arity".into()),
            None => Ok(Guarded::Recover),
        }
    }

    pub(super) fn separate(
        &mut self,
        size: usize,
        rest: Option<usize>,
        value: Value,
    ) -> Result<Option<Vec<Value>>> {
        if size == 1 && rest.is_none() {
            return Ok(Some(vec![value]));
        }
        if let Value::List(items) = &value {
            let required = size - usize::from(rest.is_some());
            if items.len() < required || (rest.is_none() && items.len() != required) {
                return Ok(None);
            }
            // Unpacking flattens the pages. A rest pattern also builds a new
            // list from the middle, even when the source was a cheap snapshot.
            self.charge_materialized(&value)?;
        }
        let mut parts = match value {
            Value::Tuple(v) => v,
            Value::List(v) => v.into(),
            _ => return Ok(None),
        };
        if let Some(i) = rest {
            let Some(span) = bindings::rest_span(size, i, parts.len()) else {
                return Ok(None);
            };
            let rest = parts.drain(span).collect();
            parts.insert(i, Value::List(rest));
        }
        Ok((size == parts.len()).then_some(parts))
    }

    pub(super) fn set(&self, name: &str, value: Value, env: &mut Env) -> Result<()> {
        if !env.mutable.contains(name) {
            return Err(format!("edit.immutable {name}"));
        }
        if let Some(ty) = env.types.get(name) {
            self.program.ensure(ty, &value)?;
        }
        let old = env.vars.get_mut(name).ok_or("name.unknown_variable")?;
        if std::mem::discriminant(old) != std::mem::discriminant(&value) {
            return Err("type.assignment".into());
        }
        *old = value;
        Ok(())
    }

    pub(super) fn loop_inputs(
        &mut self,
        names: &[String],
        sources: &[Expr],
        env: &mut Env,
    ) -> Result<Vec<Value>> {
        let mut items = Vec::with_capacity(sources.len());
        for e in sources {
            let item = self.eval(e, env)?;
            // Report the first bad source before evaluating a later one.
            if !matches!(
                item,
                Value::List(_) | Value::Dict(_) | Value::Range(..) | Value::Bytes(_)
            ) {
                return Err("type.iterable".into());
            }
            items.push(item);
        }
        // Binding a row is too late when the shortest source is empty.
        check::loop_arity(names.len(), row_width(&items))?;
        Ok(items)
    }

    /// The script VM and the typed runner evaluate their own loop sources.
    /// This primitive only sees values, and shares range, zip and budget rules.
    pub(super) fn zip_rows<'s>(
        &mut self,
        items: &'s [Value],
    ) -> Result<impl ExactSizeIterator<Item = Row<'s>> + 's> {
        let mut count = i128::MAX;
        let mut largest_start = 0;
        for item in items {
            let n = match item {
                Value::Bytes(bytes) => bytes.as_slice().len() as i128,
                Value::List(xs) => xs.len() as i128,
                Value::Dict(xs) => xs.len() as i128,
                Value::Range(start, Some(end), incl) => {
                    (i128::from(*end) - i128::from(*start) + i128::from(*incl)).max(0)
                }
                Value::Range(start, None, _) => {
                    largest_start = largest_start.max(*start);
                    i128::MAX
                }
                _ => return Err("type.iterable".into()),
            };
            count = count.min(n);
        }
        if count == i128::MAX {
            return Err("loop.unbounded".into());
        }
        if count > 65_536 {
            return Err("limit.collection".into());
        }
        let count = count as usize;
        let width = row_width(items);
        // Up to 65,536 rows. Compute the charge in u64 even on a 32-bit host.
        let storage = (count as u64)
            .saturating_mul(width as u64)
            .saturating_mul(std::mem::size_of::<Value>() as u64);
        if storage > self.bytes_left as u64 {
            return Err(self.refused_charge(storage, Charge::Iterate, "bindings"));
        }
        self.debit(storage as usize, Charge::Iterate, 1);
        // Charge the same complete zip before running any user code. An
        // unbounded range may overflow before the shortest source ends.
        // Its first bad row still consumes a step, even with an early break.
        let safe = i128::from(i64::MAX) - i128::from(largest_start) + 1;
        let valid = safe.min(count as i128) as usize;
        for _ in 0..valid {
            self.tick()?;
        }
        if valid < count {
            self.tick()?;
            return Err("range.integer".into());
        }
        Ok((0..count).map(move |index| Row {
            sources: items.iter(),
            index,
            pending: None,
            remaining: width,
        }))
    }

    pub(super) fn eval_fields(
        &mut self,
        fields: &[(String, LocatedExpr)],
        env: &mut Env,
    ) -> Result<Fields> {
        fields
            .iter()
            .map(|(key, e)| Ok((key.clone(), self.eval_at(e.line, &e.expr, env)?)))
            .collect()
    }

    fn matches(&mut self, pat: &Pattern, v: &Value, env: &mut Env) -> Result<bool> {
        match pat {
            Pattern::Wild => Ok(true),
            Pattern::Bind(k) => {
                self.charge(v)?;
                env.define(k, v.clone(), false, None)?;
                self.remember(env, k);
                Ok(true)
            }
            Pattern::Literal(e) => Ok(self.eval(e, env)? == *v),
            Pattern::Variant(tag, patterns) => {
                let Value::Variant(actual, fields) = v else {
                    return Ok(false);
                };
                if actual != tag || fields.len() != patterns.len() {
                    return Ok(false);
                }
                for (p, x) in patterns.iter().zip(fields) {
                    if !self.matches(p, x, env)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Pattern::Rest(_) => Err("pattern.rest".into()),
        }
    }

    fn assign(&mut self, lhs: &Expr, value: Value, env: &mut Env) -> Result<()> {
        if let Expr::Name(k) = lhs {
            return self.set(k, value, env);
        }
        let (base, key) = match lhs {
            Expr::Index(row, column) if matches!(row.as_ref(), Expr::Index(..)) => {
                let Expr::Index(matrix, y) = row.as_ref() else {
                    unreachable!()
                };
                let Expr::Name(name) = matrix.as_ref() else {
                    return Err("edit.target".into());
                };
                let y = self.eval(y, env)?;
                let x = self.eval(column, env)?;
                if !env.mutable.contains(name) {
                    return Err(format!("edit.immutable {name}"));
                }
                self.expression_step()?;
                self.trace_local(env, name);
                self.write_cell(
                    env.vars.get_mut(name).ok_or("name.unknown_variable")?,
                    y,
                    x,
                    value,
                    env.types.get(name).map(String::as_str),
                )?;
                self.trace_update(env, name);
                return Ok(());
            }
            Expr::Index(base, key) => (base, self.eval(key, env)?),
            Expr::Field(base, key) => (base, Value::Str(key.clone())),
            _ => return Err("edit.target".into()),
        };
        self.assign_at(base, key, value, env)
    }

    fn assign_at(&mut self, base: &Expr, key: Value, value: Value, env: &mut Env) -> Result<()> {
        let Expr::Name(name) = base else {
            return Err("edit.target".into());
        };
        if matches!(env.vars.get(name), Some(Value::List(_) | Value::Dict(_))) {
            if !env.mutable.contains(name) {
                return Err(format!("edit.immutable {name}"));
            }
            self.expression_step()?;
            self.trace_local(env, name);
            let target = env.vars.get_mut(name).unwrap();
            let ty = env.types.get(name).map(String::as_str);
            if let Value::Dict(entries) = target {
                self.write_dict(entries, key, value, ty)?;
            } else {
                self.write_item(target, key, value, ty)?;
            }
            self.trace_update(env, name);
            return Ok(());
        }
        let field = match (env.vars.get(name), &key) {
            (Some(Value::Record(..)), Value::Str(k)) => {
                self.graph().map(|g| (k.clone(), g.current()))
            }
            _ => None,
        };
        let mut target = self.eval(base, env)?;
        self.update_field(&mut target, key, value)?;
        self.set(name, target, env)?;
        if let Some((field, source)) = field {
            self.trace_field(env, name, &field, source);
        } else {
            self.trace_update(env, name);
        }
        Ok(())
    }

    pub(super) fn update_field(
        &mut self,
        target: &mut Value,
        key: Value,
        value: Value,
    ) -> Result<()> {
        match (target, key) {
            (Value::Record(owner, fields), Value::Str(k)) => {
                // Inferred locals have no binding annotation to recheck on
                // store. The record's own field type still applies, including
                // aliases and integer ranges erased by typed lowering.
                let field = self
                    .program
                    .records
                    .get(owner)
                    .and_then(|params| params.iter().find(|p| p.name == k))
                    .ok_or("name.unknown_field")?;
                self.program.ensure(&field.ty, &value)?;
                let (_, v) = fields
                    .iter_mut()
                    .find(|(key, _)| *key == k)
                    .ok_or("name.unknown_field")?;
                self.charge_replacement(v, &value)?;
                *v = value;
            }
            _ => return Err("type.assignment".into()),
        }
        Ok(())
    }

    fn append_assignment(&mut self, env: &mut Env, name: &str, rhs: &Expr) -> Result<bool> {
        let Some(Value::Str(prefix)) = env.vars.get(name) else {
            return Ok(false);
        };
        if !env.mutable.contains(name)
            || !matches!(env.types.get(name).map(String::as_str), None | Some("str"))
        {
            return Ok(false);
        }
        let part = match rhs.ungrouped() {
            Expr::Str(template) => {
                let Some((head, tail)) = template.strip_prefix('{').and_then(|s| s.split_once('}'))
                else {
                    return Ok(false);
                };
                if head.trim() != name {
                    return Ok(false);
                }
                self.expression_step()?;
                let value = self.expression_frame(false, |vm| {
                    vm.template_prefix()?;
                    vm.trace_local(env, name);
                    vm.interpolate(tail, env)
                })?;
                self.charge(&value)?;
                let Value::Str(part) = value else {
                    unreachable!()
                };
                part
            }
            Expr::Binary(left, op, right)
                if op == "+" && matches!(left.ungrouped(), Expr::Name(n) if n == name) =>
            {
                let right = right.ungrouped();
                let (suffix, operation) = match right {
                    Expr::Str(s) if !s.contains(['{', '}']) => (s, Charge::Value),
                    Expr::Name(n) => {
                        let Some(Value::Str(s)) = env.vars.get(n) else {
                            return Ok(false);
                        };
                        (s, Charge::Read)
                    }
                    _ => return Ok(false),
                };
                let part = self.append_suffix(prefix, suffix, operation)?;
                self.trace_local(env, name);
                if let Expr::Name(n) = right {
                    self.trace_local(env, n);
                }
                part
            }
            _ => return Ok(false),
        };
        let Some(Value::Str(text)) = env.vars.get_mut(name) else {
            unreachable!()
        };
        eval::append(text, &part)?;
        if self.trace.is_some() {
            self.observe_root(|| WhyAction::Assign(name.into()), rhs, &env.vars[name]);
            self.remember(env, name);
        }
        Ok(true)
    }

    fn count_body(&mut self, env: &mut Env, name: &str, body: &Block, count: usize) -> Option<()> {
        let [stmt] = body.as_slice() else { return None };
        let Stmt::Assign(Expr::Name(dst), rhs) = &stmt.kind else {
            return None;
        };
        let Expr::Binary(left, op, right) = rhs.ungrouped() else {
            return None;
        };
        if op != "+"
            || dst == name
            || !env.mutable.contains(dst)
            || !matches!(left.ungrouped(), Expr::Name(n) if n == dst)
            || !matches!(right.ungrouped(), Expr::Int(1))
        {
            return None;
        }
        self.count_each(
            stmt.line,
            env.vars.get_mut(dst)?,
            env.types.get(dst).map(String::as_str),
            count,
        )
    }

    fn sum_loop(
        &mut self,
        env: &mut Env,
        names: &[String],
        inputs: &[Value],
        body: &Block,
        count: usize,
    ) -> Option<()> {
        use super::reduce::Sum;
        use Expr::{Binary, Index, Name};
        let [stmt] = body.as_slice() else { return None };
        let Stmt::Assign(Name(dst), Binary(left, op, term)) = &stmt.kind else {
            return None;
        };
        if op != "+"
            || !matches!(&**left, Name(n) if n == dst)
            || names.contains(dst)
            || !env.mutable.contains(dst)
            || names.iter().any(|n| n == "_")
        {
            return None;
        }
        let sum = match (names, &**term) {
            ([x], Name(n)) if n == x => Sum::Items,
            ([x], Index(base, key)) => {
                let (Name(row), Name(i)) = (&**base, &**key) else {
                    return None;
                };
                if i != x || row == x {
                    return None;
                }
                Sum::Indexed(env.vars.get(row)?)
            }
            ([x, y], Binary(a, mul, b))
                if mul == "*"
                    && x != y
                    && matches!((&**a, &**b), (Name(l), Name(r)) if l == x && r == y) =>
            {
                Sum::Product
            }
            _ => return None,
        };
        let result = sum.run(
            self,
            stmt.line,
            env.vars.get(dst)?,
            env.types.get(dst).map(String::as_str),
            inputs,
            count,
        )?;
        *env.vars.get_mut(dst).expect("live accumulator") = result;
        Some(())
    }

    pub(super) fn block(&mut self, block: &Block, env: &mut Env) -> Result<Flow> {
        self.run_block(block, env, false)
    }

    fn run_block(&mut self, block: &Block, env: &mut Env, needs_value: bool) -> Result<Flow> {
        for (index, statement) in block.iter().enumerate() {
            self.line = statement.line;
            self.tick()?;
            if let Some(g) = self.graph() {
                g.begin(false);
            }
            let last = index + 1 == block.len();
            let flow = self.statement(statement, env, needs_value && last)?;
            if let Some(g) = self.graph() {
                let result = last
                    && matches!(&flow, Flow::Next(Some(v)) if needs_value || *v != Value::Unit);
                // A break can cross several nested blocks before the loop binds its value.
                g.end(result || matches!(flow, Flow::Break(Some(_))));
            }
            // A discarded expression must not pin its list through the next
            // statement, or through another iteration of the enclosing loop.
            if !matches!(flow, Flow::Next(_)) || (last && needs_value) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next(None))
    }

    pub(super) fn nested(
        &mut self,
        block: &Block,
        env: &mut Env,
        needs_value: bool,
    ) -> Result<Flow> {
        env.push();
        let flow = self.run_block(block, env, needs_value)?;
        env.pop();
        Ok(flow)
    }

    fn finish_branch(
        &mut self,
        prior: Option<std::collections::BTreeSet<usize>>,
        flow: &Flow,
        skipped: &Block,
    ) {
        if let (Some(g), Some(prior)) = (self.graph(), prior) {
            // A conditional exit also guards the path that bypasses it.
            if !matches!(flow, Flow::Continue)
                && !skipped
                    .iter()
                    .any(|s| matches!(s.kind, Stmt::Return(..) | Stmt::Break(_) | Stmt::Continue))
            {
                g.restore_control(prior);
            }
        }
    }

    fn bind_values(
        &mut self,
        env: &mut Env,
        plan: bindings::Bindings<'_>,
        mutable: bool,
        parts: impl IntoIterator<Item = Value>,
        source: Option<why::graph::Origin>,
    ) -> Result<()> {
        for (i, (name, v)) in plan.names.iter().zip(parts).enumerate() {
            let ty = plan.constraint(i);
            if let Some(t) = ty {
                self.program.ensure(t, &v)?;
            }
            match name {
                Pattern::Bind(k) | Pattern::Rest(k) => {
                    if let (Some(src), Some(g)) = (&source, self.graph()) {
                        g.replace(src.clone());
                        self.observe(|| WhyAction::Bind(k.clone()), &v, None);
                    }
                    env.define(k, v, mutable, ty)?;
                    self.remember(env, k);
                }
                Pattern::Wild => (),
                _ => return Err("pattern.binding".into()),
            }
        }
        Ok(())
    }

    fn statement(&mut self, stmt: &Statement, env: &mut Env, needs_value: bool) -> Result<Flow> {
        match &stmt.kind {
            Stmt::Expr(e) => {
                let value = self.eval(e, env)?;
                if self.graph().is_some() && (needs_value || value != Value::Unit) {
                    self.observe_root(|| WhyAction::BlockValue, e, &value);
                }
                return Ok(Flow::Next(Some(value)));
            }
            Stmt::Return(e, changes) => {
                let value = self.eval(e, env)?;
                self.note_return(stmt.line);
                self.observe_root(|| WhyAction::Return, e, &value);
                self.returned();
                if self.graph().is_some() && !changes.is_empty() {
                    let mut fields = vec![];
                    let return_line = self.line;
                    for (field, change) in changes {
                        self.line = change.line;
                        let expr = &change.expr;
                        if let Some(g) = self.graph() {
                            g.begin(false);
                        }
                        let updated = self.eval(expr, env)?;
                        self.observe_root(|| WhyAction::Write(field.clone()), expr, &updated);
                        if let Some(g) = self.graph() {
                            g.remember_write(field);
                            g.end(false);
                        }
                        fields.push((field.clone(), updated));
                    }
                    self.line = return_line;
                    return Ok(Flow::Return(value, fields));
                }
                return Ok(Flow::Return(value, self.eval_fields(changes, env)?));
            }
            Stmt::Assign(lhs, rhs) => {
                if let Expr::Name(name) = lhs {
                    if self.append_assignment(env, name, rhs)? {
                        return Ok(Flow::Next(None));
                    }
                }
                let value = self.eval(rhs, env)?;
                if let Expr::Name(k) = lhs {
                    self.observe_root(|| WhyAction::Assign(k.clone()), rhs, &value);
                    self.remember(env, k);
                }
                self.assign(lhs, value, env)?;
            }
            Stmt::Let {
                mutable,
                names,
                ty,
                value,
                fallback,
            } => {
                let plan = self.program.bindings(
                    (self.standard_call.map(|(module, _)| module), self.line),
                    names,
                    ty.as_deref(),
                );
                let raw = match (value, fallback) {
                    (Expr::Each(name, source), Some(_)) => {
                        self.expression_step()?;
                        let value =
                            self.expression_frame(false, |vm| vm.each(name, source, env, true))?;
                        // Charge the returned value on both success and early Err.
                        self.charge(&value)?;
                        value
                    }
                    _ => self.eval(value, env)?,
                };
                if fallback.is_none() && !plan.unpacks() {
                    if let Pattern::Bind(k) = &names[0] {
                        self.observe_root(|| WhyAction::Bind(k.clone()), value, &raw);
                    }
                    // Ordinary let/var needs no one-element vector.
                    self.bind_values(env, plan, *mutable, [raw], None)?;
                    return Ok(Flow::Next(None));
                }
                let parts = if let Some(recovery) = fallback {
                    let result = self.guard_values(
                        names.len(),
                        plan.rest,
                        raw,
                        matches!(recovery, Fallback::Return(None)),
                    )?;
                    match (result, recovery) {
                        (Guarded::Bound(parts), _) => parts,
                        (Guarded::Recover, Fallback::Value(e)) => {
                            let alternative = self.eval(e, env)?;
                            self.separate(names.len(), plan.rest, alternative)?
                                .ok_or("pattern.arity")?
                        }
                        (result, recovery) => {
                            let returned = match (result, recovery) {
                                (Guarded::Propagate(v), _) => v,
                                (Guarded::Recover, Fallback::Return(Some(e))) => {
                                    self.eval(e, env)?
                                }
                                _ => return Err("pattern.arity".into()),
                            };
                            if self.graph().is_some() {
                                self.observe(|| WhyAction::Return, &returned, None);
                                self.returned();
                            }
                            self.note_return(stmt.line);
                            return Ok(Flow::Return(returned, vec![]));
                        }
                    }
                } else {
                    self.separate(names.len(), plan.rest, raw)?
                        .ok_or("pattern.arity")?
                };
                let source = self.graph().map(|g| g.current());
                self.bind_values(env, plan, *mutable, parts, source)?;
            }
            Stmt::BindBlock(name, ty, block) => {
                let line = self.line;
                let v = if let [Statement {
                    kind: Stmt::Fields(fields),
                    line: fields_line,
                }] = block.as_slice()
                {
                    // This form bypasses the usual expression evaluator.
                    // Account for the field statement and the constructed record.
                    self.line = *fields_line;
                    self.tick()?;
                    self.expression_step()?;
                    let record = self.expression_frame(true, |vm| {
                        let target = vm.program.base_type(ty);
                        let args = vm.arguments(fields, Some(target), env)?;
                        vm.call(target, args, None)
                    })?;
                    self.charge(&record)?;
                    record
                } else {
                    match self.nested(block, env, true)? {
                        Flow::Next(v) => v.unwrap_or(Value::Unit),
                        flow => return Ok(flow),
                    }
                };
                self.program.ensure(ty, &v)?;
                if self.graph().is_some() {
                    self.line = line;
                    self.observe(|| WhyAction::Bind(name.clone()), &v, None);
                }
                env.define(name, v, false, Some(ty))?;
                self.remember(env, name);
            }
            Stmt::Fields(_) => return Err("syntax.fields".into()),
            Stmt::If(test, yes, no) => {
                let flag = match fold::condition(self, stmt, |k| env.vars.get(k)) {
                    Some(flag) => flag,
                    None => truth(&self.eval(test, env)?)?,
                };
                self.observe_root(|| WhyAction::Branch, test, &Value::Bool(flag));
                let (taken, skipped) = if flag { (yes, no) } else { (no, yes) };
                let control = self.graph().map(|g| {
                    g.guard_skipped_writes(skipped, env);
                    g.push_control()
                });
                // A value block can produce a record. Retain the chosen
                // fields separately while the branch guards all of them.
                let guard = if needs_value {
                    self.graph().map(|g| g.take_decision())
                } else {
                    None
                };
                let flow = self.nested(taken, env, needs_value)?;
                self.finish_branch(control, &flow, skipped);
                if let (Some(guard), Some(g)) = (guard, self.graph()) {
                    g.include_decision(guard);
                }
                return Ok(flow);
            }
            Stmt::Break(value) => {
                let Some(e) = value else {
                    return Ok(Flow::Break(None));
                };
                let result = self.eval(e, env)?;
                self.observe_root(|| WhyAction::BlockValue, e, &result);
                return Ok(Flow::Break(Some(result)));
            }
            Stmt::Continue => return Ok(Flow::Continue),
            Stmt::While(spec) => {
                let line = self.line;
                let limit =
                    loop_limit(spec.limit.as_ref().map(|e| self.eval(e, env)).transpose()?)?;
                let outer = self.graph().map(|g| g.push_control());
                let exit = 'search: {
                    for _ in 0..limit {
                        self.line = line;
                        self.tick()?;
                        let value = self.eval(&spec.test, env)?;
                        env.push();
                        let enter = match &spec.pattern {
                            Some(pattern) => self.matches(pattern, &value, env)?,
                            None => truth(&value)?,
                        };
                        self.observe_root(|| WhyAction::Branch, &spec.test, &Value::Bool(enter));
                        if let Some(g) = self.graph() {
                            // Reaching a later iteration or the fallback depends on
                            // earlier tests and any guards that led to continue.
                            g.push_control();
                        }
                        if !enter {
                            env.pop();
                            break;
                        }
                        let flow = self.block(&spec.body, env)?;
                        env.pop();
                        match flow {
                            Flow::Break(value) => break 'search Flow::Next(value),
                            Flow::Return(..) => break 'search flow,
                            Flow::Next(_) | Flow::Continue => (),
                        }
                    }
                    self.nested(&spec.otherwise, env, needs_value)?
                };
                if let (Some(g), Some(old)) = (self.graph(), outer) {
                    g.restore_control(old);
                }
                return Ok(exit);
            }
            Stmt::For(names, sources, body) => {
                let header = self.line;
                let mut out = Vec::new();
                let inputs = self.loop_inputs(names, sources, env)?;
                let mut rows = self.zip_rows(&inputs)?;
                if !needs_value
                    && self
                        .sum_loop(env, names, &inputs, body, rows.len())
                        .is_some()
                {
                    return Ok(Flow::Next(None));
                }
                if !needs_value {
                    if let Some((dst, change)) = fold::run(
                        self,
                        names,
                        &inputs,
                        body,
                        rows.len(),
                        |k| env.vars.get(k),
                        |k, ty| {
                            if !env.mutable.contains(k) || env.types.get(k).is_some_and(|t| t != ty)
                            {
                                return None;
                            }
                            env.vars.get(k)
                        },
                    ) {
                        change.apply(env.vars.get_mut(dst).expect("live accumulator"));
                        return Ok(Flow::Next(None));
                    }
                }
                let origin = self.graph().map(|g| g.current());
                let control = self.graph().map(|g| g.push_control());
                // Loop variables live across rows, but declarations in the
                // body must expire even on continue. Traces still bind each
                // row separately so every value has its own origin.
                let reuse = rows.len() > 1 && origin.is_none();
                let locals = reuse
                    && body
                        .iter()
                        .any(|s| matches!(s.kind, Stmt::Let { .. } | Stmt::BindBlock(..)));
                while let Some(row) = rows.next() {
                    let flow = env.with_row(names, row, origin.as_ref(), |scope| loop {
                        let flow = if locals {
                            self.nested(body, scope, needs_value)?
                        } else {
                            self.run_block(body, scope, needs_value)?
                        };
                        match flow {
                            Flow::Next(Some(v)) => out.push(v),
                            Flow::Next(None) | Flow::Continue => (),
                            exit => return Ok(exit),
                        }
                        if !reuse {
                            return Ok(Flow::Next(None));
                        }
                        let Some(next) = rows.next() else {
                            return Ok(Flow::Next(None));
                        };
                        // zip_rows fixes the width. with_row checked arity
                        // and duplicate names on the first row.
                        for (key, value) in names.iter().zip(next) {
                            if key != "_" {
                                *scope.vars.get_mut(key).expect("bound loop variable") = value;
                            }
                        }
                    })?;
                    match flow {
                        Flow::Break(None) => break,
                        Flow::Next(_) => (),
                        _ => return Ok(flow),
                    }
                }
                if let (Some(g), Some(old)) = (self.graph(), control) {
                    g.restore_control(old);
                }
                if needs_value {
                    // The loop builds the list. Its last branch only produced one item.
                    self.line = header;
                    let list = Value::List(out.into());
                    self.charge(&list)?;
                    return Ok(Flow::Next(Some(list)));
                }
            }
            Stmt::Each(body) => {
                let (name, items) = env.aggregate.take().ok_or("agg.outside")?;
                if self.count_body(env, &name, body, items.len()).is_some() {
                    return Ok(Flow::Next(None));
                }
                let source = env.origins.get(&name).cloned().unwrap_or_default();
                let control = self.graph().map(|g| g.add_control(source.sources.clone()));
                for v in items {
                    self.tick()?;
                    env.push();
                    env.define(&name, v, false, None)?;
                    if self.graph().is_some() {
                        env.origins.insert(name.clone(), source.clone());
                    }
                    let flow = self.block(body, env)?;
                    env.pop();
                    match flow {
                        Flow::Break(None) => break,
                        Flow::Next(_) | Flow::Continue => (),
                        _ => return Ok(flow),
                    }
                }
                if let (Some(g), Some(old)) = (self.graph(), control) {
                    g.restore_control(old);
                }
            }
            Stmt::Match(e, arms) => {
                let v = self.eval(e, env)?;
                for (index, (pat, guard, body)) in arms.iter().enumerate() {
                    env.push();
                    if self.matches(pat, &v, env)?
                        && match guard {
                            Some(e) => truth(&self.eval_at(e.line, &e.expr, env)?)?,
                            None => true,
                        }
                    {
                        self.observe(|| WhyAction::Match(index + 1), &v, None);
                        let control = self.graph().map(|g| g.push_control());
                        let flow = self.run_block(body, env, needs_value)?;
                        if let (Some(g), Some(old)) = (self.graph(), control) {
                            if !matches!(flow, Flow::Continue) {
                                g.restore_control(old);
                            }
                        }
                        env.pop();
                        return Ok(flow);
                    }
                    env.pop();
                }
                return Err("match.no_arm".into());
            }
            Stmt::Edit(target, local, body, otherwise) => {
                let header = self.line;
                let Expr::Index(base, key) = target else {
                    return Err("edit.target".into());
                };
                let Expr::Name(name) = base.as_ref() else {
                    return Err("edit.target".into());
                };
                let (key, item) = if matches!(env.vars.get(name), Some(Value::Dict(_))) {
                    // A key expression cannot assign to a dictionary slot.
                    // The edit body still gets its own copy of the selected value.
                    self.expression_step()?;
                    self.trace_local(env, name);
                    let key = self.eval(key, env)?;
                    let Value::Dict(entries) = &env.vars[name] else {
                        unreachable!()
                    };
                    let item = self.dict_for_edit(entries, &key)?;
                    (key, item)
                } else {
                    let collection = self.eval(base, env)?;
                    let key = self.eval(key, env)?;
                    if !matches!((&collection, &key), (Value::List(_), Value::Int(_))) {
                        return Err("type.index".into());
                    }
                    let item = eval::lookup(&collection, &key)?;
                    (key, item)
                };
                let input = self.graph().map(|g| g.current());
                if input.is_some() {
                    self.observe(
                        || WhyAction::Edit(local.clone()),
                        &Value::Bool(item.is_some()),
                        None,
                    );
                }
                let control = self.graph().map(|g| g.push_control());
                let Some(item) = item else {
                    let flow = self.nested(otherwise, env, needs_value)?;
                    self.finish_branch(control, &flow, body);
                    return Ok(flow);
                };
                env.push();
                if let (Some(g), Some(input)) = (self.graph(), input) {
                    g.replace(input);
                    self.observe(|| WhyAction::Bind(local.clone()), &item, None);
                }
                env.define(local, item, true, None)?;
                self.remember(env, local);
                if let Some(g) = self.graph() {
                    g.replace(Default::default());
                }
                let flow = self.run_block(body, env, needs_value)?;
                let updated = env.vars.remove(local).ok_or("edit.missing")?;
                if let Some(g) = self.graph() {
                    // A writeback has its own origin. Keep a value yielded
                    // by the body (including break) in the parent context.
                    g.begin(false);
                    if let Some(source) = env.origins.get(local) {
                        g.merge(source.clone());
                    }
                }
                env.pop();
                // The key may contain braces from external input. Never parse data as code.
                self.line = header;
                self.assign_at(base, key, updated, env)?;
                if let Some(g) = self.graph() {
                    g.end(false);
                }
                self.finish_branch(control, &flow, otherwise);
                return Ok(flow);
            }
        }
        Ok(Flow::Next(None))
    }
}

fn row_width(items: &[Value]) -> usize {
    items.len() + items.iter().filter(|v| matches!(v, Value::Dict(_))).count()
}
