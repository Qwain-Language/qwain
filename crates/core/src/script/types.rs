//! Validate declared types and check concrete values crossing typed boundaries.
use super::*;
use block::split;
use std::collections::BTreeSet;

pub(super) fn bounds(text: &str) -> Result<(i64, i128)> {
    let (a, b) = text.split_once("..").ok_or("syntax.range")?;
    let start = a.trim().parse::<i64>().map_err(|_| "syntax.range")?;
    let b = b.trim();
    let end = if b.is_empty() {
        i128::from(i64::MAX) + 1
    } else {
        let n = b
            .strip_prefix('=')
            .unwrap_or(b)
            .parse::<i64>()
            .map_err(|_| "syntax.range")?;
        i128::from(n) + i128::from(b.starts_with('='))
    };
    if end <= i128::from(start) {
        return Err("range.empty".into());
    }
    Ok((start, end))
}

pub(super) fn components(ty: &str) -> Option<(&str, Vec<&str>)> {
    if let Some(inner) = ty.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        Some(("Tuple", split(inner, ",")))
    } else {
        let (outer, inner) = ty.strip_suffix(']')?.split_once('[')?;
        Some((outer, split(inner, ",")))
    }
}

impl Script {
    // Called after validate_types has ruled out alias cycles.
    pub(super) fn resolve_alias<'a>(&'a self, mut ty: &'a str) -> &'a str {
        while let Some(alias) = self.aliases.get(ty) {
            ty = alias;
        }
        ty
    }

    // Validate the name of the source type, not just its shape. An addition
    // asserts absence in the declaration, including defaulted/optional fields.
    pub(super) fn validate_spread(&self, source: &str, target: &str, args: &[Arg]) -> Result<()> {
        let source = self.base_type(source);
        let from = self.records.get(source).ok_or("type.expected_record")?;
        let to = self.records.get(target).ok_or("call.spread_target")?;
        for arg in args {
            let Arg::Named { key, add, .. } = arg else {
                return Err("call.spread_order".into());
            };
            let present = from.iter().any(|field| field.name == *key);
            let code = match (*add, present) {
                (true, true) => "call.field_exists",
                (false, true) if source != target => "call.spread_override",
                (false, false) => "call.add_required",
                _ => continue,
            };
            return Err(arg.located(format!("{code} {key}")));
        }
        if source != target {
            for field in from {
                self.check_spread_field(field, to)?;
            }
            for field in to {
                if field.default.is_none()
                    && !from.iter().any(|p| p.name == field.name)
                    && !args
                        .iter()
                        .any(|a| matches!(a, Arg::Named { key, .. } if key == &field.name))
                {
                    return Err(format!("typed.missing_field {}", field.name));
                }
            }
        }
        Ok(())
    }

    // Looking only at the current value or the lowered Int type would lose
    // constraints, especially inside an empty collection.
    fn check_spread_field(&self, field: &Param, target: &[Param]) -> Result<()> {
        let dest = target
            .iter()
            .find(|p| p.name == field.name)
            .ok_or_else(|| format!("name.unknown_field {}", field.name))?;
        if !self.same_field_type(&field.ty, &dest.ty, &mut BTreeSet::new()) {
            return Err(format!("typed.spread_field {}", field.name));
        }
        Ok(())
    }

