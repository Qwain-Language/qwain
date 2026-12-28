//! Compact UTF-8 output. Keep record declaration order and dictionary
//! insertion order. The ordinary text limit applies after escaping.
use super::{eval, BTreeSet, Charge, Result, Value, Vm, MAX_DEPTH};
use eval::append;

impl Vm<'_> {
    pub(in crate::script) fn encode_json(&mut self, value: &Value) -> Result<Value> {
        let mut out = String::new();
        self.write_json(&mut out, value, 0)?;
        Ok(Value::Str(out))
    }

    fn write_json(&mut self, out: &mut String, value: &Value, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err("limit.json_depth".into());
        }
        self.tick()?;
        match value {
            Value::Int(_) | Value::Bool(_) => eval::append_scalar(out, value),
            Value::Str(text) => quoted(out, text),
            Value::Variant(tag, fields) => match (tag.as_str(), fields.as_slice()) {
                ("None", []) => append(out, "null"),
                // Some(None) would silently round-trip as None.
                ("Some", [Value::Variant(inner, _)]) if inner == "None" => {
                    Err("json.ambiguous_null".into())
                }
                ("Some", [v]) => self.write_json(out, v, depth + 1),
                _ => Err("json.unsupported_type".into()),
            },
            Value::List(items) => {
                if items.len() > eval::MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                append(out, "[")?;
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        append(out, ",")?;
                    }
                    self.write_json(out, item, depth + 1)?;
                }
                append(out, "]")
            }
            Value::Record(..) | Value::Dict(_) => {
                let fields: &[(String, Value)] = match value {
                    Value::Record(_, fields) => fields,
                    Value::Dict(entries) => entries,
                    _ => unreachable!(),
                };
                if fields.len() > eval::MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                // Rust embedders can supply duplicate dictionary keys. A record
                // already passed its declaration check at construction or entry.
                let mut keys = BTreeSet::new();
                let dict = matches!(value, Value::Dict(_));
                if dict {
                    self.take_bytes(
                        fields.len() * std::mem::size_of::<&str>(),
                        Charge::Materialize,
                        || "json",
                    )?;
                }
                append(out, "{")?;
                for (i, (name, field)) in fields.iter().enumerate() {
                    if dict && !keys.insert(name.as_str()) {
                        return Err("json.duplicate".into());
                    }
                    if i != 0 {
                        append(out, ",")?;
                    }
                    quoted(out, name)?;
                    append(out, ":")?;
                    self.write_json(out, field, depth + 1)?;
                }
                append(out, "}")
            }
            _ => Err("json.unsupported_type".into()),
        }
    }
}

// Bytes needing an escape are all ASCII, so both edges of an unescaped
// span are UTF-8 boundaries. Copy it once, including non-ASCII text.
fn quoted(out: &mut String, text: &str) -> Result<()> {
    const HEX: &[u8] = b"0123456789abcdef";
    append(out, "\"")?;
    let mut start = 0;
    for (i, byte) in text.bytes().enumerate() {
        let escape;
        let s = match byte {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            8 => "\\b",
            12 => "\\f",
            0..=31 => {
                escape = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[usize::from(byte >> 4)],
                    HEX[usize::from(byte & 15)],
                ];
                std::str::from_utf8(&escape).expect("ASCII JSON escape")
            }
            _ => continue,
        };
        append(out, &text[start..i])?;
        append(out, s)?;
        start = i + 1;
    }
    append(out, &text[start..])?;
    append(out, "\"")
}
