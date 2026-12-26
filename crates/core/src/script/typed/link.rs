//! Link reachable definitions only. Each function has its own lexical slots
//! and a direct, immutable reference to each fully lowered dependency.
use super::{
    located, Arc, Arg, BTreeMap, BTreeSet, Expr, Lower, Node, Result, Script, Type, TypedExpr,
    TypedFunction,
};
use crate::script::{Param, MAX_CALL_DEPTH};

#[cfg(test)]
mod tests;

pub(super) fn compile<'a>(script: &'a Script, root: &str) -> Result<TypedFunction<'a>> {
    let mut linker = Linker {
        active: BTreeSet::new(),
        ready: BTreeMap::new(),
    };
    linker.function(script.owner(root), root)
}

struct Linker<'a> {
    active: BTreeSet<(&'a str, String)>,
    ready: BTreeMap<(&'a str, String), Arc<TypedFunction<'a>>>,
}

impl<'a> Linker<'a> {
    fn function(&mut self, script: &'a Script, name: &str) -> Result<TypedFunction<'a>> {
        let function = if name == "main" && self.active.is_empty() {
            script.functions.get(name).ok_or("name.no_main")?
        } else {
            script.local_function(name)?
        };
        if self.active.len() >= MAX_CALL_DEPTH {
            return Err(format!("{} limit.calls", function.line));
        }
        let key = (script.module_name(), name.to_owned());
        if !self.active.insert(key.clone()) {
            return Err(format!("{} typed.call_cycle {name}", function.line));
        }
        // Lower the entire body before following edges. Even a call in an
        // unvisited branch or optional default must be valid in the plan.
        let mut plan =
            Lower::function(script, function).map_err(|error| located(function.line, error))?;
        for callee in plan.omitted.keys() {
            let owner = script.owner(callee);
            let child_key = (owner.module_name(), callee.clone());
            let child = match self.ready.get(&child_key) {
                Some(shared) => Arc::clone(shared),
                None => {
                    let child = Arc::new(self.function(owner, callee).map_err(|error| {
                        if owner.module_name() != script.module_name() {
                            format!("{}:{error}", owner.module_name())
                        } else {
                            error
                        }
                    })?);
                    self.ready.insert(child_key, Arc::clone(&child));
                    child
                }
            };
            // A cached child may have first been compiled on a shorter path.
            if self.active.len() + child.call_depth > MAX_CALL_DEPTH {
                return Err(format!("{} limit.calls", function.line));
            }
            plan.call_depth = plan.call_depth.max(child.call_depth + 1);
            plan.callees.insert(callee.clone(), child);
        }
        self.active.remove(&key);
        Ok(plan)
    }
}

impl Lower<'_> {
    pub(super) fn call(&mut self, name: &str, args: &[Arg]) -> Result<(Type, Node)> {
        if let Some((owner, fields)) = self.script.variants.get(name) {
            let values = self.arguments(fields, args, true)?;
            return Ok((
                Type::Enum(owner.clone()),
                Node::Variant(name.into(), values),
            ));
        }
        if let Some(fields) = self.script.records.get(name) {
            if let [Arg::Spread(base), rest @ ..] = args {
                return self.spread(name, base, rest);
            }
            let values = self.arguments(fields, args, true)?;
            return Ok((
                Type::declared(self.script, name)?,
                Node::Record(name.into(), values),
            ));
        }
        let function = self.script.local_function(name)?;
        let values = self.arguments(&function.typed_params(), args, false)?;
        self.dependency(name, &function.params, values.iter().map(|(i, _)| *i));
        Ok((
            Type::declared(self.script, &function.result)?,
            Node::Call(name.into(), values),
        ))
    }

    pub(super) fn each(&mut self, name: &str, source: &Expr) -> Result<(Type, Node)> {
        let function = self.script.local_function(name)?;
        let params = function.typed_params();
        let Some((first, rest)) = params.split_first() else {
            return Err("call.arity".into());
        };
        if rest.iter().any(|p| p.default.is_none()) {
            return Err("call.arity".into());
        }
        let input = Type::declared(self.script, &first.ty)?.list()?;
        let source = self.expr(source)?.expect(input)?;
        self.dependency(name, &params, std::iter::once(0));
        let output = Type::declared(self.script, &function.result)?.list()?;
        Ok((output, Node::Each(name.into(), Box::new(source))))
    }

    pub(super) fn arguments(
        &mut self,
        params: &[Param],
        args: &[Arg],
        record: bool,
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
            values.push((index, self.expr_as(value, &ty).map_err(|e| arg.located(e))?));
        }
        if record && values.len() != params.len() {
            return Err("typed.record_default".into());
        }
        Ok(values)
    }
}
