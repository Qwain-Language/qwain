//! Expression parser for the script interpreter. Delimiters in quoted text
//! never participate in argument lists, ranges or conditional expressions.
use super::{Arg, Expr, Result};

const LOGIC: u8 = 1;
const COMPARE: u8 = 2;
const RANGE: u8 = 3;
const CONVERT: u8 = 4;
const ADD: u8 = 5;
const MULTIPLY: u8 = 6;
const UNARY: u8 = 7;

pub(super) fn lex(mut source: &str, line: usize) -> Result<Vec<&str>> {
    let mut tokens = Vec::new();
    loop {
        source = source.trim_start_matches([' ', '\t', '\n', '\r']);
        let Some(&first) = source.as_bytes().first() else {
            return Ok(tokens);
        };
        let size = match first {
            b'"' | b'\'' => {
                let mut escaped = false;
                let end = source.bytes().enumerate().skip(1).find(|&(_, b)| {
                    if escaped {
                        escaped = false;
                        false
                    } else {
                        escaped = b == b'\\';
                        b == first
                    }
                });
                end.ok_or_else(|| format!("{line}: syntax.unclosed_string"))?
                    .0
                    + 1
            }
            b'0'..=b'9' => {
                let count = source.bytes().take_while(u8::is_ascii_digit).count();
                if source[count..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    return Err(format!("{line}: syntax.integer"));
                }
                count
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => source
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count(),
            _ if first.is_ascii() => ["..=", "..", "->", "=>", "<=", ">=", "!=", "==", "//"]
                .iter()
                .find(|op| source.starts_with(**op))
                .map_or(1, |op| op.len()),
            _ => return Err(format!("{line}: syntax.unexpected_character")),
        };
        let (token, rest) = source.split_at(size);
        tokens.push(token);
        source = rest;
    }
}

fn string(token: &str, line: usize) -> Result<Expr> {
    let mut value = String::new();
    let mut chars = token[1..token.len() - 1].chars();
    while let Some(c) = chars.next() {
        value.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('0') => '\0',
                Some(c @ ('\\' | '"' | '\'')) => c,
                _ => return Err(format!("{line}: syntax.escape")),
            },
            '\n' | '\r' => return Err(format!("{line}: syntax.unclosed_string")),
            _ => c,
        });
    }
    Ok(Expr::Str(value))
}

