//! Parse indentation and statement boundaries, leaving expression syntax to expr.
use super::*;
use std::collections::BTreeSet;

const MAX_DEPTH: usize = 48;

// Only top-level separators divide statements, parameter lists and examples.
// In particular, a comma or "else" inside a string or a call is ordinary data.
fn separators<'a>(text: &'a str, delimiter: &'a str) -> impl Iterator<Item = usize> + 'a {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut next = 0;
    text.char_indices().filter_map(move |(i, ch)| {
        if let Some(end) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == end {
                quote = None;
            }
            return None;
        }
        let outside = depth == 0;
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if outside && i >= next && !delimiter.is_empty() && text[i..].starts_with(delimiter) {
            next = i + delimiter.len();
            Some(i)
        } else {
            None
        }
    })
}

/// Trim each part and keep empty elements, including the final one after a comma.
pub(super) fn split<'a>(text: &'a str, delimiter: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for i in separators(text, delimiter) {
        parts.push(text[start..i].trim());
        start = i + delimiter.len();
    }
    parts.push(text[start..].trim());
    parts
}

pub(super) fn cut<'a>(text: &'a str, delimiter: &str) -> Option<(&'a str, &'a str)> {
    let i = separators(text, delimiter).next()?;
    Some((text[..i].trim(), text[i + delimiter.len()..].trim()))
}

pub(super) fn assignment(text: &str) -> Option<(&str, &str)> {
    let i = separators(text, "=").find(|&i| {
        !text[..i].ends_with(['!', '<', '>', '=', '.']) && !text[i + 1..].starts_with(['=', '>'])
    })?;
    Some((text[..i].trim(), text[i + 1..].trim()))
}

fn name(text: &str, line: usize) -> Result<String> {
    if crate::syntax::is_name(text) {
        Ok(text.to_owned())
    } else {
        Err(format!("{line}: syntax.identifier"))
    }
}

/// Take a line with its entire indented subtree. Each child block is parsed
/// separately, so a sibling else always attaches to the nearest matching header.
fn take<'a>(lines: &mut &'a [Line]) -> Result<(&'a Line, &'a [Line])> {
    let (line, tail) = lines.split_first().ok_or("syntax.empty_block")?;
    let n = tail.iter().take_while(|row| row.depth > line.depth).count();
    let (children, rest) = tail.split_at(n);
    if line.depth > MAX_DEPTH || children.first().is_some_and(|c| c.depth != line.depth + 1) {
        return Err(format!("{}: syntax.indent", line.no));
    }
    *lines = rest;
    Ok((line, children))
}

fn require_body(line: &Line, children: &[Line]) -> Result<()> {
    if children.is_empty() {
        Err(format!("{}: syntax.empty_block", line.no))
    } else {
        Ok(())
    }
}

fn flat(line: &Line, children: &[Line]) -> Result<()> {
    if children.is_empty() {
        Ok(())
    } else {
        Err(format!("{}: syntax.unexpected_block", line.no))
    }
}

/// State updates and expected state never add fields or accept a spread.
pub(super) fn fields(lines: &[Line]) -> Result<Vec<(String, LocatedExpr)>> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for row in lines {
        if row.depth != lines[0].depth {
            return Err(format!("{}: syntax.indent", row.no));
        }
        let (key, value) =
            cut(&row.text, ":").ok_or_else(|| format!("{}: syntax.field", row.no))?;
        if !seen.insert(key) {
            return Err(format!("{}: name.duplicate_field", row.no));
        }
        result.push((
            name(key, row.no)?,
            LocatedExpr {
                line: row.no,
                expr: expr(value, row.no)?,
            },
        ));
    }
    Ok(result)
}

