//! Exact octets. Views retain the immutable backing allocation, while
//! comparisons, encoders and host access see only the selected interval.
use super::{eval, Expr, Result, Value, Vm};
use std::sync::Arc;

#[derive(Clone)]
pub struct Bytes {
    data: Arc<[u8]>,
    start: usize,
    end: usize,
}

impl Bytes {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        if data.len() > eval::MAX_ITEMS {
            return Err("limit.collection".into());
        }
        Ok(Self {
            start: 0,
            end: data.len(),
            data: data.into(),
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.data[self.start..self.end]
    }

    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(self.as_slice().len() * 2);
        for &v in self.as_slice() {
            out.push(DIGITS[usize::from(v >> 4)] as char);
            out.push(DIGITS[usize::from(v & 15)] as char);
        }
        out
    }

    pub(super) fn slice(&self, from: i64, to: Option<i64>, inclusive: bool) -> Option<Self> {
        let span = super::list::bounds(self.as_slice().len(), from, to, inclusive)?;
        Some(Self {
            data: self.data.clone(),
            start: self.start + span.start,
            end: self.start + span.end,
        })
    }
}

impl std::fmt::Debug for Bytes {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Bytes({} bytes)", self.as_slice().len())
    }
}
impl PartialEq for Bytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for Bytes {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ByteOp {
    Encode,
    FromHex,
    FromList,
    Decode,
    Hex,
    Length,
}

impl ByteOp {
    pub(super) fn constructor(
        base: &Expr,
        method: &str,
        bound: impl FnOnce(&str) -> bool,
    ) -> Option<Self> {
        let Expr::Name(n) = base else { return None };
        if n != "Bytes" || bound(n) {
            return None;
        }
        match method {
            "from_hex" => Some(Self::FromHex),
            "from_list" => Some(Self::FromList),
            _ => None,
        }
    }

    pub(super) fn method(receiver: &str, method: &str) -> Option<Self> {
        match (receiver, method) {
            ("str", "bytes") => Some(Self::Encode),
            ("Bytes", "to_utf8") => Some(Self::Decode),
            ("Bytes", "to_hex") => Some(Self::Hex),
            ("Bytes", "len") => Some(Self::Length),
            _ => None,
        }
    }

    pub(super) fn input(self) -> &'static str {
        match self {
            Self::FromHex | Self::Encode => "str",
            Self::FromList => "List[int]",
            _ => "Bytes",
        }
    }

    pub(super) fn output(self) -> &'static str {
        match self {
            Self::FromHex | Self::FromList => "Result[Bytes, str]",
            Self::Encode => "Bytes",
            Self::Decode => "Result[str, str]",
            Self::Hex => "str",
            Self::Length => "int",
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Encode => "bytes",
            Self::FromHex => "from_hex",
            Self::FromList => "from_list",
            Self::Decode => "to_utf8",
            Self::Hex => "to_hex",
            Self::Length => "len",
        }
    }
}

fn invalid(message: &str) -> Value {
    Value::Variant("Err".into(), vec![Value::Str(message.into())])
}

impl Vm<'_> {
    pub(super) fn byte_operation(&mut self, op: ByteOp, value: Value) -> Result<Value> {
        use ByteOp::*;
        let work = match &value {
            Value::Bytes(bytes) => bytes.as_slice().len(),
            Value::Str(text) => text.len(),
            Value::List(items) => items.len(),
            _ => 0,
        };
        if op != Length {
            self.spend_steps(work.div_ceil(16), "bytes")?;
        }
        match (op, value) {
            (Encode, Value::Str(text)) => Ok(Value::Bytes(Bytes::new(text.into_bytes())?)),
            (FromHex, Value::Str(text)) => {
                if text.len() > 2 * eval::MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                let mut pairs = text.as_bytes().chunks_exact(2);
                if !pairs.remainder().is_empty() {
                    return Ok(invalid("Expected pairs of hexadecimal digits"));
                }
                let mut data = Vec::with_capacity(pairs.len());
                for pair in &mut pairs {
                    let digit = |b: u8| char::from(b).to_digit(16);
                    let (Some(a), Some(b)) = (digit(pair[0]), digit(pair[1])) else {
                        return Ok(invalid("Expected pairs of hexadecimal digits"));
                    };
                    data.push((16 * a + b) as u8);
                }
                Ok(eval::success(Value::Bytes(Bytes::new(data)?)))
            }
            (FromList, Value::List(items)) => {
                if items.len() > eval::MAX_ITEMS {
                    return Err("limit.collection".into());
                }
                let mut data = Vec::with_capacity(items.len());
                for item in &items {
                    let Value::Int(n) = item else {
                        return Err("type.expected List[int]".into());
                    };
                    let Ok(byte) = u8::try_from(*n) else {
                        return Ok(invalid("Expected an integer in 0..=255"));
                    };
                    data.push(byte);
                }
                Ok(eval::success(Value::Bytes(Bytes::new(data)?)))
            }
            (Decode, Value::Bytes(bytes)) => Ok(match std::str::from_utf8(bytes.as_slice()) {
                Ok(text) => eval::success(Value::Str(text.into())),
                Err(_) => invalid("Invalid UTF-8"),
            }),
            (Hex, Value::Bytes(bytes)) => Ok(Value::Str(bytes.to_hex())),
            (Length, Value::Bytes(bytes)) => Ok(Value::Int(bytes.as_slice().len() as i64)),
            _ => Err(format!("type.expected {}", op.input())),
        }
    }

    pub(super) fn compare_values(&mut self, a: &Value, op: &str, b: &Value) -> Result<bool> {
        if let Value::Bytes(bytes) = b {
            self.spend_steps(bytes.as_slice().len().div_ceil(16), "bytes")?;
        }
        eval::compare(a, op, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_views_share_storage_and_compare_only_visible_bytes() {
        let data = Bytes::new(vec![1, 0, 255, 4]).unwrap();
        let view = data
            .slice(1, None, false)
            .unwrap()
            .slice(0, Some(1), true)
            .unwrap();
        assert!(Arc::ptr_eq(&view.data, &data.data));
        assert_eq!(view, Bytes::new(vec![0, 255]).unwrap());
        assert_eq!(view.to_hex(), "00ff");
        assert!(view.slice(0, Some(2), true).is_none());
        assert!(view.slice(-1, None, false).is_none());
        assert!(view.slice(0, Some(i64::MAX), true).is_none());
        assert_eq!(view.slice(2, Some(1), false).unwrap().as_slice(), &[]);
        drop(data);
        assert_eq!(view.as_slice(), &[0, 255]);
    }
}
