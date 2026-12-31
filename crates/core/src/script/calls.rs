//! Function frames, contracts, host calls and isolated executable examples.
use super::*;
use execute::{truth, Flow};
use std::io::Read;

/// The checker, typed lowering and runtime must agree on both the capability
/// and the exact payload. A byte payload never changes how a path is checked.
pub(super) struct RuntimeMethod {
    pub name: &'static str,
    pub effect: &'static str,
    pub params: &'static [&'static str],
    pub output: &'static str,
}

pub(super) fn signature(name: &str) -> Option<&'static RuntimeMethod> {
    const fn method(
        name: &'static str,
        effect: &'static str,
        params: &'static [&'static str],
        output: &'static str,
    ) -> RuntimeMethod {
        RuntimeMethod {
            name,
            effect,
            params,
            output,
        }
    }
    const METHODS: &[RuntimeMethod] = &[
        method(
            "runtime.files.read_text",
            "files.read",
            &["str"],
            "Result[str, str]",
        ),
        method(
            "runtime.files.read_lines",
            "files.read",
            &["str"],
            "Result[List[str], str]",
        ),
        method(
            "runtime.files.read_bytes",
            "files.read",
            &["str"],
            "Result[Bytes, str]",
        ),
        method(
            "runtime.files.create",
            "files.create",
            &["str", "str"],
            "Result[Unit, str]",
        ),
        method(
            "runtime.files.create_bytes",
            "files.create",
            &["str", "Bytes"],
            "Result[Unit, str]",
        ),
        method(
            "runtime.files.save",
            "files.save",
            &["str", "str"],
            "Result[Unit, str]",
        ),
        method(
            "runtime.files.save_bytes",
            "files.save",
            &["str", "Bytes"],
            "Result[Unit, str]",
        ),
        // Like runtime.args, this reads VM state in main without a host grant.
        method("runtime.channel.remaining", "", &[], "int"),
        method(
            "runtime.channel.receive",
            "channel.read",
            &[],
            "Result[Bytes, str]",
        ),
        method(
            "runtime.channel.send",
            "channel.write",
            &["Bytes"],
            "Result[Unit, str]",
        ),
        method(
            "runtime.crypto.verify_ml_dsa_65",
            "crypto.verify",
            &["Bytes", "Bytes"],
            "Result[bool, str]",
        ),
        method(
            "runtime.out.write",
            "console.write",
            &["str"],
            "Result[Unit, str]",
        ),
    ];
    METHODS.iter().find(|spec| spec.name == name)
}

/// Values established by an example before invoking the function under test.
#[derive(PartialEq, Eq)]
pub(super) struct Expectation {
    inputs: Vec<Value>,
    receiver: Option<Value>,
    expected: Value,
    expected_receiver: Option<Value>,
}

impl Expectation {
    pub(super) fn matches(&self, row: &ExampleResult) -> bool {
        self.inputs == row.inputs
            && self.receiver == row.receiver
            && self.expected == row.expected
            && self.expected_receiver == row.expected_receiver
    }
}

impl<'a> Vm<'a> {
    pub(super) fn new(
        program: &'a Script,
        args: &'a [String],
        mut host: Option<&'a mut dyn FileHost>,
    ) -> Self {
        let profile = host
            .as_mut()
            .and_then(|h| h.memory_profile())
            .map(|_| Box::new(profile::Collector::new(program)));
        Self {
            program,
            args,
            host,
            streams: stream::Budget::default(),
            usage: Usage::default(),
            memory_failure: None,
            profile,
            output: String::new(),
            pending_save: None,
            in_main: false,
            main_return_line: None,
            trace: None,
            dependencies: None,
            call_observer: None,
            rejected: None,
            guards: BTreeMap::new(),
            steps: stream::VM_STEPS,
            bytes_left: stream::VM_BYTES,
            depth: 0,
            eval_depth: 0,
            line: 1,
            standard_call: None,
        }
    }