fn pattern(text: &str, line: usize, depth: usize) -> Result<Pattern> {
    if depth > MAX_DEPTH {
        return Err(format!("{line}: limit.pattern_depth"));
    }
    if text == "else" || text == "_" {
        return Ok(Pattern::Wild);
    }
    if let Some(bind) = text.strip_prefix("let ").or_else(|| text.strip_prefix('.')) {
        return Ok(Pattern::Bind(name(bind.trim(), line)?));
    }
    if matches!(text, "true" | "false")
        || text.starts_with(['"', '\'', '-'])
        || text.starts_with(|c: char| c.is_ascii_digit())
    {
        return Ok(Pattern::Literal(expr(text, line)?));
    }

    let Some((tag, args)) = text.split_once('(') else {
        return Ok(Pattern::Variant(name(text, line)?, vec![]));
    };
    let args = args
        .strip_suffix(')')
        .ok_or_else(|| format!("{line}: syntax.pattern"))?;
    let mut nested = Vec::new();
    if !args.trim().is_empty() {
        for arg in split(args, ",") {
            nested.push(pattern(arg, line, depth + 1)?);
        }
    }
    Ok(Pattern::Variant(name(tag.trim(), line)?, nested))
}

fn inline(text: &str, line: usize) -> Result<Block> {
    let kind = if let Some(value) = text.strip_prefix("return ") {
        Stmt::Return(expr(value.trim(), line)?, vec![])
    } else {
        Stmt::Expr(expr(text, line)?)
    };
    Ok(vec![Statement { line, kind }])
}

fn matching(value: Expr, mut lines: &[Line]) -> Result<Stmt> {
    let mut arms = Vec::new();
    let mut ended = false;
    while !lines.is_empty() {
        let (row, children) = take(&mut lines)?;
        if ended {
            return Err(format!("{}: match.unreachable", row.no));
        }
        let (header, body) = if let Some((head, value)) = cut(&row.text, "=>") {
            flat(row, children)?;
            (head, inline(value, row.no)?)
        } else {
            let head = row
                .text
                .strip_suffix(':')
                .ok_or_else(|| format!("{}: syntax.match_arm", row.no))?;
            require_body(row, children)?;
            (head.trim(), block(children)?)
        };
        let (pat, guard) = if let Some((pat, condition)) = cut(header, " if ") {
            (
                pat,
                Some(LocatedExpr {
                    line: row.no,
                    expr: expr(condition, row.no)?,
                }),
            )
        } else {
            (header, None)
        };
        let pat = pattern(pat, row.no, 0)?;
        ended = matches!(pat, Pattern::Wild | Pattern::Bind(_)) && guard.is_none();
        arms.push((pat, guard, body));
    }
    Ok(Stmt::Match(value, arms))
}

// Guarded initializers are evaluated top to bottom. Build their nested if
// branches in reverse so a matching value prevents evaluating all later ones.
fn guards(lines: &[Line]) -> Result<Block> {
    let mut body = Vec::new();
    if lines.len() > MAX_DEPTH {
        return Err(format!("{}: limit.guards", lines[0].no));
    }
    for row in lines.iter().rev() {
        if row.depth != lines[0].depth {
            return Err(format!("{}: syntax.indent", row.no));
        }
        let (test, value) =
            cut(&row.text, "=>").ok_or_else(|| format!("{}: syntax.guard", row.no))?;
        if test == "else" && body.is_empty() {
            body = inline(value, row.no)?;
        } else if test == "else" || body.is_empty() {
            return Err(format!("{}: syntax.guard_else", row.no));
        } else {
            let kind = Stmt::If(expr(test, row.no)?, inline(value, row.no)?, body);
            body = vec![Statement { line: row.no, kind }];
        }
    }
    Ok(body)
}

fn initializer(lines: &[Line]) -> Result<Block> {
    let first = &lines[0];
    if cut(&first.text, "=>").is_some() {
        return guards(lines);
    }
    if first.text.starts_with(['.', '+'])
        || cut(&first.text, ":").is_some_and(|(key, _)| crate::syntax::is_name(key))
    {
        let mut args = Vec::new();
        for row in lines {
            if row.depth != first.depth {
                return Err(format!("{} syntax.indent", row.no));
            }
            args.push(expr::record_arg(&row.text, row.no)?);
        }
        return Ok(vec![Statement {
            line: first.no,
            kind: Stmt::Fields(args),
        }]);
    }
    block(lines)
}

