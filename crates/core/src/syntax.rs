//! File structure for the first, deliberately small predicate language.
//! All positions refer to the unmodified UTF-8 input, including CRLF and tabs.
use crate::{Diagnostic, Result, Site};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub(crate) struct Example {
    pub at: Site,
    pub args: Vec<i64>,
    pub expected: bool,
}

pub(crate) struct Declaration<'a> {
    pub name: &'a str,
    pub params: Vec<&'a str>,
    pub examples: Vec<Example>,
    pub body: Line<'a>,
}

#[derive(Clone)]
pub(crate) struct Line<'a> {
    indent: usize,
    line: usize,
    offset: usize,
    code_len: usize,
    rest: &'a str,
}

impl<'a> Line<'a> {
    pub(crate) fn line_start(&self) -> usize {
        self.offset
    }

    /// Parse an isolated editor argument. No file-level comment stripping.
    pub(crate) fn fragment(text: &'a str) -> Self {
        Self {
            indent: 0,
            line: 1,
            offset: 0,
            code_len: text.len(),
            rest: text,
        }
    }

    pub fn site(&self) -> Site {
        let start = self.code_len - self.rest.len();
        Site {
            line: self.line,
            column: start + 1,
            offset: self.offset + start,
        }
    }

    pub fn error(&self, code: &'static str) -> Diagnostic {
        self.site().error(code)
    }

    /// The end of the last token, before any trailing whitespace or comment.
    pub(crate) fn end(&self) -> Site {
        let start = self.site();
        let width = self.rest.trim_end_matches([' ', '\t']).len();
        Site {
            line: self.line,
            column: start.column + width,
            offset: start.offset + width,
        }
    }

    pub fn done(&self) -> bool {
        self.rest.is_empty()
    }

    pub fn eat(&mut self, s: &str) -> bool {
        if let Some(after) = self.rest.strip_prefix(s) {
            if s.as_bytes()[0].is_ascii_alphabetic() && after.starts_with(ident_char) {
                return false;
            }
            self.rest = after.trim_start_matches([' ', '\t']);
            return true;
        }
        false
    }

    pub fn require(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.error("syntax.expected_token"))
        }
    }

    pub fn finish(&self) -> Result<()> {
        if self.done() {
            Ok(())
        } else {
            Err(self.error("syntax.trailing"))
        }
    }

    pub fn name(&mut self) -> Result<&'a str> {
        let word = self.rest;
        let id = &word[..word.find(|c| !ident_char(c)).unwrap_or(word.len())];
        if id.len() > 128 {
            return Err(self.error("limit.identifier"));
        }
        if id.is_empty()
            || id.as_bytes()[0].is_ascii_digit()
            || matches!(
                id,
                "_" | "fn"
                    | "return"
                    | "examples"
                    | "true"
                    | "false"
                    | "and"
                    | "or"
                    | "int"
                    | "bool"
                    | "let"
                    | "var"
                    | "if"
                    | "else"
                    | "edit"
            )
        {
            return Err(self.error("syntax.identifier"));
        }
        self.rest = word[id.len()..].trim_start_matches([' ', '\t']);
        Ok(id)
    }

    pub fn hole(&mut self) -> Result<Option<&'a str>> {
        let Some(after) = self.rest.strip_prefix('?') else {
            return Ok(None);
        };
        let named = after.starts_with(ident_char);
        self.rest = after.trim_start_matches([' ', '\t']);
        Ok(Some(if named { self.name()? } else { "" }))
    }

    pub fn starts_number(&self) -> bool {
        self.rest.starts_with('-') || self.rest.starts_with(|c: char| c.is_ascii_digit())
    }

    pub fn integer(&mut self) -> Result<i64> {
        let digits = self.rest.strip_prefix('-').unwrap_or(self.rest);
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        let size = end + self.rest.len() - digits.len();
        let literal = &self.rest[..size];
        if end == 0
            || (digits.starts_with('0') && size != 1)
            || self.rest[size..].starts_with(ident_char)
        {
            return Err(self.error("syntax.integer"));
        }
        let value = literal.parse().map_err(|_| self.error("range.integer"))?;
        self.rest = self.rest[size..].trim_start_matches([' ', '\t']);
        Ok(value)
    }

    fn header(&mut self) -> Result<(&'a str, Vec<&'a str>)> {
        self.require("fn")?;
        let name = self.name()?;
        self.require("(")?;
        let mut params = vec![];
        if !self.eat(")") {
            loop {
                let at = self.site();
                let param = self.name()?;
                if params.contains(&param) {
                    return Err(at.error("name.duplicate_parameter"));
                }
                if params.len() >= 16 {
                    return Err(at.error("limit.parameters"));
                }
                self.require(":")?;
                self.require("int")?;
                params.push(param);
                if self.eat(")") {
                    break;
                }
                self.require(",")?;
            }
        }
        self.require("->")?;
        if !self.eat("bool") {
            return Err(self.error("syntax.expected_bool_return"));
        }
        self.require(":")?;
        self.finish()?;
        Ok((name, params))
    }

    fn example(&mut self, arity: usize) -> Result<Example> {
        let at = self.site();
        let tuple = self.eat("(");
        let mut args = Vec::new();
        if !tuple || !self.eat(")") {
            loop {
                args.push(self.integer()?);
                if !tuple || self.eat(")") {
                    break;
                }
                self.require(",")?;
            }
        }
        if args.len() != arity {
            return Err(at.error("example.arity"));
        }
        self.require("=>")?;
        let expected = if self.eat("true") {
            true
        } else {
            self.require("false")?;
            false
        };
        self.finish()?;
        Ok(Example { at, args, expected })
    }
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub(crate) fn is_name(text: &str) -> bool {
    Line::fragment(text).name() == Ok(text)
}

