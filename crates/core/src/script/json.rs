//! Read and write JSON directly from Qwain values. Neither traversal calls
//! user code, performs implicit conversions or has access to the file host.
use super::*;
use std::collections::BTreeSet;
use std::fmt::Write;

mod encode;
mod tokens;

const MAX_DEPTH: usize = 40;

impl Script {
    // Keep an explicit method on a record in charge of direct calls.
    // The built-in encoder never invokes methods on nested fields.
    pub(super) fn custom_to_json(&self, owner: &str) -> bool {
        self.records.contains_key(owner) && self.functions.contains_key(&format!("{owner}.to_json"))
    }
}

impl Expr {
    // A local always wins. A method on an instance named like a type must
    // keep the same meaning in the checker, the interpreter and the IR.
    pub(super) fn json_receiver(
        &self,
        method: &str,
        bound: impl FnOnce(&str) -> bool,
    ) -> Option<&str> {
        match self {
            Self::Name(name) if method == "from_json" && !bound(name) => Some(name),
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Shape {
    Int,
    Bounded(i64, i128),
    Bool,
    Text,
    Optional(String),
    List(String),
    Dict(String),
    Record(BTreeMap<String, usize>),
}

#[derive(Debug, Default)]
pub(super) struct Schemas(BTreeMap<String, Shape>);

impl Schemas {
    // Inside an aggregate (or on its result), T becomes concrete at the
    // call site. A container of T can be encoded just like T itself. Keep
    // checking the outer shape, but never register a decoder for a hole.
    pub(super) fn check_output(&mut self, script: &Script, name: &str) -> Result<()> {
        let mut ty = script.resolve_alias(name);
        while let Some((kind, parts)) = types::components(ty) {
            let item = match (kind, parts.as_slice()) {
                ("List" | "Option", [item]) | ("Dict", ["str", item]) => *item,
                _ => return Err(format!("json.unsupported_type {ty}")),
            };
            ty = script.resolve_alias(item);
        }
        if ty == "T" && script.functions.values().any(|f| f.generic_item) {
            return Ok(());
        }
        self.register(script, name)
    }

    // Walk the reachable declarations once, even for recursive records.
    // Keep references by name rather than expanding aliases at each use.
    pub(super) fn register(&mut self, script: &Script, name: &str) -> Result<()> {
        script.validate_type(name)?;
        let mut pending = vec![name];
        while let Some(ty) = pending.pop() {
            let ty = script.resolve_alias(ty);
            if self.0.contains_key(ty) {
                continue;
            }
            let shape = if let Some(fields) = script.records.get(ty) {
                pending.extend(fields.iter().map(|field| field.ty.as_str()));
                Shape::Record(
                    fields
                        .iter()
                        .enumerate()
                        .map(|(i, f)| (f.name.clone(), i))
                        .collect(),
                )
            } else if let Some(range) = ty.strip_prefix("int in ") {
                let (lo, hi) = types::bounds(range)?;
                Shape::Bounded(lo, hi)
            } else if let Some((kind, parts)) = types::components(ty) {
                match (kind, parts.as_slice()) {
                    ("List", [item]) => {
                        pending.push(*item);
                        Shape::List((*item).into())
                    }
                    ("Option", [item]) => {
                        pending.push(*item);
                        Shape::Optional((*item).into())
                    }
                    ("Dict", ["str", item]) => {
                        pending.push(*item);
                        Shape::Dict((*item).into())
                    }
                    _ => return Err(format!("json.unsupported_type {ty}")),
                }
            } else {
                match ty {
                    "int" => Shape::Int,
                    "str" => Shape::Text,
                    "bool" => Shape::Bool,
                    _ => return Err(format!("json.unsupported_type {ty}")),
                }
            };
            self.0.insert(ty.to_owned(), shape);
        }
        Ok(())
    }
}

// Input errors are recoverable in Qwain. Exhausting the interpreter's
// budget must still stop the run, including inside a guarded call.
enum Failure {
    Invalid(String),
    Stop(String),
}

type Parsed<T> = std::result::Result<T, Failure>;

impl Vm<'_> {
    pub(super) fn decode_json(&mut self, name: &str, raw: Value) -> Result<Value> {
        let Value::Str(text) = raw else {
            return Err("type.expected str".into());
        };
        // Include scratch space for decoded strings and keys, even when a
        // later input error discards the entire partial result.
        self.take_bytes(text.len(), Charge::Materialize, || "str")?;
        let mut decoder = Decoder {
            vm: self,
            text: &text,
            pos: 0,
            path: "$".into(),
        };
        match decoder.document(name) {
            Ok(value) => Ok(eval::success(value)),
            Err(Failure::Invalid(message)) => {
                Ok(Value::Variant("Err".into(), vec![Value::Str(message)]))
            }
            Err(Failure::Stop(error)) => Err(error),
        }
    }
}

struct Decoder<'s, 'a, 'v> {
    vm: &'v mut Vm<'a>,
    text: &'s str,
    pos: usize,
    path: String,
}

impl Decoder<'_, '_, '_> {
    fn document(&mut self, name: &str) -> Parsed<Value> {
        let value = self.value(name, 0)?;
        self.space();
        if self.pos != self.text.len() {
            return Err(self.syntax("trailing data"));
        }
        // The general type boundary also counts aliases in its depth limit.
        self.vm
            .program
            .ensure(name, &value)
            .map_err(Failure::Stop)?;
        Ok(value)
    }