fn bindings(text: &str, line: usize) -> Result<Vec<Pattern>> {
    let mut rest = false;
    let mut names = BTreeSet::new();
    let mut bindings = Vec::new();
    for part in split(text, ",") {
        let tail = part.strip_prefix("..");
        let key = tail.unwrap_or(part);
        if key != "_" && !names.insert(key) {
            return Err(format!("{line}: name.duplicate_binding"));
        }
        let item = if tail.is_some() {
            if rest {
                return Err(format!("{line}: syntax.multiple_rest"));
            }
            rest = true;
            Pattern::Rest(if key == "_" {
                key.into()
            } else {
                name(key, line)?
            })
        } else if key == "_" {
            Pattern::Wild
        } else {
            Pattern::Bind(name(key, line)?)
        };
        bindings.push(item);
    }
    Ok(bindings)
}

fn binding(line: &Line, text: &str, mutable: bool, children: &[Line]) -> Result<Stmt> {
    let no = line.no;
    let Some((lhs, rhs)) = assignment(text) else {
        require_body(line, children)?;
        let (key, ty) = cut(text, ":").ok_or_else(|| format!("{no}: syntax.binding"))?;
        if mutable || ty.is_empty() {
            return Err(format!("{no}: syntax.binding"));
        }
        return Ok(Stmt::BindBlock(
            name(key, no)?,
            ty.to_owned(),
            initializer(children)?,
        ));
    };
    flat(line, children)?;
    let (names, ty) = match cut(lhs, ":") {
        Some((_, "")) => return Err(format!("{no}: syntax.type")),
        Some((keys, ty)) => (bindings(keys, no)?, Some(ty.to_owned())),
        None => (bindings(lhs, no)?, None),
    };
    let (value, fallback) = if let Some((value, other)) = cut(rhs, " else ") {
        let fallback = if other == "return" {
            Fallback::Return(None)
        } else if let Some(ret) = other.strip_prefix("return ") {
            Fallback::Return(Some(expr(ret.trim(), no)?))
        } else {
            Fallback::Value(expr(other, no)?)
        };
        (value, Some(fallback))
    } else {
        (rhs, None)
    };
    Ok(Stmt::Let {
        mutable,
        names,
        ty,
        value: expr(value, no)?,
        fallback,
    })
}

fn otherwise(lines: &mut &[Line], depth: usize) -> Result<Block> {
    if lines
        .first()
        .is_some_and(|row| row.depth == depth && row.text == "else:")
    {
        let (line, children) = take(lines)?;
        require_body(line, children)?;
        block(children)
    } else {
        Ok(vec![])
    }
}

