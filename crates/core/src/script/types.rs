//! Validate declared types and check concrete values crossing typed boundaries.
use super::*;
use block::split;
use std::collections::BTreeSet;

fn bounds(text: &str) -> Result<(i64, i128)> {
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
        if matches!(ty, "Unit" | "int" | "str" | "bool" | "IoError" | "T")
            || self.records.contains_key(ty)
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
        {
            for p in params {
                self.validate_type(&p.ty)?;
            }
        }
        for f in self.functions.values() {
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

    pub(super) fn ensure(&self, ty: &str, value: &Value) -> Result<()> {
        if self.accepts(ty, value, 0) {
            Ok(())
        } else {
            Err(format!("type.expected {ty}"))
        }
    }

    fn accepts(&self, ty: &str, value: &Value, depth: usize) -> bool {
        if depth > 48 {
            return false;
        }
        let fits = |ty: &str, v: &Value| self.accepts(ty, v, depth + 1);
        if let Some(alias) = self.aliases.get(ty) {
            return fits(alias, value);
        }
        if let Some(range) = ty.strip_prefix("int in ") {
            return matches!(value, Value::Int(n) if bounds(range).is_ok_and(|(lo,hi)| *n>=lo && i128::from(*n)<hi));
        }
        if let Some((kind, parts)) = components(ty) {
            return match (kind, parts.as_slice(), value) {
                ("Tuple", types, Value::Tuple(v)) => {
                    types.len() == v.len() && types.iter().zip(v).all(|(t, x)| fits(t, x))
                }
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
