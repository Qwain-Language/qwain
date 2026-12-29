//! Resolve lexical names, callable signatures and permissions before execution.
//! Result and argument values are checked separately at the typed VM boundaries.
use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

mod dictionaries;

// The lexical pass, lowering and execution all use the same diagnostic
// when they first have enough evidence to reject an operation.
pub(super) const INTEGER_DIVISION: &str = "operator.unsupported / (use // for integer division)";
pub(super) const MISSING_OPTION: &str =
    "type.option_annotation None needs a type (for example, let missing: Option[int] = None)";
use bindings::{Inferences, Inferred, Site};
use dictionaries::{Dictionaries, Projection};

pub(super) fn dict_key(base: Option<&Expr>, actual: &str) -> Result<()> {
    if actual == "str" {
        return Ok(());
    }
    let name = match base.map(Expr::ungrouped) {
        Some(Expr::Name(n)) => n.as_str(),
        _ => "dictionary",
    };
    Err(format!("type.dict_key {name} expected str got {actual}"))
}

// A literal selects one field even when the tuple is heterogeneous.
// Never evaluate an expression to discover its position.
pub(super) fn tuple_position(key: &Expr) -> Option<i64> {
    match key.ungrouped() {
        Expr::Int(i) => Some(*i),
        Expr::Unary(op, inner) if op == "-" => match inner.ungrouped() {
            Expr::Int(i) => i.checked_neg(),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn tuple_element(
    fields: impl Iterator<Item = typed::Type>,
) -> Result<Option<typed::Type>> {
    let mut item: Option<typed::Type> = None;
    for field in fields {
        item = Some(match item {
            None => field,
            Some(prior) => prior.common(&field).ok_or("type.tuple_index")?,
        });
    }
    Ok(item)
}

// A tuple cannot borrow an Option type from a different field. A list
// or conditional can borrow it from a populated sibling.
pub(super) fn needs_option_context(value: &Expr, absent: &impl Fn(&str) -> bool) -> bool {
    let needs = |e: &Expr| needs_option_context(e, absent);
    match value.ungrouped() {
        Expr::Name(name) => name == "None" && absent(name),
        Expr::Tuple(fields) => fields.iter().any(needs),
        Expr::List(items) => !items.is_empty() && items.iter().all(needs),
        Expr::If(_, yes, no) => needs(yes) && needs(no),
        _ => false,
    }
}

// Loops may run zero times. A return inside a guard or a loop therefore
// cannot by itself cover the path to the end of the function.
fn returns(body: &Block) -> bool {
    body.iter().any(|row| match &row.kind {
        Stmt::Return(..) => true,
        Stmt::If(_, yes, no) | Stmt::Edit(_, _, yes, no) => returns(yes) && returns(no),
        Stmt::Match(_, arms) => !arms.is_empty() && arms.iter().all(|(_, _, arm)| returns(arm)),
        _ => false,
    })
}

// The lexical pass may only know some of the captured fields. Keep
// their original positions and join them by the same rule as lowering.
pub(super) fn rest_item(
    start: usize,
    fields: impl Iterator<Item = Option<typed::Type>>,
) -> Result<Option<typed::Type>> {
    let mut item: Option<typed::Type> = None;
    for (offset, field) in fields.enumerate() {
        let Some(field) = field else { continue };
        item = Some(match item {
            None => field,
            Some(prior) => prior.common(&field).ok_or_else(|| {
                format!(
                    "type.rest_type field {} expected {prior} got {field}",
                    start + offset + 1
                )
            })?,
        });
    }
    Ok(item)
}

// A direct "each ... else" can either handle a failed call or a short list.
// For an aggregate returning T the answer depends on the caller's element type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EachMode {
    Values,
    Propagate,
    Infer,
}

pub(super) type GuardSites = BTreeMap<usize, EachMode>;

pub(super) fn check(script: &mut Script, mode: parse::Mode) -> Result<()> {
    let links = RefCell::new(contracts::Checks::default());
    let generic_guards = RefCell::new(BTreeMap::new());
    let inferred = RefCell::new(Inferences::new());
    let dict_types = RefCell::new(dictionaries::Writes::default());
    let json = RefCell::new(json::Schemas::default());
    let mut pending = Vec::new();
    let mut revisit = Vec::new();
    let unresolved = RefCell::new(BTreeSet::new());
    let empty = Scope {
        links: &links,
        producers: BTreeMap::new(),
        unresolved: &unresolved,
        settled: None,
        script,
        generic_guards: &generic_guards,
        inferred: &inferred,
        dictionaries: Dictionaries::new(&dict_types),
        json: &json,
        function: None,
        loop_value: None,
        locals: BTreeMap::new(),
        shapes: BTreeMap::new(),
        here: BTreeSet::new(),
    };
    for fields in script
        .records
        .values()
        .chain(script.variants.values().map(|(_, p)| p))
    {
        empty.clone().params(fields)?;
    }
    for f in script.functions.values() {
        // A linked body and its defaults were checked in their own module.
        if script.imports.contains_key(&f.name) {
            continue;
        }
        let owner = f.name.split_once('.').map(|(owner, _)| owner);
        if mode == parse::Mode::Signatures {
            empty
                .clone()
                .signature(f, owner)
                .map_err(|e| format!("{} {e}", f.line))?;
            continue;
        }
        for case in &f.examples {
            empty
                .example(case, owner, &f.params)
                .map_err(|e| format!("{} {e}", case.line))?;
        }
        empty.check_function(f, owner)?;
        let sites = unresolved.take();
        if !sites.is_empty() {
            revisit.push((f, owner, sites));
        }
        if !returns(&f.body) {
            return Err(format!("{} return.missing {}", f.line, f.name));
        }
        let guards = generic_guards.take();
        if f.constraint.is_some() || !guards.is_empty() {
            pending.push((Arc::clone(f), guards));
        }
    }
    // Guard discovery, lowering and execution all consume the same facts.
    let mut settled = inferred.take();
    dictionaries::finish(script, dict_types.take(), &mut settled)?;
    let schemas = json.take();
    // A comparison can precede the write that fixes an element type.
    // Revisit only functions where a read lacked that evidence. Use the
    // finished declarations without feeding new facts back into them.
    for (f, owner, sites) in revisit {
        if sites.iter().any(|site| settled.contains_key(site)) {
            Scope {
                settled: Some(&settled),
                ..empty.clone()
            }
            .check_function(f, owner)?;
        }
    }
    script.inferred = settled;
    script.json = schemas;
    for (f, mut guards) in pending {
        typed::check_body(script, &f, &mut guards, None)?;
        if f.generic_item && !guards.is_empty() {
            script.generic_guards.insert(f.line, guards.clone());
        }
        for (line, mode) in guards {
            match mode {
                EachMode::Propagate => { script.generic_result_sites.insert(line); }
                EachMode::Values => (),
                EachMode::Infer => return Err(format!("{line} type.each_source (annotate the source list or group the each expression)")),
            }
        }
    }
    Ok(())
}

// Only the final statement contributes to a binding. A collecting loop can
// skip a row on paths where a single-value binding would need a fallback.
#[derive(Clone, Copy)]
enum Output<T> {
    Statement,
    Value(T),
    Item(T),
}

impl<'a> Output<&'a str> {
    fn ty(self) -> Option<&'a str> {
        match self {
            Self::Statement => None,
            Self::Value(ty) | Self::Item(ty) => Some(ty),
        }
    }

    fn required(self) -> bool {
        matches!(self, Self::Value(ty) if ty != "Unit")
    }
}

// Keep a receiver hint for declarations and direct record constructors. A loop
// element or a pattern binding can still require dynamic method dispatch.
#[derive(Clone)]
struct Scope<'a> {
    script: &'a Script,
    links: &'a RefCell<contracts::Checks>,
    producers: BTreeMap<String, &'a Function>,
    generic_guards: &'a RefCell<GuardSites>,
    inferred: &'a RefCell<Inferences>,
    unresolved: &'a RefCell<BTreeSet<Site>>,
    settled: Option<&'a Inferences>,
    dictionaries: Dictionaries<'a>,
    json: &'a RefCell<json::Schemas>,
    // Only the function body can access runtime, never defaults, examples or contracts.
    function: Option<&'a Function>,
    loop_value: Option<Output<String>>,
    locals: BTreeMap<String, (bool, Option<String>)>,
    // Partial types such as Ok(1) or a pair containing [] cannot be
    // written as annotations. Remember them until the name is shadowed.
    shapes: BTreeMap<String, typed::Type>,
    here: BTreeSet<String>,
}

