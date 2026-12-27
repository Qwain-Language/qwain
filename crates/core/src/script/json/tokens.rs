//! JSON tokens. Positions remain UTF-8 boundaries, including on failure.
//! Never splice text from the input into diagnostics.
use super::{Decoder, Failure, Parsed};

impl Decoder<'_, '_, '_> {
    pub(super) fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    pub(super) fn consume(&mut self, literal: &str) -> bool {
        if self.text[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            true
        } else {
            false
        }
    }

    pub(super) fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }

    pub(super) fn expect(&mut self, token: &str, message: &str) -> Parsed<()> {
        if self.consume(token) {
            Ok(())
        } else {
            Err(self.syntax(message))
        }
    }

    pub(super) fn error(&self, pos: usize, code: &str, detail: &str) -> Failure {
        let (mut line, mut column, mut cr) = (1, 1, false);
        for c in self.text[..pos].chars() {
            if c == '\n' && cr {
                cr = false;
                continue;
            }
            cr = c == '\r';
            if cr || c == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        Failure::Invalid(format!(
            "json.{code} {} at {line}:{column} {detail}",
            self.path
        ))
    }

    pub(super) fn syntax(&self, message: &str) -> Failure {
        self.error(self.pos, "syntax", message)
    }

    pub(super) fn mismatch(&self, expected: &str) -> Failure {
        let rest = &self.text[self.pos..];
        let got = match self.peek() {
            Some(b'"') => "str",
            Some(b'[') => "array",
            Some(b'{') => "object",
            Some(b'-' | b'0'..=b'9') => "number",
            _ if rest.starts_with("null") => "null",
            _ if rest.starts_with("true") || rest.starts_with("false") => "bool",
            _ => return self.syntax("expected value"),
        };
        self.error(self.pos, "type", &format!("expected {expected}, got {got}"))
    }

    fn digits(&mut self) -> Parsed<()> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.syntax("expected digit"));
        }
        Ok(())
    }

    pub(super) fn integer(&mut self) -> Parsed<i64> {
        let start = self.pos;
        if !matches!(self.peek(), Some(b'-' | b'0'..=b'9')) {
            return Err(self.mismatch("int"));
        }
        self.consume("-");
        if self.consume("0") {
            if matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.syntax("leading zero"));
            }
        } else {
            self.digits()?;
        }
        let end = self.pos;
        if self.consume(".") {
            self.digits()?;
        }
        if self.consume("e") || self.consume("E") {
            if !self.consume("+") {
                self.consume("-");
            }
            self.digits()?;
        }
        if self.pos != end {
            return Err(self.error(start, "type", "expected int, got decimal"));
        }
        self.text[start..end]
            .parse()
            .map_err(|_| self.error(start, "range", "expected signed 64-bit int"))
    }

    fn hex(&mut self) -> Parsed<u32> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self
                .peek()
                .and_then(|b| char::from(b).to_digit(16))
                .ok_or_else(|| self.syntax("expected hex digit"))?;
            unit = unit * 16 + digit;
            self.pos += 1;
        }
        Ok(unit)
    }

    fn unicode(&mut self) -> Parsed<char> {
        let first = self.hex()?;
        let scalar = match first {
            0xd800..=0xdbff => {
                self.expect("\\u", "expected low surrogate")?;
                let second = self.hex()?;
                if !(0xdc00..=0xdfff).contains(&second) {
                    return Err(self.error(self.pos - 4, "syntax", "expected low surrogate"));
                }
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            0xdc00..=0xdfff => {
                return Err(self.error(self.pos - 4, "syntax", "unexpected low surrogate"))
            }
            _ => first,
        };
        char::from_u32(scalar).ok_or_else(|| self.syntax("invalid Unicode scalar"))
    }

    pub(super) fn string(&mut self) -> Parsed<String> {
        self.expect("\"", "expected quoted key")?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.text[self.pos..].chars().next() else {
                return Err(self.syntax("unterminated string"));
            };
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let escaped = match self.peek() {
                        Some(b'"' | b'\\' | b'/') => char::from(self.text.as_bytes()[self.pos]),
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.pos += 1;
                            out.push(self.unicode()?);
                            continue;
                        }
                        _ => return Err(self.syntax("invalid escape")),
                    };
                    self.pos += 1;
                    out.push(escaped);
                }
                '\0'..='\u{1f}' => return Err(self.syntax("unescaped control character")),
                _ => {
                    self.pos += ch.len_utf8();
                    out.push(ch);
                }
            }
        }
    }
}
