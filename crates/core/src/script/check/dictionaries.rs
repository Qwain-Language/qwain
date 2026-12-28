//! Collect evidence at writes in the lexical checker. All paths contribute,
//! even a loop with no iterations. Never execute a value to discover its type.
use super::bindings::{Inferences, Inferred, Site};
use super::{types, BTreeMap, BTreeSet, ByteOp, Expr, Fallback, RefCell, Result, Scope, Script};

#[derive(Clone)]
pub(super) enum Evidence {
    Empty(Site),
    EmptyList(Site),
    // An immutable empty literal has no writes. Its uses can supply a type.
    Literal(Site, &'static str),
    PartialTuple(Vec<Option<String>>),
    Value(String),
    Scalar(String, usize),
    Range,
    WrappedRange,
}

// An empty list reveals the outer kind, but guessing its element type
// would make the result depend on which branch the checker visited first.
pub(super) enum Item {
    Known(String),
    Needs(&'static str),
    Encoded,
}

impl Item {
    fn kind(&self) -> &str {
        match self {
            Self::Known(ty) => types::components(ty).map_or(ty.as_str(), |(name, _)| name),
            Self::Needs(kind) => kind,
            Self::Encoded => "T.to_json()",
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Known(ty) => ty,
            Self::Needs(kind) => kind,
            Self::Encoded => "T.to_json()",
        }
    }

    fn compatible(&self, script: &Script, other: &Self) -> bool {
        match (self, other) {
            (Self::Encoded, _) | (_, Self::Encoded) => true,
            (Self::Known(a), Self::Known(b)) => script.same_field_type(a, b, &mut BTreeSet::new()),
            _ => self.kind() == other.kind(),
        }
    }
}

#[derive(Default)]
pub(super) struct Writes {
    entries: BTreeMap<Site, (usize, Item)>,
    // The expected type at a use is weaker than a write. Keep it out of
    // inferred until every branch has been visited, even a zero-trip loop.
    contexts: Inferences,
}

pub(super) fn finish(writes: Writes, inferred: &mut Inferences) {
    for (site, (_, item)) in writes.entries {
        let binding = match item {
            Item::Known(ty) => Inferred::Collection(format!("Dict[str, {ty}]")),
            Item::Encoded => Inferred::Encoded,
            Item::Needs(_) => continue,
        };
        inferred.insert(site, binding);
    }
    for (site, context) in writes.contexts {
        inferred.entry(site).or_insert(context);
    }
}

#[derive(Clone)]
pub(super) struct Dictionaries<'a> {
    // Branches inherit visible names but share writes to the same declaration.
    locals: BTreeMap<String, Evidence>,
    writes: &'a RefCell<Writes>,
}

impl<'a> Dictionaries<'a> {
    pub(super) fn new(writes: &'a RefCell<Writes>) -> Self {
        Self {
            locals: BTreeMap::new(),
            writes,
        }
    }

    pub(super) fn shadow(&mut self, name: &str) {
        self.locals.remove(name);
    }

    pub(super) fn insert(&mut self, name: &str, evidence: Evidence) {
        if name != "_" {
            self.locals.insert(name.to_owned(), evidence);
        }
    }
}

impl Scope<'_> {
    // Ranges can name slices, but the language has no range annotation.
    // Keep this fact separate from the types allowed in Dict[str, T].
    pub(super) fn is_range(&self, value: &Expr) -> bool {
        match value.ungrouped() {
            Expr::Range(..) => true,
            Expr::Name(n) => matches!(self.dictionaries.locals.get(n), Some(Evidence::Range)),
            Expr::If(_, yes, no) => self.is_range(yes) && self.is_range(no),
            _ => false,
        }
    }

    fn wrapped_range(&self, value: &Expr) -> bool {
        match value.ungrouped() {
            Expr::Name(n) => matches!(
                self.dictionaries.locals.get(n),
                Some(Evidence::WrappedRange)
            ),
            Expr::Call(base, args) if matches!(base.as_ref(), Expr::Name(n) if n == "Some" || n == "Ok") => {
                args.first().is_some_and(|arg| self.is_range(arg.value()))
            }
            _ => false,
        }
    }