    pub(super) fn invoke_pure(
        &mut self,
        root: &Script,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Value> {
        for value in &args {
            self.charge(value)?;
        }
        self.call(name, args.into_iter().map(|v| (None, v)).collect(), None)
            .map_err(|e| format!("{} {e}", self.location(root)))
    }

    #[inline]
    pub(super) fn tick(&mut self) -> Result<()> {
        self.spend_steps(1, "execution")
    }

    #[inline]
    pub(super) fn spend_steps(&mut self, n: usize, operation: &'static str) -> Result<()> {
        let Some(left) = self.steps.checked_sub(n) else {
            self.usage.step_failure.get_or_insert(StepFailure {
                scope: "main",
                operation,
                line: self.line,
                input_line: None,
                requested_steps: n,
                remaining_steps: self.steps,
            });
            return Err("limit.steps".into());
        };
        self.steps = left;
        Ok(())
    }

    pub(super) fn location(&self, root: &Script) -> String {
        let line = match self.standard_call {
            Some((module, caller)) if self.memory_failure.is_some() => {
                format!("{caller} {module}:{}", self.line)
            }
            _ => self.line.to_string(),
        };
        if self.program.module_name() == root.module_name() {
            line
        } else {
            format!("{}:{line}", self.program.module_name())
        }
    }

    // An override on T can turn a local into a Result. Use the same
    // lexical analysis as the concrete typed call, never a sample of the
    // mapped values. An empty list still has the same propagation mode.
    fn bind_guards(&mut self, f: &Function, input: Option<&Value>, env: &mut Env) -> Result<()> {
        let Some(defaults) = self.program.generic_guards.get(&f.line) else {
            return Ok(());
        };
        let Some(Value::Record(name, _)) = input else {
            return Ok(());
        };
        if !self.program.custom_to_json(name) {
            return Ok(());
        }
        let id = self
            .program
            .records
            .keys()
            .position(|k| k == name)
            .ok_or("typed.unknown_record")?;
        let key = (self.program.module_name(), f.line, id);
        let sites = match self.guards.entry(key) {
            std::collections::btree_map::Entry::Occupied(e) => Arc::clone(e.get()),
            std::collections::btree_map::Entry::Vacant(e) => {
                let mut sites = defaults.clone();
                typed::check_body(self.program, f, &mut sites, Some(id))?;
                Arc::clone(e.insert(Arc::new(sites)))
            }
        };
        env.bound_guards = Some(sites);
        Ok(())
    }

    pub(super) fn returns_result(&self, name: &str, env: &Env) -> bool {
        let owner = self.program.owner(name);
        owner.functions.get(name).is_some_and(|f| {
            let result = owner.resolve_alias(&f.result);
            result.starts_with("Result[")
                || (result == "T"
                    && match env
                        .bound_guards
                        .as_ref()
                        .and_then(|sites| sites.get(&self.line))
                    {
                        Some(mode) => *mode == check::EachMode::Propagate,
                        None => self.program.generic_result_sites.contains(&self.line),
                    })
        })
    }

    pub(super) fn runtime(&mut self, name: &str, args: Args) -> Result<Value> {
        if !self.in_main || self.depth != 1 || self.host.is_none() {
            return Err("effect.runtime_scope".into());
        }
        let main = self.program.functions.get("main").ok_or("name.no_main")?;
        if name != "runtime.args" {
            let method = signature(name).ok_or_else(|| format!("effect.denied {name}"))?;
            if !method.effect.is_empty() && !main.effects.iter().any(|e| e == method.effect) {
                return Err(format!("effect.denied {}", method.effect));
            }
            if args.len() != method.params.len() {
                return Err("call.arity".into());
            }
            for ((_, value), &ty) in args.iter().zip(method.params) {
                if !matches!(
                    (ty, value),
                    ("str", Value::Str(_)) | ("Bytes", Value::Bytes(_))
                ) {
                    return Err(format!("type.expected {ty}"));
                }
            }
        }
        match (name, args.as_slice()) {
            ("runtime.channel.remaining", []) => Ok(Value::Int(self.frames_left() as i64)),
            ("runtime.channel.receive", []) => self.receive_frame(),
            ("runtime.channel.send", [(None, Value::Bytes(data))]) => {
                self.send_frame(data.as_slice())
            }
            (
                "runtime.crypto.verify_ml_dsa_65",
                [(None, Value::Bytes(data)), (None, Value::Bytes(sig))],
            ) => self.verify_frame(data.as_slice(), sig.as_slice()),
            ("runtime.args", []) => Ok(Value::List(
                self.args.iter().cloned().map(Value::Str).collect(),
            )),
            (
                "runtime.files.read_lines" | "runtime.files.read_text" | "runtime.files.read_bytes",
                [(None, Value::Str(path))],
            ) => {
                let binary = name == "runtime.files.read_bytes";
                let host = self.host.as_mut().ok_or("effect.files.read")?;
                let opened = if binary {
                    host.open_bytes(path)
                } else {
                    host.open(path)
                };
                let input = match opened {
                    Ok(input) => input,
                    Err(message) => return Ok(stream::io_error(&message)),
                };
                // Check the byte cap before decoding. The lookahead byte can be
                // the first byte of a valid multibyte character.
                let limit = if binary {
                    eval::MAX_ITEMS
                } else {
                    eval::MAX_TEXT
                };
                let mut bytes = Vec::new();
                if let Err(e) = input.take((limit + 1) as u64).read_to_end(&mut bytes) {
                    return Ok(stream::io_error(&e.to_string()));
                }
                if bytes.len() > limit {
                    return Err("limit.input".into());
                }
                if binary {
                    let bytes = Bytes::new(bytes)?;
                    self.host
                        .as_mut()
                        .ok_or("effect.files.read")?
                        .observed_bytes(path, bytes.as_slice());
                    return Ok(eval::success(Value::Bytes(bytes)));
                }
                let text = match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(e) => {
                        let number = e.as_bytes()[..e.utf8_error().valid_up_to()]
                            .iter()
                            .filter(|&&b| b == b'\n')
                            .count()
                            + 1;
                        return Ok(stream::io_error(&format!("line {number} io.invalid_utf8")));
                    }
                };
                if name == "runtime.files.read_text" {
                    self.host
                        .as_mut()
                        .ok_or("effect.files.read")?
                        .observed_text(path, &text);
                    return Ok(eval::success(Value::Str(text)));
                }
                if text.lines().count() > eval::MAX_ITEMS {
                    return Err("limit.input".into());
                }
                let rows = text.lines().map(|s| Value::Str(s.into())).collect();
                Ok(Value::Variant("Ok".into(), vec![Value::List(rows)]))
            }
            (
                "runtime.files.save" | "runtime.files.save_bytes",
                [(None, Value::Str(path)), (None, data)],
            ) => {
                if self.pending_save.is_some() {
                    return Err("limit.save".into());
                }
                let len = match data {
                    Value::Str(s) => s.len(),
                    Value::Bytes(b) => b.as_slice().len(),
                    _ => return Err("call.arity".into()),
                };
                self.streams.reserve_output(len)?;
                let host = self.host.as_mut().ok_or("effect.files.save")?;
                if let Err(message) = host.check_save(path) {
                    return Ok(stream::io_error(&message));
                }
                self.take_bytes(path.len() + len, Charge::Materialize, || "save")?;
                let payload = match data {
                    Value::Str(s) => PendingSave::Text(s.clone()),
                    Value::Bytes(b) => PendingSave::Binary(b.clone()),
                    _ => return Err("call.arity".into()),
                };
                self.pending_save = Some((path.clone(), payload));
                Ok(eval::success(Value::Unit))
            }
            (
                "runtime.files.create" | "runtime.files.create_bytes",
                [(None, Value::Str(name)), (None, data)],
            ) => {
                let host = self.host.as_mut().ok_or("effect.files.create")?;
                let created = match data {
                    Value::Str(s) => {
                        self.streams.reserve_output(s.len())?;
                        host.create(name, s)
                    }
                    Value::Bytes(b) => {
                        self.streams.reserve_output(b.as_slice().len())?;
                        host.create_bytes(name, b.as_slice())
                    }
                    _ => return Err("call.arity".into()),
                };
                match created {
                    Ok(()) => Ok(eval::success(Value::Unit)),
                    Err(e) => Ok(stream::io_error(&e)),
                }
            }
            ("runtime.out.write", [(None, Value::Str(text))]) => {
                if self.output.len() + text.len() > 1_048_576 {
                    return Err("limit.output".into());
                }
                self.output.push_str(text);
                Ok(Value::Variant("Ok".into(), vec![Value::Unit]))
            }
            _ => Err("call.arity".into()),
        }
    }

