//! Link each reachable definition once. All edges stay inside this snapshot.
use super::{
    located, Arg, BTreeMap, Expr, Lower, Node, Plan, Result, Script, Type, TypedExpr, TypedFunction,
};
use crate::script::{Param, MAX_CALL_DEPTH};

#[cfg(test)]
mod tests;

pub(super) fn compile<'a>(script: &'a Script, root: &str) -> Result<TypedFunction<'a>> {
    compile_bound(script, root, None)
}

// Resolve every entry before handing control to the host. A helper can be
// reachable from several roots without becoming a selectable entry itself.
pub(super) fn compile_roots<'a>(
    script: &'a Script,
    names: &[&str],
) -> Result<BTreeMap<&'a str, TypedFunction<'a>>> {
    if names.is_empty() {
        return Err("typed.no_functions".into());
    }
    let mut linker = Linker::default();
    let mut entries = BTreeMap::new();
    for &name in names {
        // Unlike the main program linker, never admit an entry point with
        // host capabilities. Dispatch has no method receiver either.
        let f = script.local_function(name)?;
        if name.contains('.') {
            return Err(format!("{} typed.signature {name}", f.line));
        }
        let index = linker.function(script.owner(name), name, None, 0)?;
        if entries.insert(f.name.as_str(), index).is_some() {
            return Err(format!("typed.duplicate_function {name}"));
        }
    }
    let graph: std::sync::Arc<[_]> = linker.plans.into();
    Ok(entries
        .into_iter()
        .map(|(name, index)| {
            (
                name,
                TypedFunction {
                    graph: graph.clone(),
                    index,
                },
            )
        })
        .collect())
}

pub(super) fn compile_bound<'a>(
    script: &'a Script,
    root: &str,
    record: Option<&str>,
) -> Result<TypedFunction<'a>> {
    let mut linker = Linker::default();
    let index = linker.function(script.owner(root), root, record, 0)?;
    Ok(TypedFunction {
        graph: linker.plans.into(),
        index,
    })
}

// An override can return any declared type. Bind T at the call site so a
// subsequent method call uses that type. Keep source names for diagnostics
// and default arguments, even if a caller needs more than one plan.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Target {
    name: String,
    record: Option<String>,
}

impl Target {
    pub(super) fn new(name: &str, record: Option<&str>) -> Self {
        Self {
            name: name.into(),
            record: record.map(str::to_owned),
        }
    }

    fn label(&self) -> String {
        match &self.record {
            Some(record) => format!("{}[{record}]", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Default)]
struct Linker<'a> {
    indices: BTreeMap<(&'a str, &'a str, Option<usize>), usize>,
    plans: Vec<Plan<'a>>,
}

impl<'a> Linker<'a> {
    fn function(
        &mut self,
        script: &'a Script,
        name: &str,
        record: Option<&str>,
        depth: usize,
    ) -> Result<usize> {
        let function = if name == "main" && depth == 0 {
            script.functions.get(name).ok_or("name.no_main")?
        } else {
            script.local_function(name)?
        };
        let binding = record
            .map(|r| {
                script
                    .records
                    .keys()
                    .position(|k| k == r)
                    .ok_or("typed.unknown_record")
            })
            .transpose()?;
        let key = (script.module_name(), function.name.as_str(), binding);
        if let Some(&index) = self.indices.get(&key) {
            return Ok(index);
        }
        if depth >= MAX_CALL_DEPTH {
            return Err(format!("{} limit.calls", function.line));
        }
        // Check the whole body before linking. Register the plan before visiting
        // its dependencies so even mutually recursive edges have a target.
        let (plan, callees) = Lower::function(script, function, None, binding.map(Type::Record))
            .map_err(|error| located(function.line, error))?;
        let index = self.plans.len();
        self.indices.insert(key, index);
        self.plans.push(plan);
        let mut height = 1;
        for callee in callees {
            let owner = script.owner(&callee.name);
            let child = self
                .function(owner, &callee.name, callee.record.as_deref(), depth + 1)
                .map_err(|error| {
                    if owner.module_name() != script.module_name() {
                        format!("{}:{error}", owner.module_name())
                    } else {
                        error
                    }
                })?;
            // A zero height marks an edge to an active ancestor. Its actual
            // depth is checked on each call by the VM, like every other edge.
            let child_height = self.plans[child].call_depth;
            if depth + 1 + child_height > MAX_CALL_DEPTH {
                return Err(format!("{} limit.calls", function.line));
            }
            height = height.max(1 + child_height);
            self.plans[index].callees.insert(callee.label(), child);
        }
        self.plans[index].call_depth = height;
        Ok(index)
    }
}

impl Type {
    // Take a hint from the first occurrence of T. The caller still checks the
    // complete result, including every other occurrence, against the context.
    fn item_hint(&self, expected: &Type) -> Option<Type> {
        match (self, expected) {
            (Type::Parameter, t) => Some(t.clone()),
            (Type::List(inner), t) => inner.item_hint(&t.element().ok()?),
            (Type::Option(a), Type::Option(b)) | (Type::Dict(a), Type::Dict(b)) => a.item_hint(b),
            (Type::Result(a, b), Type::Result(x, y)) => a.item_hint(x).or_else(|| b.item_hint(y)),
            (Type::Tuple(a), Type::Tuple(b)) => a.iter().zip(b).find_map(|(a, b)| a.item_hint(b)),
            _ => None,
        }
    }
}

impl Lower<'_> {
    fn generic_dependency(&mut self, name: &str, item: &Type) -> Result<String> {
        let record = if let Type::Record(id) = item {
            let key = self
                .script
                .records
                .keys()
                .nth(*id)
                .ok_or("typed.unknown_record")?;
            self.script
                .owner(name)
                .custom_to_json(key)
                .then_some(key.as_str())
        } else {
            None
        };
        let target = Target::new(name, record);
        let label = target.label();
        self.targets.insert(target);
        // Generic calls supply every parameter.
        self.dependencies.entry(name.to_owned()).or_default();
        Ok(label)
    }