    // Both xs[i] and xs.get(i) preserve the list type for slices.
    // Only a known integer index identifies a single list element.
    fn indexed_type(&self, base: &Expr, idx: &Expr) -> Option<String> {
        let ty = self.evidence(base)?;
        if self.canonical(&ty) == "Bytes" {
            return if self.is_range(idx) {
                Some("Bytes".into())
            } else {
                (self.evidence(idx)?.as_str() == "int").then(|| "int".into())
            };
        }
        let (kind, parts) = types::components(&ty)?;
        let item = match (kind, parts.as_slice()) {
            ("List", [_]) if self.is_range(idx) => return Some(ty),
            ("List", [item]) if self.evidence(idx)? == "int" => *item,
            ("Dict", ["str", item]) => *item,
            _ => return None,
        };
        Some(self.canonical(item).to_owned())
    }

    // An else value must match the success payload. An else return
    // leaves only the payload, so the return expression is never evidence.
    pub(super) fn guard_payload(&self, value: &Expr, recovery: &Fallback) -> Option<Evidence> {
        let integer = || Evidence::Value("int".to_owned());
        if self.wrapped_range(value) {
            return Some(Evidence::Range);
        }
        if let Some(ty) = self.evidence(value) {
            let (kind, parts) = types::components(&ty)?;
            if !matches!(kind, "Option" | "Result") {
                return None;
            }
            let payload = self.canonical(parts.first()?);
            return Some(Evidence::Value(payload.to_owned()));
        }
        if matches!(value.ungrouped(), Expr::Cast(_, t) if t == "int") {
            return Some(integer());
        }
        let Fallback::Value(default) = recovery else {
            return None;
        };
        (self.evidence(default)? == "int").then(integer)
    }

    pub(super) fn dictionary_binding(
        &self,
        value: &Expr,
        mutable: bool,
        line: usize,
        known: bool,
    ) -> Option<Evidence> {
        if !mutable && !known {
            let kind = match value.ungrouped() {
                Expr::Dict => Some("Dict["),
                Expr::List(xs) if xs.is_empty() => Some("List["),
                _ => None,
            };
            if let Some(kind) = kind {
                return Some(Evidence::Literal(self.site(line), kind));
            }
        }
        if mutable && matches!(value.ungrouped(), Expr::Dict) {
            return Some(Evidence::Empty(self.site(line)));
        }
        if mutable && !known && matches!(value.ungrouped(), Expr::List(xs) if xs.is_empty()) {
            return Some(Evidence::EmptyList(self.site(line)));
        }
        // The binding already carries an explicit or inferred type.
        if known {
            return None;
        }
        if self.is_range(value) {
            return Some(Evidence::Range);
        }
        if self.wrapped_range(value) {
            return Some(Evidence::WrappedRange);
        }
        match self.evidence(value) {
            Some(ty) if !mutable => Some(Evidence::Value(ty)),
            Some(ty) if matches!(self.canonical(&ty), "int" | "str" | "bool" | "Bytes") => {
                Some(Evidence::Scalar(ty, line))
            }
            None if !mutable => self.partial_tuple(value).map(Evidence::PartialTuple),
            _ => None,
        }
    }

    // Record a requirement at the declaration, including uses in nested
    // scopes. Never feed a partial answer back into evidence(): all paths
    // must have a chance to contribute before either engine sees it.
    pub(super) fn contextual_literal(&self, name: &str, ty: &str) {
        let (site, prefix) = match self.dictionaries.locals.get(name) {
            Some(&Evidence::Literal(site, prefix)) => (site, prefix),
            Some(&Evidence::Empty(site)) => (site, "Dict["),
            Some(&Evidence::EmptyList(site)) => (site, "List["),
            _ => return,
        };
        if ty.starts_with(prefix) {
            self.dictionaries
                .writes
                .borrow_mut()
                .contexts
                .entry(site)
                .and_modify(|previous| {
                    if matches!(previous, Inferred::Collection(t)
                        if !self.script.same_field_type(t, ty, &mut BTreeSet::new()))
                    {
                        *previous = Inferred::Ambiguous;
                    }
                })
                .or_insert_with(|| Inferred::Collection(ty.to_owned()));
        }
    }

