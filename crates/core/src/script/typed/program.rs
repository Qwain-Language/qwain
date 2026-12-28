//! Program-level lowering. Runtime calls stay separate from ordinary functions.
use super::*;
use crate::script::eval::{self, Fragment};

impl Lower<'_> {
    // Qwain converts each summand separately. Subtraction stays numeric
    // inside its summand, and a group ends the outer chain.
    pub(super) fn cast(&mut self, first: &Expr, target: &str) -> Result<(Type, Node)> {
        if matches!(first, Expr::Cast(..)) {
            return Err("type.cast".into());
        }
        let mut parts = vec![];
        for (head, subtract) in eval::cast_terms(first) {
            let mut head = self.expr(head)?;
            let mut operands = Vec::with_capacity(subtract.len());
            if !subtract.is_empty() {
                head = head.expect(Type::Int)?;
            }
            for right in subtract {
                operands.push(self.expr_as(right, &Type::Int)?);
            }
            if target == "int" && !matches!(head.ty, Type::Int | Type::Str) {
                return Err("type.cast".into());
            }
            if !matches!(head.ty, Type::Str | Type::Bool | Type::Int) {
                return Err("type.expected_scalar".into());
            }
            parts.push(CastTerm {
                head,
                subtract: operands,
            });
        }
        if target == "str" {
            return Ok((Type::Str, Node::StrSum(parts)));
        }
        if !parts.iter().any(|part| part.head.ty == Type::Str) {
            return Ok((Type::Int, Node::IntSum(parts)));
        }
        let ty = Type::Result(Box::new(Type::Int), Box::new(Type::BuiltinError("decimal")));
        let node = if parts.len() == 1 {
            Node::ParseInt(Box::new(parts.pop().unwrap().head))
        } else {
            Node::IntSum(parts)
        };
        Ok((ty, node))
    }

    pub(super) fn template(&mut self, text: &str) -> Result<Node> {
        let mut parts = vec![];
        eval::template(text, 0, |part| {
            let value = match part {
                Fragment::Text(s) => TypedExpr {
                    ty: Type::Str,
                    kind: Node::Constant(Value::Str(s.into())),
                    line: None,
                },
                Fragment::Local(name) => {
                    let slot = self.resolve(name)?;
                    TypedExpr {
                        ty: self.slots[slot].ty.clone(),
                        kind: Node::Load(slot),
                        line: None,
                    }
                }
                Fragment::Field(root, path) => {
                    self.resolve(&root)?;
                    self.expr(&path)?
                }
            };
            if !matches!(value.ty, Type::Str | Type::Bool | Type::Int) {
                return Err("type.expected_scalar".into());
            }
            parts.push(value);
            Ok(())
        })?;
        Ok(Node::Text(parts))
    }

    pub(super) fn runtime(
        &mut self,
        base: &Expr,
        method: &str,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        let Expr::Field(_, service) = base else {
            return Err("effect.runtime_scope".into());
        };
        if let (Some(input), [Arg::Pos(path), Arg::Pos(seed), Arg::Pos(Expr::Name(step))]) =
            (crate::script::stream::Input::method(service, method), args)
        {
            let f = self.script.reducer(step, input)?;
            let state = Type::declared(self.script, &f.params[0].ty)?;
            let path = self.checked(path, Type::Str)?;
            let seed = self.checked(seed, state)?;
            self.dependency(step, &f.params, 0..2);
            return Ok((
                Type::declared(self.script, &f.result)?,
                match input {
                    crate::script::stream::Input::Lines => {
                        Node::FoldLines(path, seed, step.clone())
                    }
                    crate::script::stream::Input::Chunks => {
                        Node::FoldBytes(path, seed, step.clone())
                    }
                },
            ));
        }
        let spec = crate::script::calls::signature(&format!("runtime.{service}.{method}"))
            .ok_or("effect.runtime_scope")?;
        if args.len() != spec.params.len() {
            return Err("call.arity".into());
        }
        let output = Type::declared(self.script, spec.output)?;
        Ok((
            Type::Result(Box::new(output), Box::new(Type::Str)),
            Node::Runtime(
                spec.name,
                args.iter()
                    .zip(spec.params)
                    .map(|(arg, ty)| self.expr_as(arg.value(), &Type::declared(self.script, ty)?))
                    .collect::<Result<_>>()?,
            ),
        ))
    }

    pub(super) fn list_method(
        &mut self,
        slot: usize,
        method: &str,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        let item = self.slots[slot].ty.element()?;
        let parts = match (method, args) {
            ("push!", [Arg::Pos(v)]) if eval::stable_argument(v) => {
                return Ok((Type::Unit, Node::Push(slot, self.checked(v, item)?)));
            }
            ("push!", [Arg::Pos(v)]) => vec![self.expr_as(v, &item)?],
            ("insert!", [Arg::Pos(index), Arg::Pos(v)]) => {
                vec![self.expr_as(index, &Type::Int)?, self.expr_as(v, &item)?]
            }
            ("sort!", []) if matches!(item, Type::Int | Type::Str) => vec![],
            _ => return Err(format!("call.list_method {method}")),
        };
        Ok((Type::Unit, Node::ListMethod(slot, method.into(), parts)))
    }

    pub(super) fn spread(
        &mut self,
        name: &str,
        source: &Expr,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        let base = self.expr(source)?;
        let Type::Record(id) = base.ty else {
            return Err("type.expected_record".into());
        };
        let (source, from) = self.script.records.iter().nth(id).ok_or("typed.receiver")?;
        let to = &self.script.records[name];
        self.script.validate_spread(source, name, args)?;
        let values = self.arguments(to, args)?;
        self.require_defaults(name, to, &values, from);
        Ok((
            Type::declared(self.script, name)?,
            Node::Spread(name.into(), Box::new(base), values),
        ))
    }

    pub(super) fn constructors(&self, ty: &Type) -> Result<BTreeMap<String, Vec<Type>>> {
        Ok(match ty {
            Type::Result(t, e) => [
                ("Ok".into(), vec![*t.clone()]),
                ("Err".into(), vec![*e.clone()]),
            ]
            .into(),
            Type::Option(t) => [("Some".into(), vec![*t.clone()]), ("None".into(), vec![])].into(),
            Type::Enum(owner) => self
                .script
                .variants
                .iter()
                .filter(|(_, (t, _))| t == owner)
                .map(|(tag, (_, ps))| {
                    let fields = ps
                        .iter()
                        .map(|p| Type::declared(self.script, &p.ty))
                        .collect::<Result<_>>()?;
                    Ok((tag.clone(), fields))
                })
                .collect::<Result<_>>()?,
            _ => return Err("typed.match_pattern".into()),
        })
    }

    pub(super) fn pattern(&mut self, ty: &Type, pattern: &Pattern) -> Result<Test> {
        match pattern {
            Pattern::Wild => Ok(Test::Any),
            Pattern::Bind(n) => Ok(Test::Bind(self.bind(n, ty.clone(), None, false)?)),
            Pattern::Variant(tag, ps) => {
                let tags = self.constructors(ty)?;
                let fields = tags.get(tag).ok_or("typed.match_pattern")?;
                if ps.len() != fields.len() {
                    return Err("pattern.arity".into());
                }
                let nested = fields
                    .iter()
                    .zip(ps)
                    .map(|(t, p)| self.pattern(t, p))
                    .collect::<Result<_>>()?;
                Ok(Test::Variant(tag.clone(), nested))
            }
            _ => Err("typed.match_pattern".into()),
        }
    }

    // A catch-all covers every constructor. Otherwise require full coverage
    // of one payload column with every other column unconstrained. This
    // conservative rule avoids expanding a product of enum alternatives.
    pub(super) fn missing(&self, ty: &Type, tests: &[&Test]) -> Result<Vec<String>> {
        if tests.iter().any(|p| p.unconditional()) {
            return Ok(vec![]);
        }
        let mut missing = Vec::new();
        for (tag, types) in self.constructors(ty)? {
            let rows = tests
                .iter()
                .filter_map(|p| match p {
                    Test::Variant(name, parts) if name == &tag => Some(parts),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if rows.iter().any(|row| row.iter().all(Test::unconditional)) {
                continue;
            }
            let mut covered = false;
            for (i, t) in types.iter().enumerate() {
                let col = rows
                    .iter()
                    .filter(|row| {
                        row.iter()
                            .enumerate()
                            .all(|(j, p)| i == j || p.unconditional())
                    })
                    .map(|row| &row[i])
                    .collect::<Vec<_>>();
                if !col.is_empty() && self.missing(t, &col)?.is_empty() {
                    covered = true;
                    break;
                }
            }
            if !covered {
                missing.push(tag);
            }
        }
        Ok(missing)
    }
}

impl Test {
    fn unconditional(&self) -> bool {
        matches!(self, Test::Any | Test::Bind(_))
    }
}
