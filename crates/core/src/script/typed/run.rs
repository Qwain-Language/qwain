//! Execution of a checked function over lexical slots.
use super::{
    Action, CastTerm, Instruction, Loop, Node, Plan, Recovery, Type, TypedExpr, TypedFunction,
};
use crate::script::{
    aggregate_first, eval,
    execute::{truth, Guarded},
    option_value, with_stack, Engine, Fields, FileHost, Result, Script, Value, Vm, MAX_CALL_DEPTH,
};
use crate::Logic;
use std::ops::ControlFlow;

impl Script {
    /// Lower and execute one function. Unsupported code is an error.
    /// Retain the result of Script::typed to run the same function repeatedly.
    pub fn call_typed(&self, name: &str, args: Vec<Value>) -> Result<Value> {
        with_stack(|| self.compile_input(name, &args)?.invoke_bound(args, None))
    }

    /// Host a sequence of calls to named pure functions on one stack worker.
    /// All selected functions are linked before the callback starts. Only
    /// those names can be called from Rust, even if they share helpers.
    /// Each invocation has fresh locals and limits, and no host access.
    /// The callback runs on the worker and the dispatch function cannot escape.
    pub fn with_typed_functions<T: Send>(
        &self,
        names: &[&str],
        work: impl FnOnce(&dyn Fn(&str, Vec<Value>) -> Result<Value>) -> Result<T> + Send,
    ) -> Result<T> {
        with_stack(|| {
            let entries = super::link::compile_roots(self, names)?;
            work(&|name, args| {
                entries
                    .get(name)
                    .ok_or("typed.not_selected")?
                    .invoke(args, None)
            })
        })
    }

    pub(in crate::script) fn compile_input(
        &self,
        name: &str,
        args: &[Value],
    ) -> Result<TypedFunction<'_>> {
        self.local_function(name)?;
        let binding = self.owner(name).record_binding(name, args);
        super::link::compile_bound(self, name, binding)
    }

    // A generic function called from Rust has no typed call site. Use the
    // concrete input before choosing the plan, just as a Qwain caller does.
    fn record_binding<'a>(&self, name: &str, args: &'a [Value]) -> Option<&'a str> {
        let f = self.functions.get(name)?;
        if !f.generic_item {
            return None;
        }
        let value = match args.first()? {
            Value::List(items) if f.aggregate => items.first()?,
            value => value,
        };
        match value {
            Value::Record(key, _) if self.custom_to_json(key) => Some(key),
            _ => None,
        }
    }

    /// Build the complete main call graph before accepting any host operation.
    pub fn run_typed(
        &self,
        args: &[String],
        reader: impl FnMut(&str) -> Result<String> + Send,
    ) -> Result<String> {
        self.run_typed_with_host(args, reader)
    }

    pub fn run_typed_with_host(
        &self,
        args: &[String],
        host: impl FileHost + Send,
    ) -> Result<String> {
        self.run_main(Engine::Typed, args, host)
    }

    /// One host, one VM and one finalization for either evaluator. Preparing
    /// the typed call graph must finish before even querying the host profile.
    pub fn run_main(
        &self,
        engine: Engine,
        args: &[String],
        mut host: impl FileHost + Send,
    ) -> Result<String> {
        with_stack(move || {
            let plan = match engine {
                Engine::Source => None,
                Engine::Typed => Some(super::link::compile(self, "main")?),
            };
            let mut vm = Vm::new(self, args, Some(&mut host));
            let value = match plan {
                Some(plan) => {
                    vm.in_main = true;
                    plan.execute(vec![], &mut vm, None)
                }
                None => vm.call("main", vec![], None),
            };
            vm.finish_run(self, value)
        })
    }
}

impl<'script> TypedFunction<'script> {
    /// Every call gets fresh locals, budgets and an empty set of host capabilities.
    pub fn call(&self, args: Vec<Value>) -> Result<Value> {
        self.with_caller(|call| call(args))
    }

    /// Share a stack worker for the duration of a host callback. The plan
    /// is shared. Each invocation gets its own VM and has no host access.
    pub fn with_caller<T: Send>(
        &self,
        work: impl FnOnce(&dyn Fn(Vec<Value>) -> Result<Value>) -> Result<T> + Send,
    ) -> Result<T> {
        with_stack(|| work(&|args| self.invoke(args, None)))
    }

    /// Commit the new receiver only after all type and contract checks pass.
    pub fn call_method(&self, receiver: &mut Value, args: Vec<Value>) -> Result<Value> {
        with_stack(move || self.invoke(args, Some(receiver)))
    }

    /// Execute up to 1024 inputs on one worker. Results follow input order.
    /// The first error discards the batch and identifies the one-based input.
    pub fn call_predicate_batch(&self, inputs: Vec<Vec<Value>>) -> Result<Vec<bool>> {
        if inputs.len() > 1024 {
            return Err("limit.batch".into());
        }
        if self.slots()[self.result_slot()].ty != Type::Bool {
            return Err("typed.predicate_result".into());
        }
        self.with_caller(move |call| {
            inputs
                .into_iter()
                .enumerate()
                .map(|(index, args)| {
                    call(args)
                        .and_then(|value| truth(&value))
                        .map_err(|e| format!("batch.input {} {e}", index + 1))
                })
                .collect()
        })
    }

    // The public call APIs and the example runner already own a stack worker.
    pub(in crate::script) fn invoke(
        &self,
        args: Vec<Value>,
        receiver: Option<&mut Value>,
    ) -> Result<Value> {
        let plan = self.plan();
        if let Some(record) = plan.script.record_binding(plan.name, &args) {
            return super::link::compile_bound(plan.script, plan.name, Some(record))?
                .invoke_bound(args, receiver);
        }
        self.invoke_bound(args, receiver)
    }

    pub(in crate::script) fn invoke_bound(
        &self,
        args: Vec<Value>,
        receiver: Option<&mut Value>,
    ) -> Result<Value> {
        self.invoke_in(args, receiver, &mut Vm::new(self.plan().script, &[], None))
    }

    // A bounded search shares one allowance across all successful calls.
    // Stop at the first failure. A failed VM may still have an active frame.
    pub(in crate::script) fn invoke_in(
        &self,
        args: Vec<Value>,
        receiver: Option<&mut Value>,
        budget: &mut Vm<'script>,
    ) -> Result<Value> {
        for value in &args {
            budget.charge(value)?;
        }
        if let Some(obj) = receiver.as_deref() {
            budget.charge(obj)?;
        }
        self.execute(args.into_iter().map(Some).collect(), budget, receiver)
            .map_err(|e| format!("{} {e}", budget.location(self.plan().script)))
    }

    // Nested calls get fresh slots, but never a new stack, step or memory budget.
    fn execute(
        &self,
        args: Vec<Option<Value>>,
        budget: &mut Vm<'script>,
        receiver: Option<&mut Value>,
    ) -> Result<Value> {
        self.plan().execute(&self.graph, args, budget, receiver)
    }
}

impl<'script> Plan<'script> {
    fn execute(
        &self,
        graph: &[Plan<'script>],
        mut args: Vec<Option<Value>>,
        budget: &mut Vm<'script>,
        receiver: Option<&mut Value>,
    ) -> Result<Value> {
        budget.tick()?;
        if budget.depth >= MAX_CALL_DEPTH {
            return Err("limit.calls".into());
        }
        let caller_line = budget.line;
        let caller_standard = budget.standard_call;
        budget.standard_call = self.standard.map(|module| (module, caller_line));
        let caller = budget.program;
        budget.program = self.script;
        budget.line = self.line;
        if args.len() > self.result_slot {
            return Err("call.arity".into());
        }
        // The lowering pass reserves the parameter prefix before allocating
        // result, default-expression and body slots. Reuse the argument
        // buffer and validate that prefix in declaration order.
        args.resize_with(self.slots.len(), || None);
        budget.depth += 1;
        let result = Frame {
            plan: self,
            graph,
            layout: &self.slots,
            slots: args,
            locals: vec![],
            scoped: false,
            budget,
            changes: vec![],
        }
        .run(receiver);
        budget.depth -= 1;
        if result.is_ok() {
            budget.program = caller;
            budget.line = caller_line;
            budget.standard_call = caller_standard;
        }
        result
    }
}

enum Exit {
    Return(Value),
    Break(Option<Value>),
    Continue,
}

// Each lexical binding has its own slot. A nested block can update an outer
// variable without copying an environment or restoring shadowed names.
struct Frame<'frame, 'script> {
    plan: &'frame Plan<'script>,
    graph: &'frame [Plan<'script>],
    layout: &'frame [super::Slot],
    slots: Vec<Option<Value>>,
    // Keep only live lexical bindings. In particular, a previous iteration's
    // snapshot must not turn a later write into a copy-on-write operation.
    locals: Vec<usize>,
    scoped: bool,
    // Share resource accounting and primitive operations with the script VM.
    // Control flow and expressions execute exclusively from the typed IR.
    budget: &'frame mut Vm<'script>,
    changes: Fields,
}

impl<'frame, 'script> Frame<'frame, 'script> {
    fn target(&self, name: &str) -> Result<&'frame Plan<'script>> {
        let index = *self.plan.callees.get(name).ok_or("typed.missing_callee")?;
        Ok(&self.graph[index])
    }

