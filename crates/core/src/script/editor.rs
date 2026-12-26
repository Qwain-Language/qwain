//! Snapshot-bound comparison edits for editor clients.
//!
//! The caller selects an operator in a checked predicate. The editor uses the
//! original physical source for all coordinates, including tabs and CRLF.
use super::expr::lex;
use crate::{Operator, Site, MAX_SOURCE};
use std::ops::Range;

mod records;
mod symbols;
pub use records::{field_fix, FieldFix, FieldOrigin, RecordOrigin};
pub use symbols::{Reference, Symbol};

/// Source-level names and lines survive even when typed lowering is unavailable.
pub struct Declaration<'a> {
    pub line: usize,
    pub name: &'a str,
    pub parameters: Vec<(&'a str, &'a str)>,
    pub result: &'a str,
    pub examples: Vec<usize>,
}

impl super::Script {
    pub fn declarations(&self) -> Vec<Declaration<'_>> {
        let mut items: Vec<_> = self
            .local_functions()
            .map(|f| Declaration {
                line: f.line,
                name: &f.name,
                parameters: f
                    .params
                    .iter()
                    .map(|p| (p.name.as_str(), p.ty.as_str()))
                    .collect(),
                result: &f.result,
                examples: f.examples.iter().map(|e| e.line).collect(),
            })
            .collect();
        items.sort_by_key(|item| item.line);
        items
    }

    /// In the same order used by nominal types in the typed plan.
    pub fn record_names(&self) -> impl Iterator<Item = &str> {
        self.records.keys().map(String::as_str)
    }
}

/// Zero-based line and UTF-16 code unit offset, as used by LSP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

/// A half-open, single-line edit. The private byte range and snapshot bind the
/// public fields to the change that was previewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub start: Position,
    pub end: Position,
    pub new_text: String,
    snapshot: Box<str>,
    bytes: Range<usize>,
    approved: Box<str>,
}

fn line_prefix(before: &str) -> (usize, &str) {
    let line = before.bytes().filter(|&b| b == b'\n').count();
    let prefix = before.rsplit_once('\n').map_or(before, |(_, s)| s);
    (line, prefix)
}

fn positions(source: &str, bytes: &Range<usize>) -> (Position, Position) {
    let (line, prefix) = line_prefix(&source[..bytes.start]);
    let character = prefix.encode_utf16().count();
    let end = character + source[bytes.clone()].encode_utf16().count();
    (
        Position { line, character },
        Position {
            line,
            character: end,
        },
    )
}

impl TextEdit {
    fn new(source: &str, bytes: Range<usize>, text: &str) -> Self {
        let (start, end) = positions(source, &bytes);
        Self {
            start,
            end,
            new_text: text.into(),
            snapshot: source.into(),
            bytes,
            approved: text.into(),
        }
    }

    /// Return a candidate without changing the source. Even an unrelated
    /// change elsewhere in the document requires a fresh preview.
    pub fn apply(&self, source: &str) -> Result<String, String> {
        if source != &*self.snapshot {
            return Err("edit.stale_revision".into());
        }
        if self.new_text != *self.approved
            || (self.start, self.end) != positions(source, &self.bytes)
        {
            return Err("edit.modified".into());
        }
        let mut candidate = source.to_owned();
        candidate.replace_range(self.bytes.clone(), &self.new_text);
        Ok(candidate)
    }
}

fn operator_span(source: &str, at: Site, op: Operator) -> Result<Range<usize>, String> {
    if source.len() > MAX_SOURCE {
        return Err("limit.source".into());
    }
    let before = source.get(..at.offset).ok_or("edit.invalid_site")?;
    let (line, prefix) = line_prefix(before);
    if at.line != line + 1 || at.column != prefix.len() + 1 {
        return Err("edit.invalid_site".into());
    }
    let token = op.spelling();
    let end = at.offset + token.len();
    if source.get(at.offset..end) != Some(token) || source[end..].starts_with('=') {
        return Err("edit.unexpected_operator".into());
    }
    // Lex only through the requested token. This rejects the tail of an arrow,
    // strings and comments, while ignoring any prose after the expression.
    let tokens = lex(&source[at.offset - prefix.len()..end], at.line)
        .map_err(|_| "edit.unexpected_operator")?;
    if tokens.last() != Some(&token) || tokens.contains(&"#") {
        return Err("edit.unexpected_operator".into());
    }
    Ok(at.offset..end)
}

/// Replace exactly the selected comparison token, preserving all trivia.
pub fn replace_operator(
    source: &str,
    at: Site,
    old: Operator,
    new: Operator,
) -> Result<TextEdit, String> {
    let span = operator_span(source, at, old)?;
    Ok(TextEdit::new(source, span, new.spelling()))
}