    fn bind(
        &mut self,
        params: &[Param],
        args: Args,
        env: &mut Env,
        function: Option<&str>,
    ) -> Result<Fields> {
        // A complete positional call already has the required order. Keep
        // the general binder for constructors, named arguments and defaults.
        if function.is_some() && args.len() == params.len() && args.iter().all(|(k, _)| k.is_none())
        {
            for (p, (_, v)) in params.iter().zip(args) {
                self.bind_input(env, p, v)?;
            }
            return Ok(vec![]);
        }
        let mut slots = vec![None; params.len()];
        for (i, (key, val)) in args.into_iter().enumerate() {
            let index = match key {
                Some(key) => params
                    .iter()
                    .position(|p| p.name == key)
                    .ok_or_else(|| format!("call.unknown_argument {key}"))?,
                None => i,
            };
            let slot = slots.get_mut(index).ok_or("call.arity")?;
            if slot.replace(val).is_some() {
                return Err("call.duplicate_argument".into());
            }
        }
        let mut fields = Vec::new();
        for (i, (p, value)) in params.iter().zip(slots).enumerate() {
            let v = match value {
                Some(v) => v,
                None => {
                    if let Some(g) = self.graph() {
                        g.begin(false);
                    }
                    if let Some(name) = function {
                        self.record_use(name, Some(i));
                    }
                    let default = self.eval(p.default.as_ref().ok_or("call.arity")?, env)?;
                    if let Some(g) = self.graph() {
                        env.origins.insert(p.name.clone(), g.current());
                        g.end(true);
                    }
                    default
                }
            };
            if function.is_some() {
                self.bind_input(env, p, v)?;
            } else {
                self.program.ensure(&p.ty, &v)?;
                env.vars.insert(p.name.clone(), v.clone());
                fields.push((p.name.clone(), v));
            }
        }
        Ok(fields)
    }