pub(crate) fn parse(text: &str) -> Result<Vec<Declaration<'_>>> {
    if text.len() > crate::MAX_SOURCE {
        return Err(Site::START.error("limit.source"));
    }
    let mut offset = 0;
    let mut style = None;
    let mut lines = Vec::new();
    for (number, original) in text.split_inclusive('\n').enumerate() {
        let raw = original.strip_suffix('\n').unwrap_or(original);
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let code = raw.split('#').next().unwrap();
        let rest = code.trim_start_matches([' ', '\t']);
        let mut row = Line {
            indent: 0,
            line: number + 1,
            offset,
            code_len: code.len(),
            rest,
        };
        offset += original.len();
        if row.done() {
            continue;
        }
        let prefix = &code[..code.len() - rest.len()];
        if !prefix.is_empty() {
            let tabs = prefix.starts_with('\t');
            let unit = if tabs { "\t" } else { "    " };
            row.indent = prefix.len() / unit.len();
            if row.indent > 2
                || prefix != unit.repeat(row.indent)
                || *style.get_or_insert(tabs) != tabs
            {
                return Err(row.error("syntax.indent"));
            }
        }
        lines.push(row);
    }
    let mut lines = lines.into_iter().peekable();
    let mut functions = Vec::new();
    let mut names = HashSet::new();
    let mut count = 0;
    while let Some(mut head) = lines.next() {
        if head.indent != 0 {
            return Err(head.error("syntax.indent"));
        }
        if functions.len() >= 32 {
            return Err(head.error("limit.functions"));
        }
        let at = head.site();
        let (name, params) = head.header()?;
        if !names.insert(name) {
            return Err(at.error("name.duplicate_function"));
        }
        let mut examples = vec![];
        let mut seen = HashSet::new();
        let mut body = lines.next().ok_or(at.error("syntax.return"))?;
        if body.indent == 1 && body.eat("examples") {
            body.require(":")?;
            body.finish()?;
            while let Some(mut line) = lines.next_if(|line| line.indent == 2) {
                count += 1;
                if count > 1024 {
                    return Err(line.error("limit.examples"));
                }
                let example = line.example(params.len())?;
                if !seen.insert(example.args.clone()) {
                    return Err(example.at.error("example.duplicate"));
                }
                examples.push(example);
            }
            if examples.is_empty() {
                return Err(body.error("example.empty"));
            }
            body = lines.next().ok_or(at.error("syntax.return"))?;
        }
        if body.indent != 1 || !body.eat("return") {
            return Err(body.error("syntax.return"));
        }
        functions.push(Declaration {
            name,
            params,
            examples,
            body,
        });
    }
    if functions.is_empty() {
        return Err(Site::START.error("syntax.empty"));
    }
    Ok(functions)
}