    fn run(&mut self, receiver: Option<&mut Value>) -> Result<Value> {
        let plan = self.plan;
        for (index, default) in plan.defaults.iter().enumerate() {
            let value = match self.slots[index].take() {
                Some(input) => input,
                None => self.eval(default.as_ref().ok_or("call.arity")?)?,
            };
            if plan.first_slot.is_some() {
                // $items is internal. Check the user-declared element below
                // so errors cite its actual type, including any range alias.
                self.slots[index] = Some(value);
            } else {
                let list_binding = matches!(value, Value::List(_));
                self.store(index, value)?;
                self.budget.usage.list_bindings += u64::from(list_binding);
            }
        }

        match (plan.receiver, receiver.as_deref()) {
            (Some(slots), Some(obj)) => self.store(slots.before, obj.clone())?,
            (None, None) => (),
            _ => return Err("call.receiver".into()),
        }
        let f = &plan.script.functions[plan.name];
        let mut skip = false;
        if let Some(slot) = plan.first_slot {
            let Some(Value::List(items)) = &self.slots[0] else {
                return Err("type.aggregate_input".into());
            };
            plan.script.check_aggregate(f, items)?;
            if let Some(item) = items.first() {
                self.budget.charge(item)?;
            }
            if let Some(value) = aggregate_first(items, f.empty_none) {
                self.store(slot, value)?;
            } else {
                skip = true;
            }
        } else if f.constraint.is_some() {
            plan.script
                .check_items(f, self.slots[..plan.result_slot].iter().flatten())?;
        }
        self.conditions(f, true)?;
        let result = if skip {
            option_value(None)
        } else {
            let Some(Exit::Return(value)) = self.block(&plan.body)? else {
                return Err(format!("return.missing {}", plan.name));
            };
            if f.empty_none {
                option_value(Some(value))
            } else {
                value
            }
        };
        // Check the declared result before checking whether it can commit a patch.
        self.store(plan.result_slot, result)?;
        if !self.changes.is_empty()
            && matches!(&self.slots[plan.result_slot], Some(Value::Variant(tag, _)) if tag == "Err")
        {
            return Err("edit.invalid_return".into());
        }
        if let (Some(slots), Some(obj)) = (plan.receiver, receiver.as_deref()) {
            let mut after = obj.clone();
            self.budget
                .patch_fields(&mut after, std::mem::take(&mut self.changes))?;
            self.store(slots.after, after)?;
        }
        self.conditions(f, false)?;
        if let (Some(slots), Some(obj)) = (plan.receiver, receiver) {
            *obj = self.slots[slots.after]
                .take()
                .ok_or("typed.uninitialized")?;
        }
        self.slots[plan.result_slot]
            .take()
            .ok_or_else(|| "return.missing".into())
    }

    fn conditions(&mut self, f: &crate::script::Function, entry: bool) -> Result<()> {
        let plan = self.plan;
        for (index, (raw, condition)) in f.contracts.iter().zip(&plan.contracts).enumerate() {
            if plan.script.entry_rule(f, raw) == entry {
                self.budget.line = plan.line;
                if !self.condition(condition)? {
                    if !entry {
                        self.budget
                            .reject_result(index, self.slots[plan.result_slot].as_ref());
                    }
                    return Err(format!("contract.failed {}", plan.name));
                }
            }
        }
        Ok(())
    }

    fn store(&mut self, index: usize, value: Value) -> Result<()> {
        // The IR proves the shape. A narrowed type may still reject a concrete
        // integer, including an element of an aliased list.
        if let Some(declared) = &self.layout[index].declared {
            self.plan.script.ensure(declared, &value)?;
        }
        if self.scoped && self.slots[index].is_none() {
            self.locals.push(index);
        }
        self.slots[index] = Some(value);
        Ok(())
    }

    fn bind_local(&mut self, index: usize, value: Value) -> Result<()> {
        if self.layout[index].name == "_" {
            if let Some(declared) = &self.layout[index].declared {
                self.plan.script.ensure(declared, &value)?;
            }
            return Ok(());
        }
        self.store(index, value)
    }

