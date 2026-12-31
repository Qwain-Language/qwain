//! Edit tokens of a single typed target. String contents are never tokens.
//! The caller reparses the entire module and checks the replacement's type.
use super::{expr, ExpressionTarget, Result, MAX_MUTATIONS};
use crate::script::typed::Type;

pub(super) struct Edit {
    pub offset: usize,
    pub before: String,
    pub after: String,
    pub boundary: Option<i64>,
    pub replacement: String,
}

pub(super) fn changes(site: &ExpressionTarget) -> Result<Vec<Edit>> {
    let source = &site.expression;
    let tokens = expr::lex(source, site.line)?;
    let mut edits = Vec::new();
    let offset = |token: &str| token.as_ptr() as usize - source.as_ptr() as usize;
    let edit = |from: usize, to: usize, after: String, boundary| {
        let mut replacement = source.clone();
        replacement.replace_range(from..to, &after);
        Edit {
            offset: site.offset + from,
            before: source[from..to].into(),
            after,
            boundary,
            replacement,
        }
    };
    for (i, &op) in tokens.iter().enumerate() {
        if i == 0 || !matches!(op, "<" | ">" | "<=" | ">=" | "+") {
            continue;
        }
        let mut start = i - 1;
        if !atom(tokens[start]) {
            continue;
        }
        while start >= 2 && tokens[start - 1] == "." && expr::plain_name(tokens[start - 2]) {
            start -= 2;
        }
        // Only report a fragment if it really is a complete simple operand.
        if start > 0
            && !matches!(
                tokens[start - 1],
                "(" | "["
                    | ","
                    | ":"
                    | "if"
                    | "and"
                    | "or"
                    | "not"
                    | "=="
                    | "!="
                    | "<"
                    | ">"
                    | "<="
                    | ">="
            )
        {
            continue;
        }
        let mut end = i + 1;
        let negative = tokens.get(end) == Some(&"-");
        end += usize::from(negative);
        let Some(&rhs) = tokens.get(end) else {
            continue;
        };
        if tokens.get(end + 1).is_some_and(|s| {
            !matches!(
                *s,
                ")" | "]"
                    | ","
                    | ":"
                    | "else"
                    | "and"
                    | "or"
                    | "=="
                    | "!="
                    | "<"
                    | ">"
                    | "<="
                    | ">="
            )
        }) {
            continue;
        }
        let from = offset(tokens[start]);
        let to = offset(rhs) + rhs.len();
        let lhs = source[from..offset(op)].trim_end();
        let (after, boundary) = if op == "+" {
            if negative || !atom(rhs) {
                continue;
            }
            (lhs.to_owned(), None)
        } else {
            let Ok(n) = rhs.parse::<i64>() else { continue };
            let n = if negative { -n } else { n };
            // Move a strict bound out by one. For inclusive bounds exclude
            // just the endpoint. Never wrap an integer at either extreme.
            let (sign, bound) = match op {
                "<" => ("<", n.checked_sub(1)),
                ">" => (">", n.checked_add(1)),
                "<=" => ("<", Some(n)),
                _ => (">", Some(n)),
            };
            let Some(bound) = bound else { continue };
            (format!("{lhs} {sign} {bound}"), Some(bound))
        };
        edits.push(edit(from, to, after, boundary));
        if edits.len() > MAX_MUTATIONS {
            break;
        }
    }
    // Both arms must be whole local names. Never interpret the tail
    // of a nested conditional as the two results of the outer one.
    if let ["if", condition @ .., ":", yes, "else", ":", no] = tokens.as_slice() {
        let local = |name: &str| site.variables.iter().any(|v| v == name);
        if site.expected == Type::Int
            && yes != no
            && local(yes)
            && local(no)
            && !condition.iter().any(|t| matches!(*t, "if" | "else"))
        {
            for name in [*yes, *no] {
                if edits.len() > MAX_MUTATIONS {
                    break;
                }
                let from = offset(name);
                edits.push(edit(from, from + name.len(), "0".into(), None));
            }
        }
    }
    Ok(edits)
}

fn atom(token: &str) -> bool {
    expr::plain_name(token) || token.parse::<i64>().is_ok()
}