fn positional(args: &[Arg], count: usize) -> Result<()> {
    if args.iter().any(|arg| !matches!(arg, Arg::Pos(_))) {
        return Err("call.unexpected_label".into());
    }
    if args.len() != count {
        return Err("call.arity".into());
    }
    Ok(())
}

fn arity(params: &[Param], count: usize) -> Result<()> {
    if params
        .get(count..)
        .is_none_or(|tail| tail.iter().any(|p| p.default.is_none()))
    {
        return Err("call.arity".into());
    }
    Ok(())
}

fn arguments(
    scope: &Scope<'_>,
    params: &[Param],
    args: &[Arg],
    record: Option<&str>,
) -> Result<()> {
    let mut supplied = vec![false; params.len()];
    let mut named = false;
    let mut spread = false;
    for (i, arg) in args.iter().enumerate() {
        let index = match arg {
            Arg::Spread(_) if record.is_none() => return Err("call.spread_target".into()),
            Arg::Spread(_) if i != 0 => return Err("call.spread_order".into()),
            Arg::Spread(_) => {
                spread = true;
                named = true;
                continue;
            }
            Arg::Pos(_) if named => return Err("call.positional_after_named".into()),
            Arg::Pos(_) => i,
            Arg::Named { key, add, line, .. } => {
                if *add && !spread {
                    return Err(arg.located(format!("call.add_without_spread {key}")));
                }
                named = true;
                params.iter().position(|p| &p.name == key).ok_or_else(|| {
                    let code = if line.is_some() || *add {
                        "name.unknown_field"
                    } else {
                        "call.unknown_argument"
                    };
                    arg.located(format!("{code} {key}"))
                })?
            }
        };
        let slot = supplied.get_mut(index).ok_or("call.arity")?;
        if *slot {
            let code = if matches!(arg, Arg::Named { line: Some(_), .. }) {
                "name.duplicate_field"
            } else {
                "call.duplicate_argument"
            };
            return Err(arg.located(format!("{code} {}", params[index].name)));
        }
        *slot = true;
        scope
            .expected(arg.value(), &params[index].ty)
            .map_err(|e| arg.located(e))?;
    }
    if let (Some(target), [Arg::Spread(base), rest @ ..]) = (record, args) {
        if let Some(source) = scope.hint(base).filter(|ty| *ty != "T") {
            scope.script.validate_spread(source, target, rest)?;
        }
    }
    // The fields copied from a spread are checked against the actual record.
    if !spread
        && params
            .iter()
            .zip(supplied)
            .any(|(p, set)| !set && p.default.is_none())
    {
        return Err("call.arity".into());
    }
    Ok(())
}

pub(super) fn loop_arity(names: usize, width: usize) -> Result<()> {
    if names == width && names != 0 {
        Ok(())
    } else {
        Err(format!("loop.arity expected {width} got {names}"))
    }
}

fn variant_arity(tag: &str) -> Option<usize> {
    match tag {
        "Ok" | "Err" | "Some" => Some(1),
        "None" => Some(0),
        _ => None,
    }
}

impl<'scope> Scope<'scope> {
    fn while_loop(&self, spec: &While, output: Output<&str>) -> Result<()> {
        if let Some(limit) = &spec.limit {
            self.value(limit)?;
            self.expected(limit, "int")?;
        }
        self.value(&spec.test)?;
        let mut inner = self.nested();
        inner.loop_value = Some(match output {
            Output::Value(ty) => Output::Value(ty.to_owned()),
            Output::Item(ty) => Output::Item(ty.to_owned()),
            Output::Statement => Output::Statement,
        });
        if let Some(pat) = &spec.pattern {
            if let Some(ty) = self.item_type(&spec.test)? {
                inner.match_pattern(pat, &ty)?;
            } else {
                inner.pattern(pat, false, None)?;
            }
        } else {
            self.expected(&spec.test, "bool")?;
        }
        inner.block(&spec.body)?;
        if matches!(output, Output::Value(_)) && spec.otherwise.is_empty() {
            return Err("loop.missing_else".into());
        }
        self.nested().block_result(&spec.otherwise, output)
    }

    fn nested(&self) -> Self {
        Self {
            here: BTreeSet::new(),
            ..self.clone()
        }
    }

    fn params(&mut self, params: &[Param]) -> Result<()> {
        for p in params {
            if let Some(default) = &p.default {
                self.value(default)?;
                self.expected(default, &p.ty)?;
            }
            self.bind(&p.name, false, Some(&p.ty))?;
        }
        Ok(())
    }

    fn check_function(&self, f: &'scope Function, owner: Option<&str>) -> Result<()> {
        let mut scope = self.clone();
        scope
            .signature(f, owner)
            .map_err(|e| format!("{} {e}", f.line))?;
        if f.aggregate {
            let ty = &f.params[0].ty;
            let first = if f.empty_none {
                ty.clone()
            } else {
                format!("Option[{ty}]")
            };
            scope.bind("first", false, Some(&first))?;
        }
        scope.function = Some(f);
        scope.block(&f.body)
    }

    fn signature(&mut self, f: &Function, owner: Option<&str>) -> Result<()> {
        if f.name != "main" && !f.effects.is_empty() {
            return Err("effect.runtime_scope".into());
        }
        if !f.aggregate {
            self.params(&f.params)?;
        }
        if let Some(owner) = owner {
            self.bind("self", false, Some(owner))?;
        }
        if !f.contracts.is_empty() {
            let mut contract = self.nested();
            contract.bind("result", false, Some(&f.result))?;
            if let Some(owner) = owner {
                contract.bind("before", false, Some(owner))?;
                contract.bind("after", false, Some(owner))?;
            }
            for test in &f.contracts {
                contract.value(test)?;
                contract.expected(test, "bool")?;
            }
        }
        Ok(())
    }

    fn example(&self, case: &Example, owner: Option<&str>, params: &[Param]) -> Result<()> {
        if owner.is_some() != case.receiver.is_some() {
            return Err("example.receiver".into());
        }
        if let Some(e) = &case.receiver {
            self.value(e)?;
        }
        self.value(&case.args)?;
        let mut args = &case.args;
        while let Expr::Group(e) = args {
            args = e;
        }
        let count = match args {
            Expr::Tuple(v) => v.len(),
            _ => 1,
        };
        arity(params, count)?;
        self.value(&case.expected)?;
        if let Some(owner) = owner {
            self.fields(owner, &case.changes)?;
        }
        Ok(())
    }

    fn fields(&self, owner: &str, fields: &[(String, LocatedExpr)]) -> Result<()> {
        let params = self
            .script
            .records
            .get(owner)
            .ok_or("type.expected_record")?;
        for (key, value) in fields {
            let p = params
                .iter()
                .find(|p| p.name == *key)
                .ok_or_else(|| format!("name.unknown_field {key}"))?;
            self.value(&value.expr)?;
            self.expected(&value.expr, &p.ty)?;
        }
        Ok(())
    }

    fn bind(&mut self, name: &str, mutable: bool, ty: Option<&str>) -> Result<()> {
        if self.script.rules.contains_key(name) {
            return Err(format!("name.duplicate_rules {name}"));
        }
        if name == "_" {
            return Ok(());
        }
        if !self.here.insert(name.into()) {
            return Err(format!("name.duplicate_variable {name}"));
        }
        self.dictionaries.shadow(name);
        self.shapes.remove(name);
        self.producers.remove(name);
        self.locals
            .insert(name.into(), (mutable, ty.map(str::to_owned)));
        Ok(())
    }

    fn pattern(&mut self, pat: &Pattern, mutable: bool, ty: Option<&str>) -> Result<()> {
        match pat {
            Pattern::Wild => Ok(()),
            Pattern::Bind(n) | Pattern::Rest(n) => self.bind(n, mutable, ty),
            Pattern::Literal(e) => self.value(e),
            Pattern::Variant(tag, fields) => {
                let expected = variant_arity(tag)
                    .or_else(|| self.script.variants.get(tag).map(|(_, p)| p.len()))
                    .ok_or_else(|| format!("name.unknown_variant {tag}"))?;
                if expected != fields.len() {
                    return Err(format!("pattern.arity {tag}"));
                }
                for field in fields {
                    self.pattern(field, false, None)?;
                }
                Ok(())
            }
        }
    }

    fn writable(&self, target: &Expr) -> Result<()> {
        let Expr::Name(name) = target else {
            return Err("edit.immutable".into());
        };
        if !self.locals.get(name).is_some_and(|(mutable, _)| *mutable) {
            return Err(format!("edit.immutable {name}"));
        }
        Ok(())
    }