    fn bind_input(&mut self, env: &mut Env, p: &Param, v: Value) -> Result<()> {
        self.program.ensure(&p.ty, &v)?;
        if self.depth == 1 && self.graph().is_some() {
            // A later default can read this parameter while binding.
            self.trace_input(&p.name, &v, env);
        }
        self.usage.list_bindings += u64::from(matches!(v, Value::List(_)));
        env.vars.insert(p.name.clone(), v);
        Ok(())
    }

    fn record_use(&mut self, name: &str, parameter: Option<usize>) {
        if let Some(deps) = &mut self.dependencies {
            if !deps.record(self.program.module_name(), name, parameter) {
                self.dependencies = None;
            }
        }
    }

    pub(super) fn call(
        &mut self,
        name: &str,
        args: Args,
        receiver: Option<&mut Value>,
    ) -> Result<Value> {
        self.tick()?;
        if self.depth >= MAX_CALL_DEPTH {
            return Err("limit.calls".into());
        }
        let mut env = Env::default();
        if matches!(name, "Ok" | "Err" | "Some" | "None") {
            if args.len() != usize::from(name != "None")
                || args.iter().any(|(key, _)| key.is_some())
            {
                return Err("call.arity".into());
            }
            return Ok(Value::Variant(
                name.into(),
                args.into_iter().map(|(_, v)| v).collect(),
            ));
        }
        if let Some(params) = self.program.records.get(name) {
            // Defaults can use earlier fields. Seed their environment with
            // explicit inputs and capture the complete map only after binding.
            let traced = self
                .graph()
                .is_some_and(|g| g.record_args(params, &args, &mut env));
            let fields = self.bind(params, args, &mut env, None)?;
            if traced {
                if let Some(g) = self.graph() {
                    g.replace(why::graph::Origin::record(env.origins));
                }
            }
            return Ok(Value::Record(name.into(), fields));
        }
        if let Some((_, params)) = self.program.variants.get(name) {
            let fields = self.bind(params, args, &mut env, None)?;
            return Ok(Value::Variant(
                name.into(),
                fields.into_iter().map(|(_, v)| v).collect(),
            ));
        }
        let caller = self.program;
        self.program = caller.owner(name);
        self.record_use(name, None);
        let f = self
            .program
            .functions
            .get(name)
            .ok_or_else(|| format!("name.unknown_function {name}"))?;
        let line = self.line;
        let caller_standard = self.standard_call;
        self.standard_call = f.standard.map(|module| (module, line));
        let outer = self.in_main;
        self.in_main = name == "main" && self.depth == 0 && self.host.is_some();
        self.line = f.line;
        self.depth += 1;
        if let Some(trace) = &mut self.trace {
            trace.enter(f);
        }
        if let Some(g) = self.graph() {
            g.enter(f, line, &args, receiver.is_some(), &mut env);
        }
        if f.aggregate {
            let mut values = args.into_iter();
            let Some((None, Value::List(items))) = values.next() else {
                return Err("type.aggregate_input".into());
            };
            if values.next().is_some() {
                return Err("call.arity".into());
            }
            let p = &f.params[0];
            self.program.check_aggregate(f, &items)?;
            if f.generic_item {
                self.bind_guards(f, items.first(), &mut env)?;
            }
            if let Some(item) = items.first() {
                self.charge(item)?;
            }
            if let Some(graph) = self.graph() {
                let input = env.origins.get(&p.name).cloned().unwrap_or_default();
                if f.empty_none {
                    graph.add_control(input.sources.clone());
                }
                env.origins.insert("first".into(), input);
            }
            if let Some(first) = aggregate_first(&items, f.empty_none) {
                env.vars.insert("first".into(), first);
            }
            env.aggregate = Some((p.name.clone(), items));
        } else {
            if f.generic_item {
                self.bind_guards(f, args.first().map(|(_, v)| v), &mut env)?;
            }
            self.bind(&f.params, args, &mut env, Some(name))?;
            self.program.check_items(f, env.vars.values())?;
        }
        if let Some(obj) = receiver.as_deref() {
            let owner = name.split_once('.').ok_or("call.receiver")?.0;
            self.program.ensure(owner, obj)?;
            env.vars.insert("self".into(), obj.clone());
        } else if name.contains('.') {
            return Err("call.receiver".into());
        }
        if self.depth == 1 && self.graph().is_some() {
            self.trace_receiver(&mut env);
        }
        if let Some(observer) = &mut self.call_observer {
            observer.observe(self.program.module_name(), f, &env);
        }
        self.check_contracts(f, &mut env, true)?;
        let (value, changes) = if f.empty_none && !env.vars.contains_key("first") {
            let none = option_value(None);
            self.observe(|| WhyAction::Return, &none, None);
            self.returned();
            (none, vec![])
        } else {
            // Contracts resolve names in the signature. A body local can
            // have the same spelling as a type used by a contract.
            let flow = if f.contracts.is_empty() {
                self.block(&f.body, &mut env)?
            } else {
                self.nested(&f.body, &mut env, false)?
            };
            let Flow::Return(value, changes) = flow else {
                return Err(format!("return.missing {name}"));
            };
            (
                if f.empty_none {
                    option_value(Some(value))
                } else {
                    value
                },
                changes,
            )
        };
        let returned_line = self.line;
        self.program.ensure(&f.result, &value)?;
        if !f.contracts.is_empty() {
            if f.aggregate {
                env.vars.remove("first");
                env.origins.remove("first");
            }
            env.vars.insert("result".into(), value.clone());
        }
        if let Some(obj) = receiver {
            if !changes.is_empty()
                && (!name.ends_with('!') || matches!(&value,Value::Variant(tag,_) if tag=="Err"))
            {
                return Err("edit.invalid_return".into());
            }
            let mut after = obj.clone();
            self.patch_fields(&mut after, changes)?;
            env.vars.insert("before".into(), obj.clone());
            env.vars.insert("after".into(), after.clone());
            self.contracts(f, &mut env)?;
            if self.graph().is_some() && name.ends_with('!') {
                self.line = returned_line;
                self.trace_commit(obj, &after);
            }
            *obj = after;
        } else {
            if !changes.is_empty() {
                return Err("edit.no_receiver".into());
            }
            self.contracts(f, &mut env)?;
        }
        if let Some(g) = self.graph() {
            g.leave();
        }
        if let Some(trace) = &mut self.trace {
            trace.leave();
        }
        self.program = caller;
        self.standard_call = caller_standard;
        self.in_main = outer;
        self.depth -= 1;
        self.line = line;
        Ok(value)
    }