// An interpolation can contain a complete expression. Skip tokenization
// only for one ordinary identifier, using the same rules as Parser::name.
pub(super) fn plain_name(text: &str) -> bool {
    text.len() <= 128
        && identifier(text)
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn identifier(token: &str) -> bool {
    token.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && !matches!(
            token,
            "_" | "let"
                | "var"
                | "fn"
                | "return"
                | "if"
                | "else"
                | "for"
                | "each"
                | "match"
                | "in"
                | "and"
                | "or"
                | "not"
                | "true"
                | "false"
        )
}

struct Parser<'a> {
    tokens: &'a [&'a str],
    line: usize,
    // Limit both parser recursion and the depth of a left-associated AST,
    // which is traversed recursively by the evaluator and by Drop.
    operators: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, code: &str) -> String {
        format!("{}: {code}", self.line)
    }

    fn peek(&self) -> &'a str {
        self.tokens.first().copied().unwrap_or("")
    }

    fn take(&mut self, token: &str) -> bool {
        if self.tokens.first() != Some(&token) {
            return false;
        }
        self.tokens = &self.tokens[1..];
        true
    }

    fn require(&mut self, token: &str) -> Result<()> {
        self.take(token)
            .then_some(())
            .ok_or_else(|| self.error(&format!("syntax.expected {token}")))
    }

    fn operator(&mut self, op: &str) -> Result<()> {
        self.operators += 1;
        if self.operators > 128 {
            return Err(self.error("limit.expression_operators"));
        }
        self.require(op)
    }

    fn name(&mut self) -> Result<String> {
        let name = self.peek();
        if !identifier(name) || name.len() > 128 {
            return Err(self.error("syntax.identifier"));
        }
        self.tokens = &self.tokens[1..];
        let mut name = name.to_owned();
        if self.take("!") {
            if self.peek() != "(" {
                return Err(self.error("syntax.expected_call"));
            }
            name.push('!');
        }
        Ok(name)
    }

    fn number(&mut self, negative: bool) -> Result<Expr> {
        let digits = self.peek();
        if digits.starts_with('0') && (digits.len() > 1 || negative) {
            return Err(self.error("syntax.integer"));
        }
        self.tokens = &self.tokens[1..];
        let text = if negative {
            format!("-{digits}")
        } else {
            digits.to_owned()
        };
        text.parse()
            .map(Expr::Int)
            .map_err(|_| self.error("range.integer"))
    }

    fn values(&mut self, depth: usize, close: &str) -> Result<Vec<Expr>> {
        let mut values = Vec::new();
        if !self.take(close) {
            loop {
                values.push(self.parse(LOGIC, depth)?);
                if self.take(close) {
                    break;
                }
                self.require(",")?;
                if self.take(close) {
                    break;
                }
            }
        }
        Ok(values)
    }

    fn argument(&mut self, depth: usize, line: Option<usize>) -> Result<Arg> {
        if self.take("..") {
            return Ok(Arg::Spread(self.parse(LOGIC, depth)?));
        }
        let add = self.take("+");
        let shorthand = !add && self.take(".");
        let labeled = self.tokens.get(1) == Some(&":") && identifier(self.peek());
        if !(add || shorthand || labeled) {
            return Ok(Arg::Pos(self.parse(LOGIC, depth)?));
        }
        let key = self.name()?;
        let value = if shorthand || (add && self.peek() != ":") {
            Expr::Name(key.clone())
        } else {
            self.require(":")?;
            if line.is_some() {
                self.tuple_or_value(depth)?
            } else if !add && matches!(self.peek(), "," | ")") {
                Expr::Name(key.clone())
            } else {
                self.parse(LOGIC, depth)?
            }
        };
        Ok(Arg::Named {
            key,
            value,
            add,
            line,
        })
    }

    fn tuple_or_value(&mut self, depth: usize) -> Result<Expr> {
        let first = self.parse(LOGIC, depth)?;
        if self.peek() != "," {
            return Ok(first);
        }
        let mut values = vec![first];
        while self.take(",") {
            values.push(self.parse(LOGIC, depth)?);
        }
        Ok(Expr::Tuple(values))
    }

    fn arguments(&mut self, depth: usize) -> Result<Vec<Arg>> {
        let mut args = Vec::new();
        while !self.take(")") {
            args.push(self.argument(depth, None)?);
            if !self.take(",") {
                self.require(")")?;
                break;
            }
        }
        Ok(args)
    }

    fn dictionary(&mut self, depth: usize) -> Result<Expr> {
        if self.take("}") {
            return Ok(Expr::Dict);
        }
        self.require("for")?;
        let mut names = vec![self.name()?];
        while self.take(",") {
            names.push(self.name()?);
        }
        self.require("in")?;
        let mut sources = vec![self.parse(LOGIC, depth)?];
        while self.take(",") {
            sources.push(self.parse(LOGIC, depth)?);
        }
        self.require(":")?;
        self.require("last")?;
        let key = self.parse(LOGIC, depth)?;
        self.require("=>")?;
        let value = self.parse(LOGIC, depth)?;
        self.require("}")?;
        Ok(Expr::DictFor(
            names,
            sources,
            Box::new(key),
            Box::new(value),
        ))
    }

    fn prefix(&mut self, min: u8, depth: usize) -> Result<Expr> {
        let token = self.peek();
        match token {
            "if" => {
                self.take("if");
                let test = self.parse(LOGIC, depth)?;
                self.require(":")?;
                let yes = self.parse(LOGIC, depth)?;
                self.require("else")?;
                self.require(":")?;
                let no = self.parse(LOGIC, depth)?;
                Ok(Expr::If(Box::new(test), Box::new(yes), Box::new(no)))
            }
            "each" => {
                self.take("each");
                let function = self.name()?;
                self.require("in")?;
                Ok(Expr::Each(function, Box::new(self.parse(LOGIC, depth)?)))
            }
            "true" | "false" => {
                self.take(token);
                Ok(Expr::Bool(token == "true"))
            }
            "not" if min <= COMPARE => {
                self.take("not");
                Ok(Expr::Unary(
                    token.into(),
                    Box::new(self.parse(COMPARE, depth)?),
                ))
            }
            "-" => {
                self.take("-");
                if self.peek().starts_with(|c: char| c.is_ascii_digit()) {
                    self.number(true)
                } else {
                    Ok(Expr::Unary(
                        token.into(),
                        Box::new(self.parse(UNARY, depth)?),
                    ))
                }
            }
            "(" => {
                self.take("(");
                if self.take(")") {
                    return Ok(Expr::Tuple(Vec::new()));
                }
                let first = self.parse(LOGIC, depth)?;
                if self.take(")") {
                    return Ok(Expr::Group(Box::new(first)));
                }
                self.require(",")?;
                let mut items = vec![first];
                items.extend(self.values(depth, ")")?);
                Ok(Expr::Tuple(items))
            }
            "[" => {
                self.take("[");
                Ok(Expr::List(self.values(depth, "]")?))
            }
            "{" => {
                self.take("{");
                self.dictionary(depth)
            }
            _ if token.starts_with(['"', '\'']) => {
                self.take(token);
                string(token, self.line)
            }
            _ if token.starts_with(|c: char| c.is_ascii_digit()) => self.number(false),
            _ => self.name().map(Expr::Name),
        }
    }

    fn comparison(&mut self, first: Expr, depth: usize) -> Result<Expr> {
        let mut comparisons = Vec::new();
        let mut membership = false;
        loop {
            let op = self.peek();
            if !matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" | "not") {
                break;
            }
            if membership || (!comparisons.is_empty() && matches!(op, "in" | "not")) {
                return Err(self.error("syntax.mixed_membership"));
            }
            self.operator(op)?;
            let op = if op == "not" {
                self.require("in")?;
                "not in"
            } else {
                op
            };
            membership = matches!(op, "in" | "not in");
            comparisons.push((op.into(), self.parse(COMPARE + 1, depth)?));
        }
        Ok(Expr::Compare(Box::new(first), comparisons))
    }

    fn parse(&mut self, min: u8, depth: usize) -> Result<Expr> {
        if depth >= 32 {
            return Err(self.error("limit.expression_depth"));
        }
        let mut lhs = self.prefix(min, depth + 1)?;
        let mut connective = None;
        let mut has_range = false;
        loop {
            let op = self.peek();
            let precedence = match op {
                "or" | "and" => LOGIC,
                "<" | ">" | "<=" | ">=" | "==" | "!=" | "in" | "not" => COMPARE,
                ".." | "..=" => RANGE,
                "->" => CONVERT,
                "+" | "-" => ADD,
                "*" | "/" | "//" | "%" => MULTIPLY,
                "(" | "." | "[" => UNARY + 1,
                _ => break,
            };
            if precedence < min {
                break;
            }
            if precedence == COMPARE {
                lhs = self.comparison(lhs, depth + 1)?;
                continue;
            }
            self.operator(op)?;
            let left = Box::new(lhs);
            lhs = match op {
                "(" => Expr::Call(left, self.arguments(depth + 1)?),
                "." => Expr::Field(left, self.name()?),
                "[" => {
                    let index = self.parse(LOGIC, depth + 1)?;
                    self.require("]")?;
                    Expr::Index(left, Box::new(index))
                }
                "->" => Expr::Cast(left, self.name()?),
                ".." | "..=" => {
                    if has_range {
                        return Err(self.error("syntax.range"));
                    }
                    has_range = true;
                    let end = if op == ".."
                        && matches!(
                            self.peek(),
                            "" | ")" | "]" | "}" | "," | ":" | "=>" | "else" | "and" | "or"
                        ) {
                        None
                    } else {
                        Some(Box::new(self.parse(RANGE + 1, depth + 1)?))
                    };
                    Expr::Range(left, end, op == "..=")
                }
                _ => {
                    if precedence == LOGIC && connective.replace(op).is_some_and(|last| last != op)
                    {
                        return Err(self.error("syntax.mixed_logic"));
                    }
                    let right = self.parse(precedence + 1, depth + 1)?;
                    Expr::Binary(left, op.into(), Box::new(right))
                }
            };
        }
        Ok(lhs)
    }
}

