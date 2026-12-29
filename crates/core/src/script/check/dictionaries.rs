//! Collect evidence at writes in the lexical checker. All paths contribute,
//! even a loop with no iterations. Never execute a value to discover its type.
use super::bindings::{Inferences, Inferred, Site, Vacant};
use super::{types, BTreeMap, BTreeSet, ByteOp, Expr, Fallback, RefCell, Result, Scope, Script};

#[derive(Clone)]
pub(super) enum Evidence {
    Empty(Site),
    EmptyList(Site),
    // An immutable empty literal has no writes. Its uses can supply a type.
    Literal(Site, &'static str),
    PartialTuple(Vec<Projection>),
    Value(String),
    Scalar(String, usize),
    Range,
    WrappedRange,
}

#[derive(Clone, Default)]
pub(super) struct Projection {
    pub ty: Option<String>,
    pub vacant: Option<Vacant>,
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
    vacant: BTreeMap<Site, Vacant>,
    conflict: Option<Site>,
    copies: BTreeMap<Site, BTreeSet<Site>>,
}

impl Writes {
    fn record_shape(&mut self, site: Site, value: Vacant) {
        if let Some(shape) = self.vacant.get_mut(&site) {
            if !shape.merge(value) {
                self.conflict.get_or_insert(site);
            }
        } else {
            self.vacant.insert(site, value);
        }
    }
}

pub(super) fn finish(script: &Script, writes: Writes, inferred: &mut Inferences) -> Result<()> {
    use super::typed::Type;
    if let Some(Site { line, .. }) = writes.conflict {
        return Err(format!(
            "{line} type.collection_shape incompatible empty rows"
        ));
    }
    for (site, (_, item)) in writes.entries {
        let binding = match item {
            Item::Known(ty) => Inferred::Collection(format!("Dict[str, {ty}]")),
            Item::Encoded => Inferred::Encoded,
            Item::Needs(_) => continue,
        };
        inferred.insert(site, binding);
    }
    // Resolve direct copies from completed writes. A cycle without any
    // element evidence supplies no type and does not trigger a retry.
    let mut copies = Inferences::new();
    for (target, sources) in writes.copies {
        let mut hints = sources.iter().filter_map(|s| match inferred.get(s) {
            Some(Inferred::Collection(ty)) => Some(ty),
            _ => None,
        });
        if let Some(first) = hints.next() {
            if hints.all(|ty| ty == first) {
                copies.insert(target, Inferred::Collection(first.clone()));
            }
        }
    }
    for (site, ty) in copies {
        inferred.entry(site).or_insert(ty);
    }
    for (site, context) in writes.contexts {
        inferred.entry(site).or_insert(context);
    }
    for (site, shape) in writes.vacant {
        // A later populated row takes precedence, but it must still
        // accommodate every earlier empty leaf (including dead branches).
        if let Some(Inferred::Collection(name)) = inferred.get(&site) {
            if let Ok(ty) = Type::declared(script, name) {
                if !Type::vacant(&shape)?.fits(&ty) {
                    return Err(format!(
                        "{} type.collection_shape empty row cannot fit {name}",
                        site.line
                    ));
                }
            }
        } else {
            inferred.entry(site).or_insert(Inferred::Vacant(shape));
        }
    }
    Ok(())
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
        // A preceding write already tells us the value type even though
        // the complete dictionary constraint is installed after this pass.
        if let Expr::Name(name) = base.ungrouped() {
            if let Some(Evidence::Empty(site)) = self.dictionaries.locals.get(name) {
                let writes = self.dictionaries.writes.borrow();
                if let Some((_, Item::Known(item))) = writes.entries.get(site) {
                    return Some(self.canonical(item).to_owned());
                }
            }
        }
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

    // Only the destination can change. A copy taken before the first
    // write must remain free to acquire its own element type.
    pub(super) fn projected_binding(
        &self,
        site: Site,
        field: Projection,
        mutable: bool,
    ) -> Option<Evidence> {
        if let Some(ty) = field.ty {
            if matches!(self.canonical(&ty), "int" | "str" | "bool" | "Bytes") {
                return Some(if mutable {
                    Evidence::Scalar(ty, site.line)
                } else {
                    Evidence::Value(ty)
                });
            }
            return None;
        }
        match field.vacant? {
            shape if mutable => self.mutable_shape(site, shape),
            Vacant::List => Some(Evidence::Literal(site, "List[")),
            Vacant::Dict => Some(Evidence::Literal(site, "Dict[")),
            _ => None,
        }
    }

    fn mutable_shape(&self, site: Site, shape: Vacant) -> Option<Evidence> {
        match shape {
            Vacant::List => Some(Evidence::EmptyList(site)),
            Vacant::Dict => Some(Evidence::Empty(site)),
            rows @ Vacant::Rows(_) => {
                self.dictionaries
                    .writes
                    .borrow_mut()
                    .record_shape(site, rows);
                Some(Evidence::EmptyList(site))
            }
            _ => None,
        }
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
        if mutable && !known {
            if let Some(shape) = self.vacant_value(value) {
                return self.mutable_shape(self.site(line), shape);
            }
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
    pub(super) fn partial_tuple(&self, value: &Expr) -> Option<Vec<Projection>> {
        match value.ungrouped() {
            Expr::Name(name) => match self.dictionaries.locals.get(name)? {
                Evidence::PartialTuple(fields) => Some(fields.clone()),
                _ => None,
            },
            Expr::Tuple(items) if items.len() >= 2 => Some(
                self.tuple_fields(items)?
                    .into_iter()
                    .zip(items)
                    .map(|(ty, item)| Projection {
                        ty,
                        vacant: Vacant::literal(item),
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    // Check literal rows column by column. Seeing [] in the first row
    // must not conceal a conflict between two later populated rows.
    pub(super) fn check_tuple_rows(&self, rows: &[Expr]) -> Result<()> {
        use super::typed::Type;
        let Expr::Tuple(first) = rows[0].ungrouped() else {
            return Ok(());
        };
        let mut columns: Vec<Option<Type>> = vec![None; first.len()];
        for row in rows {
            let Expr::Tuple(fields) = row.ungrouped() else {
                continue;
            };
            if fields.len() != columns.len() {
                return Err("type.collection_shape incompatible tuple widths".into());
            }
            for (i, (column, field)) in columns.iter_mut().zip(fields).enumerate() {
                let ty = if let Some(shape) = Vacant::literal(field) {
                    Type::vacant(&shape)?
                } else if let Some(ty) = self
                    .evidence(field)
                    .and_then(|name| Type::declared(self.script, &name).ok())
                {
                    ty
                } else {
                    continue;
                };
                *column = Some(match column {
                    None => ty,
                    Some(prior) => prior.common(&ty).ok_or_else(|| {
                        format!("type.collection_shape incompatible tuple field {}", i + 1)
                    })?,
                });
            }
        }
        Ok(())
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
                            return Some(spec.output.to_owned());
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
                let index = items
                    .iter()
                    .position(|v| Vacant::literal(v).is_none() && !self.untyped_absence(v))?;
                let item = self.evidence(&items[index])?;
                // A slice may exclude the first element. A heterogeneous
                // literal supplies no reliable element type to its slices.
                if !items
                    .iter()
                    .enumerate()
                    .all(|(i, other)| i == index || self.fits_item(other, &item))
                {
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
                let (empty, other) = if Vacant::literal(yes).is_some() {
                    (yes, no)
                } else {
                    (no, yes)
                };
                let ty = self.evidence(other)?;
                return self.fits_item(empty, &ty).then_some(ty);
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
    // Only syntactically empty data qualifies. Never infer from an
    // unexecuted call or carry a constraint across a shadowed name.
    fn vacant_value(&self, value: &Expr) -> Option<Vacant> {
        match value.ungrouped() {
            Expr::Name(name) => {
                let &Evidence::Literal(origin, kind) = self.dictionaries.locals.get(name)? else {
                    return None;
                };
                let leaf = if kind == "List[" {
                    Vacant::List
                } else {
                    Vacant::Dict
                };
                // A proven empty let can be used with several item types.
                self.inferred
                    .borrow_mut()
                    .insert(origin, Inferred::Vacant(leaf.clone()));
                Some(leaf)
            }
            Expr::Index(base, index) if !self.is_range(index) => {
                let Expr::Name(name) = base.ungrouped() else {
                    return None;
                };
                let (parent, _) = self.collection_site(name)?;
                self.dictionaries
                    .writes
                    .borrow()
                    .vacant
                    .get(&parent)?
                    .leaf()
            }
            _ => Vacant::literal(value),
        }
    }

    fn collection_site(&self, name: &str) -> Option<(Site, bool)> {
        match *self.dictionaries.locals.get(name)? {
            Evidence::Empty(site) => Some((site, true)),
            Evidence::EmptyList(site) => Some((site, false)),
            _ => None,
        }
    }

    fn vacant_item(&self, site: Site, value: &Expr, dict: bool) {
        if matches!(value.ungrouped(), Expr::Index(..)) {
            // Another row can hold live data even when a sibling was empty.
            return;
        }
        if let Some(item) = self.vacant_value(value) {
            self.dictionaries
                .writes
                .borrow_mut()
                .record_shape(site, item.container(dict));
        }
    }

    // Treat the edited row as a new mutable binding. Its writes belong
    // to the containing collection only after leaving the lexical scope.
    pub(super) fn edit_body(
        &self,
        place: &Expr,
        key: &str,
        line: usize,
        body: &super::Block,
    ) -> Result<()> {
        let mut inner = self.nested();
        inner.bind(key, true, None)?;
        let Expr::Index(base, _) = place else {
            return Err("edit.target".into());
        };
        let Expr::Name(name) = base.ungrouped() else {
            return inner.block(body);
        };
        let Some((parent, dict)) = self.collection_site(name) else {
            return inner.block(body);
        };
        let leaf = self
            .dictionaries
            .writes
            .borrow()
            .vacant
            .get(&parent)
            .and_then(Vacant::leaf);
        let site = self.site(line);
        let row = match leaf {
            Some(Vacant::List) => Evidence::EmptyList(site),
            Some(Vacant::Dict) => Evidence::Empty(site),
            _ => return inner.block(body),
        };
        inner.dictionaries.insert(key, row);
        inner.block(body)?;
        let mut writes = self.dictionaries.writes.borrow_mut();
        if let Some(shape) = writes.vacant.remove(&site) {
            writes.record_shape(parent, shape.container(dict));
        }
        let nested = writes.entries.remove(&site);
        drop(writes);
        let ty = match nested {
            Some((_, Item::Known(item))) => Some(format!("Dict[str, {item}]")),
            _ => match self.inferred.borrow_mut().remove(&site) {
                Some(Inferred::Collection(ty)) => Some(ty),
                _ => None,
            },
        };
        if let Some(ty) = ty {
            if dict {
                self.record_entry(parent, name, line, Item::Known(ty))?;
            } else {
                self.record_list(parent, name, &format!("List[{ty}]"))?;
            }
        }
        Ok(())
    }

    fn record_list(&self, site: Site, name: &str, ty: &str) -> Result<()> {
        self.script.validate_type(ty)?;
        let mut inferred = self.inferred.borrow_mut();
        if let Some(Inferred::Collection(prior)) = inferred.get(&site) {
            if !self.script.same_field_type(prior, ty, &mut BTreeSet::new()) {
                return Err(format!(
                    "type.assignment {name} expected {prior} got {ty} (line {})",
                    site.line
                ));
            }
        } else {
            inferred.insert(site, Inferred::Collection(ty.to_owned()));
        }
        Ok(())
    }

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
                    self.record_list(*site, name, &format!("List[{item}]"))?;
                } else {
                    self.vacant_item(*site, value, false);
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
                    if let Some(shape) = self.vacant_value(value) {
                        if matches!(shape, Vacant::Rows(_)) && !dict {
                            self.dictionaries
                                .writes
                                .borrow_mut()
                                .record_shape(*site, shape);
                        }
                    } else if let Expr::Name(source) = value.ungrouped() {
                        if let Some((origin, kind)) = self.collection_site(source) {
                            if kind == dict {
                                self.dictionaries
                                    .writes
                                    .borrow_mut()
                                    .copies
                                    .entry(*site)
                                    .or_default()
                                    .insert(origin);
                            }
                        }
                    }
                    if matches!(
                        (dict, value.ungrouped()),
                        (true, Expr::List(_)) | (false, Expr::Dict | Expr::DictFor(..))
                    ) {
                        return Err(format!(
                            "type.assignment {name} expected {kind} (line {})",
                            site.line
                        ));
                    }
                    return Ok(());
                };
                let ty = self.canonical(&actual);
                match types::components(ty) {
                    Some(("Dict", parts)) if dict && parts.len() == 2 && parts[0] == "str" => {
                        self.record_entry(*site, name, line, Item::Known(parts[1].to_owned()))
                    }
                    Some(("List", _)) if !dict => self.record_list(*site, name, ty),
                    _ => Err(format!(
                        "type.assignment {name} expected {kind} got {ty} (line {})",
                        site.line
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
        self.vacant_item(site, value, true);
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