    fn contracts(&mut self, f: &Function, env: &mut Env) -> Result<()> {
        // Postconditions validate a result that has already been computed.
        // Keep their execution, errors and resource charges, but don't spend
        // the dependency graph's event budget re-evaluating the same helpers.
        if !f.contracts.is_empty() && self.graph().is_some() {
            let recorder = self.trace.take();
            let checked = self.check_contracts(f, env, false);
            self.trace = recorder;
            return checked;
        }
        self.check_contracts(f, env, false)
    }

    fn check_contracts(&mut self, f: &Function, env: &mut Env, entry: bool) -> Result<()> {
        for (index, test) in f.contracts.iter().enumerate() {
            if self.program.entry_rule(f, test) != entry {
                continue;
            }
            self.line = f.line;
            if !truth(&self.eval(test, env)?)? {
                if !entry {
                    self.reject_result(index, env.vars.get("result"));
                }
                return Err(format!("contract.failed {}", f.name));
            }
        }
        Ok(())
    }

    // Do not attribute a nested failure or an entry check to the caller's result.
    pub(super) fn reject_result(&mut self, index: usize, value: Option<&Value>) {
        if self.depth == 1 {
            self.rejected = match value {
                Some(Value::Int(n)) => Some((index, (*n).into())),
                Some(Value::Bool(b)) => Some((index, (*b).into())),
                _ => None,
            };
        }
    }