    fn value(&mut self, ty: &str, depth: usize) -> Parsed<Value> {
        if depth > MAX_DEPTH {
            return Err(Failure::Stop("limit.json_depth".into()));
        }
        self.vm.tick().map_err(Failure::Stop)?;
        self.space();
        let program = self.vm.program;
        let ty = program.resolve_alias(ty);
        let shape = program
            .json
            .0
            .get(ty)
            .ok_or_else(|| Failure::Stop("json.schema".into()))?;
        let extra = if matches!(shape, Shape::Record(_)) {
            ty.len()
        } else {
            0
        };
        self.vm
            .take_bytes(
                std::mem::size_of::<Value>() + extra,
                Charge::Materialize,
                || "json",
            )
            .map_err(Failure::Stop)?;
        match shape {
            Shape::Optional(item) => {
                let value = if self.consume("null") {
                    None
                } else {
                    Some(self.value(item, depth + 1)?)
                };
                Ok(option_value(value))
            }
            Shape::Int | Shape::Bounded(..) => {
                let start = self.pos;
                let n = self.integer()?;
                if let Shape::Bounded(lo, hi) = shape {
                    if n < *lo || i128::from(n) >= *hi {
                        return Err(self.error(start, "range", &format!("expected {ty}")));
                    }
                }
                Ok(Value::Int(n))
            }
            Shape::Bool if self.consume("true") => Ok(Value::Bool(true)),
            Shape::Bool if self.consume("false") => Ok(Value::Bool(false)),
            Shape::Bool => Err(self.mismatch("bool")),
            Shape::Text if self.peek() == Some(b'"') => Ok(Value::Str(self.string()?)),
            Shape::Text => Err(self.mismatch("str")),
            Shape::List(item) => self.list(item, depth),
            Shape::Record(fields) => self.object(ty, Some(fields), depth),
            Shape::Dict(item) => self.object(item, None, depth),
        }
    }

    fn list(&mut self, item: &str, depth: usize) -> Parsed<Value> {
        if !self.consume("[") {
            return Err(self.mismatch("array"));
        }
        let mut items = Items::default();
        self.space();
        if !self.consume("]") {
            loop {
                if items.len() >= eval::MAX_ITEMS {
                    return Err(Failure::Stop("limit.collection".into()));
                }
                let parent = self.path.len();
                write!(self.path, "[{}]", items.len()).unwrap();
                items.push(self.value(item, depth + 1)?);
                self.path.truncate(parent);
                self.space();
                if self.consume("]") {
                    break;
                }
                self.expect(",", "expected comma or ]")?;
            }
        }
        Ok(Value::List(items))
    }

    fn object(
        &mut self,
        ty: &str,
        schema: Option<&BTreeMap<String, usize>>,
        depth: usize,
    ) -> Parsed<Value> {
        if !self.consume("{") {
            return Err(self.mismatch("object"));
        }
        let program = self.vm.program;
        let mut seen = BTreeSet::new();
        let mut fields = Vec::new();
        self.space();
        if !self.consume("}") {
            loop {
                if fields.len() >= eval::MAX_ITEMS {
                    return Err(Failure::Stop("limit.collection".into()));
                }
                self.space();
                let start = self.pos;
                let key = self.string()?;
                let parent = self.path.len();
                let child = if let Some(indices) = schema {
                    let Some(&index) = indices.get(&key) else {
                        return Err(self.error(start, "unknown", "unexpected field"));
                    };
                    let field = &program.records[ty][index];
                    self.path.push('.');
                    self.path.push_str(&field.name);
                    &field.ty
                } else {
                    // Input keys can contain private text and control characters.
                    self.path.push_str(".*");
                    ty
                };
                if !seen.insert(key.clone()) {
                    return Err(self.error(start, "duplicate", "duplicate key"));
                }
                self.space();
                self.expect(":", "expected colon")?;
                fields.push((key, self.value(child, depth + 1)?));
                self.path.truncate(parent);
                self.space();
                if self.consume("}") {
                    break;
                }
                self.expect(",", "expected comma or }")?;
            }
        }
        let Some(indices) = schema else {
            return Ok(Value::Dict(fields.into()));
        };
        if fields.len() != indices.len() {
            for field in &program.records[ty] {
                if !seen.contains(&field.name) {
                    self.path.push('.');
                    self.path.push_str(&field.name);
                    return Err(self.error(self.pos - 1, "missing", "required field"));
                }
            }
        }
        // A Qwain record stores fields in declaration order. JSON need not.
        fields.sort_unstable_by_key(|(name, _)| indices[name]);
        Ok(Value::Record(ty.into(), fields))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_work_is_charged_even_when_the_document_is_rejected() {
        let script = Script::parse(
            "type Numbers = List[int]\nfn read(s: str) -> Result[Numbers, str]:\n    return Numbers.from_json(s)",
        ).unwrap();
        let raw = "[1,2,]";
        let decode = |vm: &mut Vm<'_>| vm.decode_json("Numbers", Value::Str(raw.into()));
        let mut vm = Vm::new(&script, &[], None);
        let before = vm.bytes_left;
        assert!(matches!(decode(&mut vm).unwrap(), Value::Variant(tag, _) if tag == "Err"));
        let cost = before - vm.bytes_left;
        assert!(cost > raw.len());

        vm.bytes_left = cost - 1;
        assert_eq!(decode(&mut vm).unwrap_err(), "limit.memory");
        let failure = vm.memory_failure.unwrap();
        assert_eq!(failure.operation, "materialize");
        assert_eq!(failure.component, "json");

        let mut vm = Vm::new(&script, &[], None);
        vm.steps = 1;
        assert_eq!(decode(&mut vm).unwrap_err(), "limit.steps");
    }
}
