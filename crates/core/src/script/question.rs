//! Turn an answer about behavior into an executable example. The caller
//! receives new snapshots and decides which (if any) to adopt.
use super::{Alternative, ComparisonChoices, Result, Script, Value};

/// Shared bound for distinguishing edits and comparing library versions.
pub const MAX_PROBE_PAIRS: usize = 256;

/// Flat records use declaration order, even when the source used a type alias.
pub(super) fn input_literal(value: &Value) -> String {
    if let Value::Record(name, fields) = value {
        let values = fields
            .iter()
            .map(|(_, v)| scalar_literal(v))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{name}({values})")
    } else {
        scalar_literal(value)
    }
}

/// Format a checked scalar as Qwain source. Interpolation delimiters must
/// remain literal when the new example is parsed and evaluated again.
pub(super) fn scalar_literal(v: &Value) -> String {
    match v {
        Value::Int(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Str(text) => {
            let mut s = String::from("\"");
            for c in text.chars() {
                match c {
                    '{' => s.push_str("{{"),
                    '}' => s.push_str("}}"),
                    '\\' => s.push_str("\\\\"),
                    '"' => s.push_str("\\\""),
                    '\t' => s.push_str("\\t"),
                    '\n' => s.push_str("\\n"),
                    '\r' => s.push_str("\\r"),
                    '\0' => s.push_str("\\0"),
                    _ => s.push(c),
                }
            }
            s.push('"');
            s
        }
        _ => unreachable!("checked scalar signature"),
    }
}

#[derive(Debug)]
pub struct ComparisonQuestion {
    snapshot: String,
    function: String,
    args: Vec<i64>,
    alternatives: Vec<Alternative>,
    answers: Vec<bool>,
}

impl ComparisonQuestion {
    pub fn function(&self) -> &str {
        &self.function
    }

    pub fn args(&self) -> &[i64] {
        &self.args
    }

    fn from_choices(script: &Script, name: &str, choices: ComparisonChoices) -> Option<Self> {
        let q = choices.question?;
        Some(Self {
            snapshot: script.source.clone(),
            function: name.into(),
            args: q.args,
            alternatives: choices.alternatives,
            answers: q.answers,
        })
    }
}

#[derive(Debug)]
pub struct ComparisonDecision {
    /// Original body plus the confirmed example. May still fail the original tests.
    pub requirements: String,
    pub example: String,
    /// Complete sources, one per surviving alternative. No implicit winner.
    pub candidates: Vec<String>,
    pub next: Option<ComparisonQuestion>,
}

impl Script {
    pub fn ask_comparison(&self, name: &str) -> Result<ComparisonQuestion> {
        let choices = self.comparison_choices(name)?;
        ComparisonQuestion::from_choices(self, name, choices)
            .ok_or_else(|| "question.no_witness".into())
    }

    pub fn answer_comparison(
        &self,
        q: &ComparisonQuestion,
        answer: bool,
    ) -> Result<ComparisonDecision> {
        if self.source != q.snapshot {
            return Err("question.stale_revision".into());
        }
        let name = q.function();
        let args = match q.args() {
            [one] => one.to_string(),
            many => format!(
                "({})",
                many.iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let example = format!("{args} => {answer}");
        let requirements = self.insert_example(name, &example)?;
        let revised = Self::parse(&requirements)?;

        // Re-run the search with the new example, rather than simply trusting
        // old votes. Check that the only survivors are exactly the agreeing ones.
        let choices = revised.comparison_choices(name)?;
        let expected = q
            .alternatives
            .iter()
            .zip(&q.answers)
            .filter_map(|(a, vote)| (*vote == answer).then_some(a));
        if choices.alternatives.is_empty() || !choices.alternatives.iter().eq(expected) {
            return Err("question.survivors_changed".into());
        }
        let mut candidates = Vec::with_capacity(choices.alternatives.len());
        for a in &choices.alternatives {
            let patch = revised.preview_comparison(name, a.ordinal, a.old, a.new)?;
            candidates.push(patch.source);
        }
        let next = ComparisonQuestion::from_choices(&revised, name, choices);
        Ok(ComparisonDecision {
            requirements,
            example,
            candidates,
            next,
        })
    }

    /// Input is one example at relative depth zero, with tabs for nested
    /// method inputs and field expectations. Match the file's indentation.
    pub(super) fn insert_example(&self, name: &str, example: &str) -> Result<String> {
        let f = self.functions.get(name).ok_or("question.function")?;
        let body = f.body.first().ok_or("question.body")?.line;
        // A caller can have no examples yet even when its dependencies do.
        // Match the first statement's indentation and the preceding newline.
        let Some(first) = f.examples.first().map(|case| case.line) else {
            let offset = self
                .source
                .split_inclusive('\n')
                .take(body - 1)
                .map(str::len)
                .sum::<usize>();
            let unit = if self.source[offset..].starts_with(' ') {
                "    "
            } else {
                "\t"
            };
            let eol = if self.source[..offset].ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            let mut source = self.source.clone();
            source.insert_str(
                offset,
                &format!("{unit}examples:{eol}{unit}{unit}{example}{eol}{eol}"),
            );
            return Ok(source);
        };
        let mut lines = self.source.split_inclusive('\n');
        let mut offset = 0;
        let mut unit = "\t";
        let mut insert = None;
        // A logical example may occupy several physical lines. Leave blank
        // lines and comments above the return exactly where the author put them.
        for n in 1..body {
            let line = lines.next().ok_or("question.location")?;
            offset += line.len();
            if n == first && line.starts_with(' ') {
                unit = "    ";
            }
            if n >= first && !line.trim().is_empty() && !line.trim_start().starts_with('#') {
                let newline = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
                insert = Some((offset, newline));
            }
        }
        let (offset, newline) = insert.ok_or("question.location")?;
        let mut source = self.source.clone();
        let mut addition = String::new();
        for line in example.lines() {
            addition.push_str(unit);
            addition.push_str(unit);
            addition.push_str(&line.replace('\t', unit));
            addition.push_str(newline);
        }
        source.insert_str(offset, &addition);
        Ok(source)
    }
}