    pub(super) fn patch_fields(&self, target: &mut Value, changes: Fields) -> Result<()> {
        let Value::Record(ty, fields) = target else {
            return Err("type.expected_record".into());
        };
        let ty = ty.clone();
        for (key, value) in changes {
            let (_, v) = fields
                .iter_mut()
                .find(|(k, _)| k == &key)
                .ok_or_else(|| format!("name.unknown_field {key}"))?;
            *v = value;
        }
        self.program.ensure(&ty, target)
    }

    pub(super) fn example_inputs(&mut self, ex: &Example, env: &mut Env) -> Result<Vec<Value>> {
        // In the input column, () denotes an empty argument list even
        // though evaluating the same expression as a return value gives Unit.
        let mut input = &ex.args;
        while let Expr::Group(e) = input {
            input = e;
        }
        Ok(match self.eval(&ex.args, env)? {
            Value::Unit if matches!(input, Expr::Tuple(items) if items.is_empty()) => vec![],
            Value::Tuple(args) => args,
            v => vec![v],
        })
    }

    pub(super) fn expectation(&mut self, ex: &Example) -> Result<Expectation> {
        let mut env = Env::default();
        let receiver = ex
            .receiver
            .as_ref()
            .map(|e| self.eval(e, &mut env))
            .transpose()?;
        let mut expected_receiver = receiver.clone();
        let inputs = self.example_inputs(ex, &mut env)?;
        let expected = self.eval(&ex.expected, &mut env)?;
        if let Some(before) = &mut expected_receiver {
            let fields = self.eval_fields(&ex.changes, &mut env)?;
            self.patch_fields(before, fields)?;
        }
        Ok(Expectation {
            inputs,
            receiver,
            expected,
            expected_receiver,
        })
    }

    pub(super) fn example(&mut self, f: &Function, ex: &Example) -> Result<ExampleResult> {
        // Setup and expected values are requirements, not part of the call's graph.
        let trace = self.trace.take();
        let observer = self.call_observer.take();
        let Expectation {
            inputs,
            mut receiver,
            expected,
            expected_receiver,
        } = self.expectation(ex).inspect_err(|_| {
            // A call used to construct an argument or expectation can
            // fail before the function under test is ever entered.
            self.rejected = None;
        })?;
        let before = receiver.clone();
        let args = inputs.iter().cloned().map(|v| (None, v)).collect();
        self.trace = trace;
        self.call_observer = observer;
        let actual = self.call(&f.name, args, receiver.as_mut())?;
        Ok(ExampleResult {
            line: ex.line,
            function: f.name.clone(),
            inputs,
            receiver: before,
            expected,
            actual,
            expected_receiver,
            actual_receiver: receiver,
        })
    }
}
