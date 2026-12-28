//! Accept a new requirement independently of any proposed implementation.
use super::*;
use crate::script::{properties, question::input_literal, ExampleConflict};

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
        [one] => format!("{} => ?", input_literal(one)),
        _ => format!(
            "({}) => ?",
            inputs
                .iter()
                .map(input_literal)
                .collect::<Vec<_>>()
                .join(", ")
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
        if input.contains(['\r', '\n']) {
            return Err("gaps.literal".into());
        }
        let text = input.trim_matches([' ', '\t']);
        let args = text
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(text);
        let args = crate::script::block::split(args, ",");
        if args.len() != f.params.len() {
            return Err("call.arity".into());
        }
        let inputs = args
            .into_iter()
            .zip(&f.params)
            .map(|(arg, param)| {
                let ty = self.resolve_alias(&param.ty);
                let value = if let Some(fields) = self.records.get(ty) {
                    // Parse only the positional literal we render. Never evaluate
                    // a call, default, expression or pasted source at this boundary.
                    let body = arg
                        .strip_prefix(ty)
                        .and_then(|s| s.strip_prefix('('))
                        .and_then(|s| s.strip_suffix(')'))
                        .ok_or("gaps.literal")?;
                    let parts = body.split(',').collect::<Vec<_>>();
                    if fields.len() != parts.len() {
                        return Err("call.arity".into());
                    }
                    let entries = fields
                        .iter()
                        .zip(parts)
                        .map(|(field, text)| Ok((field.name.clone(), scalar(text)?)))
                        .collect::<Result<Vec<_>>>()?;
                    Value::Record(ty.into(), entries)
                } else {
                    scalar(arg)?
                };
                self.ensure(&param.ty, &value)?;
                Ok(value)
            })
            .collect::<Result<Vec<_>>>()?;
        self.new_question(f, inputs)
    }

    /// Ask about the second observation of a violated relation without
    /// suggesting its current result. Written examples are probed first.
    pub fn ask_counterexample(&self, name: &str) -> Result<ExampleQuestion<'_>> {
        let f = self.gap_function(name)?;
        if f.examples.len() == properties::MAX_ROWS {
            return Err("gaps.example_limit".into());
        }
        let item = self
            .audit()?
            .functions
            .into_iter()
            .find(|f| f.name == name)
            .ok_or("audit.no_property")?;
        match item.finding {
            Some(Finding::Property { second, .. }) => self.new_question(f, second.args),
            Some(Finding::Incomplete { .. }) => Err("audit.incomplete".into()),
            Some(Finding::Example { .. }) => Err("gaps.failing_example".into()),
            _ => Err("audit.no_property_counterexample".into()),
        }
    }

    fn new_question<'a>(
        &'a self,
        f: &'a Function,
        inputs: Vec<Value>,
    ) -> Result<ExampleQuestion<'a>> {
        if self
            .passing_examples(&f.name)?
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