    fn check_constraint(&self, item: &Type, constraint: Option<&str>) -> Result<()> {
        let Some(key) = constraint else { return Ok(()) };
        match item {
            Type::Parameter if self.constraint == Some(key) => Ok(()),
            Type::Record(i) => self.script.require_contract(
                self.script
                    .records
                    .keys()
                    .nth(*i)
                    .ok_or("typed.unknown_record")?,
                key,
            ),
            _ => Err(format!("contract.required @{key}")),
        }
    }

    fn generic_call(
        &mut self,
        name: &str,
        input: &Expr,
        mapped: bool,
        expected: Option<&Type>,
    ) -> Result<(Type, Node)> {
        let function = &self.script.functions[name];
        if !function.aggregate {
            return Err("typed.generic_each".into());
        }
        let shape = |item: &Type| {
            let result = Type::with_item(self.script, &function.result, Some(item))?;
            if mapped {
                result.list()
            } else {
                Ok(result)
            }
        };
        let hint = match expected {
            Some(ty) => shape(&Type::Parameter)?.item_hint(ty),
            None => None,
        };
        let input = match hint {
            Some(item) => {
                let list = item.list()?;
                let ty = if mapped { list.list()? } else { list };
                self.expr_as(input, &ty)?
            }
            None => self.expr(input)?,
        };
        if mapped {
            let input = if matches!(&input.kind, Node::List(items) if items.is_empty())
                && input.ty == Type::IntList
            {
                input.expect(Type::IntMatrix)?
            } else {
                input
            };
            let item = input.ty.read_element()?.read_element()?;
            self.check_constraint(&item, function.constraint.as_deref())?;
            Ok((
                shape(&item)?,
                Node::Each(self.generic_dependency(name, &item)?, Box::new(input)),
            ))
        } else {
            let item = input.ty.read_element()?;
            self.check_constraint(&item, function.constraint.as_deref())?;
            Ok((
                shape(&item)?,
                Node::Call(self.generic_dependency(name, &item)?, vec![(0, input)]),
            ))
        }
    }

    pub(super) fn call(
        &mut self,
        name: &str,
        args: &[Arg],
        expected: Option<&Type>,
    ) -> Result<(Type, Node)> {
        if let Some((owner, fields)) = self.script.variants.get(name) {
            let values = self.arguments(fields, args)?;
            self.require_defaults(name, fields, &values, &[]);
            return Ok((
                Type::Enum(owner.clone()),
                Node::Variant(name.into(), values),
            ));
        }
        if let Some(fields) = self.script.records.get(name) {
            if let [Arg::Spread(base), rest @ ..] = args {
                return self.spread(name, base, rest);
            }
            let values = self.arguments(fields, args)?;
            self.require_defaults(name, fields, &values, &[]);
            return Ok((
                Type::declared(self.script, name)?,
                Node::Record(name.into(), values),
            ));
        }
        let function = self.script.local_function(name)?;
        if function.generic_item && !function.aggregate {
            let mut values = Vec::new();
            for (i, arg) in args.iter().enumerate() {
                let slot = match arg {
                    Arg::Named { key, .. } => function
                        .params
                        .iter()
                        .position(|p| p.name == *key)
                        .ok_or("call.unknown_argument")?,
                    Arg::Pos(_) => i,
                    _ => return Err("call.argument".into()),
                };
                values.push((slot, self.expr(arg.value())?));
            }
            let item = &values.first().ok_or("call.arity")?.1.ty;
            if values.len() != function.params.len() || values.iter().any(|(_, v)| &v.ty != item) {
                return Err("type.generic_mismatch".into());
            }
            self.check_constraint(item, function.constraint.as_deref())?;
            let result = Type::with_item(self.script, &function.result, Some(item))?;
            let target = self.generic_dependency(name, item)?;
            return Ok((result, Node::Call(target, values)));
        }
        if function.generic_item {
            let [Arg::Pos(input)] = args else {
                return Err("call.arity".into());
            };
            return self.generic_call(name, input, false, expected);
        }
        let values = self.arguments(&function.typed_params(), args)?;
        self.dependency(name, &function.params, values.iter().map(|(i, _)| *i));
        Ok((
            Type::declared(self.script, &function.result)?,
            Node::Call(name.into(), values),
        ))
    }