/// Use one space on each side with a same-line operand. Leave indentation,
/// line endings and whitespace before a trailing comment untouched.
pub fn format_comparison(source: &str, at: Site, op: Operator) -> Result<Option<TextEdit>, String> {
    let mut span = operator_span(source, at, op)?;
    let left = source[..span.start].trim_end_matches([' ', '\t']);
    let right = source[span.end..].trim_start_matches([' ', '\t']);
    let mut formatted = String::new();
    if !left.is_empty() && !left.ends_with(['\n', '\r']) {
        span.start = left.len();
        formatted.push(' ');
    }
    formatted.push_str(op.spelling());
    if !right.is_empty() && !right.starts_with(['\n', '\r', '#']) {
        span.end = source.len() - right.len();
        formatted.push(' ');
    }
    let old = &source[span.clone()];
    if old == formatted {
        return Ok(None);
    }
    // Both fragments contain only ASCII. Trim their common edges so a
    // one-sided spacing fix can be a single insertion or deletion.
    let start = old
        .bytes()
        .zip(formatted.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let tail = old[start..]
        .bytes()
        .rev()
        .zip(formatted[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    Ok(Some(TextEdit::new(
        source,
        span.start + start..span.end - tail,
        &formatted[start..formatted.len() - tail],
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operator::*;

    fn site(source: &str, needle: &str) -> Site {
        let offset = source.find(needle).unwrap();
        let mut lines = source[..offset].split('\n');
        let column = lines.next_back().unwrap().len() + 1;
        Site {
            line: lines.count() + 1,
            column,
            offset,
        }
    }

    #[test]
    fn utf16_counts_surrogate_pairs_tabs_and_crlf() {
        for nl in ["\r\n", "\n"] {
            let source = format!("# Кубок{nl}\t\"Я🦀#\" >= 'я' # >= 🥇{nl}");
            let at = site(&source, ">=");
            assert_eq!(at.column, 12);
            let edit = replace_operator(&source, at, Ge, Gt).unwrap();
            assert_eq!(
                edit.start,
                Position {
                    line: 1,
                    character: 8
                }
            );
            assert_eq!(
                edit.end,
                Position {
                    line: 1,
                    character: 10
                }
            );
            assert_eq!(edit.new_text, ">");
            assert_eq!(
                edit.apply(&source).unwrap(),
                format!("# Кубок{nl}\t\"Я🦀#\" > 'я' # >= 🥇{nl}")
            );
        }
    }

    #[test]
    fn require_consistent_source_coordinates_on_a_utf8_boundary() {
        let source = "'🦀' > x";
        let at = site(source, ">");
        for bad in [
            Site { line: 2, ..at },
            Site { column: 3, ..at },
            Site {
                offset: 2,
                column: 3,
                ..at
            },
            Site {
                offset: usize::MAX,
                ..at
            },
        ] {
            assert_eq!(
                replace_operator(source, bad, Gt, Ge).unwrap_err(),
                "edit.invalid_site"
            );
        }
    }

    #[test]
    fn require_a_complete_operator_token_in_code() {
        for (src, needle, op) in [
            ("x >= y", ">", Gt),
            ("x > y", ">", Ge),
            ("x<=y", "<", Lt),
            ("x => y", ">", Gt),
            ("x -> int", ">", Gt),
            ("return 'x > y'", ">", Gt),
            ("return x # x > y", ">", Gt),
        ] {
            let at = site(src, needle);
            assert_eq!(
                replace_operator(src, at, op, Ne).unwrap_err(),
                "edit.unexpected_operator"
            );
            assert!(format_comparison(src, at, op).is_err());
        }
    }

    #[test]
    fn applying_a_preview_requires_the_same_document_and_edit() {
        let source = "x > y # note";
        let mut edit = replace_operator(source, site(source, ">"), Gt, Ge).unwrap();
        assert_eq!(
            edit.apply("x > y # edit").unwrap_err(),
            "edit.stale_revision"
        );
        assert_eq!(edit.apply(source).unwrap(), "x >= y # note");
        edit.new_text.push_str(" 42 #");
        assert_eq!(edit.apply(source).unwrap_err(), "edit.modified");
        edit.new_text = ">=".into();
        edit.end.character += 1;
        assert_eq!(edit.apply(source).unwrap_err(), "edit.modified");
    }

    #[test]
    fn formatting_is_local_and_idempotent() {
        for (before, after) in [
            ("\tx\t  >=\t  y  # x>=y\r\n", "\tx >= y  # x>=y\r\n"),
            ("0>=x<10", "0 >= x<10"),
            ("\t'🐢#'>=y", "\t'🐢#' >= y"),
            ("(x\r\n\t\t>=y)", "(x\r\n\t\t>= y)"),
            ("(x>=   # keep\n\ty)", "(x >=   # keep\n\ty)"),
        ] {
            let edit = format_comparison(before, site(before, ">="), Ge)
                .unwrap()
                .unwrap();
            assert_eq!(edit.apply(before).unwrap(), after);
            assert!(format_comparison(after, site(after, ">="), Ge)
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn one_sided_spacing_uses_an_insertion_or_deletion_only() {
        let src = "x> y";
        let edit = format_comparison(src, site(src, ">"), Gt).unwrap().unwrap();
        assert_eq!(edit.start, edit.end);
        assert_eq!(edit.start.character, 1);
        assert_eq!(edit.new_text, " ");
        assert_eq!(edit.apply(src).unwrap(), "x > y");

        let src = "x >  y";
        let edit = format_comparison(src, site(src, ">"), Gt).unwrap().unwrap();
        assert_eq!(edit.end.character - edit.start.character, 1);
        assert!(edit.new_text.is_empty());
        assert_eq!(edit.apply(src).unwrap(), "x > y");
    }
}