fn statement(line: &Line, children: &[Line], rest: &mut &[Line]) -> Result<Stmt> {
    let text = line.text.as_str();
    let no = line.no;
    if text == "continue" {
        flat(line, children)?;
        return Ok(Stmt::Continue);
    }
    if text == "break" || text.starts_with("break ") {
        flat(line, children)?;
        let value = text
            .strip_prefix("break ")
            .map(|s| expr(s.trim(), no))
            .transpose()?;
        return Ok(Stmt::Break(value));
    }
    if let Some(value) = text.strip_prefix("let ") {
        return binding(line, value.trim(), false, children);
    }
    if let Some(value) = text.strip_prefix("var ") {
        return binding(line, value.trim(), true, children);
    }
    if let Some(value) = text.strip_prefix("return ") {
        return Ok(Stmt::Return(expr(value.trim(), no)?, fields(children)?));
    }
    if let Some(header) = text.strip_suffix(':') {
        require_body(line, children)?;
        if let Some(test) = header.strip_prefix("if ") {
            return Ok(Stmt::If(
                expr(test.trim(), no)?,
                block(children)?,
                otherwise(rest, line.depth)?,
            ));
        }
        if let Some(value) = header.strip_prefix("match ") {
            return matching(expr(value.trim(), no)?, children);
        }
        if let Some(edit) = header.strip_prefix("edit ") {
            let (target, local) = cut(edit, " as ").ok_or_else(|| format!("{no}: syntax.edit"))?;
            return Ok(Stmt::Edit(
                expr(target, no)?,
                name(local, no)?,
                block(children)?,
                otherwise(rest, line.depth)?,
            ));
        }
        if let Some(spec) = header.strip_prefix("while ") {
            let (test, limit) = match cut(spec, " limit ") {
                Some((test, limit)) => (test, Some(expr(limit, no)?)),
                None => (spec, None),
            };
            let (pattern, test) = match assignment(test) {
                Some((pat, value)) => (Some(pattern(pat, no, 0)?), value),
                None => (None, test),
            };
            let otherwise = if rest
                .first()
                .is_some_and(|r| r.depth == line.depth && r.text.starts_with("else: "))
            {
                let (row, inner) = take(rest)?;
                flat(row, inner)?;
                inline(row.text[5..].trim(), row.no)?
            } else {
                otherwise(rest, line.depth)?
            };
            return Ok(Stmt::While(Box::new(While {
                pattern,
                test: expr(test, no)?,
                limit,
                body: block(children)?,
                otherwise,
            })));
        }
        if let Some(spec) = header.strip_prefix("for ") {
            let (keys, sources) = cut(spec, " in ").ok_or_else(|| format!("{no}: syntax.for"))?;
            let keys = split(keys, ",")
                .into_iter()
                .map(|k| name(k, no))
                .collect::<Result<_>>()?;
            let sources = split(sources, ",")
                .into_iter()
                .map(|s| expr(s, no))
                .collect::<Result<_>>()?;
            return Ok(Stmt::For(keys, sources, block(children)?));
        }
        if header == "each" {
            return Ok(Stmt::Each(block(children)?));
        }
        return Err(format!("{no}: syntax.statement"));
    }
    flat(line, children)?;
    if let Some((target, value)) = assignment(text) {
        let target = expr(target, no)?;
        if !matches!(target, Expr::Name(_) | Expr::Index(..) | Expr::Field(..)) {
            return Err(format!("{no}: syntax.assignment_target"));
        }
        return Ok(Stmt::Assign(target, expr(value, no)?));
    }
    Ok(Stmt::Expr(expr(text, no)?))
}

