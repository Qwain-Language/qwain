//! Confirm one concrete difference. Only the caller supplies the expected result.
use crate::{
    analyze, syntax, Analysis, Counterexample, Program, Result, Side, Site, DEFAULT_STEPS,
};

#[derive(Debug, Eq, PartialEq)]
pub struct Trial {
    /// Original code, before the answer was added. Suitable for a blind replay.
    pub source: String,
    pub actual: bool,
    /// Counts include the new example.
    pub passed: usize,
    pub total: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ConfirmedExample {
    pub function: String,
    pub args: Vec<i64>,
    pub expected: bool,
    pub a: Trial,
    pub b: Trial,
}

impl ConfirmedExample {
    pub fn selected(&self) -> Side {
        if self.a.actual == self.expected {
            Side::A
        } else {
            Side::B
        }
    }

    pub fn example(&self) -> String {
        example(&self.args, self.expected)
    }

    pub fn selected_source(&self) -> Result<String> {
        let trial = match self.selected() {
            Side::A => &self.a,
            Side::B => &self.b,
        };
        insert(&trial.source, &self.function, &self.args, self.expected)
    }

    // Replay the exact call, independent of future changes to the search order.
    pub(crate) fn evaluate(
        a: &Program,
        b: &Program,
        function: &str,
        args: &[i64],
        expected: bool,
    ) -> Result<Self> {
        let a = a.recheck(function, args, expected)?;
        let b = b.recheck(function, args, expected)?;
        if a.actual == b.actual {
            return Err(Site::START.error("example.no_divergence"));
        }
        Ok(Self {
            function: function.into(),
            args: args.to_vec(),
            expected,
            a,
            b,
        })
    }
}

impl Program {
    /// Recheck both snapshots including the author's example. A previous failure
    /// or a budget error cannot be turned into a successful selection.
    pub fn confirm(
        &self,
        other: &Self,
        case: &Counterexample,
        expected: bool,
    ) -> Result<ConfirmedExample> {
        if case.from_example {
            return Err(Site::START.error("example.duplicate"));
        }
        let answer = ConfirmedExample::evaluate(self, other, &case.function, &case.args, expected)?;
        if (case.a.value, case.b.value) != (answer.a.actual, answer.b.actual) {
            return Err(Site::START.error("example.stale_observation"));
        }
        Ok(answer)
    }

    pub(crate) fn recheck(&self, function: &str, args: &[i64], expected: bool) -> Result<Trial> {
        let source = insert(self.source(), function, args, expected)?;
        let Analysis::Ready(program) = analyze(&source)? else {
            return Err(Site::START.error("edit.incomplete"));
        };
        let rows = program.test(DEFAULT_STEPS)?;
        let mut actual = None;
        for row in &rows {
            if row.function == function && row.args == args {
                actual = Some(row.actual);
            } else if !row.passed() {
                return Err(row.at.error("example.previous_failure"));
            }
        }
        Ok(Trial {
            source: self.source().into(),
            actual: actual.ok_or(Site::START.error("example.missing"))?,
            passed: rows.iter().filter(|row| row.passed()).count(),
            total: rows.len(),
        })
    }
}

pub(crate) fn example(args: &[i64], expected: bool) -> String {
    let input = match args {
        [one] => one.to_string(),
        _ => format!(
            "({})",
            args.iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!("{input} => {expected}")
}

/// The only change is one insertion at a parser-derived line boundary. Works
/// for the original draft and either completed branch, including CRLF files.
pub(crate) fn insert(source: &str, function: &str, args: &[i64], expected: bool) -> Result<String> {
    let decl = syntax::parse(source)?
        .into_iter()
        .find(|f| f.name == function)
        .ok_or(Site::START.error("name.unknown_function"))?;
    if args.len() != decl.params.len() {
        return Err(decl.body.site().error("example.arity"));
    }
    if let Some(old) = decl.examples.iter().find(|e| e.args == args) {
        return Err(old.at.error("example.duplicate"));
    }
    let body = decl.body.line_start();
    let unit = if source[body..].starts_with('\t') {
        "\t"
    } else {
        "    "
    };
    let last = decl.examples.last();
    let at = match last {
        Some(row) => {
            let start = row.at.offset;
            start
                + source[start..]
                    .find('\n')
                    .ok_or(row.at.error("syntax.return"))?
                + 1
        }
        None => body,
    };
    let eol = if source[..at].ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let row = example(args, expected);
    let mut addition = String::new();
    if last.is_none() {
        addition.push_str(&format!("{unit}examples:{eol}"));
    }
    addition.push_str(&format!("{unit}{unit}{row}{eol}"));
    if source.len() + addition.len() > crate::MAX_SOURCE {
        return Err(decl.body.site().error("limit.source"));
    }
    let mut text = source.to_owned();
    text.insert_str(at, &addition);
    Ok(text)
}
