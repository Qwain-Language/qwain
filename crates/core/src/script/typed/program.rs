//! Program-level lowering. Runtime calls stay separate from ordinary functions.
use super::*;
use crate::script::eval::{self, Fragment};

impl Lower<'_> {
    // Qwain converts each summand separately. Subtraction stays numeric
    // inside its summand, and a group ends the outer chain.
    pub(super) fn cast(&mut self, mut first: &Expr, target: &str) -> Result<(Type, Node)> {
        if matches!(first, Expr::Cast(..)) {
            return Err("type.cast".into());
        }
        let mut tail = vec![];
        while let Expr::Binary(left, op, right) = first {
            if !matches!(op.as_str(), "+" | "-") {
                break;
            }
            tail.push((op.as_str(), right.as_ref()));
            first = left;
        }
        let mut parts = vec![];
        loop {
            let mut value = self.expr(first)?;
            while let Some(("-", right)) = tail.last() {
                let left = Box::new(value.expect(Type::Int)?);
                value = TypedExpr {
                    ty: Type::Int,
                    kind: Node::Subtract(left, self.checked(right, Type::Int)?),
                    line: None,
                };
                tail.pop();
            }
            if target == "int" && !matches!(value.ty, Type::Int | Type::Str) {
                return Err("type.cast".into());
            }
            if !matches!(value.ty, Type::Str | Type::Bool | Type::Int) {
                return Err("type.expected_scalar".into());
            }
            parts.push(value);
            let Some((_, next)) = tail.pop() else {
                break;
            };
            first = next;
        }
        if target == "str" {
            return Ok((Type::Str, Node::StrSum(parts)));
        }
        if !parts.iter().any(|part| part.ty == Type::Str) {
            return Ok((Type::Int, Node::IntSum(parts)));
        }
        let ty = Type::Result(Box::new(Type::Int), Box::new(Type::BuiltinError("decimal")));
        let node = if parts.len() == 1 {
            Node::ParseInt(Box::new(parts.pop().unwrap()))
        } else {
            Node::IntSum(parts)
        };
        Ok((ty, node))
    }

    pub(super) fn template(&mut self, text: &str) -> Result<Node> {
        let mut parts = vec![];
        eval::template(text, 0, |part| {
            match part {
                Fragment::Text(s) => parts.push(TypedExpr {
                    ty: Type::Str,
                    kind: Node::Constant(Value::Str(s.into())),
                    line: None,
                }),
                Fragment::Field(root, path) => {
                    self.resolve(&root)?;
                    let value = self.expr(&path)?;
                    if !matches!(value.ty, Type::Str | Type::Bool | Type::Int) {
                        return Err("type.expected_scalar".into());
                    }
                    parts.push(value)
                }
            }
            Ok(())
        })?;
        Ok(Node::Text(parts))
    }

    pub(super) fn runtime(
        &mut self,
        base: &Expr,
        method: &str,
        arg: &Expr,
    ) -> Result<(Type, Node)> {
        let Expr::Field(_, service) = base else {
            return Err("effect.runtime_scope".into());
        };
        let (name, output) = match (service.as_str(), method) {
            ("files", "read_lines") => ("runtime.files.read_lines", Type::Str.list()?),
            ("out", "write") => ("runtime.out.write", Type::Unit),
            _ => return Err("effect.runtime_scope".into()),
        };
        Ok((
            Type::Result(Box::new(output), Box::new(Type::Str)),
            Node::Runtime(name, vec![self.expr_as(arg, &Type::Str)?]),
        ))
    }

    // Value blocks may have local computations before the last expression.
    // Reject escaping returns here until expressions can carry control flow.
    pub(super) fn sequence(
        &mut self,
        prefix: &[Statement],
        last: &Statement,
        ty: Type,
    ) -> Result<TypedExpr> {
        self.scopes.push(BTreeMap::new());
        let mut code = Vec::new();
        for row in prefix {
            if !matches!(
                row.kind,
                Stmt::Let { fallback: None, .. }
                    | Stmt::Assign(..)
                    | Stmt::BindBlock(..)
                    | Stmt::Expr(_)
            ) {
                return Err(format!("{} typed.initializer_prefix", row.line));
            }
            let (kind, _) = self
                .statement(&row.kind)
                .map_err(|e| located(row.line, e))?;
            code.push(Instruction {
                line: row.line,
                kind,
            });
        }
        let mut tail = self
            .init_value(&last.kind, ty.clone())
            .map_err(|e| located(last.line, e))?;
        tail.line = Some(last.line);
        self.scopes.pop();
        Ok(TypedExpr {
            ty,
            kind: Node::Sequence(code, Box::new(tail)),
            line: None,
        })
    }

    pub(super) fn list_method(
        &mut self,
        slot: usize,
        method: &str,
        args: &[Arg],
    ) -> Result<(Type, Node)> {
        let item = self.slots[slot].ty.element()?;
        let parts = match (method, args) {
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