    fn scoped<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let mark = self.locals.len();
        let outer = std::mem::replace(&mut self.scoped, true);
        let result = work(self);
        self.scoped = outer;
        for index in self.locals.drain(mark..) {
            self.slots[index] = None;
        }
        result
    }

    // None means the test failed or the limit ran out. Only that path
    // evaluates the fallback, after the loop bindings have gone out of scope.
    fn while_body<T>(&mut self, spec: &Loop<T>) -> Result<Option<Exit>> {
        let line = self.budget.line;
        let limit = crate::script::execute::loop_limit(
            spec.limit.as_ref().map(|e| self.eval(e)).transpose()?,
        )?;
        for _ in 0..limit {
            self.budget.line = line;
            self.budget.tick()?;
            let value = self.eval(&spec.test)?;
            let flow = self.scoped(|s| {
                let enter = match &spec.pattern {
                    Some(pat) => s.matches(pat, &value)?,
                    None => truth(&value)?,
                };
                enter.then(|| s.block(&spec.body)).transpose()
            })?;
            match flow {
                None => break,
                Some(None | Some(Exit::Continue)) => (),
                Some(exit) => return Ok(exit),
            }
        }
        Ok(None)
    }

    fn interpolate(&mut self, parts: &[TypedExpr]) -> Result<Value> {
        let mut out = String::new();
        for part in parts {
            // A template's literal spans are part of the parent string.
            // Explicit casts still evaluate every summand, including literals.
            if let Node::Constant(Value::Str(text)) = &part.kind {
                eval::append(&mut out, text)?;
                continue;
            }
            if let Node::Load(slot) = part.kind {
                self.budget.expression_step()?;
                let value = self.slots[slot].as_ref().ok_or("typed.uninitialized")?;
                self.budget.charge_read(value)?;
                eval::append_scalar(&mut out, value)?;
            } else {
                eval::append_scalar(&mut out, &self.eval(part)?)?;
            }
        }
        Ok(Value::Str(out))
    }

    fn append_assignment(&mut self, slot: usize, expr: &TypedExpr) -> Result<bool> {
        use crate::script::Charge;
        if !matches!(self.layout[slot].declared.as_deref(), None | Some("str")) {
            return Ok(false);
        }
        let Some(Value::Str(prefix)) = &self.slots[slot] else {
            return Ok(false);
        };
        let part = match &expr.kind {
            Node::Text(parts) if matches!(parts.first().map(|p| &p.kind), Some(Node::Load(n)) if *n == slot) =>
            {
                self.budget.expression_step()?;
                self.budget.eval_depth += 1;
                let value = self
                    .budget
                    .template_prefix()
                    .and_then(|_| self.interpolate(&parts[1..]));
                self.budget.eval_depth -= 1;
                let value = value?;
                self.budget.charge(&value)?;
                let Value::Str(part) = value else {
                    unreachable!()
                };
                part
            }
            Node::Add(left, right) if matches!(left.kind, Node::Load(n) if n == slot) => {
                let (suffix, operation) = match &right.kind {
                    Node::Constant(Value::Str(s)) => (s, Charge::Value),
                    Node::Load(n) => {
                        let Some(Value::Str(s)) = &self.slots[*n] else {
                            return Ok(false);
                        };
                        (s, Charge::Read)
                    }
                    _ => return Ok(false),
                };
                self.budget.append_suffix(prefix, suffix, operation)?
            }
            _ => return Ok(false),
        };
        let Some(Value::Str(text)) = &mut self.slots[slot] else {
            unreachable!()
        };
        eval::append(text, &part)?;
        Ok(true)
    }

    fn count_body(&mut self, body: &[Instruction], count: usize) -> Option<()> {
        let [stmt] = body else { return None };
        let Action::Store(dst, expr) = &stmt.kind else {
            return None;
        };
        let Node::Add(left, right) = &expr.kind else {
            return None;
        };
        if !matches!(left.kind, Node::Load(n) if n == *dst)
            || !matches!(right.kind, Node::Constant(Value::Int(1)))
        {
            return None;
        }
        self.budget.count_each(
            stmt.line,
            self.slots[*dst].as_mut()?,
            self.layout[*dst].declared.as_deref(),
            count,
        )
    }

    fn sum_loop(
        &mut self,
        slots: &[usize],
        inputs: &[Value],
        body: &[Instruction],
        count: usize,
    ) -> Option<()> {
        use crate::script::reduce::Sum;
        let [stmt] = body else { return None };
        let Action::Store(dst, expr) = &stmt.kind else {
            return None;
        };
        let Node::Add(left, term) = &expr.kind else {
            return None;
        };
        if !matches!(&left.kind, Node::Load(n) if n == dst) {
            return None;
        }
        let sum = match (slots, &term.kind) {
            ([x], Node::Load(n)) if n == x => Sum::Items,
            ([x], Node::LocalIndex(row, key)) if matches!(&key.kind, Node::Load(i) if i == x) => {
                Sum::Indexed(self.slots[*row].as_ref()?)
            }
            ([x, y], Node::Multiply(a, b)) if matches!((&a.kind, &b.kind), (Node::Load(l), Node::Load(r)) if l == x && r == y) => {
                Sum::Product
            }
            _ => return None,
        };
        let result = sum.run(
            self.budget,
            stmt.line,
            self.slots[*dst].as_ref()?,
            self.layout[*dst].declared.as_deref(),
            inputs,
            count,
        )?;
        self.slots[*dst] = Some(result);
        Some(())
    }

    fn block(&mut self, block: &[Instruction]) -> Result<Option<Exit>> {
        for instruction in block {
            self.budget.line = instruction.line;
            self.budget.tick()?;
            match &instruction.kind {
                Action::Switch(subject, arms) => {
                    if let Some(value) = self.select(subject, arms, |s, body| s.block(body))? {
                        return Ok(Some(value));
                    }
                }
                Action::Store(index, expr) => {
                    if expr.ty == Type::Str && self.append_assignment(*index, expr)? {
                        continue;
                    }
                    if let Some(exit) = self.initialize(*index, expr)? {
                        return Ok(Some(exit));
                    }
                }
                Action::Eval(expr) => {
                    self.eval(expr)?;
                }
                Action::Write(slot, key, value) => {
                    let value = self.eval(value)?;
                    let key = self.eval(key)?;
                    self.update(*slot, key, value)?;
                }
                Action::WriteField(slot, field, value) => {
                    // The field name is static. Evaluating a synthetic key
                    // here would consume an extra step and string charge.
                    let value = self.eval(value)?;
                    self.update(*slot, Value::Str(field.clone()), value)?;
                }
                Action::WriteCell(slot, y, x, value) => {
                    let value = self.eval(value)?;
                    let y = self.eval(y)?;
                    let x = self.eval(x)?;
                    self.budget.expression_step()?;
                    self.budget.write_cell(
                        self.slots[*slot].as_mut().ok_or("typed.uninitialized")?,
                        y,
                        x,
                        value,
                        self.layout[*slot].declared.as_deref(),
                    )?;
                }
                Action::Edit(slot, key, local, body, missing) => {
                    self.budget.expression_step()?;
                    let (key, item) = if matches!(self.layout[*slot].ty, Type::Dict(_)) {
                        let key = self.eval(key)?;
                        let Some(Value::Dict(entries)) = &self.slots[*slot] else {
                            return Err("typed.uninitialized".into());
                        };
                        let item = self.budget.dict_for_edit(entries, &key)?;
                        (key, item)
                    } else {
                        let map = self.load(*slot)?;
                        let key = self.eval(key)?;
                        let item = eval::lookup(&map, &key)?;
                        (key, item)
                    };
                    let flow = if let Some(item) = item {
                        let (flow, updated) = self.scoped(|s| {
                            s.store(*local, item)?;
                            let flow = s.block(body)?;
                            let updated = s.slots[*local].take().ok_or("edit.missing")?;
                            Ok((flow, updated))
                        })?;
                        // Check the completed row against the collection's
                        // declared type at the edit site, after the body.
                        self.budget.line = instruction.line;
                        self.update(*slot, key, updated)?;
                        flow
                    } else {
                        self.scoped(|s| s.block(missing))?
                    };
                    if flow.is_some() {
                        return Ok(flow);
                    }
                }
                Action::Guard(slots, rest, init, recovery) => {
                    let raw = self.eval(init)?;
                    let result = self.budget.guard_values(
                        slots.len(),
                        *rest,
                        raw,
                        matches!(recovery, Recovery::Propagate),
                    )?;
                    let values = match (result, recovery) {
                        (Guarded::Bound(v), _) => v,
                        (Guarded::Propagate(value), _) => {
                            self.budget.note_return(instruction.line);
                            return Ok(Some(Exit::Return(value)));
                        }
                        (Guarded::Recover, Recovery::Return(e)) => {
                            self.budget.note_return(instruction.line);
                            return self.eval(e).map(Exit::Return).map(Some);
                        }
                        (Guarded::Recover, Recovery::Value(e)) => {
                            let alternative = self.eval(e)?;
                            self.budget
                                .separate(slots.len(), *rest, alternative)?
                                .ok_or("pattern.arity")?
                        }
                        _ => return Err("type.propagation".into()),
                    };
                    self.bind(slots, values)?;
                }
                Action::Update(expr, changes) => {
                    let value = self.eval(expr)?;
                    for (field, e) in changes {
                        let part = self.eval_operand(e)?;
                        self.changes.push((field.clone(), part));
                    }
                    return Ok(Some(Exit::Return(value)));
                }
                Action::Unpack(slots, rest, source) => {
                    let value = self.eval(source)?;
                    let items = self
                        .budget
                        .separate(slots.len(), *rest, value)?
                        .ok_or("pattern.arity")?;
                    self.bind(slots, items)?;
                }
                Action::Break(expr) => {
                    return Ok(Some(Exit::Break(
                        expr.as_ref().map(|e| self.eval(e)).transpose()?,
                    )))
                }
                Action::Continue => return Ok(Some(Exit::Continue)),
                Action::While(spec) => match self.while_body(spec)? {
                    Some(Exit::Break(_)) => (),
                    Some(exit) => return Ok(Some(exit)),
                    None => {
                        if let Some(exit) = self.scoped(|s| s.block(&spec.otherwise))? {
                            return Ok(Some(exit));
                        }
                    }
                },
                Action::Each(input, item, body) => {
                    let Some(Value::List(items)) = self.slots[*input].take() else {
                        return Err("agg.outside".into());
                    };
                    if self.count_body(body, items.len()).is_some() {
                        continue;
                    }
                    for value in items {
                        self.budget.tick()?;
                        let flow = self.scoped(|s| {
                            s.store(*item, value)?;
                            s.block(body)
                        })?;
                        match flow {
                            Some(Exit::Break(None)) => break,
                            None | Some(Exit::Continue) => (),
                            flow => return Ok(flow),
                        }
                    }
                }
                Action::For(slots, sources, body) => {
                    let inputs = sources
                        .iter()
                        .map(|s| self.eval(s))
                        .collect::<Result<Vec<_>>>()?;
                    let rows = self.budget.zip_rows(&inputs)?;
                    if self.sum_loop(slots, &inputs, body, rows.len()).is_some() {
                        continue;
                    }
                    if let Some((dst, change)) = crate::script::fold::run(
                        self.budget,
                        slots,
                        &inputs,
                        body,
                        rows.len(),
                        |k| self.slots[*k].as_ref(),
                        |k, ty| {
                            let slot = &self.layout[*k];
                            if !slot.mutable || slot.declared.as_ref().is_some_and(|t| t != ty) {
                                return None;
                            }
                            self.slots[*k].as_ref()
                        },
                    ) {
                        change.apply(self.slots[*dst].as_mut().expect("live accumulator"));
                        continue;
                    }
                    for row in rows {
                        let flow = self.scoped(|s| {
                            s.bind(slots, row)?;
                            s.block(body)
                        })?;
                        match flow {
                            Some(Exit::Break(None)) => break,
                            None | Some(Exit::Continue) => (),
                            flow => return Ok(flow),
                        }
                    }
                }
                Action::Return(expr) => {
                    self.budget.note_return(instruction.line);
                    return self.eval(expr).map(Exit::Return).map(Some);
                }
                Action::If(test, yes, no) => {
                    let flag = match crate::script::fold::condition(self.budget, instruction, |k| {
                        self.slots[*k].as_ref()
                    }) {
                        Some(flag) => flag,
                        None => self.condition(test)?,
                    };
                    let branch = if flag { yes } else { no };
                    if let Some(value) = self.scoped(|s| s.block(branch))? {
                        return Ok(Some(value));
                    }
                }
            }
        }
        Ok(None)
    }

    fn select<T, U>(
        &mut self,
        subject: &TypedExpr,
        arms: &[super::Arm<T>],
        run: impl Fn(&mut Self, &T) -> Result<U>,
    ) -> Result<U> {
        let value = self.eval(subject)?;
        for arm in arms {
            let result = self.scoped(|s| {
                if s.matches(&arm.pattern, &value)?
                    && match &arm.guard {
                        Some(g) => truth(&s.eval_operand(g)?)?,
                        None => true,
                    }
                {
                    return run(s, &arm.body).map(Some);
                }
                Ok(None)
            })?;
            if let Some(result) = result {
                return Ok(result);
            }
        }
        Err("match.no_arm".into())
    }

    fn matches(&mut self, pattern: &super::Test, v: &Value) -> Result<bool> {
        use super::Test;
        match pattern {
            Test::Any => Ok(true),
            Test::Literal(expr) => Ok(self.eval(expr)? == *v),
            Test::Bind(i) => {
                self.budget.charge(v)?;
                self.store(*i, v.clone())?;
                Ok(true)
            }
            Test::Variant(name, patterns) => {
                let Value::Variant(tag, values) = v else {
                    return Ok(false);
                };
                if name != tag || patterns.len() != values.len() {
                    return Ok(false);
                }
                for (p, v) in patterns.iter().zip(values) {
                    if !self.matches(p, v)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    fn load(&mut self, index: usize) -> Result<Value> {
        let value = self.slots[index].as_ref().ok_or("typed.uninitialized")?;
        self.budget.charge_read(value)?;
        Ok(value.clone())
    }

    fn update(&mut self, index: usize, key: Value, value: Value) -> Result<()> {
        self.budget.expression_step()?;
        if let Some(Value::Dict(entries)) = self.slots[index].as_mut() {
            return self.budget.write_dict(
                entries,
                key,
                value,
                self.layout[index].declared.as_deref(),
            );
        }
        if let Some(target @ Value::List(_)) = self.slots[index].as_mut() {
            return self.budget.write_item(
                target,
                key,
                value,
                self.layout[index].declared.as_deref(),
            );
        }
        let mut target = self.load(index)?;
        self.budget.update_field(&mut target, key, value)?;
        self.store(index, target)
    }

    fn bind(&mut self, slots: &[usize], values: impl IntoIterator<Item = Value>) -> Result<()> {
        let mut values = values.into_iter();
        for &index in slots {
            self.bind_local(index, values.next().ok_or("pattern.arity")?)?;
        }
        if values.next().is_some() {
            return Err("pattern.arity".into());
        }
        Ok(())
    }

    // Evaluate arguments in source order. Slots reflect declaration order, so
    // skipped parameters can evaluate their defaults in the callee's frame.
    fn arguments(
        &mut self,
        target: &Plan<'_>,
        args: &[(usize, TypedExpr)],
    ) -> Result<Vec<Option<Value>>> {
        let mut values = Vec::with_capacity(target.slots.len());
        values.resize_with(target.result_slot, || None);
        let direct = target.receiver.is_none() && target.first_slot.is_none();
        self.fill_arguments(&mut values, args, direct)?;
        Ok(values)
    }

    fn fill_arguments(
        &mut self,
        values: &mut [Option<Value>],
        args: &[(usize, TypedExpr)],
        direct: bool,
    ) -> Result<()> {
        for (index, expr) in args {
            let slot = values.get_mut(*index).ok_or("call.arity")?;
            let value = match expr.kind {
                Node::Load(index) if direct => {
                    let parent = self.budget.line;
                    self.budget.line = expr.line.unwrap_or(parent);
                    self.budget.expression_step()?;
                    let value = self.slots[index].as_ref().ok_or("typed.uninitialized")?;
                    self.budget.charge_argument(value)?;
                    self.budget.line = parent;
                    value.clone()
                }
                _ => self.eval_operand(expr)?,
            };
            if slot.replace(value).is_some() {
                return Err("call.duplicate_argument".into());
            }
        }
        Ok(())
    }

    fn constructor(&mut self) -> Result<()> {
        self.budget.tick()?;
        if self.budget.depth >= MAX_CALL_DEPTH {
            return Err("limit.calls".into());
        }
        Ok(())
    }

    fn construct(
        &mut self,
        name: &str,
        args: &[(usize, TypedExpr)],
        variant: bool,
        spread: Option<&TypedExpr>,
    ) -> Result<Value> {
        let script = self.plan.script;
        let params = if variant {
            &script.variants.get(name).ok_or("type.expected_variant")?.1
        } else {
            script.records.get(name).ok_or("type.expected_record")?
        };
        let mut values = vec![None; params.len()];
        if let Some(base) = spread {
            let Value::Record(_, fields) = self.eval(base)? else {
                return Err("type.expected_record".into());
            };
            // Only keep the fields being copied. An overridden field must
            // not force a page copy if a later argument updates its list.
            for (field, v) in fields {
                let i = params
                    .iter()
                    .position(|p| p.name == field)
                    .ok_or("name.unknown_field")?;
                if !args.iter().any(|(slot, _)| *slot == i) {
                    values[i] = Some(v);
                }
            }
        }
        self.fill_arguments(&mut values, args, false)?;
        self.constructor()?;
        if values.iter().any(Option::is_none) {
            let defaults = self.plan.constructors.get(name).ok_or("call.arity")?;
            values.resize_with(defaults.slots.len(), || None);
            let mut local = Frame {
                plan: self.plan,
                graph: self.graph,
                layout: &defaults.slots,
                slots: values,
                locals: vec![],
                scoped: false,
                budget: self.budget,
                changes: vec![],
            };
            for i in 0..params.len() {
                let value = match local.slots[i].take() {
                    Some(value) => value,
                    None => local.eval(defaults.values.get(&i).ok_or("call.arity")?)?,
                };
                local.store(i, value)?;
            }
            values = local.slots;
        } else {
            for (p, value) in params.iter().zip(&values) {
                script.ensure(&p.ty, value.as_ref().ok_or("call.arity")?)?;
            }
        }
        let mut fields = Vec::with_capacity(params.len());
        for (param, value) in params.iter().zip(values) {
            let value = value.ok_or("call.arity")?;
            fields.push((param.name.clone(), value));
        }
        Ok(if variant {
            Value::Variant(name.into(), fields.into_iter().map(|(_, v)| v).collect())
        } else {
            Value::Record(name.into(), fields)
        })
    }

    fn condition(&mut self, expr: &TypedExpr) -> Result<bool> {
        truth(&self.eval(expr)?)
    }

    fn arithmetic(&mut self, a: &TypedExpr, op: &str, b: &TypedExpr) -> Result<Value> {
        match (self.eval(a)?, self.eval(b)?) {
            (Value::Int(left), Value::Int(right)) => eval::numeric(left, op, right),
            (Value::Str(mut left), Value::Str(right)) if op == "+" => {
                eval::append(&mut left, &right)?;
                Ok(Value::Str(left))
            }
            _ => Err("type.arithmetic".into()),
        }
    }

    fn cast_term(&mut self, term: &CastTerm) -> Result<Value> {
        for _ in &term.subtract {
            self.budget.tick()?;
        }
        let mut value = self.eval(&term.head)?;
        for right in &term.subtract {
            value = eval::numeric(eval::as_int(value)?, "-", eval::as_int(self.eval(right)?)?)?;
            self.budget.charge(&value)?;
        }
        Ok(value)
    }

    // Arguments, guards and receiver updates are expressions even when they
    // start a new source line. Only restore the caller's line on success.
    fn eval_operand(&mut self, expr: &TypedExpr) -> Result<Value> {
        let Some(line) = expr.line else {
            return self.eval(expr);
        };
        let parent = self.budget.line;
        self.budget.line = line;
        let value = self.eval(expr)?;
        self.budget.line = parent;
        Ok(value)
    }

    fn initialize(&mut self, slot: usize, expr: &TypedExpr) -> Result<Option<Exit>> {
        let value = if expr.is_initializer() {
            match self.initializer(expr)? {
                ControlFlow::Break(exit) => return Ok(Some(exit)),
                ControlFlow::Continue(value) => value.unwrap_or(Value::Unit),
            }
        } else {
            self.eval(expr)?
        };
        self.bind_local(slot, value)?;
        Ok(None)
    }

    // A nested value loop can return from the enclosing function. Forward that
    // exit through every enclosing initializer without evaluating its tail.
    fn initializer(&mut self, expr: &TypedExpr) -> Result<ControlFlow<Exit, Option<Value>>> {
        if let Node::Statements(body) = &expr.kind {
            // A statement can transfer control without producing a value.
            // An explicit () instead yields Some(Unit) and is collected.
            return self.scoped(|s| {
                Ok(match s.block(body)? {
                    Some(exit) => ControlFlow::Break(exit),
                    None => ControlFlow::Continue(None),
                })
            });
        }
        if let Node::Sequence(prefix, last) = &expr.kind {
            return self.scoped(|s| match s.block(prefix)? {
                Some(exit) => Ok(ControlFlow::Break(exit)),
                None => s.initializer(last),
            });
        }
        let header = expr.line.ok_or("typed.initializer")?;
        self.budget.line = header;
        self.budget.tick()?;
        match &expr.kind {
            Node::Select(subject, arms) => {
                self.select(subject, arms, |s, branch| s.initializer(branch))
            }
            // A statement if has initializer branches. An inline if has
            // expression operands and pays for a read of the selected value.
            Node::If(test, yes, no) if yes.is_initializer() => {
                let branch = if self.condition(test)? { yes } else { no };
                self.initializer(branch)
            }
            Node::While(spec) => match self.while_body(spec)? {
                Some(Exit::Break(value)) => Ok(ControlFlow::Continue(value)),
                Some(exit) => Ok(ControlFlow::Break(exit)),
                None => self.initializer(&spec.otherwise),
            },
            Node::Collect(slots, sources, item) => {
                let inputs = sources
                    .iter()
                    .map(|s| self.eval(s))
                    .collect::<Result<Vec<_>>>()?;
                let mut out = vec![];
                for row in self.budget.zip_rows(&inputs)? {
                    match self.scoped(|s| {
                        s.bind(slots, row)?;
                        s.initializer(item)
                    })? {
                        ControlFlow::Continue(Some(value)) => out.push(value),
                        ControlFlow::Continue(None) | ControlFlow::Break(Exit::Continue) => (),
                        ControlFlow::Break(Exit::Break(None)) => break,
                        exit => return Ok(exit),
                    }
                }
                // Only a completed collection creates a new value at the boundary.
                self.budget.line = header;
                let value = Value::List(out.into());
                self.budget.charge(&value)?;
                Ok(ControlFlow::Continue(Some(value)))
            }
            _ => self
                .eval(expr)
                .map(|value| ControlFlow::Continue(Some(value))),
        }
    }

    fn eval(&mut self, expr: &TypedExpr) -> Result<Value> {
        self.budget.expression_step()?;
        if let Node::Load(index) = &expr.kind {
            return self.load(*index);
        }
        // The source interpreter charges each + before evaluating the first
        // term. A failed conversion can skip the remaining terms, not this cost.
        if let Node::IntSum(parts) | Node::StrSum(parts) = &expr.kind {
            for _ in 1..parts.len() {
                self.budget.tick()?;
            }
        }
        self.budget.eval_depth += 1;
        let returned = matches!(
            expr.kind,
            Node::Call(..) | Node::Method(..) | Node::ValueMethod(..)
        );
        let value = self.node(&expr.kind);
        self.budget.eval_depth -= 1;
        let value = value?;
        if returned {
            self.budget.charge_return(&value)?;
        } else if matches!(expr.kind, Node::Get(..)) {
            self.budget.charge_lookup(&value)?;
        } else if matches!(
            expr.kind,
            Node::Index(..)
                | Node::LocalIndex(..)
                | Node::If(..)
                | Node::Field(..)
                | Node::ContractField(..)
        ) {
            self.budget.charge_read(&value)?;
        } else {
            self.budget.charge(&value)?;
        }
        Ok(value)
    }

    fn node(&mut self, node: &Node) -> Result<Value> {
        match node {
            Node::Spread(name, base, args) => self.construct(name, args, false, Some(base)),
            Node::Tuple(items) => items
                .iter()
                .map(|item| self.eval(item))
                .collect::<Result<Vec<_>>>()
                .map(Value::Tuple),
            Node::FoldLines(path, seed, step) | Node::FoldBytes(path, seed, step) => {
                use crate::script::stream::Input;
                let input = if matches!(node, Node::FoldBytes(..)) {
                    Input::Chunks
                } else {
                    Input::Lines
                };
                let target = self.target(step)?;
                let path = self.eval(path)?;
                let seed = self.eval(seed)?;
                let graph = self.graph;
                self.budget
                    .fold_file(input, path, seed, step, |vm, state, line| {
                        target.execute(graph, vec![Some(state), Some(line)], vm, None)
                    })
            }
            Node::Runtime(name, args) => {
                let args = args
                    .iter()
                    .map(|arg| Ok((None, self.eval(arg)?)))
                    .collect::<Result<_>>()?;
                self.budget.runtime(name, args)
            }
            Node::StrSum(parts) => eval::str_sum(parts.iter().map(|part| self.cast_term(part))),
            Node::Text(parts) => self.interpolate(parts),
            Node::Push(slot, arg) => {
                self.budget.expression_step()?;
                let item = self.eval(arg)?;
                let list = self.slots[*slot].as_mut().ok_or("typed.uninitialized")?;
                self.budget
                    .push_item(list, item, self.layout[*slot].declared.as_deref())
            }
            Node::ListMethod(slot, method, args) => {
                self.budget.expression_step()?;
                let source = self.load(*slot)?;
                self.budget.charge_materialized(&source)?;
                let Value::List(list) = source else {
                    return Err("type.expected_list".into());
                };
                let args = args
                    .iter()
                    .map(|arg| Ok((None, self.eval(arg)?)))
                    .collect::<Result<_>>()?;
                let mut list: Vec<_> = list.into();
                let result = self.budget.list_method(&mut list, method, args)?;
                self.store(*slot, Value::List(list.into()))?;
                Ok(result)
            }
            Node::Sequence(..)
            | Node::Collect(..)
            | Node::Statements(..)
            | Node::While(..)
            | Node::Select(..) => {
                unreachable!("block expressions are handled by initializer")
            }
            Node::Constant(value) => Ok(value.clone()),
            Node::Load(_) => unreachable!("loads are budgeted before cloning"),
            Node::List(items) => items
                .iter()
                .map(|item| self.eval(item))
                .collect::<Result<_>>()
                .map(Value::List),
            Node::Range(first, end, inclusive) => {
                let start = eval::as_int(self.eval(first)?)?;
                let stop = end
                    .as_ref()
                    .map(|e| eval::as_int(self.eval(e)?))
                    .transpose()?;
                Ok(Value::Range(start, stop, *inclusive))
            }
            Node::Call(name, args) => {
                let target = self.target(name)?;
                let values = self.arguments(target, args)?;
                target.execute(self.graph, values, self.budget, None)
            }
            Node::Method(slot, name, args) => {
                let target = self.target(name)?;
                self.budget.expression_step()?;
                let mut owner = self.load(*slot)?;
                let values = self.arguments(target, args)?;
                let result = target.execute(self.graph, values, self.budget, Some(&mut owner))?;
                if name.ends_with('!') {
                    self.store(*slot, owner)?;
                }
                Ok(result)
            }
            Node::ValueMethod(base, name, args) => {
                let target = self.target(name)?;
                let mut owner = self.eval(base)?;
                let values = self.arguments(target, args)?;
                target.execute(self.graph, values, self.budget, Some(&mut owner))
            }
            Node::Wrap(success, inner) => {
                let v = self.eval(inner)?;
                self.constructor()?;
                Ok(Value::Variant(
                    if *success { "Ok" } else { "Err" }.into(),
                    vec![v],
                ))
            }
            Node::Variant(name, args) => self.construct(name, args, true, None),
            Node::Bytes(op, input) => {
                let input = self.eval(input)?;
                self.budget.byte_operation(*op, input)
            }
            Node::FromJson(name, raw) => {
                let raw = self.eval(raw)?;
                self.budget.decode_json(name, raw)
            }
            Node::ToJson(value) => {
                let input = self.eval(value)?;
                // A heterogeneous host input must never silently use the
                // built-in encoder for an override outside the linked plan.
                if matches!(&input, Value::Record(key, _) if self.plan.script.custom_to_json(key)) {
                    return Err("type.generic_mismatch".into());
                }
                self.budget.encode_json(&input)
            }
            Node::Split(text, sep) => {
                eval::split_text(vec![(None, self.eval(text)?), (None, self.eval(sep)?)])
            }
            Node::ParseInt(raw) => eval::int_sum(std::iter::once(self.eval(raw))),
            Node::IntSum(parts) => eval::int_sum(parts.iter().map(|part| self.cast_term(part))),
            Node::Contains(a, b, negate) => {
                let key = self.eval(a)?;
                if let Node::Load(slot) = &b.kind {
                    if let Some(Value::Dict(entries)) = &self.slots[*slot] {
                        self.budget.expression_step()?;
                        return Ok(Value::Bool(
                            self.budget.dict_contains(entries, &key, *negate)?,
                        ));
                    }
                }
                let right = self.eval(b)?;
                Ok(Value::Bool(
                    self.budget.compare_values(&key, "in", &right)? != *negate,
                ))
            }
            Node::LocalGet(slot, index) => {
                self.budget.expression_step()?;
                let key = self.eval(index)?;
                let Some(Value::Dict(entries)) = &self.slots[*slot] else {
                    return Err("typed.uninitialized".into());
                };
                Ok(option_value(self.budget.dict_get(entries, &key)?))
            }
            Node::Get(base, key) => Ok(match eval::lookup(&self.eval(base)?, &self.eval(key)?)? {
                Some(v) => Value::Variant("Some".into(), vec![v]),
                None => Value::Variant("None".into(), vec![]),
            }),
            Node::DictFor(slots, sources, key, value) => {
                let inputs = sources
                    .iter()
                    .map(|s| self.eval(s))
                    .collect::<Result<Vec<_>>>()?;
                let mut entries = Fields::new();
                let mut indices = std::collections::BTreeMap::<String, usize>::new();
                for row in self.budget.zip_rows(&inputs)? {
                    self.budget.tick()?;
                    let (k, value) = self.scoped(|s| {
                        s.bind(slots, row)?;
                        let Value::Str(k) = s.eval(key)? else {
                            return Err("type.expected_str".into());
                        };
                        Ok((k, s.eval(value)?))
                    })?;
                    if let Some(&i) = indices.get(&k) {
                        entries[i].1 = value;
                    } else {
                        indices.insert(k.clone(), entries.len());
                        entries.push((k, value));
                    }
                }
                Ok(Value::Dict(crate::script::Entries::indexed(
                    entries, indices,
                )))
            }
            Node::Each(name, source) | Node::TryEach(name, source) => {
                let target = self.target(name)?;
                let Value::List(items) = self.eval(source)? else {
                    return Err("type.expected_list".into());
                };
                if items.len() > 65_536 {
                    return Err("limit.collection".into());
                }
                let attempt = matches!(node, Node::TryEach(..));
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    self.budget.tick()?;
                    let result = target.execute(self.graph, vec![Some(item)], self.budget, None)?;
                    if attempt {
                        match result {
                            Value::Variant(tag, fields) if tag == "Ok" && fields.len() == 1 => {
                                out.extend(fields)
                            }
                            err @ Value::Variant(_, _) => return Ok(err),
                            _ => return Err("type.expected_result".into()),
                        }
                    } else {
                        out.push(result);
                    }
                }
                let values = Value::List(out.into());
                Ok(if attempt {
                    eval::success(values)
                } else {
                    values
                })
            }
            Node::Record(name, args) => self.construct(name, args, false, None),
            Node::Present(inner) => {
                let v = self.eval(inner)?;
                self.constructor()?;
                Ok(option_value(Some(v)))
            }
            Node::Absent => {
                self.constructor()?;
                Ok(option_value(None))
            }
            Node::ContractField(base, name) => {
                if let Node::Load(slot) = base.kind {
                    self.budget.expression_step()?;
                    let Some(Value::Record(_, fields)) = &self.slots[slot] else {
                        return Err("type.expected_record".into());
                    };
                    return fields
                        .iter()
                        .find(|(k, _)| k == name)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| format!("name.unknown_field {name}"));
                }
                let Value::Record(_, fields) = self.eval(base)? else {
                    return Err("type.expected_record".into());
                };
                fields
                    .into_iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v)
                    .ok_or_else(|| format!("name.unknown_field {name}"))
            }
            Node::Field(base, index) => {
                if let Node::Load(slot) = base.kind {
                    self.budget.expression_step()?;
                    let Some(Value::Record(_, fields)) = &self.slots[slot] else {
                        return Err("type.expected_record".into());
                    };
                    return fields
                        .get(*index)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| "name.unknown_field".into());
                }
                let Value::Record(_, fields) = self.eval(base)? else {
                    return Err("type.expected_record".into());
                };
                fields
                    .into_iter()
                    .nth(*index)
                    .map(|(_, v)| v)
                    .ok_or_else(|| "name.unknown_field".into())
            }
            Node::Sort(source) => {
                let value = self.eval(source)?;
                self.budget.charge_materialized(&value)?;
                let Value::List(items) = value else {
                    return Err("type.sort".into());
                };
                self.budget.list_method(&mut items.into(), "sort", vec![])
            }
            Node::LocalIndex(slot, index) => {
                self.budget.expression_step()?;
                let key = self.eval(index)?;
                let list = self.slots[*slot].as_ref().ok_or("typed.uninitialized")?;
                self.budget.index_value(list, &key)
            }
            Node::Index(source, index) => {
                let list = self.eval(source)?;
                let key = self.eval(index)?;
                self.budget.index_value(&list, &key)
            }
            Node::Negate(v) => eval::numeric(0, "-", eval::as_int(self.eval(v)?)?),
            Node::Not(v) => Ok(Value::Bool(!self.condition(v)?)),
            Node::Add(a, b) => self.arithmetic(a, "+", b),
            Node::Subtract(a, b) => self.arithmetic(a, "-", b),
            Node::Multiply(a, b) => self.arithmetic(a, "*", b),
            Node::Divide(a, b) => self.arithmetic(a, "//", b),
            Node::Remainder(a, b) => self.arithmetic(a, "%", b),
            Node::Logic(Logic::And, a, b) => {
                Ok(Value::Bool(self.condition(a)? && self.condition(b)?))
            }
            Node::Logic(Logic::Or, a, b) => {
                Ok(Value::Bool(self.condition(a)? || self.condition(b)?))
            }
            Node::Rule(name, arg, negate) => {
                let value = self.eval(arg)?;
                Ok(Value::Bool(
                    self.plan.script.rule_matches(name, &value)? ^ negate,
                ))
            }
            Node::Compare(first, rest) => {
                let mut left = self.eval(first)?;
                for (op, other) in rest {
                    let right = self.eval(other)?;
                    if !self.budget.compare_values(&left, op.spelling(), &right)? {
                        return Ok(Value::Bool(false));
                    }
                    left = right;
                }
                Ok(Value::Bool(true))
            }
            Node::If(test, yes, no) => {
                let branch = if self.condition(test)? { yes } else { no };
                self.eval(branch)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::{Bool, Int, List, Str};

    const CUP: &str = include_str!("../../../../../examples/quasimodo/tournament.qwain");

    fn ints(items: &[i64]) -> Value {
        List(items.iter().copied().map(Int).collect())
    }

    fn same(script: &Script, name: &str, args: Vec<Value>) -> Result<Value> {
        let expected = script.call(name, args.clone());
        let actual = script.call_typed(name, args);
        assert_eq!(actual, expected, "{name}");
        actual
    }

    #[test]
    fn a_guard_or_receiver_update_points_to_its_own_line() {
        let script = Script::parse(
            r#"type Pair:
    left: int
    right: int
fn Pair.change!(n: int) -> int:
    return n
        left: n
        # A comment need not count as an update.
        right: 1 // n
fn update(n: int) -> int:
    var pair = Pair(1, 2)
    return pair.change!(n)
fn choose(n: int) -> int:
    let result: int
        match Some(n):
            Some(.x) if 1 // x > 0 => 10
            _ => 20
    return result
"#,
        )
        .unwrap();
        for (f, line, expected) in [("update", 8, 1), ("choose", 15, 10)] {
            assert_eq!(
                same(&script, f, vec![Int(0)]).unwrap_err(),
                format!("{line} runtime.division_by_zero")
            );
            assert_eq!(same(&script, f, vec![Int(1)]).unwrap(), Int(expected));
        }
    }

    #[test]
    fn both_engines_agree_at_every_memory_charge_in_a_small_program() {
        let script = Script::parse(
            r#"import std.text.join
import std.stats.count
type Bag:
    items: List[int]
    label: str = "old"
fn copy(bag: Bag) -> Bag:
    return Bag(..bag, label: "new")
fn probe() -> int:
    let parts = split("aa,bb,cc", ",") else return -1
    let label = join(parts, "-")
    let xs = [3, 5, 7]
    let bag = copy(Bag(xs.sort()))
    var rows = [bag.items, xs]
    let before = rows
    rows[0][1] = 9
    let result: Result[List[int], str] = Ok(rows[0])
    let row = result else return -1
    let first = row.get(0) else return -1
    var total = 0
    for i, x in 0.., row:
        total = total + i + x
    return total + count(parts) + first + before[0][1]
"#,
        )
        .unwrap();
        let plan = script.typed("probe").unwrap();

        // Pay exactly one more charge on each pass. This covers nested
        // components and call boundaries without allocating a large input.
        let mut available = 0;
        let mut operations = std::collections::BTreeSet::new();
        for _ in 0..512 {
            let mut source = Vm::new(&script, &[], None);
            let mut typed = Vm::new(&script, &[], None);
            source.bytes_left = available;
            typed.bytes_left = available;
            let a = source.call("probe", vec![], None);
            let b = plan.execute(vec![], &mut typed, None);
            assert_eq!(a, b, "budget {available}");
            assert_eq!(
                source.memory_failure, typed.memory_failure,
                "budget {available}"
            );
            assert_eq!(
                (source.bytes_left, source.steps),
                (typed.bytes_left, typed.steps),
                "budget {available}"
            );
            assert_eq!(source.bytes_left, 0, "budget {available}");
            let Some(failure) = source.memory_failure else {
                assert_eq!(a.unwrap(), Int(33));
                for op in [
                    "read",
                    "value",
                    "return",
                    "iterate",
                    "detach",
                    "materialize",
                ] {
                    assert!(operations.contains(op), "{op}");
                }
                return;
            };
            assert_eq!(a.unwrap_err(), "limit.memory");
            assert!(failure.requested_bytes > 0);
            operations.insert(failure.operation);
            available += failure.requested_bytes as usize;
        }
        panic!("probe never finished");
    }

    #[test]
    fn building_lists_and_reading_local_values_share_a_linear_budget() {
        let script = Script::parse(
            "type Data:\n\tvalues: List[int]\n\tseed: int\n\
             fn sample(n: int) -> int:\n\
             \tvar xs: List[int] = []\n\
             \tfor i in 0..n:\n\
             \t\txs.push!(i + 1)\n\
             \tlet data = Data(values: xs, seed: 1)\n\
             \tvar total = 0\n\
             \tfor i in 0..n:\n\
             \t\ttotal = total + xs[i] + data.seed\n\
             \treturn total",
        )
        .unwrap();
        let plan = script.typed("sample").unwrap();
        let mut tree = Vm::new(&script, &[], None);
        let mut typed = Vm::new(&script, &[], None);
        tree.bytes_left = 2 * 1024 * 1024;
        typed.bytes_left = tree.bytes_left;
        let expected = Int(501500);
        assert_eq!(
            tree.call("sample", vec![(None, Int(1000))], None).unwrap(),
            expected
        );
        assert_eq!(
            plan.execute(vec![Some(Int(1000))], &mut typed, None)
                .unwrap(),
            expected
        );
        assert_eq!(
            (typed.steps, typed.bytes_left),
            (tree.steps, tree.bytes_left)
        );
    }

    #[test]
    fn pushing_checks_narrow_elements_and_preserves_copies() {
        let script = Script::parse(
            "type Bit = int in 0..=1\n\
             type Bits = List[Bit]\n\
             fn extend(x: int) -> List[int]:\n\
             \tvar xs: Bits = [1]\n\
             \tlet before = xs\n\
             \txs.push!(x)\n\
             \treturn before",
        )
        .unwrap();
        assert_eq!(same(&script, "extend", vec![Int(0)]).unwrap(), ints(&[1]));
        assert!(same(&script, "extend", vec![Int(2)])
            .unwrap_err()
            .contains("type.expected Bits"));
    }

    #[test]
    fn casts_share_grouping_lazy_errors_and_resource_cost() {
        let script = Script::parse(
            "fn join(n: int) -> str:\n\
             \treturn 9 - n - 2 + 7 - 3 + (1 + 2) -> str\n\
             fn parse(raw: str) -> int:\n\
             \tlet n = raw + 5 - 2 + 8 - 1 -> int else -1\n\
             \treturn n\n\
             fn lazy(raw: str) -> int:\n\
             \tlet n = raw + 1 - (10 // 0) -> int else -1\n\
             \treturn n",
        )
        .unwrap();
        for (name, arg, expected) in [
            ("join", Int(1), Str("643".into())),
            ("parse", Str("2".into()), Int(12)),
            ("lazy", Str("bad".into()), Int(-1)),
        ] {
            let plan = script.typed(name).unwrap();
            let mut tree = Vm::new(&script, &[], None);
            let mut typed = Vm::new(&script, &[], None);
            assert_eq!(
                tree.call(name, vec![(None, arg.clone())], None).unwrap(),
                expected
            );
            assert_eq!(
                plan.execute(vec![Some(arg)], &mut typed, None).unwrap(),
                expected
            );
            assert_eq!(
                (typed.steps, typed.bytes_left),
                (tree.steps, tree.bytes_left),
                "{name}"
            );
        }
    }

    #[test]
    fn count_and_templates_consume_the_same_budget_in_both_interpreters() {
        let script = Script::parse(
            "import std.stats.count\n\
             fn describe(xs: List[int]) -> str:\n\
             \tlet n = count(xs)\n\
             \treturn \"size {n} of {n}!\"\n\
             fn cast(xs: List[int]) -> str:\n\
             \treturn \"size \" + count(xs) + \"!\" -> str",
        )
        .unwrap();
        for name in ["describe", "cast"] {
            let plan = script.typed(name).unwrap();
            assert_eq!(plan.callees().next().unwrap().name(), "count");
            for xs in [ints(&[]), ints(&[7, 9, 9])] {
                let mut tree = Vm::new(&script, &[], None);
                let mut typed = Vm::new(&script, &[], None);
                let result = tree.call(name, vec![(None, xs.clone())], None).unwrap();
                assert_eq!(
                    plan.execute(vec![Some(xs)], &mut typed, None).unwrap(),
                    result
                );
                assert_eq!(
                    (typed.steps, typed.bytes_left),
                    (tree.steps, tree.bytes_left),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn tournament_examples_use_the_typed_body_and_the_same_contracts() {
        let script = Script::parse(CUP).unwrap();
        let examples = script.test().unwrap();
        for (name, count) in [("median", 2), ("medal", 3), ("leads", 4), ("fits", 5)] {
            let plan = script.typed(name).unwrap();
            let mut tested = 0;
            for case in examples.iter().filter(|case| case.function == name) {
                let result = plan.call(case.inputs.clone()).unwrap();
                assert_eq!(result, case.actual, "line {}", case.line);
                assert_eq!(result, case.expected);
                tested += 1;
            }
            assert_eq!(tested, count);
        }
        assert_eq!(
            same(&script, "medal", vec![Int(2)]).unwrap(),
            Str("серебро".into())
        );
        for (marks, error) in [
            (&[21, 100, -1][..], "type.expected Ballot"),
            (&[21, 101, 2][..], "type.expected Ballot"),
            (&[21, 10][..], "contract.failed median"),
            (&[21][..], "bounds.index"),
        ] {
            assert!(same(&script, "median", vec![ints(marks)])
                .unwrap_err()
                .contains(error));
        }
    }

    #[test]
    fn league_links_forward_calls_and_returns_structures() {
        let source = include_str!("../../../../../examples/league.qw");
        let s = Script::parse(source).unwrap();
        let examples = s.test_typed("summarize").unwrap();
        assert_eq!(examples.len(), 4);
        assert!(examples.iter().all(|row| row.passed()));
        let Value::Record(name, fields) = &examples[2].actual else {
            panic!()
        };
        assert_eq!(name, "Summary");
        assert_eq!(
            fields,
            &[("qualified".into(), Int(2)), ("best".into(), Int(83))]
        );
    }

    #[test]
    fn insertion_point_zips_an_open_range_with_a_board_and_breaks_ties() {
        let s = Script::parse(CUP).unwrap();
        let standing = |team: &str, total: i64, peak: i64| {
            Value::Record(
                "Standing".into(),
                vec![
                    ("team".into(), Str(team.into())),
                    ("total".into(), Int(total)),
                    ("peak".into(), Int(peak)),
                ],
            )
        };
        let board = List(
            vec![
                standing("Стриж", 187, 94),
                standing("Маяк", 183, 94),
                standing("Волна", 183, 92),
            ]
            .into(),
        );
        let position =
            |board, total, peak| same(&s, "insertion_point", vec![board, Int(total), Int(peak)]);
        for (total, peak, expected) in [
            (188, 95, 0),
            (183, 95, 1),
            (183, 94, 2),
            (183, 92, 3),
            (179, 100, 3),
        ] {
            assert_eq!(position(board.clone(), total, peak).unwrap(), Int(expected));
        }
        assert_eq!(position(List(vec![].into()), 97, 88).unwrap(), Int(0));
        let invalid = List(vec![standing("Парус", 184, 101)].into());
        assert!(position(invalid, 180, 90)
            .unwrap_err()
            .contains("type.expected Board"));
        assert!(position(board, 180, 101)
            .unwrap_err()
            .contains("type.expected Score"));
    }

    #[test]
    fn tally_maps_median_then_unpacks_and_reorders_fields() {
        let s = Script::parse(CUP).unwrap();
        let tally = |card: Vec<Value>| same(&s, "tally", vec![List(card.into())]);
        let valid = vec![ints(&[0, 1, 0]), ints(&[30, 40, 35]), ints(&[95, 90, 93])];
        let expected = Value::Record(
            "Tally".into(),
            vec![("total".into(), Int(128)), ("peak".into(), Int(93))],
        );
        assert_eq!(tally(valid).unwrap(), expected);
        assert!(tally(vec![ints(&[4, 8, 1]); 2])
            .unwrap_err()
            .contains("pattern.arity"));
        assert!(tally(vec![ints(&[4, 8]); 3])
            .unwrap_err()
            .contains("contract.failed median"));
        assert!(tally(vec![ints(&[101, 82, 61]); 3])
            .unwrap_err()
            .contains("type.expected Card"));
    }

    #[test]
    fn each_rebinds_defaults_and_constructs_new_records_for_every_element() {
        let s = Script::parse(
            "type Entry:\n\
             \tn: int\n\
             \tnext: int\n\
             fn pairs(values: List[int]) -> List[Entry]:\n\
             \treturn each pair in values\n\
             fn pair(n: int, next: int = n + 1) -> Entry:\n\
             \treturn Entry(.next, .n)",
        )
        .unwrap();
        let entry = |n| {
            Value::Record(
                "Entry".into(),
                vec![("n".into(), Int(n)), ("next".into(), Int(n + 1))],
            )
        };
        assert_eq!(
            same(&s, "pairs", vec![ints(&[2, 8])]).unwrap(),
            List(vec![entry(2), entry(8)].into())
        );
        assert_eq!(
            same(&s, "pairs", vec![ints(&[])]).unwrap(),
            List(vec![].into())
        );
        assert_eq!(
            same(&s, "pairs", vec![ints(&[1, i64::MAX])]).unwrap_err(),
            "6 runtime.overflow"
        );
    }

    #[test]
    fn nested_loops_walk_a_snapshot_and_can_return_from_the_inner_body() {
        let s = Script::parse(
            "fn positive(grid: List[List[int]]) -> int:\n\
             \tvar rows = grid\n\
             \tfor row in rows:\n\
             \t\trows = [[1]]\n\
             \t\tfor mark in row:\n\
             \t\t\tif mark > 0:\n\
             \t\t\t\treturn mark\n\
             \treturn 0",
        )
        .unwrap();
        let grid = List(vec![ints(&[]), ints(&[-5, 0]), ints(&[-1, 73]), ints(&[82])].into());
        assert_eq!(same(&s, "positive", vec![grid]).unwrap(), Int(73));
        assert_eq!(
            same(&s, "positive", vec![List(vec![].into())]).unwrap(),
            Int(0)
        );
    }

    #[test]
    fn nested_calls_evaluate_argument_expressions_in_source_order_and_defaults_in_callee() {
        let s = Script::parse(
            "fn outer(n: int) -> int:\n\
             \treturn combine(c: n + 4, a: n + 1)\n\
             fn combine(a: int, b: int = a + 1, c: int = b) -> int where result > 0:\n\
             \treturn a * 100 + b * 10 + c\n\
             fn order(xs: List[int]) -> int:\n\
             \treturn combine(c: xs[0], a: 1 // 0)\n\
             fn parent(n: int) -> int:\n\
             \treturn outer(n) // 0",
        )
        .unwrap();
        assert_eq!(same(&s, "outer", vec![Int(2)]).unwrap(), Int(346));
        assert_eq!(
            same(&s, "outer", vec![Int(-4)]).unwrap_err(),
            "3 contract.failed combine"
        );
        assert_eq!(
            same(&s, "order", vec![ints(&[])]).unwrap_err(),
            "6 bounds.index"
        );
        assert_eq!(
            same(&s, "parent", vec![Int(2)]).unwrap_err(),
            "8 runtime.division_by_zero"
        );
    }

    #[test]
    fn record_arguments_bind_in_declaration_order_and_validate_even_unused_fields() {
        let s = Script::parse(
            "type Place = int in 1..=3\n\
             type Row:\n\
             \tplace: Place\n\
             \ttotal: int\n\
             fn rank(place: int) -> int:\n\
             \tlet r = Row(total: 54, .place)\n\
             \treturn r.total + r.place\n\
             fn points(place: int) -> int:\n\
             \treturn Row(total: 54, .place).total",
        )
        .unwrap();
        assert_eq!(same(&s, "rank", vec![Int(2)]).unwrap(), Int(56));
        assert_eq!(
            same(&s, "points", vec![Int(4)]).unwrap_err(),
            "9 type.expected Place"
        );
    }

    #[test]
    fn loops_stop_at_shortest_source_and_keep_integer_boundaries() {
        let s = Script::parse(
            "fn checksum(xs: List[int], last: int) -> int:\n\
             \tvar result_sum = 0\n\
             \tfor i, x in 1..=last, xs:\n\
             \t\tlet contribution = i * x\n\
             \t\tresult_sum = result_sum + contribution\n\
             \treturn result_sum\n\
             fn upper(n: int) -> int:\n\
             \tfor i in 0..n:\n\
             \t\treturn i\n\
             \treturn -1\n\
             fn offset(xs: List[int], start: int) -> int:\n\
             \tfor i, x in start.., xs:\n\
             \t\treturn i\n\
             \treturn -1",
        )
        .unwrap();
        for (n, expected) in [(0, 0), (1, 3), (2, 13), (3, 34), (i64::MAX, 34)] {
            let args = vec![ints(&[3, 5, 7]), Int(n)];
            assert_eq!(same(&s, "checksum", args).unwrap(), Int(expected));
        }
        assert_eq!(same(&s, "upper", vec![Int(0)]).unwrap(), Int(-1));
        assert_eq!(same(&s, "upper", vec![Int(1)]).unwrap(), Int(0));
        assert!(same(&s, "upper", vec![Int(65_537)])
            .unwrap_err()
            .contains("limit.collection"));
        assert_eq!(
            same(&s, "offset", vec![ints(&[1]), Int(i64::MAX)]).unwrap(),
            Int(i64::MAX)
        );
        assert!(same(&s, "offset", vec![ints(&[1, 2]), Int(i64::MAX)])
            .unwrap_err()
            .contains("range.integer"));
    }

    #[test]
    fn a_nested_call_cannot_reset_resource_limits() {
        let s = Script::parse(
            "fn outer(x: int) -> int:\n\treturn inc(x)\n\
             fn inc(x: int) -> int:\n\treturn x + 1",
        )
        .unwrap();
        let plan = s.typed("outer").unwrap();
        for error in ["limit.calls", "limit.steps", "limit.memory"] {
            let mut budget = Vm::new(&s, &[], None);
            match error {
                "limit.calls" => budget.depth = 47,
                "limit.steps" => budget.steps = 5,
                _ => budget.bytes_left = std::mem::size_of::<Value>(),
            }
            let depth = budget.depth;
            assert_eq!(
                plan.execute(vec![Some(Int(1))], &mut budget, None)
                    .unwrap_err(),
                error
            );
            assert_eq!((budget.depth, budget.eval_depth), (depth, 0));
        }
        assert_eq!(plan.call(vec![Int(1)]).unwrap(), Int(2));
    }

    #[test]
    fn assignments_and_shadowed_names_survive_nested_branches() {
        let script = Script::parse(
            "import std.stats.count\n\
             fn rank(xs: List[int], base: int = 3) -> int:\n\
             \tif count(xs) == 0:\n\
             \t\treturn base\n\
             \tlet ordered = xs.sort()\n\
             \tvar score = base\n\
             \tif ordered[0] > score:\n\
             \t\tlet base = ordered[0]\n\
             \t\tscore = base\n\
             \telse:\n\
             \t\tscore = -1\n\
             \treturn score + base",
        )
        .unwrap();
        let plan = script.typed("rank").unwrap();
        for (items, expected) in [(&[][..], 3), (&[7, 5][..], 8), (&[-2, 9][..], 2)] {
            let args = vec![ints(items)];
            assert_eq!(plan.call(args.clone()).unwrap(), Int(expected));
            assert_eq!(script.call("rank", args).unwrap(), Int(expected));
        }
    }

    #[test]
    fn indexing_and_arithmetic_are_lazy_in_unselected_paths() {
        let script = Script::parse(
            "fn head(xs: List[int], n: int) -> bool:\n\
             \treturn n == 0 or (n > 0 and 1 < n < xs[0])\n\
             fn select(x: int) -> int:\n\
             \treturn if x == 0: 42 else: 8 // x",
        )
        .unwrap();
        for (n, expected) in [(0, true), (-1, false), (1, false)] {
            assert_eq!(
                same(&script, "head", vec![ints(&[]), Int(n)]).unwrap(),
                Bool(expected)
            );
        }
        assert!(same(&script, "head", vec![ints(&[]), Int(2)])
            .unwrap_err()
            .contains("bounds.index"));
        assert_eq!(same(&script, "select", vec![Int(0)]).unwrap(), Int(42));
    }

    #[test]
    fn defaults_local_writes_return_ranges_and_result_contracts_are_checked() {
        let script = Script::parse(
            "type Score = int in 0..=100\n\
             fn add(x: Score, y: int = x + 1) -> Score where result > x:\n\
             \tvar next: Score = x\n\
             \tnext = y\n\
             \treturn next + 1",
        )
        .unwrap();
        assert_eq!(same(&script, "add", vec![Int(5)]).unwrap(), Int(7));
        for (args, reason) in [
            (vec![], "call.arity"),
            (vec![Int(1), Int(2), Int(3)], "call.arity"),
            (vec![Int(101)], "type.expected Score"),
            (vec![Int(0), Int(-1)], "type.expected Score"),
            (vec![Int(99)], "type.expected Score"),
            (vec![Int(2), Int(1)], "contract.failed add"),
        ] {
            assert!(same(&script, "add", args).unwrap_err().contains(reason));
        }
    }

    #[test]
    fn arithmetic_has_checked_boundaries_and_euclidean_remainders() {
        let script = Script::parse(
            "fn scale(n: int) -> int:\n\treturn -n * 2 - 1\n\
             fn quotient(x: int, y: int) -> int:\n\treturn x // y\n\
             fn residue(x: int, y: int) -> int:\n\treturn x % y",
        )
        .unwrap();
        assert_eq!(same(&script, "scale", vec![Int(3)]).unwrap(), Int(-7));
        for n in [i64::MAX, i64::MIN] {
            assert!(same(&script, "scale", vec![Int(n)])
                .unwrap_err()
                .contains("runtime.overflow"));
        }
        assert_eq!(
            same(&script, "quotient", vec![Int(-7), Int(3)]).unwrap(),
            Int(-3)
        );
        assert_eq!(
            same(&script, "residue", vec![Int(-7), Int(3)]).unwrap(),
            Int(2)
        );
        assert_eq!(
            same(&script, "residue", vec![Int(i64::MIN), Int(-1)]).unwrap(),
            Int(0)
        );
        assert!(same(&script, "quotient", vec![Int(1), Int(0)])
            .unwrap_err()
            .contains("runtime.division_by_zero"));
    }

    #[test]
    fn match_evaluates_only_the_chosen_value_and_reports_its_source_line() {
        let script = Script::parse(
            "fn pick(n: int, xs: List[int]) -> int:\n\
             \tlet chosen: int\n\
             \t\tmatch n:\n\
             \t\t\t0 => xs[0]\n\
             \t\t\t1 => 22\n\
             \t\t\telse => n // 0\n\
             \treturn chosen",
        )
        .unwrap();
        let pick = |n| same(&script, "pick", vec![Int(n), ints(&[])]);
        assert_eq!(pick(1).unwrap(), Int(22));
        assert_eq!(pick(0).unwrap_err(), "4 bounds.index");
        assert_eq!(pick(2).unwrap_err(), "6 runtime.division_by_zero");
    }

    #[test]
    fn a_batch_preserves_order_and_evaluates_defaults_for_each_input() {
        let script = Script::parse(CUP).unwrap();
        let fits = script.typed("fits").unwrap();
        let inputs = [vec![Int(3), Int(2)], vec![Int(3), Int(2), Int(4)]];
        let batch = inputs.iter().cycle().take(1024).cloned().collect();
        let answers = fits.call_predicate_batch(batch).unwrap();
        assert_eq!(answers.len(), 1024);
        for (i, answer) in answers.into_iter().enumerate() {
            assert_eq!(answer, i % 2 == 1);
        }
        assert!(fits.call_predicate_batch(vec![]).unwrap().is_empty());
        assert_eq!(
            fits.call_predicate_batch(vec![vec![]; 1025]).unwrap_err(),
            "limit.batch"
        );
        assert_eq!(
            script
                .typed("medal")
                .unwrap()
                .call_predicate_batch(vec![])
                .unwrap_err(),
            "typed.predicate_result"
        );
    }

    #[test]
    fn a_batch_error_identifies_the_first_invalid_input_without_leaking_state() {
        let script =
            Script::parse("fn first(xs: List[int]) -> bool:\n\treturn xs[0] == 1").unwrap();
        let first = script.typed("first").unwrap();
        let inputs = vec![vec![ints(&[1])], vec![ints(&[])], vec![]];
        assert_eq!(
            first.call_predicate_batch(inputs).unwrap_err(),
            "batch.input 2 2 bounds.index"
        );
        assert_eq!(
            first.call_predicate_batch(vec![vec![ints(&[2])]]).unwrap(),
            vec![false]
        );
    }

    #[test]
    fn sorting_does_not_change_the_source_and_calls_keep_the_vm_limits() {
        let script = Script::parse(
            "fn ordered(xs: List[int]) -> bool:\n\
             \treturn xs.sort() == [1, 2] and xs[0] == 2\n\
             fn join_text(x: str, y: str) -> str:\n\
             \treturn if x < y: x + y else: y + x",
        )
        .unwrap();
        assert_eq!(
            same(&script, "ordered", vec![ints(&[2, 1])]).unwrap(),
            Bool(true)
        );
        assert_eq!(
            same(&script, "join_text", vec![Str("Б".into()), Str("А".into())]).unwrap(),
            Str("АБ".into())
        );
        assert_eq!(
            same(&script, "ordered", vec![List(vec![Int(0); 65_537].into())]).unwrap_err(),
            "limit.collection"
        );
        let long = Str("x".repeat(1 << 20));
        assert!(same(&script, "join_text", vec![long, Str("z".into())])
            .unwrap_err()
            .contains("limit.text"));
    }
}