    pub(super) fn same_field_type<'a>(
        &'a self,
        left: &'a str,
        right: &'a str,
        seen: &mut BTreeSet<(&'a str, &'a str)>,
    ) -> bool {
        let a = self.resolve_alias(left);
        let b = self.resolve_alias(right);
        // Type validation already checked the depth and ruled out cycles.
        // Memoize repeated pairs instead of expanding a whole tree of aliases.
        if a == b || !seen.insert((a, b)) {
            return true;
        }
        if let (Some(x), Some(y)) = (a.strip_prefix("int in "), b.strip_prefix("int in ")) {
            return matches!((bounds(x), bounds(y)), (Ok(lo), Ok(hi)) if lo == hi);
        }
        match (components(a), components(b)) {
            (Some((k, xs)), Some((l, ys))) if k == l && xs.len() == ys.len() => xs
                .into_iter()
                .zip(ys)
                .all(|(x, y)| self.same_field_type(x, y, seen)),
            _ => false,
        }
    }

    pub(super) fn validate_type(&self, ty: &str) -> Result<()> {
        self.check_type(ty, 0, &mut BTreeSet::new())
    }

    fn check_type<'a>(
        &'a self,
        ty: &'a str,
        depth: usize,
        seen: &mut BTreeSet<(&'a str, usize)>,
    ) -> Result<()> {
        if depth > 40 {
            return Err("limit.type_depth".into());
        }
        if let Some(alias) = self.aliases.get(ty) {
            // Repeated tuple components can reference the same aliases.
            if seen.insert((ty, depth)) {
                self.check_type(alias, depth + 1, seen)?;
            }
            return Ok(());
        }
        if let Some(range) = ty.strip_prefix("int in ") {
            bounds(range)?;
            return Ok(());
        }
        if let Some((target, name)) = ty
            .split_once(" in ")
            .filter(|(t, _)| crate::syntax::is_name(t))
        {
            let rule = self
                .rules
                .get(name)
                .ok_or_else(|| format!("rule.unknown {name}"))?;
            if rule.target != target {
                return Err(format!("rule.target {name} requires {}", rule.target));
            }
            return Ok(());
        }
        if let Some((kind, parts)) = components(ty) {
            match (kind, parts.len()) {
                ("List" | "Option", 1) | ("Result" | "Dict", 2) | ("Tuple", 2..) => (),
                _ => return Err(format!("type.invalid {ty}")),
            }
            for part in parts {
                self.check_type(part, depth + 1, seen)?;
            }
            return Ok(());
        }
        if matches!(
            ty,
            "Unit" | "int" | "str" | "bool" | "Bytes" | "IoError" | "T"
        ) || self.records.contains_key(ty)
            || self.variants.values().any(|(tag, _)| tag == ty)
        {
            return Ok(());
        }
        Err(format!("type.unknown {ty}"))
    }

    pub(super) fn validate_types(&self) -> Result<()> {
        for alias in self.aliases.keys() {
            self.validate_type(alias)?;
        }
        for params in self
            .records
            .values()
            .chain(self.variants.values().map(|(_, p)| p))
            .chain(self.field_contracts.values())
        {
            for p in params {
                self.validate_type(&p.ty)?;
            }
        }
        for (ty, contracts) in &self.implements {
            let fields = self.records.get(ty).ok_or("contract.record")?;
            let mut seen = BTreeSet::new();
            for key in contracts {
                if !seen.insert(key) {
                    return Err(format!("contract.duplicate {key}"));
                }
                let required = self
                    .field_contracts
                    .get(key)
                    .ok_or_else(|| format!("contract.unknown {key}"))?;
                for field in required {
                    if !fields.iter().any(|p| {
                        p.name == field.name
                            && self.same_field_type(&p.ty, &field.ty, &mut BTreeSet::new())
                    }) {
                        return Err(format!("contract.field {ty}.{} @{key}", field.name));
                    }
                }
            }
        }
        for f in self.functions.values() {
            if let Some(key) = &f.constraint {
                if !self.field_contracts.contains_key(key) {
                    return Err(format!("{} contract.unknown {key}", f.line));
                }
            }
            if f.aggregate && f.params.len() != 1 {
                return Err(format!("{} agg.parameter", f.line));
            }
            if f.name == "main"
                && (!f.params.is_empty()
                    || !matches!(
                        self.resolve_alias(&f.result),
                        "Result[Unit, IoError]" | "Result[Unit,IoError]" | "Unit"
                    ))
            {
                return Err(format!("{} type.main_signature", f.line));
            }
            if let Some((owner, _)) = f.name.split_once('.') {
                if !self.records.contains_key(owner) {
                    return Err(format!("{} type.unknown {owner}", f.line));
                }
            }
            for ty in f.params.iter().map(|p| &p.ty).chain([&f.result]) {
                self.validate_type(ty)
                    .map_err(|e| format!("{} {e}", f.line))?;
            }
        }
        Ok(())
    }

    pub(super) fn require_contract(&self, ty: &str, key: &str) -> Result<()> {
        if self
            .implements
            .get(ty)
            .is_some_and(|keys| keys.iter().any(|k| k == key))
        {
            Ok(())
        } else {
            Err(format!("contract.required {ty} @{key}"))
        }
    }

    // An aggregate declares the type of one element, even though its caller
    // supplies a list. Validate that boundary before binding or charging first.
    pub(super) fn check_aggregate(&self, f: &Function, items: &Items) -> Result<()> {
        let ty = f.params[0].ty.as_str();
        let known = match ty {
            "T" => true,
            "int" => items.integers(),
            "List[int]" => items.matrix(),
            _ => false,
        };
        if !known {
            for item in items.iter() {
                self.ensure(ty, item)?;
            }
        }
        self.check_items(f, items.iter())
    }

    // Public entry points and ordinary calls both receive concrete values.
    // Every occurrence of T in one call must refer to the same record.
    pub(super) fn check_items<'a>(
        &self,
        f: &Function,
        items: impl Iterator<Item = &'a Value>,
    ) -> Result<()> {
        let Some(key) = &f.constraint else {
            return Ok(());
        };
        let mut item_type = None;
        for v in items {
            let Value::Record(ty, _) = v else {
                return Err(format!("contract.required @{key}"));
            };
            self.require_contract(ty, key)?;
            if item_type.replace(ty).is_some_and(|other| other != ty) {
                return Err("type.generic_mismatch".into());
            }
            self.ensure(ty, v)?;
        }
        Ok(())
    }

    pub(super) fn ensure(&self, ty: &str, value: &Value) -> Result<()> {
        if let Some((name, rule)) = self.refinement(ty) {
            self.ensure(&rule.target, value)?;
            if let Some(line) = rule.failure(value)? {
                return Err(format!("rule.failed {name} (L{line})"));
            }
            return Ok(());
        }
        if self.accepts(ty, value, 0) {
            Ok(())
        } else {
            Err(format!("type.expected {ty}"))
        }
    }

    pub(super) fn ensure_dict_entry(&self, declared: &str, value: &Value) -> Result<()> {
        let mut ty = declared;
        let mut depth = 1;
        while let Some(alias) = self.aliases.get(ty) {
            depth += 1;
            ty = alias;
        }
        if ty == "T" {
            return Ok(());
        }
        // validate_type already checked arity. The only supported key is
        // str, so the first comma separates it from the entire value type,
        // including any nested commas. Avoid allocating a Vec on every write.
        if let Some((key, item)) = ty
            .strip_prefix("Dict[")
            .and_then(|args| args.strip_suffix(']'))
            .and_then(|args| args.split_once(','))
        {
            if key.trim() == "str" && self.accepts(item.trim(), value, depth) {
                return Ok(());
            }
        }
        Err(format!("type.expected {declared}"))
    }

    // The existing prefix was checked on store. Preserve the alias and depth
    // checks of accepts when validating a single changed item or matrix cell.
    pub(super) fn ensure_list_element(
        &self,
        declared: &str,
        item: &Value,
        levels: usize,
    ) -> Result<()> {
        let mut ty = declared;
        let mut depth = 0;
        for _ in 0..levels {
            while let Some(alias) = self.aliases.get(ty) {
                ty = alias;
                depth += 1;
            }
            if ty == "T" {
                return Ok(());
            }
            let Some(inner) = ty.strip_prefix("List[").and_then(|t| t.strip_suffix(']')) else {
                return Err(format!("type.expected {declared}"));
            };
            // Declarations have already passed validate_type, including arity.
            ty = inner.trim();
            depth += 1;
        }
        if self.accepts(ty, item, depth) {
            return Ok(());
        }
        Err(format!("type.expected {declared}"))
    }

    fn accepts(&self, ty: &str, value: &Value, depth: usize) -> bool {
        if depth > 48 {
            return false;
        }
        let fits = |ty: &str, v: &Value| self.accepts(ty, v, depth + 1);
        if let Some(alias) = self.aliases.get(ty) {
            return fits(alias, value);
        }
        if let Some((_, rule)) = self.refinement(ty) {
            return fits(&rule.target, value) && matches!(rule.failure(value), Ok(None));
        }
        if let Some(range) = ty.strip_prefix("int in ") {
            return matches!(value, Value::Int(n) if bounds(range).is_ok_and(|(lo,hi)| *n>=lo && i128::from(*n)<hi));
        }
        if let Some((kind, parts)) = components(ty) {
            return match (kind, parts.as_slice(), value) {
                ("Tuple", types, Value::Tuple(v)) => {
                    types.len() == v.len() && types.iter().zip(v).all(|(t, x)| fits(t, x))
                }
                ("List", ["int"], Value::List(v)) if depth < 48 => v.integers(),
                ("List", ["List[int]"], Value::List(v)) if depth < 47 => v.matrix(),
                ("List", [t], Value::List(v)) => v.iter().all(|x| fits(t, x)),
                ("Dict", ["str", t], Value::Dict(v)) => v.iter().all(|(_, x)| fits(t, x)),
                ("Result", [ok, err], Value::Variant(tag, v)) => match (tag.as_str(), v.as_slice())
                {
                    ("Ok", [x]) => fits(ok, x),
                    ("Err", [x]) => fits(err, x),
                    _ => false,
                },
                ("Option", [t], Value::Variant(tag, v)) => match (tag.as_str(), v.as_slice()) {
                    ("Some", [x]) => fits(t, x),
                    ("None", []) => true,
                    _ => false,
                },
                _ => false,
            };
        }
        match (ty, value) {
            ("T", _)
            | ("Unit", Value::Unit)
            | ("Bytes", Value::Bytes(_))
            | ("str" | "IoError", Value::Str(_))
            | ("int", Value::Int(_))
            | ("bool", Value::Bool(_)) => true,
            (_, Value::Record(name, values)) if name == ty => {
                self.records.get(ty).is_some_and(|params| {
                    params.len() == values.len()
                        && params
                            .iter()
                            .zip(values)
                            .all(|(p, (name, v))| p.name == *name && fits(&p.ty, v))
                })
            }
            (_, Value::Variant(tag, values)) => {
                self.variants.get(tag).is_some_and(|(owner, params)| {
                    owner == ty
                        && params.len() == values.len()
                        && params.iter().zip(values).all(|(p, v)| fits(&p.ty, v))
                })
            }
            _ => false,
        }
    }
}