    pub(super) fn empty_collection(&self, name: &str) -> bool {
        matches!(
            self.dictionaries.locals.get(name),
            Some(Evidence::Literal(..) | Evidence::Empty(_) | Evidence::EmptyList(_))
        )
    }

    // One unknown field (e.g. []) must not erase a sibling's domain.
    pub(super) fn partial_tuple(&self, value: &Expr) -> Option<Vec<Option<String>>> {
        match value.ungrouped() {
            Expr::Name(name) => match self.dictionaries.locals.get(name)? {
                Evidence::PartialTuple(fields) => Some(fields.clone()),
                _ => None,
            },
            Expr::Tuple(items) if items.len() >= 2 => self.tuple_fields(items),
            _ => None,
        }
    }

    fn tuple_fields(&self, items: &[Expr]) -> Option<Vec<Option<String>>> {
        // A chain of (previous, previous) can double the inferred type at
        // every step. Bound it before allocating the joined representation.
        let mut remaining = crate::MAX_SOURCE;
        items
            .iter()
            .map(|item| {
                let field = self.evidence(item);
                remaining = remaining.checked_sub(2 + field.as_ref().map_or(0, String::len))?;
                Some(field)
            })
            .collect()
    }

    // A later element can use the first element's context. For example,
    // [] fits List[int] in [[1], []], but cannot be an int in [0, []].
    // Check nested literals without requiring them to supply a type.
    fn fits_item(&self, value: &Expr, expected: &str) -> bool {
        let expected = self.canonical(expected);
        match value.ungrouped() {
            Expr::If(_, yes, no) => self.fits_item(yes, expected) && self.fits_item(no, expected),
            Expr::List(xs) => {
                let Some(("List", parts)) = types::components(expected) else {
                    return false;
                };
                matches!(parts.as_slice(), [item] if xs.iter().all(|x| self.fits_item(x, item)))
            }
            Expr::Dict => expected.starts_with("Dict["),
            Expr::Name(n) if n == "None" && !self.locals.contains_key(n) => {
                expected.starts_with("Option[")
            }
            Expr::Call(base, args) if matches!(base.as_ref(), Expr::Name(n) if n == "Some") => {
                let Some(("Option", parts)) = types::components(expected) else {
                    return false;
                };
                matches!((parts.as_slice(), args.as_slice()), ([item], [arg]) if self.fits_item(arg.value(), item))
            }
            _ => self.evidence(value).is_some_and(|ty| {
                self.script
                    .same_field_type(expected, &ty, &mut BTreeSet::new())
            }),
        }
    }