pub(super) fn block(mut lines: &[Line]) -> Result<Block> {
    let depth = lines.first().ok_or("syntax.empty_block")?.depth;
    let mut out = Vec::new();
    while !lines.is_empty() {
        let (row, children) = take(&mut lines)?;
        if row.depth != depth {
            return Err(format!("{}: syntax.indent", row.no));
        }
        let kind = statement(row, children, &mut lines)?;
        out.push(Statement { line: row.no, kind });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(source: &str) -> Result<Block> {
        let rows: Vec<_> = source
            .lines()
            .enumerate()
            .map(|(i, raw)| {
                let text = raw.trim_start_matches('\t');
                Line {
                    no: i + 1,
                    depth: raw.len() - text.len() + 1,
                    text: text.into(),
                }
            })
            .collect();
        block(&rows)
    }

    #[test]
    fn top_level_separators_ignore_nested_syntax_and_strings() {
        assert_eq!(
            split(r#"a, call([1, 2], {"x,y" => 1}), "a\",b", 'ц,д',"#, ","),
            [
                "a",
                r#"call([1, 2], {"x,y" => 1})"#,
                r#""a\",b""#,
                "'ц,д'",
                ""
            ]
        );
        assert_eq!(
            split(r#"("x => y", "z") => "a => b""#, "=>"),
            [r#"("x => y", "z")"#, r#""a => b""#]
        );
        assert!(assignment(r#"a == b or f("x = y") != 0"#).is_none());
        assert_eq!(
            assignment("var n: int in 0..=10 = 1"),
            Some(("var n: int in 0..=10", "1"))
        );
    }

    #[test]
    fn binding_fallback_is_distinct_from_conditional_expression() {
        let rows = body(concat!(
            "let a, ..middle, _ = values else return Err(Empty)\n",
            "let title = if a == 0: \"x else y\" else: \"z\"\n",
            "let score = raw -> int else return\n",
            "let path = paths.get(0) else \"default\""
        ))
        .unwrap();
        let Stmt::Let {
            names,
            fallback: Some(Fallback::Return(Some(_))),
            ..
        } = &rows[0].kind
        else {
            panic!()
        };
        assert!(
            matches!(names.as_slice(), [Pattern::Bind(_), Pattern::Rest(key), Pattern::Wild] if key=="middle")
        );
        assert!(matches!(
            rows[1].kind,
            Stmt::Let {
                value: Expr::If(..),
                fallback: None,
                ..
            }
        ));
        assert!(matches!(
            rows[2].kind,
            Stmt::Let {
                fallback: Some(Fallback::Return(None)),
                ..
            }
        ));
        assert!(matches!(
            rows[3].kind,
            Stmt::Let {
                fallback: Some(Fallback::Value(_)),
                ..
            }
        ));
    }

    #[test]
    fn branch_guards_nested_patterns_and_value_blocks() {
        let rows = body(concat!(
            "let reply: str\n",
            "\tmatch result:\n",
            "\t\tOk(Person(.first, .last)) if first != \"\":\n",
            "\t\t\tlet name = first + last\n",
            "\t\t\tname\n",
            "\t\tErr(let error) => return error\n",
            "\t\telse => \"unknown\"\n",
            "let mark: str\n",
            "\tn == 0 => \"zero\"\n",
            "\telse => \"nonzero\"",
        ))
        .unwrap();
        let Stmt::BindBlock(_, _, init) = &rows[0].kind else {
            panic!()
        };
        let Stmt::Match(_, arms) = &init[0].kind else {
            panic!()
        };
        assert!(
            matches!(&arms[0].0, Pattern::Variant(ok, inner) if ok == "Ok" && matches!(&inner[0], Pattern::Variant(_, fields) if fields.len() == 2))
        );
        assert!(arms[0].1.is_some());
        assert!(matches!(arms[0].2[1].kind, Stmt::Expr(_)));
        assert!(matches!(arms[1].2[0].kind, Stmt::Return(..)));
        assert!(matches!(arms[2].0, Pattern::Wild));
        let Stmt::BindBlock(_, _, guards) = &rows[1].kind else {
            panic!()
        };
        assert!(matches!(guards[0].kind, Stmt::If(..)));
    }

    #[test]
    fn sibling_else_belongs_to_the_right_edit_or_if() {
        let rows = body(concat!(
            "edit ledger[id] as entry:\n",
            "\tif valid:\n",
            "\t\tleft[begin..end] = right\n",
            "\telse:\n",
            "\t\treturn Err(Invalid)\n",
            "else:\n",
            "\treturn Err(Missing)\n",
            "return Ok(entry)\n",
            "\tcount: n - 1"
        ))
        .unwrap();
        let Stmt::Edit(_, _, yes, no) = &rows[0].kind else {
            panic!()
        };
        let Stmt::If(_, a, b) = &yes[0].kind else {
            panic!()
        };
        assert!(matches!(a[0].kind, Stmt::Assign(Expr::Index(..), _)));
        assert_eq!((b[0].line, no[0].line), (5, 7));
        assert!(matches!(&rows[1].kind, Stmt::Return(_, changes) if changes[0].0 == "count"));
    }

    #[test]
    fn malformed_declarations_and_extra_indentation_fail() {
        for source in [
            "let a, a = values",
            "let a, ..p, ..q = values",
            "let n: int\n\ttrue => 1",
            "return Ok(1)\n\tx: 7\n\tx: 8",
            "each:\n\t\treturn 1",
            "x = 0\n\treturn 1",
            "match x:\n\telse => 1\n\t1 => 2",
            "if x:",
            "else:\n\treturn 1",
        ] {
            assert!(body(source).is_err(), "{source}");
        }
    }
}
