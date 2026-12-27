//! Record origins for an immutable editor buffer. The type checker has already
//! proved that every target field is either copied or supplied exactly once.
//! Use the original tokens to recover spellings, including shorthand and trivia.
use super::super::{expr, parse, Line, Result, Script};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct RecordOrigin {
    pub offset: usize,
    pub end: usize,
    pub target: String,
    pub base: String,
    pub fields: Vec<FieldOrigin>,
}

#[derive(Debug)]
pub struct FieldOrigin {
    pub name: String,
    pub kind: &'static str,
    /// None means "read this field from the base". Share the base text.
    pub value: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Token<'a> {
    pub text: &'a str,
    pub line: usize,
    pub offset: usize,
}

impl Token<'_> {
    fn end(&self) -> usize {
        self.offset + self.text.len()
    }
}

struct Site<'a> {
    line: usize,
    owner: usize,
    target: &'a str,
    base: &'a [Token<'a>],
    fields: Vec<&'a [Token<'a>]>,
}

pub(super) fn arguments<'a>(tokens: &'a [Token<'a>]) -> Option<Vec<&'a [Token<'a>]>> {
    let (mut depth, mut start) = (0, 0);
    let mut args = vec![];
    for (i, t) in tokens.iter().enumerate() {
        match t.text {
            "," | ")" if depth == 0 => {
                if start < i {
                    args.push(&tokens[start..i]);
                }
                if t.text == ")" {
                    return Some(args);
                }
                start = i + 1;
            }
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
    }
    None
}

pub(super) struct SourceTokens<'a> {
    pub lines: Vec<Line>,
    pub groups: BTreeMap<usize, Vec<Token<'a>>>,
}

pub(super) fn tokens(source: &str) -> Result<SourceTokens<'_>> {
    let mut groups = BTreeMap::<usize, Vec<Token>>::new();
    let mut invalid = false;
    let lines = parse::lines_with(source, |first, line, code| {
        let group = groups.entry(first).or_default();
        if let Ok(parts) = expr::lex(code, line) {
            group.extend(parts.into_iter().map(|text| Token {
                text,
                line,
                offset: text.as_ptr() as usize - source.as_ptr() as usize,
            }));
        } else {
            invalid = true;
        }
    })?;
    if invalid {
        return Err("edit.location".into());
    }
    Ok(SourceTokens { lines, groups })
}