    fn place(&self, target: &Expr) -> Result<()> {
        self.value(target)?;
        if let Expr::Index(base, _) = target {
            self.writable_index(base)?;
        }
        self.writable(match target {
            Expr::Field(base, _) | Expr::Index(base, _) => base,
            _ => target,
        })
    }

    fn writable_index(&self, base: &Expr) -> Result<()> {
        if let Some(ty) = self.evidence(base) {
            let ty = self.canonical(&ty);
            if ty == "Bytes" {
                return Err("edit.immutable Bytes".into());
            }
            if matches!(types::components(ty), Some(("Tuple", _))) {
                return Err("edit.immutable Tuple".into());
            }
        } else if self.partial_tuple(base).is_some() {
            return Err("edit.immutable Tuple".into());
        }
        Ok(())
    }

    // Infer only facts independent of control flow. A range still needs to
    // check the concrete integer at execution time.
    fn canonical<'a>(&'a self, ty: &'a str) -> &'a str {
        let ty = self.script.base_type(ty);
        if ty.starts_with("int in ") {
            "int"
        } else if ty == "IoError" {
            "str"
        } else {
            ty
        }
    }

    // After an early return, the local can only hold a successfully decoded
    // value. A replacement supplied by an else expression needs its own check.
    fn decoded_type<'a>(&'a self, value: &'a Expr) -> Option<&'a str> {
        let Expr::Call(callee, _) = value.ungrouped() else {
            return None;
        };
        let Expr::Field(base, method) = callee.as_ref() else {
            return None;
        };
        let name = base.json_receiver(method, |n| self.locals.contains_key(n))?;
        Some(self.canonical(name))
    }

    fn hint<'a>(&'a self, e: &'a Expr) -> Option<&'a str> {
        if self.script.rule_test(e).is_some() {
            return Some("bool");
        }
        use Expr::*;
        let ty = match e {
            Int(_) => "int",
            Str(_) => "str",
            Bool(_) | Compare(..) => "bool",
            Unary(op, _) => {
                if op == "not" {
                    "bool"
                } else {
                    "int"
                }
            }
            Binary(_, op, _) if matches!(op.as_str(), "and" | "or") => "bool",
            Binary(a, _, b) => {
                let left = self.hint(a)?;
                return (self.hint(b) == Some(left)).then_some(left);
            }
            Group(e) => return self.hint(e),
            Name(n) => self.locals.get(n)?.1.as_deref()?,
            Call(base, _) => {
                if let Field(receiver, method) = base.as_ref() {
                    if let Some(op) =
                        ByteOp::constructor(receiver, method, |n| self.locals.contains_key(n))
                    {
                        return Some(op.output());
                    }
                    if let Some(op) = self
                        .hint(receiver)
                        .and_then(|ty| ByteOp::method(ty, method))
                    {
                        return Some(op.output());
                    }
                    if method == "to_json" {
                        let owner = self.hint(receiver)?;
                        // The caller supplies T. A record method may return
                        // something other than the built-in encoder's str.
                        if owner == "T" {
                            return None;
                        }
                        if !self.script.custom_to_json(owner) {
                            return Some("str");
                        }
                    }
                }
                let Name(n) = &**base else { return None };
                if self.script.records.contains_key(n) {
                    n
                } else {
                    &self.script.functions.get(n)?.result
                }
            }
            Field(base, key) => {
                &self
                    .script
                    .records
                    .get(self.hint(base)?)?
                    .iter()
                    .find(|p| p.name == *key)?
                    .ty
            }
            _ => return None,
        };
        Some(self.canonical(ty))
    }

    fn expected(&self, e: &Expr, ty: &str) -> Result<()> {
        match e {
            Expr::Group(inner) => return self.expected(inner, ty),
            Expr::If(_, yes, no) => {
                self.expected(yes, ty)?;
                return self.expected(no, ty);
            }
            _ => {}
        }
        let expected = self.canonical(ty);
        // A declared collection constrains each literal element, including
        // nested empty locals. An opaque T carries no such information.
        match e {
            Expr::Name(name) => {
                self.contextual_literal(name, expected);
                if matches!(self.shapes.get(name), Some(typed::Type::EmptyList))
                    && expected.starts_with("List[")
                    || matches!(self.shapes.get(name), Some(typed::Type::EmptyDict))
                        && expected.starts_with("Dict[")
                {
                    return Ok(());
                }
            }
            Expr::List(items) => {
                if let Some(("List", fields)) = types::components(expected) {
                    if let [item] = fields.as_slice() {
                        for value in items {
                            self.expected(value, item)?;
                        }
                    }
                }
            }
            Expr::Tuple(items) => {
                if let Some(("Tuple", fields)) = types::components(expected) {
                    if items.len() == fields.len() {
                        for (value, field) in items.iter().zip(fields) {
                            self.expected(value, field)?;
                        }
                    }
                }
            }
            _ => {}
        }
        // Indexing, a successful get and a loop binding carry the same
        // evidence here as they do in a list literal or binary expression.
        if expected == "T" {
            return Ok(());
        }
        if let Some(actual) = self.item_type(e)? {
            if actual.contains_wrapper() {
                if let Ok(target) = typed::Type::declared(self.script, expected) {
                    if !actual.fits(&target) {
                        return Err(format!("type.expected {ty}"));
                    }
                    return Ok(());
                }
            }
        }
        let mismatch = if matches!(expected, "int" | "str" | "bool" | "Bytes") {
            self.scalar_input(e)
                .is_some_and(|input| input.name() != Some(expected))
        } else if let Some(actual) = self.evidence(e) {
            let actual = self.canonical(&actual);
            if actual == expected {
                false
            } else if matches!(actual, "int" | "str" | "bool" | "Bytes") {
                true
            } else {
                let declared = |ty| typed::Type::declared(self.script, ty);
                matches!((declared(actual), declared(expected)), (Ok(a), Ok(b)) if !a.fits(&b))
            }
        } else {
            false
        };
        if mismatch {
            return Err(format!("type.expected {ty}"));
        }
        Ok(())
    }

    fn parameters(&self, name: &str) -> Result<&[Param]> {
        if name == "main" {
            return Err("effect.entry_call".into());
        }
        if let Some(params) = self.script.records.get(name) {
            return Ok(params);
        }
        if let Some((_, params)) = self.script.variants.get(name) {
            return Ok(params);
        }
        self.script
            .functions
            .get(name)
            .map(|f| f.params.as_slice())
            .ok_or_else(|| format!("name.unknown_function {name}"))
    }

