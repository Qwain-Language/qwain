//! Accept a new requirement independently of any proposed implementation.
use super::*;
use crate::script::{properties, ExampleConflict};

/// A checked input borrows the exact snapshot that supplied its existing rows.
pub struct ExampleQuestion<'a> {
    script: &'a Script,
    project: Option<(&'a Snapshot, &'a str)>,
    function: &'a Function,
    inputs: Vec<Value>,
}

#[derive(Debug)]
pub struct Requirement {
    /// A preview of the selected file. The implementation is unchanged.
    pub source: String,
    pub example: String,
    pub row: ExampleResult,
}

pub(super) fn question_text(inputs: &[Value]) -> String {
    match inputs {
        [one] => format!("{} => ?", literal(one)),
        _ => format!(
            "({}) => ?",
            inputs.iter().map(literal).collect::<Vec<_>>().join(", ")
        ),
    }
}

// Never splice an expression supplied by the host into executable source.
fn scalar(text: &str) -> Result<Value> {
    match text.trim_matches([' ', '\t']) {
        "true" => Ok(Value::Bool(true)),
        "false" => Ok(Value::Bool(false)),
        s if !s.starts_with('+') => s
            .parse::<i64>()
            .map(Value::Int)
            .map_err(|_| "gaps.literal".into()),
        _ => Err("gaps.literal".into()),
    }
}

impl Script {
    /// Accept a proposed input even if bounded search did not find it.
    /// No new call runs until the host supplies an expected result.
    pub fn ask_example(&self, name: &str, input: &str) -> Result<ExampleQuestion<'_>> {
        let f = self.gap_function(name)?;
        if f.examples.len() == properties::MAX_ROWS {
            return Err("gaps.example_limit".into());
        }
        if input.len() > 4096 {
            return Err("gaps.input_limit".into());
        }
        let text = input.trim_matches([' ', '\t']);
        let args = text
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(text);
        if args.split(',').count() != f.params.len() {
            return Err("call.arity".into());
        }
        let inputs = args
            .split(',')
            .zip(&f.params)
            .map(|(arg, param)| {
                let value = scalar(arg)?;
                self.ensure(&param.ty, &value)?;
                Ok(value)
            })
            .collect::<Result<Vec<_>>>()?;
        if self
            .passing_examples(name)?
            .iter()
            .any(|r| r.inputs == inputs)
        {
            return Err("gaps.known_input".into());
        }
        Ok(ExampleQuestion {
            script: self,
            project: None,
            function: f,
            inputs,
        })
    }
}

impl Snapshot {
    pub fn ask_example<'a>(
        &'a self,
        path: &'a str,
        name: &str,
        input: &str,
    ) -> Result<ExampleQuestion<'a>> {
        let mut question = self.file(path)?.ask_example(name, input)?;
        question.project = Some((self, path));
        Ok(question)
    }
}

impl ExampleQuestion<'_> {
    pub fn example(&self) -> String {
        question_text(&self.inputs)
    }

    /// Reparse the new row, check properties, then compare both interpreters on
    /// the selected function. A wrong result still yields a useful requirement.
    pub fn answer(
        &self,
        text: &str,
        conflict: &mut Option<ExampleConflict>,
    ) -> Result<Requirement> {
        *conflict = None;
        if text.len() > 128 {
            return Err("gaps.literal".into());
        }
        let expected = scalar(text)?;
        self.script.ensure(&self.function.result, &expected)?;
        let name = &self.function.name;
        let example = self.example().replace('?', &literal(&expected));
        let source = self.script.insert_example(name, &example)?;
        let mut rows = if let Some((project, path)) = self.project {
            project
                .with_source(path, &source)?
                .file(path)?
                .test_typed(name)?
        } else {
            Script::parse_with_conflict(&source, conflict)?.test_typed(name)?
        };
        let row = rows.pop().ok_or("behavior.missing_example")?;
        if rows.len() != self.function.examples.len()
            || rows.iter().any(|r| !r.passed())
            || row.inputs != self.inputs
            || row.expected != expected
        {
            return Err("question.survivors_changed".into());
        }
        Ok(Requirement {
            source,
            example,
            row,
        })
    }
}