fn sites(source: &str, mut visit: impl FnMut(Site<'_>)) -> Result<()> {
    let SourceTokens { lines, groups } = tokens(source)?;
    let mut owner = 0;
    for (i, row) in lines.iter().enumerate() {
        let tokens = &groups[&row.no];
        if row.depth == 0 {
            owner = row.no;
        }
        for (j, head) in tokens.windows(3).enumerate() {
            if head[1].text == "(" && head[2].text == ".." {
                if let Some(args) = arguments(&tokens[j + 2..]) {
                    if let Some((base, fields)) = args.split_first() {
                        visit(Site {
                            line: row.no,
                            owner,
                            target: head[0].text,
                            base,
                            fields: fields.to_vec(),
                        });
                    }
                }
            }
        }
        if let [kw, _, colon, target] = tokens.as_slice() {
            if kw.text != "let" || colon.text != ":" {
                continue;
            }
            let mut rows = lines[i + 1..].iter().take_while(|r| r.depth > row.depth);
            let Some(first) = rows.next() else { continue };
            let base = &groups[&first.no];
            if base.first().is_some_and(|t| t.text == "..") {
                visit(Site {
                    line: row.no,
                    owner,
                    target: target.text,
                    base,
                    fields: rows.map(|r| groups[&r.no].as_slice()).collect(),
                });
            }
        }
    }
    Ok(())
}

fn spelling(source: &str, parts: &[Token<'_>]) -> String {
    let mut text = String::new();
    let mut last: Option<Token> = None;
    for &t in parts {
        if let Some(prev) = last {
            if t.line == prev.line {
                text.push_str(&source[prev.end()..t.offset]);
            } else {
                text.push(' ');
            }
        }
        text.push_str(t.text);
        last = Some(t);
    }
    text
}

fn label<'a>(arg: &'a [Token<'a>]) -> Option<(Token<'a>, &'a [Token<'a>])> {
    let (first, rest) = arg.split_first()?;
    let (key, tail) = if matches!(first.text, "." | "+") {
        rest.split_first()?
    } else {
        (first, rest)
    };
    Some((
        *key,
        match tail {
            [colon, value @ ..] if colon.text == ":" => value,
            [] if matches!(first.text, "." | "+") => &[],
            _ => return None,
        },
    ))
}

impl Script {
    /// Only include bodies for which the caller obtained a complete typed plan.
    /// This also excludes target defaults the typed interpreter cannot lower.
    pub fn record_origins(&self, checked: &BTreeSet<usize>) -> Vec<RecordOrigin> {
        let mut origins = vec![];
        let mut budget = 256 * 1024usize;
        let mut remaining = 4096usize;
        let source = &self.source;
        let _ = sites(source, |site| {
            if !checked.contains(&site.owner) || site.base.len() < 2 || budget == 0 {
                return;
            }
            let target = self.resolve_alias(site.target);
            let Some(decl) = self.records.get(target) else {
                return;
            };
            if remaining < decl.len() {
                return;
            }
            let base = spelling(source, &site.base[1..]);
            let explicit: BTreeMap<_, _> = site
                .fields
                .iter()
                .filter_map(|arg| {
                    let (key, value) = label(arg)?;
                    let expression = if value.is_empty() {
                        key.text.to_owned()
                    } else {
                        spelling(source, value)
                    };
                    let kind = if arg[0].text == "+" {
                        "added"
                    } else {
                        "updated"
                    };
                    Some((key.text, (kind, expression)))
                })
                .collect();
            if explicit.len() != site.fields.len() {
                return;
            }
            let size = target.len()
                + base.len()
                + decl.iter().map(|p| p.name.len()).sum::<usize>()
                + explicit.values().map(|(_, v)| v.len()).sum::<usize>();
            if size > budget {
                budget = 0;
                return;
            }
            remaining -= decl.len();
            budget -= size;
            let fields = decl
                .iter()
                .map(|p| {
                    let (kind, value) = explicit
                        .get(p.name.as_str())
                        .map_or(("copied", None), |(k, v)| (*k, Some(v.clone())));
                    FieldOrigin {
                        name: p.name.clone(),
                        kind,
                        value,
                    }
                })
                .collect();
            origins.push(RecordOrigin {
                offset: site.base[0].offset,
                end: site.base.last().unwrap().end(),
                target: target.to_owned(),
                base,
                fields,
            });
        });
        origins
    }
}

#[derive(Debug)]
pub struct FieldFix {
    pub offset: usize,
    pub original: String,
    pub replacement: String,
    pub line: usize,
}

/// One unambiguous syntactic correction. Check the entire candidate statically.
/// Never evaluate input, including examples, during inspection.
pub fn field_fix(source: &str, diagnostic: &str) -> Option<FieldFix> {
    if source.len() > crate::MAX_SOURCE {
        return None;
    }
    let (line, body) = diagnostic.split_once(' ')?;
    let line = line.parse::<usize>().ok()?;
    let field = body.strip_prefix("call.add_required ")?;
    let mut candidates = Vec::new();
    sites(source, |site| {
        for arg in site.fields {
            let Some((key, value)) = label(arg) else {
                continue;
            };
            if key.text != field || (site.line != line && key.line != line) || arg[0].text == "+" {
                continue;
            }
            let end = if value.is_empty() {
                arg.last().unwrap().end()
            } else {
                key.end()
            };
            let offset = arg[0].offset;
            if source[offset..end].contains(['\r', '\n']) {
                continue;
            }
            candidates.push(FieldFix {
                offset,
                line: arg[0].line,
                original: source[offset..end].to_owned(),
                replacement: format!("+{field}"),
            });
        }
    })
    .ok()?;
    if candidates.len() != 1 {
        return None;
    }
    let fix = candidates.pop()?;
    let mut next = source.to_owned();
    next.replace_range(
        fix.offset..fix.offset + fix.original.len(),
        &fix.replacement,
    );
    let script = Script::parse(&next).ok()?;
    for name in script.local_function_names() {
        if name == "main" {
            script.typed_entry().ok()?;
        } else {
            script.typed(name).ok()?;
        }
    }
    Some(fix)
}