    fn producer(&self, value: &Expr) -> Option<&'scope Function> {
        match value.ungrouped() {
            Expr::Name(n) => self.producers.get(n).copied(),
            Expr::Call(head, _) => match head.as_ref() {
                Expr::Name(n) => contracts::local(self.script, n),
                _ => None,
            },
            _ => None,
        }
    }

    fn direct(&self, name: &str, args: &[Arg]) -> Result<()> {
        if self.script.rules.contains_key(name) {
            return Err(format!("rule.expected_one_record {name}"));
        }
        if name == "split" {
            positional(args, 2)?;
            self.expected(args[0].value(), "str")?;
            return self.expected(args[1].value(), "str");
        }
        if let Some(n) = variant_arity(name) {
            return positional(args, n);
        }
        let params = self.parameters(name)?;
        if let Some(f) = self.script.functions.get(name).filter(|f| f.aggregate) {
            positional(args, 1)?;
            // Even an empty list with a declared element type carries a bound.
            let source = args[0].value();
            if f.generic_item {
                // A generic aggregate takes its item type from the caller.
                // Its T cannot supply a type to an empty local.
                if self.scalar(source).is_some() {
                    return Err("type.expected List[T]".into());
                }
            } else {
                self.expected(source, &format!("List[{}]", f.params[0].ty))?;
            }
            if let (Some(key), Some(ty)) = (&f.constraint, self.evidence(source)) {
                if let Some(("List", items)) = types::components(self.script.resolve_alias(&ty)) {
                    if let [item] = items.as_slice() {
                        let item = self.script.resolve_alias(item);
                        if item != "T" {
                            self.script.require_contract(item, key)?;
                        }
                    }
                }
            }
            return Ok(());
        }
        arguments(
            self,
            params,
            args,
            self.script.records.contains_key(name).then_some(name),
        )
    }

    fn effect(&self, action: &str) -> Result<()> {
        let main = self
            .function
            .filter(|f| f.name == "main")
            .ok_or("effect.runtime_scope")?;
        if !action.is_empty() && !main.effects.iter().any(|e| e == action) {
            return Err(format!("effect.denied {action}"));
        }
        Ok(())
    }

    // Host paths, text payloads and JSON documents all require text. The
    // shallow checker knows a literal's outer shape even without an item
    // type. Leave genuinely dynamic values for the interpreter to check.
    fn text_argument(&self, value: &Expr) -> Result<()> {
        self.expected(value, "str")
    }

    fn method(&self, base: &Expr, method: &str, args: &[Arg]) -> Result<()> {
        if let Some(op) = ByteOp::constructor(base, method, |n| self.locals.contains_key(n)) {
            positional(args, 1)?;
            let input = args[0].value();
            if op == ByteOp::FromHex {
                return self.text_argument(input);
            }
            if let Some(ty) = self.evidence(input) {
                if ty != "T"
                    && ty != "List[int]"
                    && !matches!(types::components(&ty),Some(("List",ref parts)) if parts.len()==1 && self.canonical(parts[0])=="int")
                {
                    return Err("type.expected List[int]".into());
                }
            }
            return Ok(());
        }
        if let Some(name) = base.json_receiver(method, |n| self.locals.contains_key(n)) {
            positional(args, 1)?;
            self.text_argument(args[0].value())?;
            return self.json.borrow_mut().register(self.script, name);
        }
        if let Expr::Field(root, service) = base {
            if matches!(&**root, Expr::Name(n) if n=="runtime") && service != "args" {
                let spec = calls::signature(&format!("runtime.{service}.{method}"))
                    .ok_or_else(|| format!("name.unknown_method {service}.{method}"))?;
                self.effect(spec.effect)?;
                positional(args, spec.params.len())?;
                for (arg, &ty) in args.iter().zip(spec.params) {
                    if ty == "str" {
                        self.text_argument(arg.value())?;
                    } else {
                        let value = arg.value();
                        if matches!(
                            value.ungrouped(),
                            Expr::Dict | Expr::List(_) | Expr::Tuple(_) | Expr::Range(..)
                        ) || self
                            .evidence(value)
                            .is_some_and(|t| self.canonical(&t) != ty)
                        {
                            return Err(format!("type.expected {ty}"));
                        }
                        self.expected(value, ty)?;
                    }
                }
                return Ok(());
            }
        }
        self.value(base)?;
        if matches!(method, "to_utf8" | "bytes" | "to_hex" | "len") {
            match self.evidence(base).as_deref() {
                Some(ty) if ByteOp::method(self.canonical(ty), method).is_some() => {
                    return positional(args, 0)
                }
                None | Some("T") if args.is_empty() => return Ok(()),
                _ => {}
            }
        }
        if method == "to_json" {
            if let Some(ty) = self.hint(base) {
                if !self.script.custom_to_json(ty) {
                    positional(args, 0)?;
                    self.json.borrow_mut().check_output(self.script, ty)?;
                    return Ok(());
                }
            } else if self.is_bytes(base) {
                return Err("json.unsupported_type Bytes".into());
            } else if args.is_empty() {
                // A loop variable or pattern can have only a runtime type.
                return Ok(());
            }
        }
        if self.is_bytes(base) {
            if method == "get" {
                positional(args, 1)?;
                return self.sequence_index(args[0].value(), true);
            }
            if method.ends_with('!') {
                return Err("edit.immutable Bytes".into());
            }
            return Err(format!("name.unknown_method Bytes.{method}"));
        }
        if method.ends_with('!') {
            self.writable(base)?;
        }
        if let Some(owner) = self
            .evidence(base)
            .filter(|ty| self.script.records.contains_key(ty))
        {
            let name = format!("{owner}.{method}");
            let f = self
                .script
                .functions
                .get(&name)
                .ok_or_else(|| format!("name.unknown_method {name}"))?;
            return arguments(self, &f.params, args, None);
        }
        let arity = match method {
            "sort" | "sort!" => 0,
            "get" | "push!" => 1,
            "insert!" => 2,
            _ => {
                let mut error = format!("name.unknown_method {method}");
                for f in self.script.functions.values() {
                    if f.name.split_once('.').is_some_and(|(_, key)| key == method) {
                        match arguments(self, &f.params, args, None) {
                            Ok(()) => return Ok(()),
                            Err(e) => error = e,
                        }
                    }
                }
                return Err(error);
            }
        };
        positional(args, arity)?;
        match method {
            "get" => self.check_index(base, args[0].value()),
            "push!" => self.expect_list_item(base, args[0].value()),
            "insert!" => {
                self.expected(args[0].value(), "int")?;
                self.expect_list_item(base, args[1].value())
            }
            _ => Ok(()),
        }
    }

    fn interpolation(&self, text: &str) -> Result<()> {
        eval::template(text, self.function.map_or(0, |f| f.line), |part| {
            let require_local = |name: &str| {
                if self.locals.contains_key(name) {
                    Ok(())
                } else {
                    Err(format!("name.unknown_variable {name}"))
                }
            };
            let field = match part {
                eval::Fragment::Text(_) => return Ok(()),
                eval::Fragment::Local(name) => {
                    require_local(name)?;
                    Expr::Name(name.to_owned())
                }
                eval::Fragment::Field(name, path) => {
                    require_local(&name)?;
                    self.value(&path)?;
                    path
                }
            };
            if let Some(input) = self.scalar_input(&field) {
                input.text()?;
            }
            Ok(())
        })
    }

    // A literal collection is never a scalar, even when it is empty or
    // its element type is unknown. An opaque generic item may be a scalar.
    fn scalar_input(&self, value: &Expr) -> Option<eval::ScalarInput> {
        use eval::ScalarInput::*;
        match value.ungrouped() {
            Expr::List(_)
            | Expr::Tuple(_)
            | Expr::Dict
            | Expr::DictFor(..)
            | Expr::Each(..)
            | Expr::Range(..) => return Some(Other),
            Expr::Call(base, _) if matches!(base.as_ref(), Expr::Name(tag) if matches!(tag.as_str(), "Some" | "Ok" | "Err")) => {
                return Some(Other)
            }
            Expr::Name(name)
                if self.shapes.contains_key(name)
                    || self.empty_collection(name)
                    || self.untyped_absence(value) =>
            {
                return Some(Other);
            }
            e if e.is_runtime_args() => return Some(Other),
            _ => {}
        }
        Some(match self.canonical(&self.evidence(value)?) {
            "int" => Int,
            "str" => Str,
            "bool" => Bool,
            "Bytes" => Bytes,
            "T" => return None,
            _ => Other,
        })
    }

    fn iteration(&self, names: &[String], sources: &[Expr]) -> Result<Self> {
        for source in sources {
            self.value(source)?;
        }
        let mut inner = self.nested();
        for n in names {
            inner.bind(n, false, None)?;
        }
        self.loop_evidence(&mut inner, names, sources)?;
        if sources
            .iter()
            .all(|e| matches!(e.ungrouped(), Expr::Range(_, None, _)))
        {
            return Err("loop.unbounded".into());
        }
        Ok(inner)
    }

    fn is_bytes(&self, base: &Expr) -> bool {
        self.evidence(base)
            .is_some_and(|ty| self.canonical(&ty) == "Bytes")
    }

    fn sequence_index(&self, key: &Expr, bytes: bool) -> Result<()> {
        if let Expr::If(_, yes, no) = key.ungrouped() {
            self.sequence_index(yes, bytes)?;
            self.sequence_index(no, bytes)?;
            if self.is_range(yes) && self.scalar(no) == Some("int")
                || self.is_range(no) && self.scalar(yes) == Some("int")
            {
                return Err("type.index_mismatch".into());
            }
            return Ok(());
        }
        if self.is_range(key) {
            return Ok(());
        }
        if let Some(input) = self.scalar_input(key) {
            if input.name() != Some("int") {
                if bytes {
                    return Err("type.expected int or range".into());
                }
                let actual = self.evidence(key).unwrap_or_else(|| "non-integer".into());
                return Err(format!(
                    "type.list_index expected int or range got {actual}"
                ));
            }
        }
        Ok(())
    }

    // Only check operators when their operand types are known independently
    // of execution. A constrained int is still an integer for this decision.
    fn scalar(&self, e: &Expr) -> Option<&'static str> {
        self.scalar_input(e)?.name()
    }

    fn arithmetic(&self, a: &Expr, op: &str, b: &Expr) -> Result<()> {
        let operand = |value| match self.scalar_input(value) {
            Some(eval::ScalarInput::Other) => Err(format!("type.arithmetic {op}")),
            input => Ok(input.and_then(eval::ScalarInput::name)),
        };
        let (Some(left), Some(right)) = (operand(a)?, operand(b)?) else {
            return Ok(());
        };
        match (left, op, right) {
            ("int", "/", "int") => Err(INTEGER_DIVISION.into()),
            ("int", "+" | "-" | "*" | "//" | "%", "int") | ("str", "+", "str") => Ok(()),
            _ => Err(format!("type.arithmetic {left} {op} {right}")),
        }
    }

    fn comparison(&self, a: &Expr, op: &str, b: &Expr) -> Result<()> {
        if matches!(op, "in" | "not in") {
            self.membership(b, a)?;
        }
        let side = |operand| match self.scalar_input(operand) {
            Some(eval::ScalarInput::Other) if matches!(op, "<" | "<=" | ">" | ">=") => {
                Err("type.comparison".to_owned())
            }
            input => Ok(input.and_then(eval::ScalarInput::name)),
        };
        let right = side(b)?;
        let left = side(a)?;
        let Some(right) = right else {
            return Ok(());
        };
        if matches!(op, "in" | "not in") {
            if right == "Bytes" {
                if left.is_some_and(|ty| ty != "int") {
                    return Err("type.expected int".into());
                }
                return Ok(());
            }
            return Err(format!(
                "type.membership expected a collection after {op}, got {right}"
            ));
        }
        let Some(left) = left else {
            return Ok(());
        };
        if left != right || (matches!(left, "bool" | "Bytes") && !matches!(op, "==" | "!=")) {
            return Err(format!("type.comparison {left} {op} {right}"));
        }
        Ok(())
    }

    fn value(&self, value: &Expr) -> Result<()> {
        use Expr::*;
        if let Some((name, arg, _)) = self.script.rule_test(value) {
            self.value(arg)?;
            return self.expected(arg, &self.script.rules[name].target);
        }
        match value {
            Int(_) | Bool(_) | Dict => (),
            Str(s) => self.interpolation(s)?,
            Name(n) if self.locals.contains_key(n) => (),
            Name(n) if n.starts_with(|c: char| c.is_ascii_uppercase()) => self.direct(n, &[])?,
            Name(n) => return Err(format!("name.unknown_variable {n}")),
            Field(..) if value.is_runtime_args() => self.effect("")?,
            Field(e, key) => {
                self.value(e)?;
                if let Some(fields) = self.evidence(e).and_then(|ty| self.script.records.get(&ty)) {
                    if !fields.iter().any(|p| p.name == *key) {
                        return Err(format!("name.unknown_field {key}"));
                    }
                }
            }
            Unary(op, e) => {
                self.value(e)?;
                self.expected(e, if op == "not" { "bool" } else { "int" })?;
            }
            Cast(e, target) => {
                // In x + y -> str the cast applies to each term. In
                // (x + y) -> str the addition must type-check on its own.
                for (head, subtract) in eval::cast_terms(e, target)? {
                    self.value(head)?;
                    if subtract.is_empty() {
                        if let Some(input) = self.scalar_input(head) {
                            input.cast(target)?;
                        }
                    } else {
                        self.expected(head, "int")?;
                        for right in subtract {
                            self.value(right)?;
                            self.expected(right, "int")?;
                        }
                    }
                }
            }
            Group(e) => self.value(e)?,
            Binary(a, op, b) if matches!(op.as_str(), "and" | "or") => {
                for operand in [a, b] {
                    self.value(operand)?;
                    self.expected(operand, "bool")?;
                }
            }
            Binary(a, op, b) => {
                self.value(a)?;
                self.value(b)?;
                self.arithmetic(a, op, b)?;
            }
            Index(a, b) => {
                self.value(a)?;
                self.check_index(a, b)?;
                self.value(b)?;
            }
            Compare(first, tail) => {
                self.value(first)?;
                let mut left = first.as_ref();
                let mut common = self.item_type(first)?;
                for (op, e) in tail {
                    self.value(e)?;
                    let right = self.item_type(e)?;
                    if let (Some(a), Some(b)) = (&common, &right) {
                        if matches!(op.as_str(), "==" | "!=") {
                            // A middle [] may borrow an element type but
                            // cannot erase a constraint from an earlier pair.
                            common = Some(a.comparison(op, b)?);
                            left = e;
                            continue;
                        }
                    }
                    if matches!(op.as_str(), "<" | ">" | "<=" | ">=")
                        && [common.as_ref(), right.as_ref()]
                            .into_iter()
                            .flatten()
                            .any(|t| {
                                t.contains_wrapper() || t.collection() || *t == typed::Type::Range
                            })
                    {
                        return Err("type.comparison".into());
                    }
                    self.comparison(left, op, e)?;
                    common = right;
                    left = e;
                }
            }
            Range(start, end, _) => {
                self.value(start)?;
                self.expected(start, "int")?;
                if let Some(e) = end {
                    self.value(e)?;
                    self.expected(e, "int")?;
                }
            }
            If(test, yes, no) => {
                self.value(test)?;
                self.expected(test, "bool")?;
                self.value(yes)?;
                self.value(no)?;
                self.check_branches(yes, no)?;
            }
            List(items) | Tuple(items) => {
                for e in items {
                    self.value(e)?;
                }
                if matches!(value, List(_)) && items.len() > 1 {
                    self.check_list_items(items)?;
                }
            }
            Each(name, source) => {
                self.value(source)?;
                match variant_arity(name) {
                    Some(1) => (),
                    Some(_) => return Err("call.arity".into()),
                    None => {
                        let params = self.parameters(name)?;
                        arity(params, 1)?;
                        if let Some(f) = self.script.functions.get(name).filter(|f| !f.generic_item)
                        {
                            let item = &f.typed_params()[0].ty;
                            self.expected(source, &format!("List[{item}]"))?;
                        }
                    }
                }
            }
            DictFor(names, sources, k, v) => {
                let inner = self.iteration(names, sources)?;
                inner.value(k)?;
                inner.check_dictionary_key(None, k)?;
                inner.value(v)?;
            }
            Call(callee, args) => {
                let input = match &**callee {
                    Field(base, method) => match &**base {
                        Field(root, service) if matches!(&**root, Name(n) if n == "runtime") => {
                            stream::Input::method(service, method)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(input) = input {
                    self.effect("files.read")?;
                    positional(args, 3)?;
                    let Name(step) = args[2].value() else {
                        return Err("stream.reducer".into());
                    };
                    self.script.reducer(step, input)?;
                    self.value(args[0].value())?;
                    return self.value(args[1].value());
                }
                match &**callee {
                    Name(n) => self.direct(n, args)?,
                    Field(base, method) => self.method(base, method, args)?,
                    _ => return Err("type.callee".into()),
                }
                for arg in args {
                    self.value(arg.value()).map_err(|e| arg.located(e))?;
                }
                if let (Some(_), Name(n), [arg]) = (self.function, callee.as_ref(), args.as_slice())
                {
                    if let (Some(from), Some(to)) =
                        (self.producer(arg.value()), contracts::local(self.script, n))
                    {
                        self.links.borrow_mut().verify(self.script, from, to)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn block(&mut self, body: &Block) -> Result<()> {
        self.block_result(body, Output::Statement)
    }

    fn block_result(&mut self, body: &Block, output: Output<&str>) -> Result<()> {
        for (i, row) in body.iter().enumerate() {
            let result = if i + 1 == body.len() {
                output
            } else {
                Output::Statement
            };
            self.statement(row, result).map_err(|e| {
                if e.starts_with(|c: char| c.is_ascii_digit()) {
                    e
                } else {
                    format!("{} {e}", row.line)
                }
            })?;
        }
        Ok(())
    }

    // Source-only bodies can contain statements outside the typed subset.
    // An annotated List[List[T]] still gives us T, even for an empty list.
    fn mapped_result(&self, source: &Expr) -> Option<EachMode> {
        let mut ty = self.hint(source)?;
        for _ in 0..2 {
            let item = ty.strip_prefix("List[")?.strip_suffix(']')?.trim();
            ty = self.script.resolve_alias(item);
        }
        // hint(Call) can still contain the callee's unbound T. Only
        // lowering the call can determine the caller's concrete item.
        if ty == "T" {
            return None;
        }
        Some(if ty.starts_with("Result[") {
            EachMode::Propagate
        } else {
            EachMode::Values
        })
    }

    fn site(&self, line: usize) -> Site {
        Site {
            module: self.function.and_then(|f| f.standard),
            line,
            index: 0,
        }
    }

    fn collection(&self, ty: &str) -> Option<String> {
        let ty = self.canonical(ty);
        (ty.starts_with("List[") || ty.starts_with("Dict[")).then(|| ty.to_owned())
    }

    // Work out all destination types before any name shadows an outer one.
    // A rest keeps the list's domain. A fixed position takes one element,
    // which can itself be a restricted list or dictionary.
    fn projections(
        &self,
        names: &[Pattern],
        value: &Expr,
        guarded: Option<&dictionaries::Evidence>,
    ) -> Result<Option<Vec<Projection>>> {
        let ty = match guarded {
            Some(dictionaries::Evidence::Value(t)) => Some(t.clone()),
            Some(dictionaries::Evidence::PartialTuple(_)) => None,
            _ => self.evidence(value),
        };
        let known = ty.as_deref().map(|t| self.canonical(t));
        let mut projected = match (known, known.and_then(types::components)) {
            (Some(list), Some(("List", fields))) if fields.len() == 1 => names
                .iter()
                .map(|pat| match pat {
                    Pattern::Rest(_) => Projection::Known(list.to_owned()),
                    _ => Projection::Known(fields[0].to_owned()),
                })
                .collect(),
            (_, shape) => {
                let mut fields = match (guarded, shape) {
                    (Some(dictionaries::Evidence::PartialTuple(fields)), _) => fields.clone(),
                    (_, Some(("Tuple", fields))) => fields
                        .into_iter()
                        .map(|t| Projection::Known(t.to_owned()))
                        .collect(),
                    (_, None) => {
                        let Some(fields) = self.partial_tuple(value) else {
                            return Ok(None);
                        };
                        fields
                    }
                    _ => return Ok(None),
                };
                self.tuple_slots(names, &mut fields)?;
                if fields.len() != names.len() {
                    return Err("pattern.arity".into());
                }
                fields
            }
        };
        for (pat, slot) in names.iter().zip(&mut projected) {
            if matches!(pat, Pattern::Wild) || matches!(pat, Pattern::Rest(n) if n == "_") {
                *slot = Projection::default();
            }
        }
        Ok(projected
            .iter()
            .any(|slot| !matches!(slot, Projection::Unknown))
            .then_some(projected))
    }

    fn tuple_slots(&self, names: &[Pattern], fields: &mut Vec<Projection>) -> Result<()> {
        if let Some(i) = names.iter().position(|p| matches!(p, Pattern::Rest(_))) {
            let Some(span) = bindings::rest_span(names.len(), i, fields.len()) else {
                return Err("pattern.arity".into());
            };
            let middle = &fields[span.clone()];
            rest_item(i, middle.iter().map(|field| field.shape(self.script)))?;
            let rest = middle
                .first()
                .and_then(Projection::declared)
                .and_then(|first| {
                    if !middle.iter().all(|t| {
                        t.declared().is_some_and(|t| {
                            self.script.same_field_type(first, t, &mut BTreeSet::new())
                        })
                    }) {
                        return None;
                    }
                    let list = format!("List[{first}]");
                    self.script.validate_type(&list).ok()?;
                    Some(list)
                });
            fields.splice(span, [rest.map_or(Projection::Unknown, Projection::Known)]);
        }
        Ok(())
    }

    fn untyped_absence(&self, value: &Expr) -> bool {
        needs_option_context(value, &|name| {
            !self.locals.contains_key(name) && !self.script.variants.contains_key(name)
        })
    }

    fn list_payload(&self, value: &Expr, guarded: Option<&dictionaries::Evidence>) -> bool {
        if let Some(dictionaries::Evidence::Value(ty)) = guarded {
            return self.canonical(ty).starts_with("List[");
        }
        // [] has no element type but is still a list. This also covers
        // Ok, whose error type may be supplied by the enclosing function.
        let payload = match value.ungrouped() {
            Expr::Call(base, args)
                if matches!(base.as_ref(), Expr::Name(n) if n=="Some" || n=="Ok")
                    && args.len() == 1 =>
            {
                args[0].value()
            }
            other => other,
        };
        matches!(payload.ungrouped(), Expr::List(_))
            || self
                .evidence(payload)
                .is_some_and(|ty| self.canonical(&ty).starts_with("List["))
    }

    // A bare else return forwards the original failure. A replacement
    // expression, by contrast, has its own check against the result type.
    fn propagation(&self, value: &Expr) -> Result<()> {
        use typed::Type;
        let Some(f) = self.function else {
            return Ok(());
        };
        let source = match value {
            Expr::Each(name, _) => {
                let owner = self.script.owner(name);
                let Some(step) = owner.functions.get(name) else {
                    return Ok(());
                };
                // Direct each stops only on Result. Other mappings can
                // still have a fallback for list destructuring.
                let Ok(ty @ Type::Result(..)) = Type::declared(owner, &step.result) else {
                    return Ok(());
                };
                ty
            }
            _ => {
                let Some(source @ (Type::Result(..) | Type::Option(_))) = self.item_type(value)?
                else {
                    return Ok(());
                };
                source
            }
        };
        // Concrete generic arguments may be known only at specialization.
        if let Ok(result) = Type::declared(self.script, f.body_result()) {
            source.check_propagation(&result)?;
        }
        Ok(())
    }

    // A projection keeps the payload evidence of its own field, even
    // when the other fields do not have a printable type yet.
    fn keep_shapes(&mut self, names: &[Pattern], ty: &typed::Type) -> Result<()> {
        use typed::Type;
        let mut remaining = crate::MAX_SOURCE;
        ty.charge_shape(&mut remaining)?;
        for (i, pat) in names.iter().enumerate() {
            let Pattern::Bind(name) = pat else { continue };
            let field = match ty {
                _ if names.len() == 1 => ty,
                Type::Tuple(fields) if names.len() == fields.len() => &fields[i],
                Type::List(item) => item,
                _ => continue,
            };
            if field.contains_wrapper() || field.collection() {
                self.shapes.insert(name.clone(), field.clone());
            }
        }
        Ok(())
    }

    // A fallback supplies a value only on failure. Its type must agree
    // with an existing success, even if this input always succeeds.
    fn binding_type(
        &self,
        value: &Expr,
        fallback: Option<&Fallback>,
        declared: Option<&str>,
        mutable: bool,
    ) -> Result<Option<typed::Type>> {
        let Some(input) = self.item_type(value)? else {
            return Ok(None);
        };
        let Some(fallback) = fallback else {
            return Ok(
                (input.contains_wrapper() || (!mutable && input.collection())).then_some(input),
            );
        };
        let Some(payload) = input.payload() else {
            return Ok(None);
        };
        let mut item = payload.clone();
        if let Fallback::Value(expr) = fallback {
            if let Some(other) = self.item_type(expr)? {
                item = item
                    .common(&other)
                    .ok_or_else(|| format!("type.expected {item}"))?;
            }
        }
        if let Some(name) = declared {
            if let Ok(target) = typed::Type::declared(self.script, name) {
                if !item.fits(&target) {
                    return Err(format!("type.expected {name}"));
                }
            }
        }
        Ok(Some(item))
    }

    fn match_pattern(&mut self, pat: &Pattern, ty: &typed::Type) -> Result<()> {
        match pat {
            Pattern::Literal(expr) => {
                self.value(expr)?;
                self.expected(expr, &ty.to_string())
            }
            Pattern::Variant(tag, fields) => {
                let tags = ty.constructors(self.script)?;
                let types = tags
                    .get(tag)
                    .ok_or_else(|| format!("match.pattern {tag}"))?;
                if fields.len() != types.len() {
                    return Err(format!("pattern.arity {tag}"));
                }
                for (field, t) in fields.iter().zip(types) {
                    self.match_pattern(field, t)?;
                }
                Ok(())
            }
            Pattern::Bind(n) => {
                let name = ty.to_string();
                // IR record numbers and uninhabited fields are not type names.
                let known = typed::Type::declared(self.script, &name).ok().as_ref() == Some(ty);
                self.bind(n, false, known.then_some(&name))?;
                if !known && ty.contains_wrapper() {
                    self.shapes.insert(n.clone(), ty.clone());
                }
                Ok(())
            }
            _ => self.pattern(pat, false, None),
        }
    }

    fn statement(&mut self, row: &Statement, output: Output<&str>) -> Result<()> {
        if output.required()
            && matches!(
                row.kind,
                Stmt::Assign(..)
                    | Stmt::Let { .. }
                    | Stmt::BindBlock(..)
                    | Stmt::Edit(..)
                    | Stmt::Each(..)
            )
        {
            return Err("block.missing_value".into());
        }
        match &row.kind {
            Stmt::Let {
                mutable,
                names,
                ty,
                value,
                fallback,
            } => {
                self.value(value)?;
                if let (Expr::Each(name, source), Some(_)) = (value, fallback) {
                    let owner = self.script.owner(name);
                    if owner
                        .functions
                        .get(name)
                        .is_some_and(|f| f.generic_item && owner.resolve_alias(&f.result) == "T")
                    {
                        let mode = self
                            .mapped_result(source)
                            .unwrap_or(match names.as_slice() {
                                [Pattern::Bind(_) | Pattern::Wild] => EachMode::Propagate,
                                _ => EachMode::Infer,
                            });
                        self.generic_guards.borrow_mut().insert(row.line, mode);
                    }
                }
                if let Some(Fallback::Value(e) | Fallback::Return(Some(e))) = fallback {
                    self.value(e)?;
                    if let (Some(Fallback::Return(_)), Some(f)) = (fallback, self.function) {
                        self.expected(e, f.body_result())?;
                    }
                }
                if let Some(ty) = ty {
                    self.script.validate_type(ty)?;
                    if fallback.is_none() && names.len() == 1 {
                        self.expected(value, ty)?;
                    }
                }
                // An unpack annotation applies to each destination.
                let single = matches!(names.as_slice(), [Pattern::Bind(_) | Pattern::Wild]);
                let inferred = if ty.is_none() || (single && fallback.is_some()) {
                    self.binding_type(value, fallback.as_ref(), ty.as_deref(), *mutable)?
                } else {
                    None
                };
                if ty.is_none()
                    && fallback.is_none()
                    && self.untyped_absence(value)
                    && inferred.as_ref().is_none_or(typed::Type::missing_option)
                {
                    return Err(MISSING_OPTION.into());
                }
                let guarded = fallback
                    .as_ref()
                    .and_then(|recovery| self.guard_payload(value, recovery));
                if matches!(fallback, Some(Fallback::Return(None)))
                    && names.len() > 1
                    && self.list_payload(value, guarded.as_ref())
                {
                    return Err(bindings::SHORT_LIST.into());
                }
                if matches!(fallback, Some(Fallback::Return(None))) {
                    self.propagation(value)?;
                }
                if !single {
                    let slots = self.projections(names, value, guarded.as_ref())?;
                    if let (None, Some(slots)) = (ty, slots) {
                        for (index, (pat, slot)) in names.iter().zip(slots).enumerate() {
                            let collection = slot.declared().and_then(|ty| self.collection(ty));
                            self.pattern(pat, *mutable, collection.as_deref())?;
                            let site = Site {
                                index,
                                ..self.site(row.line)
                            };
                            if let Some(ty) = collection {
                                if *mutable {
                                    self.inferred
                                        .borrow_mut()
                                        .insert(site, Inferred::Collection(ty));
                                }
                            } else if let Pattern::Bind(name) = pat {
                                if let Some(fact) = self.projected_binding(site, slot, *mutable) {
                                    self.dictionaries.insert(name, fact);
                                }
                            }
                        }
                        if let Some(t) = inferred {
                            self.keep_shapes(names, &t)?;
                        }
                        return Ok(());
                    }
                }
                let collection =
                    if *mutable && ty.is_none() && matches!(names.as_slice(), [Pattern::Bind(_)]) {
                        match (&guarded, fallback) {
                            (_, None) => self.evidence(value).and_then(|t| self.collection(&t)),
                            (Some(dictionaries::Evidence::Value(t)), _) => self.collection(t),
                            _ => None,
                        }
                    } else {
                        None
                    };
                if let Some(t) = &collection {
                    self.inferred
                        .borrow_mut()
                        .insert(self.site(row.line), Inferred::Collection(t.clone()));
                }
                let hint =
                    ty.clone()
                        .or(collection)
                        .or_else(|| match (names.as_slice(), fallback) {
                            ([Pattern::Bind(_)], Some(Fallback::Return(_))) if !mutable => {
                                if self.function.is_some_and(|f| f.aggregate && f.generic_item)
                                    && matches!(value.ungrouped(), Expr::Name(n) if n == "first")
                                    && self.hint(value) == Some("Option[T]")
                                {
                                    Some("T".into())
                                } else {
                                    self.decoded_type(value).map(str::to_owned)
                                }
                            }
                            ([_], None) if !mutable => match self.hint(value) {
                                // A call such as head([2]) has a concrete type. When
                                // forwarding the caller's item instead, keep its T
                                // until we know which encoder the caller supplied.
                                Some("T") if matches!(value.ungrouped(), Expr::Call(..)) => {
                                    Some(self.evidence(value).unwrap_or_else(|| "T".into()))
                                }
                                hint => hint.map(str::to_owned),
                            },
                            _ => None,
                        });
                let evidence = match (names.as_slice(), ty, fallback) {
                    ([Pattern::Bind(name)], None, None) => self
                        .dictionary_binding(value, *mutable, row.line, hint.is_some())
                        .map(|fact| (name, fact)),
                    ([Pattern::Bind(name)], None, Some(_)) => guarded.map(|fact| (name, fact)),
                    _ => None,
                };
                // Capture before binding in case the new let shadows its source.
                let origin = match (names.as_slice(), fallback) {
                    ([Pattern::Bind(n)], None) if !mutable => self.producer(value).map(|f| (n, f)),
                    _ => None,
                };
                for pat in names {
                    self.pattern(pat, *mutable, hint.as_deref())?;
                }
                if let Some((name, f)) = origin {
                    self.producers.insert(name.clone(), f);
                }
                if let Some((name, fact)) = evidence {
                    self.dictionaries.insert(name, fact);
                }
                if let (None, Some(t)) = (ty, inferred) {
                    if t.contains_wrapper() || (!*mutable && t.collection()) {
                        self.keep_shapes(names, &t)?;
                    } else if let ([Pattern::Bind(name)], Some(_)) = (names.as_slice(), fallback) {
                        if self.evidence(&Expr::Name(name.clone())).is_some() {
                            return Ok(());
                        }
                        let ty = t.to_string();
                        if typed::Type::declared(self.script, &ty).ok() == Some(t) {
                            self.dictionaries
                                .insert(name, dictionaries::Evidence::Value(ty));
                        }
                    }
                }
            }
            Stmt::BindBlock(n, ty, init) => {
                self.script.validate_type(ty)?;
                if let [Statement {
                    kind: Stmt::Fields(fields),
                    ..
                }] = init.as_slice()
                {
                    let name = self.script.base_type(ty);
                    let params = self
                        .script
                        .records
                        .get(name)
                        .ok_or("type.expected_record")?;
                    arguments(self, params, fields, Some(name))?;
                    for arg in fields {
                        self.value(arg.value()).map_err(|e| arg.located(e))?;
                    }
                } else {
                    self.nested()
                        .block_result(init, Output::Value(self.canonical(ty)))?;
                }
                self.bind(n, false, Some(ty))?;
            }
            Stmt::Assign(place, value) => {
                match place {
                    Expr::Index(row, column) if matches!(row.as_ref(), Expr::Index(..)) => {
                        self.place(row)?;
                        self.writable_index(row)?;
                        self.value(column)?;
                        self.check_index(row, column)?;
                        if let Expr::Index(_, index) = row.as_ref() {
                            if self.is_range(index) || self.is_range(column) {
                                return Err("type.expected int".into());
                            }
                        }
                    }
                    _ => self.place(place)?,
                }
                self.value(value)?;
                if let Expr::Name(name) = place {
                    self.assignment(name, value, row.line)?;
                }
                if let Expr::Index(base, index) = place {
                    if self.evidence(index).as_deref() == Some("int") {
                        self.expect_list_item(base, value)?;
                    } else if self.is_range(index) {
                        if let Some(ty) = self.evidence(base) {
                            if self.canonical(&ty).starts_with("List[") {
                                self.expected(value, &ty)?;
                            }
                        }
                    }
                }
                self.dictionary_write(place, value, row.line)?;
            }
            Stmt::Edit(place, key, yes, no) => {
                if !matches!(place, Expr::Index(..)) {
                    return Err("edit.target".into());
                }
                self.place(place)?;
                self.edit_body(place, key, row.line, yes)?;
                self.nested().block(no)?;
            }
            Stmt::Return(value, fields) => {
                self.value(value)?;
                if let Some(f) = self.function {
                    self.expected(value, f.body_result())?;
                }
                if !fields.is_empty() {
                    let owner = self
                        .function
                        .filter(|f| f.name.ends_with('!'))
                        .and_then(|f| f.name.split_once('.'))
                        .ok_or("edit.invalid_return")?
                        .0;
                    // Reject explicit Err patches even on paths no example executes.
                    // An indirect result is still checked before committing the receiver.
                    if matches!(value.ungrouped(), Expr::Call(callee, _) if matches!(callee.ungrouped(), Expr::Name(n) if n == "Err"))
                    {
                        return Err("edit.invalid_return".into());
                    }
                    self.fields(owner, fields)?;
                }
            }
            Stmt::Fields(_) => return Err("syntax.fields".into()),
            Stmt::Expr(e) => {
                self.value(e)?;
                if let Some(ty) = output.ty() {
                    self.expected(e, ty)?;
                }
            }
            Stmt::If(test, yes, no) => {
                self.value(test)?;
                self.expected(test, "bool")?;
                if output.required() && no.is_empty() {
                    return Err("if.missing_else".into());
                }
                self.nested().block_result(yes, output)?;
                self.nested().block_result(no, output)?;
            }
            Stmt::While(spec) => self.while_loop(spec, output)?,
            Stmt::Break(expr) => match (self.loop_value.as_ref().ok_or("loop.outside")?, expr) {
                (Output::Statement | Output::Item(_), None) => {}
                (Output::Value(ty) | Output::Item(ty), Some(value)) => {
                    self.value(value)?;
                    self.expected(value, ty)?;
                }
                _ => return Err("loop.break_value".into()),
            },
            Stmt::Continue => {
                self.loop_value.as_ref().ok_or("loop.outside")?;
            }
            Stmt::For(names, sources, body) => {
                let mut inner = self.iteration(names, sources)?;
                inner.loop_value = Some(Output::Statement);
                let item = match output.ty().and_then(types::components) {
                    Some(("List", parts)) if parts.len() == 1 => {
                        Output::Item(self.canonical(parts[0]))
                    }
                    _ => Output::Statement,
                };
                inner.block_result(body, item)?;
            }
            Stmt::Match(value, arms) => {
                self.value(value)?;
                let subject = self.item_type(value)?;
                for (pat, guard, body) in arms {
                    let mut inner = self.nested();
                    if let Some(ty) = &subject {
                        inner.match_pattern(pat, ty)?;
                    } else {
                        inner.pattern(pat, false, None)?;
                    }
                    if let Some(e) = guard {
                        inner.value(&e.expr)?;
                        inner.expected(&e.expr, "bool")?;
                    }
                    inner.block_result(body, output)?;
                }
                if let Some(ty) = subject {
                    ty.check_match(self.script, arms)?;
                }
            }
            Stmt::Each(body) => {
                let p = self
                    .function
                    .filter(|f| f.aggregate)
                    .and_then(|f| f.params.first())
                    .ok_or("agg.outside")?;
                let mut inner = self.nested();
                inner.loop_value = Some(Output::Statement);
                inner.bind(&p.name, false, Some(&p.ty))?;
                inner.block(body)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(source: &str, code: &str) {
        let error = Script::parse(source).unwrap_err();
        assert!(
            error.contains(code),
            "{source}\nexpected {code}, got {error}"
        );
    }

    #[test]
    fn unexecuted_calls_still_require_valid_signatures_and_names() {
        for (call, code) in [
            ("missing()", "name.unknown_function missing"),
            ("add()", "call.arity"),
            ("add(x: 1, n: 2)", "call.unknown_argument n"),
            ("add(1, x: 2)", "call.duplicate_argument"),
            ("add(false)", "type.expected int"),
            ("each missing in []", "name.unknown_function missing"),
            ("split('abc')", "call.arity"),
            ("Some(1, 2)", "call.arity"),
            ("'bad {oops}'", "name.unknown_variable oops"),
            ("[1].missing()", "name.unknown_method missing"),
        ] {
            rejected(
                &format!(
                    "fn add(x: int, y: int = 1) -> int:\n\tif false:\n\t\t{call}\n\treturn x + y"
                ),
                code,
            );
        }
    }

    #[test]
    fn known_scalar_errors_do_not_depend_on_execution_or_lowering() {
        for (src, code) in [
            (
                "fn f() -> bool:\n\treturn true or 0 < 'x'",
                "type.comparison int < str",
            ),
            (
                "fn f() -> int:\n\tlet a = true + true\n\treturn 0",
                "type.arithmetic bool + bool",
            ),
            (
                "fn f(x: int) -> int where result == false:\n\treturn x",
                "type.comparison int == bool",
            ),
            (
                "fn f(x: int) -> bool:\n\treturn 0 < x < true",
                "type.comparison int < bool",
            ),
            (
                "fn f() -> str:\n\treturn (42 + 'abc') -> str",
                "type.arithmetic int + str",
            ),
            (
                "fn f() -> int:\n\treturn false -> int",
                "type.cast bool -> int",
            ),
        ] {
            rejected(src, code);
        }
    }

    #[test]
    fn simple_return_types_are_checked_before_execution() {
        rejected("fn f() -> bool:\n\treturn 123", "type.expected bool");
        rejected("fn f() -> int:\n\treturn 'abc'", "type.expected int");
        rejected(
            "fn f() -> int:\n\treturn if true: 1 else: false",
            "type.expected int",
        );
        rejected("fn f(x: int) -> bool:\n\treturn (x)", "type.expected bool");
        rejected("fn main() -> Unit:\n\treturn 0", "type.expected Unit");
        Script::parse("type Small = int in 1..=4\nfn f(n: Small) -> int:\n\treturn n").unwrap();
    }

    #[test]
    fn declared_receiver_and_record_fields_are_checked_even_in_dead_code() {
        let head="type Row:\n\tx: int\n\ty: int\nfn Row.read() -> int:\n\treturn self.x\nfn f(row: Row) -> int:\n\tif false:\n";
        for (body, code) in [
            ("row.missing()", "name.unknown_method Row.missing"),
            ("row.read(1)", "call.arity"),
            ("row.y = 0", "edit.immutable row"),
            ("let r: Row\n\t\t\tx: 1", "call.arity"),
            ("let r: Row\n\t\t\tx: 1\n\t\t\tz: 2", "name.unknown_field z"),
        ] {
            rejected(&format!("{head}\t\t{body}\n\treturn row.read()"), code);
        }
    }

    #[test]
    fn nested_writes_obey_the_innermost_binding() {
        for write in ["a = []", "a[0] = 2", "a.push!(2)", "a.sort!()"] {
            rejected(
                &format!("fn f() -> int:\n\tlet a = [1]\n\tif false:\n\t\t{write}\n\treturn 0"),
                "4 edit.immutable a",
            );
        }
        Script::parse(
            "fn f() -> int:\n\tlet x = 1\n\tif true:\n\t\tvar x = 2\n\t\tx = 3\n\treturn x",
        )
        .unwrap();
        rejected(
            "fn f() -> int:\n\tif false:\n\t\tlet x = 1\n\treturn x",
            "name.unknown_variable x",
        );
    }

    #[test]
    fn runtime_requires_the_main_body_and_specific_permissions() {
        rejected(
            "fn f() -> int:\n\tif false:\n\t\truntime.args\n\treturn 0",
            "effect.runtime_scope",
        );
        rejected(
            "fn main() -> Unit uses [files.read]:\n\tif false:\n\t\truntime.out.write('x')",
            "effect.denied console.write",
        );
        rejected(
            "fn main() -> Unit uses [console.write]:\n\truntime.files.read_lines('x')",
            "effect.denied files.read",
        );
        rejected("fn main() -> Unit:\n\tmain()", "effect.entry_call");
    }

    #[test]
    fn defaults_examples_and_contracts_have_distinct_scopes() {
        rejected(
            "fn f(x: int = y, y: int = 7) -> int:\n\treturn x",
            "name.unknown_variable y",
        );
        rejected(
            "fn f(x: int) -> int:\n\texamples:\n\t\t1 => x\n\treturn x",
            "name.unknown_variable x",
        );
        rejected("type Tally:\n\tn: int\nfn Tally.read() -> int where before.n == after.n:\n\treturn after.n","name.unknown_variable after");
        Script::parse("fn f(x: int, y: int = x) -> int where result == y:\n\texamples:\n\t\t1 => 1\n\treturn y").unwrap();
    }
}