    // Only use facts independent of evaluation order. A bare [], None or
    // {} can consume context from another write but cannot supply it.
    pub(super) fn evidence(&self, value: &Expr) -> Option<String> {
        if let Expr::Call(callee, args) = value.ungrouped() {
            if let Expr::Field(base, method) = callee.as_ref() {
                if let Expr::Field(root, service) = base.as_ref() {
                    if matches!(root.as_ref(),Expr::Name(n) if n=="runtime") {
                        if let Some(spec) =
                            crate::script::calls::signature(&format!("runtime.{service}.{method}"))
                        {
                            return Some(format!("Result[{}, str]", spec.output));
                        }
                    }
                }
                if let Some(op) = ByteOp::constructor(base, method, |n| self.locals.contains_key(n))
                {
                    return Some(op.output().into());
                }
                if matches!(method.as_str(), "to_utf8" | "bytes" | "to_hex" | "len") {
                    if let Some(op) = self
                        .evidence(base)
                        .and_then(|ty| ByteOp::method(self.canonical(&ty), method))
                    {
                        return Some(op.output().into());
                    }
                }
                if let Some(ty) = base.json_receiver(method, |n| self.locals.contains_key(n)) {
                    let result = format!("Result[{ty}, str]");
                    self.script.validate_type(&result).ok()?;
                    return Some(result);
                }
                // Retain the payload before an else clause, even when the
                // Option is saved in a local or passed through a tuple first.
                if method == "get" && args.len() == 1 {
                    let item = self.indexed_type(base, args[0].value())?;
                    let option = format!("Option[{item}]");
                    self.script.validate_type(&option).ok()?;
                    return Some(option);
                }
                // Sorting preserves all elements, including their declared bounds.
                // A user-defined record method named sort has no such guarantee.
                if method == "sort" && args.is_empty() {
                    let ty = self.evidence(base)?;
                    return self.canonical(&ty).starts_with("List[").then_some(ty);
                }
                if method == "to_json" && args.is_empty() {
                    if matches!(base.ungrouped(), Expr::Dict)
                        || matches!(base.ungrouped(), Expr::List(xs) if xs.is_empty())
                        || matches!(base.ungrouped(), Expr::Name(n) if n=="None" && !self.locals.contains_key(n))
                    {
                        return Some("str".into());
                    }
                    let ty = self.evidence(base)?;
                    let ty = self.script.resolve_alias(&ty);
                    if self.script.custom_to_json(ty) {
                        let f = self.script.functions.get(&format!("{ty}.to_json"))?;
                        return Some(self.canonical(&f.result).to_owned());
                    }
                    return Some("str".into());
                }
            }
        }
        match value.ungrouped() {
            Expr::Name(name) => {
                match self.dictionaries.locals.get(name) {
                    Some(Evidence::Value(ty) | Evidence::Scalar(ty, _)) => return Some(ty.clone()),
                    Some(Evidence::EmptyList(site)) => {
                        return match self.inferred.borrow().get(site) {
                            Some(Inferred::Collection(ty)) => Some(ty.clone()),
                            _ => None,
                        };
                    }
                    _ => {}
                }
                if !self.locals.contains_key(name) {
                    if let Some((owner, _)) = self.script.variants.get(name) {
                        return Some(owner.clone());
                    }
                }
            }
            Expr::Tuple(items) if items.len() >= 2 => {
                let fields = self
                    .tuple_fields(items)?
                    .into_iter()
                    .collect::<Option<Vec<_>>>()?;
                let tuple = format!("({})", fields.join(", "));
                self.script.validate_type(&tuple).ok()?;
                return Some(tuple);
            }
            Expr::List(items) => {
                let (first, rest) = items.split_first()?;
                let item = self.evidence(first)?;
                // A slice may exclude the first element. A heterogeneous
                // literal supplies no reliable element type to its slices.
                if !rest.iter().all(|other| self.fits_item(other, &item)) {
                    return None;
                }
                let list = format!("List[{item}]");
                self.script.validate_type(&list).ok()?;
                return Some(list);
            }
            Expr::Call(base, args) if matches!(base.as_ref(), Expr::Name(n) if n == "Some") => {
                let inner = self.evidence(args.first()?.value())?;
                let option = format!("Option[{inner}]");
                self.script.validate_type(&option).ok()?;
                return Some(option);
            }
            Expr::Call(base, _) if matches!(base.as_ref(), Expr::Name(n) if self.script.variants.contains_key(n)) =>
            {
                return self.evidence(base);
            }
            Expr::If(_, yes, no) => {
                let a = self.evidence(yes)?;
                let b = self.evidence(no)?;
                return (a == b).then_some(a);
            }
            Expr::Binary(a, op, b) if !matches!(op.as_str(), "and" | "or") => {
                let left = self.evidence(a)?;
                return (self.evidence(b)? == left).then_some(left);
            }
            Expr::Index(base, idx) => return self.indexed_type(base, idx),
            Expr::Cast(_, t) if t == "str" => return Some(t.clone()),
            _ => {}
        }
        let ty = self.hint(value)?;
        if ty == "T" {
            if let Expr::Call(callee, args) = value.ungrouped() {
                if let Expr::Name(name) = callee.as_ref() {
                    let f = self.script.functions.get(name)?;
                    if f.generic_item && f.aggregate {
                        let source = self.evidence(args.first()?.value())?;
                        let ("List", parts) = types::components(&source)? else {
                            return None;
                        };
                        let [item] = parts.as_slice() else {
                            return None;
                        };
                        return Some(self.canonical(item).to_owned());
                    }
                }
            }
        }
        // A generic result may depend on the arguments. Never treat T
        // as a concrete type or substitute a guessed element type.
        if ty
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|n| n == "T")
        {
            return None;
        }
        Some(ty.to_owned())
    }

    pub(super) fn loop_evidence(&self, inner: &mut Self, names: &[String], sources: &[Expr]) {
        let mut types = Vec::new();
        for src in sources {
            if self.is_range(src) {
                types.push("int".to_owned());
                continue;
            }
            let Some(ty) = self.evidence(src) else { return };
            if self.canonical(&ty) == "Bytes" {
                types.push("int".to_owned());
                continue;
            }
            let Some((kind, parts)) = types::components(&ty) else {
                return;
            };
            match (kind, parts.as_slice()) {
                ("List", [item]) => types.push(self.canonical(item).to_owned()),
                ("Dict", ["str", item]) => {
                    types.push("str".to_owned());
                    types.push(self.canonical(item).to_owned());
                }
                _ => return,
            }
        }
        if types.len() == names.len() {
            for (name, ty) in names.iter().zip(types) {
                inner.dictionaries.insert(name, Evidence::Value(ty));
            }
        }
    }

    // An empty initializer can take its element type from a concrete write.
    // Branches share the declaration site, while shadowing creates a new site.
    pub(super) fn expect_list_item(&self, base: &Expr, value: &Expr) -> Result<()> {
        if let Some(ty) = self.evidence(base) {
            if let Some(("List", parts)) = types::components(self.canonical(&ty)) {
                if let [item] = parts.as_slice() {
                    self.expected(value, item)?;
                }
            }
        } else if let Expr::Name(name) = base.ungrouped() {
            if let Some(Evidence::EmptyList(site)) = self.dictionaries.locals.get(name) {
                if let Some(item) = self.evidence(value) {
                    let ty = format!("List[{item}]");
                    self.script.validate_type(&ty)?;
                    self.inferred
                        .borrow_mut()
                        .insert(*site, Inferred::Collection(ty));
                }
            }
        }
        Ok(())
    }

    // A replacement of the whole variable and an indexed write must
    // constrain the same declaration, including across nested scopes.
    pub(super) fn assignment(&self, name: &str, value: &Expr, line: usize) -> Result<()> {
        if let Some((_, Some(ty))) = self.locals.get(name) {
            return self.expected(value, ty);
        }
        let Some(fact) = self.dictionaries.locals.get(name) else {
            return Ok(());
        };
        match fact {
            Evidence::Scalar(ty, origin) => {
                let expected = self.canonical(ty);
                if let Some(actual) = self.scalar(value) {
                    if expected != actual {
                        return Err(format!("type.assignment {name} expected {expected} got {actual} (line {origin})"));
                    }
                }
                self.expected(value, ty)
            }
            Evidence::Empty(site) | Evidence::EmptyList(site) => {
                let dict = matches!(fact, Evidence::Empty(_));
                let kind = if dict { "Dict" } else { "List" };
                let Some(actual) = self.evidence(value) else {
                    if matches!(
                        (dict, value.ungrouped()),
                        (true, Expr::List(_)) | (false, Expr::Dict | Expr::DictFor(..))
                    ) {
                        return Err(format!(
                            "type.assignment {name} expected {kind} (line {})",
                            site.1
                        ));
                    }
                    return Ok(());
                };
                let ty = self.canonical(&actual);
                match types::components(ty) {
                    Some(("Dict", parts)) if dict && parts.len() == 2 && parts[0] == "str" => {
                        self.record_entry(*site, name, line, Item::Known(parts[1].to_owned()))
                    }
                    Some(("List", _)) if !dict => {
                        let mut inferred = self.inferred.borrow_mut();
                        if let Some(Inferred::Collection(prior)) = inferred.get(site) {
                            if !self.script.same_field_type(prior, ty, &mut BTreeSet::new()) {
                                return Err(format!(
                                    "type.assignment {name} expected {prior} got {ty} (line {})",
                                    site.1
                                ));
                            }
                        } else {
                            inferred.insert(*site, Inferred::Collection(ty.to_owned()));
                        }
                        Ok(())
                    }
                    _ => Err(format!(
                        "type.assignment {name} expected {kind} got {ty} (line {})",
                        site.1
                    )),
                }
            }
            _ => Ok(()),
        }
    }

    pub(super) fn dictionary_write(&self, place: &Expr, value: &Expr, line: usize) -> Result<()> {
        let Expr::Index(base, key) = place else {
            return Ok(());
        };
        let Expr::Name(name) = base.as_ref() else {
            return Ok(());
        };
        let Some(&Evidence::Empty(site)) = self.dictionaries.locals.get(name) else {
            return Ok(());
        };
        if let Some(ty) = self.evidence(key) {
            if ty != "str" {
                return Err(format!("type.dict_key {name} expected str got {ty}"));
            }
        }
        let item = match value.ungrouped() {
            Expr::List(xs) if xs.is_empty() => Item::Needs("List"),
            Expr::Dict => Item::Needs("Dict"),
            Expr::Name(n) if n == "None" && !self.locals.contains_key(n) => Item::Needs("Option"),
            _ => match self.evidence(value) {
                Some(ty) => Item::Known(ty),
                // A proven receiver type wins, even inside a generic
                // aggregate. Only defer an actual call on an opaque T.
                None if self.function.is_some_and(|f| f.generic_item)
                    && matches!(value.ungrouped(), Expr::Call(callee, args)
                        if args.is_empty() && matches!(callee.as_ref(), Expr::Field(base, method)
                            if method == "to_json" && self.hint(base) == Some("T"))) =>
                {
                    Item::Encoded
                }
                None => return Ok(()),
            },
        };
        self.record_entry(site, name, line, item)
    }

    fn record_entry(&self, site: Site, name: &str, line: usize, item: Item) -> Result<()> {
        let writes = &mut self.dictionaries.writes.borrow_mut().entries;
        if let Some((prior, expected)) = writes.get(&site) {
            // A whole dictionary can carry a restricted integer domain.
            // Element expressions provide only the base type. Keep the
            // domain for runtime checks in either order of the two writes.
            if let (Item::Known(a), Item::Known(b)) = (expected, &item) {
                if self.canonical(a) == "int" && self.canonical(b) == "int" {
                    if self.script.resolve_alias(b) == "int" {
                        return Ok(());
                    }
                    if self.script.resolve_alias(a) == "int" {
                        self.script.validate_type(&format!("Dict[str, {b}]"))?;
                        writes.insert(site, (line, item));
                        return Ok(());
                    }
                }
            }
            if !expected.compatible(self.script, &item) {
                return Err(format!(
                    "type.dict_conflict {name} got {} (line {prior} wrote {})",
                    item.label(),
                    expected.label()
                ));
            }
            if matches!(expected, Item::Known(_)) || matches!(item, Item::Encoded) {
                return Ok(());
            }
        }
        if let Item::Known(ty) = &item {
            self.script.validate_type(&format!("Dict[str, {ty}]"))?;
        }
        writes.insert(site, (line, item));
        Ok(())
    }
}