    pub(super) fn each(
        &mut self,
        name: &str,
        source: &Expr,
        expected: Option<&Type>,
    ) -> Result<(Type, Node)> {
        let function = self.script.local_function(name)?;
        if function.generic_item {
            return self.generic_call(name, source, true, expected);
        }
        let params = function.typed_params();
        let Some((first, rest)) = params.split_first() else {
            return Err("call.arity".into());
        };
        if rest.iter().any(|p| p.default.is_none()) {
            return Err("call.arity".into());
        }
        let input = Type::declared(self.script, &first.ty)?.list()?;
        let source = self.expr_as(source, &input)?;
        self.dependency(name, &params, std::iter::once(0));
        let output = Type::declared(self.script, &function.result)?.list()?;
        Ok((output, Node::Each(name.into(), Box::new(source))))
    }

    pub(super) fn arguments(
        &mut self,
        params: &[Param],
        args: &[Arg],
    ) -> Result<Vec<(usize, TypedExpr)>> {
        // Name/arity validation has already run for the whole module. Preserve
        // the evaluation order of supplied arguments, including named ones.
        let mut values = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            let (index, value) = match arg {
                Arg::Pos(e) => (i, e),
                Arg::Named { key, value: e, .. } => {
                    let index = params
                        .iter()
                        .position(|p| p.name == *key)
                        .ok_or("call.unknown_argument")?;
                    (index, e)
                }
                Arg::Spread(_) => return Err("typed.spread".into()),
            };
            let parameter = params.get(index).ok_or("call.arity")?;
            let ty = Type::declared(self.script, &parameter.ty)?;
            let mut expr = self.expr_as(value, &ty).map_err(|e| arg.located(e))?;
            if let Arg::Named { line, .. } = arg {
                expr.line = *line;
            }
            values.push((index, expr));
        }
        Ok(values)
    }

    pub(super) fn require_defaults(
        &mut self,
        name: &str,
        fields: &[Param],
        supplied: &[(usize, TypedExpr)],
        copied: &[Param],
    ) {
        if supplied.len() == fields.len() || copied.len() == fields.len() {
            return;
        }
        for (i, p) in fields.iter().enumerate() {
            if p.default.is_some()
                && !supplied.iter().any(|(slot, _)| *slot == i)
                && !copied.iter().any(|field| field.name == p.name)
            {
                self.pending_fields.insert((name.into(), i));
            }
        }
    }

    // Run after the function body. A default can construct another record,
    // including the same one. Queue each missing field once instead of inlining.
    pub(super) fn field_defaults(&mut self) -> Result<BTreeMap<String, super::FieldDefaults>> {
        let mut plans = BTreeMap::new();
        self.type_parameter = None;
        while let Some((name, index)) = self.pending_fields.pop_first() {
            let plan = plans
                .entry(name.clone())
                .or_insert_with(super::FieldDefaults::default);
            if plan.values.contains_key(&index) {
                continue;
            }
            let fields = self
                .script
                .records
                .get(&name)
                .or_else(|| self.script.variants.get(&name).map(|(_, fields)| fields))
                .ok_or("type.expected_record")?;
            self.slots = std::mem::take(&mut plan.slots);
            if self.slots.is_empty() {
                self.slots = fields
                    .iter()
                    .map(|p| {
                        Ok(super::Slot {
                            name: p.name.clone(),
                            ty: Type::declared(self.script, &p.ty)?,
                            declared: Some(p.ty.clone()),
                            mutable: false,
                        })
                    })
                    .collect::<Result<_>>()?;
            }
            // Only earlier fields are visible, even if a caller has identically named locals.
            self.scopes = vec![fields[..index]
                .iter()
                .enumerate()
                .map(|(i, p)| (p.name.clone(), i))
                .collect()];
            let raw = fields[index].default.as_ref().ok_or("call.arity")?;
            let ty = self.slots[index].ty.clone();
            let value = self.expr_as(raw, &ty)?;
            plan.values.insert(index, value);
            plan.slots = std::mem::take(&mut self.slots);
        }
        Ok(plans)
    }
}
