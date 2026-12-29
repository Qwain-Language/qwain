//! Context-sensitive values, checked error exits and lexical mutation targets.
use super::*;
use crate::script::{Fallback, LocatedExpr};

impl Lower<'_> {
    fn operand(&mut self, value: &LocatedExpr, ty: &Type) -> Result<TypedExpr> {
        let mut expr = self.expr_as(&value.expr, ty)?;
        expr.line = Some(value.line);
        Ok(expr)
    }

    // Both statement and value matches use the same exhaustiveness check.
    // Each tag owns a distinct set of lexical slots for its payload.
    pub(super) fn cases<T>(
        &mut self,
        ty: &Type,
        arms: &[(Pattern, Option<LocatedExpr>, Block)],
        mut lower: impl FnMut(&mut Self, &Block) -> Result<T>,
    ) -> Result<Vec<Arm<T>>> {
        let mut cases = Vec::new();
        for (pat, guard, body) in arms {
            self.scopes.push(BTreeMap::new());
            let pattern = self.pattern(ty, pat)?;
            let guard = guard
                .as_ref()
                .map(|g| self.operand(g, &Type::Bool))
                .transpose()?;
            let body = lower(self, body)?;
            self.scopes.pop();
            cases.push(Arm {
                pattern,
                guard,
                body,
            });
        }
        let guaranteed = cases
            .iter()
            .filter(|a| a.guard.is_none())
            .map(|a| &a.pattern)
            .collect::<Vec<_>>();
        let missing = self.missing(ty, &guaranteed)?;
        if !missing.is_empty() {
            return Err(format!("typed.match_missing {}", missing.join(", ")));
        }
        Ok(cases)
    }

    pub(super) fn expr_as(&mut self, expr: &Expr, ty: &Type) -> Result<TypedExpr> {
        let kind = match (expr, ty) {
            (Expr::Group(inner), _) => return self.expr_as(inner, ty),
            (Expr::Tuple(fields), Type::Tuple(types)) if fields.len() == types.len() => {
                Node::Tuple(
                    fields
                        .iter()
                        .zip(types)
                        .map(|(field, expected)| self.expr_as(field, expected))
                        .collect::<Result<_>>()?,
                )
            }
            (
                Expr::List(items),
                Type::IntList | Type::IntMatrix | Type::RecordList(_) | Type::List(_),
            ) => {
                let element = ty.element()?;
                Node::List(
                    items
                        .iter()
                        .map(|e| self.expr_as(e, &element))
                        .collect::<Result<_>>()?,
                )
            }
            (Expr::Name(_), Type::Option(_)) if self.absent(expr) => Node::Absent,
            (Expr::Call(callee, args), Type::Option(inner)) if matches!(&**callee, Expr::Name(n) if n=="Some") =>
            {
                let [Arg::Pos(v)] = args.as_slice() else {
                    return Err("call.arity".into());
                };
                Node::Present(Box::new(self.expr_as(v, inner)?))
            }
            (Expr::List(items), Type::EmptyList) if items.is_empty() => Node::List(vec![]),
            (Expr::Dict, Type::Dict(_) | Type::EmptyDict) => {
                Node::Constant(Value::Dict(Default::default()))
            }
            (Expr::Call(callee, args), Type::Result(ok, err)) if matches!(&**callee,Expr::Name(n) if n=="Ok" || n=="Err") =>
            {
                let [Arg::Pos(v)] = args.as_slice() else {
                    return Err("call.arity".into());
                };
                let success = matches!(&**callee,Expr::Name(n) if n=="Ok");
                Node::Wrap(
                    success,
                    Box::new(self.expr_as(v, if success { ok } else { err })?),
                )
            }
            (Expr::If(test, yes, no), _) => Node::If(
                self.checked(test, Type::Bool)?,
                Box::new(self.expr_as(yes, ty)?),
                Box::new(self.expr_as(no, ty)?),
            ),
            _ => return self.expr_with(expr, Some(ty))?.expect(ty.clone()),
        };
        Ok(TypedExpr {
            ty: ty.clone(),
            kind,
            line: None,
        })
    }

    pub(super) fn returning(
        &mut self,
        e: &Expr,
        fields: &[(String, LocatedExpr)],
    ) -> Result<Action> {
        let out = self.expr_as(e, &self.result.clone())?;
        if fields.is_empty() {
            return Ok(Action::Return(out));
        }
        let receiver = self.receiver.ok_or("edit.no_receiver")?;
        if !receiver.mutable || matches!(out.kind, Node::Wrap(false, _)) {
            return Err("edit.invalid_return".into());
        }
        let owner = self.slots[receiver.before]
            .declared
            .as_ref()
            .ok_or("typed.receiver")?;
        let params = self
            .script
            .records
            .get(owner)
            .ok_or("type.expected_record")?;
        let mut changes = Vec::new();
        let mut seen = BTreeSet::new();
        for (key, value) in fields {
            if !seen.insert(key) {
                return Err("edit.duplicate_field".into());
            }
            let p = params
                .iter()
                .find(|p| p.name == *key)
                .ok_or_else(|| format!("name.unknown_field {key}"))?;
            let ty = Type::declared(self.script, &p.ty)?;
            changes.push((key.clone(), self.operand(value, &ty)?));
        }
        Ok(Action::Update(out, changes))
    }

    pub(super) fn variable(&self, base: &Expr, mutable: bool) -> Result<usize> {
        let Expr::Name(name) = base else {
            return Err("edit.target".into());
        };
        let slot = self.resolve(name)?;
        if mutable && !self.slots[slot].mutable {
            return Err(format!("edit.immutable {name}"));
        }
        Ok(slot)
    }

    pub(super) fn method(
        &mut self,
        base: &Expr,
        method: &str,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        if method.ends_with('!') {
            self.variable(base, true)?;
        }
        let receiver = self.expr(base)?;
        let ty = match receiver.ty {
            Type::Str => "str",
            Type::Bytes => "Bytes",
            _ => "",
        };
        if let Some(op) = crate::script::ByteOp::method(ty, method) {
            if !args.is_empty() {
                return Err("call.arity".into());
            }
            return Ok((
                Type::declared(self.script, op.output())?,
                Node::Bytes(op, Box::new(receiver)),
            ));
        }
        if let Node::Load(slot) = receiver.kind {
            if receiver.ty.element().is_ok() {
                return self.list_method(slot, method, args);
            }
        }
        self.record_method(receiver, method, args)
    }

    fn record_method(
        &mut self,
        value: TypedExpr,
        method: &str,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        let Type::Record(id) = value.ty else {
            return Err("typed.call".into());
        };
        let owner = self.script.records.keys().nth(id).ok_or("typed.receiver")?;
        let qualified = format!("{owner}.{method}");
        let function = self.script.local_function(&qualified)?;
        let args = self.arguments(&function.params, args)?;
        self.dependency(&qualified, &function.params, args.iter().map(|(i, _)| *i));
        let ty = Type::declared(self.script, &function.result)?;
        let call = match value.kind {
            Node::Load(slot) => Node::Method(slot, qualified, args),
            _ => Node::ValueMethod(Box::new(value), qualified, args),
        };
        Ok((ty, call))
    }

    pub(super) fn encoded_item_type(&self) -> Result<Type> {
        if let Some(Type::Record(id)) = self.type_parameter {
            let owner = self.script.records.keys().nth(id).ok_or("typed.receiver")?;
            if let Some(f) = self.script.functions.get(&format!("{owner}.to_json")) {
                return Type::declared(self.script, &f.result);
            }
        }
        Ok(Type::Str)
    }

    pub(super) fn json_output(&mut self, base: &Expr) -> Result<(Type, Node)> {
        // There is no payload to inspect in a bare None, [] or {}. Choose
        // a private empty shape only for this direct serialization.
        let value = match base.ungrouped() {
            Expr::Name(n) if n == "None" && self.resolve(n).is_err() => {
                self.expr_as(base, &Type::Option(Box::new(Type::Unit)))?
            }
            Expr::List(xs) if xs.is_empty() => self.expr_as(base, &Type::Unit.list()?)?,
            Expr::Dict => self.expr_as(base, &Type::Dict(Box::new(Type::Unit)))?,
            _ => self.expr(base)?,
        };
        if let Type::Record(id) = value.ty {
            let name = self.script.records.keys().nth(id).ok_or("typed.receiver")?;
            if self.script.custom_to_json(name) {
                return self.record_method(value, "to_json", &[]);
            }
        }
        Ok((Type::Str, Node::ToJson(Box::new(value))))
    }

    // A concrete generic instantiation can reveal a key that was opaque
    // to the lexical pass. Apply the same rule before starting the VM.
    pub(super) fn dictionary_key(&mut self, key: &Expr) -> Result<TypedExpr> {
        let key = self.expr(key)?;
        if !key.ty.fits(&Type::Str) {
            crate::script::check::dict_key(None, &key.ty.to_string())?;
        }
        key.expect(Type::Str)
    }

    pub(super) fn read_index(&mut self, base: &Type, key: &Expr) -> Result<(TypedExpr, Type)> {
        // Even a guaranteed miss must evaluate and charge the key. Keep
        // writes on index(), which requires a concrete destination.
        match base {
            Type::Tuple(fields) => {
                use crate::script::check::{tuple_element, tuple_position};
                let index = self.expr_as(key, &Type::Int)?;
                let item = match tuple_position(key) {
                    Some(i) => usize::try_from(i).ok().and_then(|i| fields.get(i)).cloned(),
                    None => tuple_element(fields.iter().cloned())?,
                };
                // A constant miss is still lazy. The read fails at runtime
                // and get returns None, just as on an empty dictionary.
                Ok((index, item.unwrap_or(Type::Never)))
            }
            Type::EmptyList => self.index(&Type::IntList, key),
            Type::EmptyDict => Ok((self.dictionary_key(key)?, Type::Never)),
            Type::Never => Ok((self.expr(key)?, Type::Never)),
            _ => self.index(base, key),
        }
    }

    fn index(&mut self, base: &Type, key: &Expr) -> Result<(TypedExpr, Type)> {
        if let Type::Dict(item) = base {
            return Ok((self.dictionary_key(key)?, *item.clone()));
        }
        let key = self.expr(key)?;
        let item = match (base, &key.ty) {
            (Type::Bytes, Type::Range) => Type::Bytes,
            (Type::Bytes, Type::Int) => Type::Int,
            (Type::EmptyDict, _) => return Err("typed.dict_annotation".into()),
            (_, Type::Range) => {
                base.element()?;
                base.clone()
            }
            (_, Type::Int) => base.element()?,
            _ => return Err(format!("typed.expected Int got {:?}", key.ty)),
        };
        Ok((key, item))
    }

    pub(super) fn write(&mut self, base: &Expr, key: &Expr, value: &Expr) -> Result<Action> {
        if let Expr::Index(matrix, row) = base {
            let slot = self.variable(matrix, true)?;
            let item = self.slots[slot].ty.element()?.element()?;
            return Ok(Action::WriteCell(
                slot,
                self.expr_as(row, &Type::Int)?,
                self.expr_as(key, &Type::Int)?,
                self.expr_as(value, &item)?,
            ));
        }
        let slot = self.variable(base, true)?;
        if self.slots[slot].ty == Type::Bytes {
            return Err("edit.immutable Bytes".into());
        }
        let (key, ty) = self.index(&self.slots[slot].ty.clone(), key)?;
        Ok(Action::Write(slot, key, self.expr_as(value, &ty)?))
    }

    // One dictionary contributes a key and a value to each zipped row.
    pub(super) fn iteration(
        &mut self,
        names: &[String],
        inputs: &[Expr],
    ) -> Result<(Vec<usize>, Vec<TypedExpr>)> {
        let sources = inputs
            .iter()
            .map(|e| self.expr(e))
            .collect::<Result<Vec<_>>>()?;
        let mut types = vec![];
        for source in &sources {
            match &source.ty {
                Type::Range | Type::Bytes => types.push(Type::Int),
                Type::Dict(t) => types.extend([Type::Str, *t.clone()]),
                t => types.push(t.read_element()?),
            }
        }
        if types.len() != names.len() || names.is_empty() {
            return Err("typed.loop_arity".into());
        }
        if sources
            .iter()
            .all(|e| matches!(e.kind, Node::Range(_, None, _)))
        {
            return Err("loop.unbounded".into());
        }
        self.scopes.push(BTreeMap::new());
        let slots = names
            .iter()
            .zip(types)
            .map(|(n, t)| self.bind(n, t, None, false))
            .collect::<Result<_>>()?;
        Ok((slots, sources))
    }

    // An unpack annotation applies per destination. In particular,
    // a, b: str gives [] a List[str] context on both sides of a guard.
    pub(super) fn binding_input(
        &mut self,
        bindings: Bindings<'_>,
        value: &Expr,
    ) -> Result<TypedExpr> {
        if bindings.unpacks() {
            if let Some(t) = bindings.annotation() {
                let ty = match (bindings.rest, bindings.names.len()) {
                    (None, _) => self.annotation(t)?.list()?,
                    (Some(_), 1) => self.annotation(t)?,
                    _ => return self.expr(value),
                };
                match value.ungrouped() {
                    Expr::List(_) => return self.expr_as(value, &ty),
                    Expr::Call(base, args)
                        if matches!(base.as_ref(), Expr::Name(n) if n == "Some")
                            && matches!(args.as_slice(), [Arg::Pos(v)] if matches!(v.ungrouped(), Expr::List(_))) =>
                    {
                        return self.expr_as(value, &Type::Option(Box::new(ty)));
                    }
                    _ => (),
                }
            }
        }
        self.expr(value)
    }

    pub(super) fn guard(
        &mut self,
        line: usize,
        mutable: bool,
        bindings: Bindings<'_>,
        value: &Expr,
        fallback: &Fallback,
    ) -> Result<Action> {
        let mut init = self.binding_input(bindings, value)?;
        // Only a direct each with an else clause short-circuits on Err.
        if matches!(value, Expr::Each(..)) {
            if let (Type::List(item), Node::Each(_, _)) = (&init.ty, &init.kind) {
                if let Type::Result(ok, error) = &**item {
                    init.ty = Type::Result(Box::new(ok.clone().list()?), error.clone());
                    let Node::Each(name, source) = init.kind else {
                        unreachable!()
                    };
                    init.kind = Node::TryEach(name, source);
                }
            }
        }
        let unpack = bindings.unpacks();
        // Inside a generic body, T itself carries no Result contract.
        // Destructuring can still fail on length, but a single binding
        // has no such fallback. Do not silently assume T is a Result.
        if !unpack
            && matches!(value, Expr::Each(..))
            && matches!(&init.ty, Type::List(t) if **t == Type::Parameter)
        {
            if let Some(mode) = self
                .generic_guards
                .as_mut()
                .and_then(|sites| sites.get_mut(&line))
            {
                *mode = EachMode::Infer;
            }
            return Err("type.each_source".into());
        }
        let ty = match &init.ty {
            Type::Result(ok, _) | Type::Option(ok) => &**ok,
            ty if unpack => ty,
            _ => return Err("typed.fallback".into()),
        };
        let recovery = match fallback {
            Fallback::Return(None) => {
                // A sole ..rest accepts every list length, including zero.
                // A tuple's fixed arity is checked by pattern_slots below.
                // Other list patterns could fail *after* Some or Ok.
                if bindings.names.len() > 1 && !matches!(ty, Type::Tuple(_)) {
                    return Err(bindings::SHORT_LIST.into());
                }
                init.ty.check_propagation(&self.result)?;
                Recovery::Propagate
            }
            Fallback::Return(Some(e)) => Recovery::Return(self.expr_as(e, &self.result.clone())?),
            Fallback::Value(e) if *ty == Type::Never => {
                let value = match bindings.annotation().filter(|_| !unpack) {
                    Some(t) => self.expr_as(e, &self.annotation(t)?)?,
                    None => self.expr(e)?,
                };
                let slots = self.pattern_slots(bindings, &value.ty, mutable)?;
                return Ok(Action::Guard(
                    slots,
                    bindings.rest,
                    init,
                    Recovery::Value(value),
                ));
            }
            Fallback::Value(e) => Recovery::Value(self.expr_as(e, ty)?),
        };
        let slots = self.pattern_slots(bindings, ty, mutable)?;
        Ok(Action::Guard(slots, bindings.rest, init, recovery))
    }

    pub(super) fn pattern_slots(
        &mut self,
        bindings: Bindings<'_>,
        ty: &Type,
        mutable: bool,
    ) -> Result<Vec<usize>> {
        let names = bindings.names;
        let items: Vec<Type> = match (bindings.unpacks(), ty) {
            (true, Type::Tuple(fields)) => tuple_items(bindings, fields)?,
            (true, list) => {
                let element = list.read_element()?;
                names
                    .iter()
                    .map(|pattern| match pattern {
                        Pattern::Rest(_) => list.clone(),
                        _ => element.clone(),
                    })
                    .collect()
            }
            (false, item) => vec![item.clone()],
        };
        let mut slots = Vec::with_capacity(names.len());
        for (i, (pat, mut item)) in names.iter().zip(items).enumerate() {
            let declared = bindings.constraint(i);
            let name = match pat {
                Pattern::Rest(n) => n.as_str(),
                _ => binding(pat)?,
            };
            let target = if let Some(annotation) = declared {
                Some(self.annotation(annotation)?)
            } else {
                bindings.vacant(i).map(Type::vacant).transpose()?
            };
            if let Some(ty) = target {
                if !item.fits(&ty) {
                    return Err("typed.binding".into());
                }
                item = ty;
            }
            slots.push(self.bind(name, item, declared, mutable)?);
        }
        Ok(slots)
    }
}

fn tuple_items(bindings: Bindings<'_>, fields: &[Type]) -> Result<Vec<Type>> {
    let names = bindings.names;
    let mut items = fields.to_vec();
    if let Some(i) = bindings.rest {
        let span = bindings::rest_span(names.len(), i, fields.len()).ok_or("pattern.arity")?;
        let middle = &fields[span.clone()];
        // Only the captured fields form a list and need a common type.
        // An empty rest uses the same default item type as [].
        let item = crate::script::check::rest_item(i, middle.iter().cloned().map(Some))?
            .unwrap_or(Type::Int);
        items.splice(span, [item.list()?]);
    }
    if items.len() != names.len() {
        return Err("pattern.arity".into());
    }
    Ok(items)
}