/// A block entry is one constructor argument, with no trailing comma.
pub(super) fn record_arg(text: &str, line: usize) -> Result<Arg> {
    let tokens = lex(text, line)?;
    let mut parser = Parser {
        tokens: &tokens,
        line,
        operators: 0,
    };
    let arg = parser.argument(0, Some(line))?;
    if !parser.tokens.is_empty() || matches!(arg, Arg::Pos(_)) {
        return Err(format!("{line} syntax.field"));
    }
    Ok(arg)
}

/// A comma-separated return can omit its tuple's outer parentheses.
pub(super) fn expr(text: &str, line: usize) -> Result<Expr> {
    let tokens = lex(text, line)?;
    let mut parser = Parser {
        tokens: &tokens,
        line,
        operators: 0,
    };
    let value = parser.tuple_or_value(0)?;
    if !parser.tokens.is_empty() {
        return Err(parser.error("syntax.trailing"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Expr {
        expr(source, 41).unwrap_or_else(|e| panic!("{source}: {e}"))
    }

    #[test]
    fn arithmetic_inside_comparisons_and_explicit_logic_groups() {
        let Expr::Binary(left, op, right) =
            parse("not x == 9 or (active and 0 <= x < hi - 1 + a * 2)")
        else {
            panic!()
        };
        assert_eq!(op, "or");
        assert!(
            matches!(*left, Expr::Unary(ref op, ref inner) if op == "not" && matches!(**inner, Expr::Compare(..)))
        );
        let Expr::Group(inner) = *right else { panic!() };
        let Expr::Binary(_, and, chain) = *inner else {
            panic!()
        };
        assert_eq!(and, "and");
        let Expr::Compare(_, comparisons) = *chain else {
            panic!()
        };
        assert_eq!(comparisons.len(), 2);
        let Expr::Binary(sub, add, product) = &comparisons[1].1 else {
            panic!()
        };
        assert_eq!(add, "+");
        assert!(matches!(**sub, Expr::Binary(_,ref op,_) if op == "-"));
        assert!(matches!(**product, Expr::Binary(_,ref op,_) if op == "*"));
        assert_eq!(
            expr("x or y and z", 6).unwrap_err(),
            "6: syntax.mixed_logic"
        );
    }

    #[test]
    fn cast_distinguishes_a_chain_from_a_grouped_sum() {
        let Expr::Cast(chain, _) = parse("1 + 2 -> str") else {
            panic!()
        };
        let Expr::Cast(sum, _) = parse("(1 + 2) -> str") else {
            panic!()
        };
        assert!(matches!(*chain, Expr::Binary(..)));
        assert!(matches!(*sum, Expr::Group(s) if matches!(*s, Expr::Binary(..))));
    }

    #[test]
    fn ranges_have_a_distinct_inclusive_end_and_membership_is_one_test() {
        let Expr::Compare(_, tests) = parse("count(items) not in 1..=3") else {
            panic!()
        };
        assert!(matches!(&tests[..], [(op, Expr::Range(_, Some(_), true))] if op=="not in"));
        let Expr::Index(_, index) = parse("xs[begin..end]") else {
            panic!()
        };
        assert!(matches!(*index, Expr::Range(_, Some(_), false)));
        assert!(matches!(parse("1.."), Expr::Range(_, None, false)));
        assert!(expr("1 <= x in 1..", 1).is_err());
    }

    #[test]
    fn method_calls_and_named_constructors_preserve_argument_order() {
        let Expr::Call(method, args) =
            parse("rows[i].push!(Row(..point, +team, +total: item.total,))")
        else {
            panic!()
        };
        assert!(
            matches!(*method, Expr::Field(ref obj, ref m) if m == "push!" && matches!(**obj, Expr::Index(..)))
        );
        let [Arg::Pos(Expr::Call(_, fields))] = &args[..] else {
            panic!()
        };
        assert!(
            matches!(&fields[..], [Arg::Spread(Expr::Name(point)), Arg::Named { key: a, value: Expr::Name(b), add: true, .. }, Arg::Named { key: e, value: Expr::Field(..), add: true, .. }]
                        if point=="point" && a=="team" && a==b && e=="total")
        );
    }

    #[test]
    fn collection_and_mapping_expressions_keep_each_source() {
        let Expr::DictFor(names, sources, key, value) =
            parse("{for i, row in 1.., rows: last row.team => i}")
        else {
            panic!()
        };
        assert_eq!(names, ["i", "row"]);
        assert!(matches!(
            &sources[..],
            [Expr::Range(_, None, false), Expr::Name(_)]
        ));
        assert!(matches!(*key, Expr::Field(..)));
        assert!(matches!(*value, Expr::Name(_)));
        assert!(
            matches!(parse("each convert in [[1,2], [3,4]]"), Expr::Each(_, xs) if matches!(*xs, Expr::List(_)))
        );
        assert!(matches!(parse("rows, log"), Expr::Tuple(fields) if fields.len()==2));
        assert!(matches!(parse("raw -> int"), Expr::Cast(_, t) if t=="int"));
    }

    #[test]
    fn quoted_delimiters_and_unicode_survive_lexing() {
        let Expr::If(_, yes, no) =
            parse(r#"if line == "": "Кубок «{row.team}» #\n" else: 'a\"b,=>({{}}'"#)
        else {
            panic!()
        };
        assert!(matches!(*yes, Expr::Str(s) if s == "Кубок «{row.team}» #\n"));
        assert!(matches!(*no, Expr::Str(s) if s == "a\"b,=>({{}}"));
        assert!(matches!(parse("-9223372036854775808"), Expr::Int(i64::MIN)));
    }

    #[test]
    fn malformed_or_oversize_expressions_are_diagnostics() {
        for source in [
            "",
            "fn",
            "1.5",
            "1in x",
            "01",
            "-0",
            "9223372036854775808",
            "x invalid",
            "a[",
            "x..=",
            "x..=2..3",
            "f(1,,2)",
            "f(.x: 2)",
            "a !",
            "x not less",
            r#""a\z""#,
            r#""a\""#,
            "if x: y",
            "each f items",
            "f(1 2)",
            "]",
            "ф",
        ] {
            assert!(expr(source, 8).unwrap_err().starts_with("8:"), "{source}");
        }
        let nested = format!("{}x{}", "f(".repeat(512), ")".repeat(512));
        assert_eq!(expr(&nested, 8).unwrap_err(), "8: limit.expression_depth");
        for suffix in [".x", " + x", " <= x"] {
            let chain = format!("x{}", suffix.repeat(512));
            assert_eq!(
                expr(&chain, 8).unwrap_err(),
                "8: limit.expression_operators"
            );
        }
    }
}
