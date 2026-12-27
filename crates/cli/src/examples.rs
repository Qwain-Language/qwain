//! Example diagnostics for scripts, projects and local repair reviews.
//! A state mismatch names only the fields that differ.
use super::{answer::quoted, diagnose::join, read_source};
use qwain_core::script::{ExampleResult, Script, Value};

pub(super) fn json(v: &Value) -> String {
    let fields =
        |pairs: &[(String, Value)]| join(pairs, |(k, val)| format!("{}:{}", quoted(k), json(val)));
    match v {
        Value::Unit => "null".into(),
        Value::Int(n) => n.to_string(),
        Value::Bool(v) => v.to_string(),
        Value::Str(s) => quoted(s),
        Value::List(items) => format!("[{}]", join(items.iter(), json)),
        Value::Tuple(items) => format!(r#"{{"tuple":[{}]}}"#, join(items, json)),
        Value::Dict(items) => format!(r#"{{"dict":{{{}}}}}"#, fields(items)),
        Value::Record(name, items) => format!(
            r#"{{"record":{},"fields":{{{}}}}}"#,
            quoted(name),
            fields(items)
        ),
        Value::Variant(tag, items) => format!(
            r#"{{"variant":{},"values":[{}]}}"#,
            quoted(tag),
            join(items, json)
        ),
        Value::Range(lo, hi, inclusive) => format!(
            r#"{{"start":{lo},"end":{},"inclusive":{inclusive}}}"#,
            hi.map_or_else(|| "null".into(), |n| n.to_string())
        ),
    }
}

// For large lists two truncated previews often look identical. Follow the
// first difference down to a cell without formatting the entire matrix.
fn describe(mut path: String, mut expected: &Value, mut actual: &Value) -> String {
    while let (Value::List(left), Value::List(right)) = (expected, actual) {
        if left.len() != right.len() {
            return format!("{path} length expected {}, got {}", left.len(), right.len());
        }
        let Some((i, (a, b))) = left
            .iter()
            .zip(right.iter())
            .enumerate()
            .find(|(_, (a, b))| a != b)
        else {
            break;
        };
        path.push_str(&format!("[{i}]"));
        expected = a;
        actual = b;
    }
    let want = super::why::display(expected);
    let got = super::why::display(actual);
    if want == got {
        format!("{path} differs beyond the preview. Use test --json for full values.")
    } else if path == "result" {
        format!("Expected {want}, got {got}")
    } else {
        format!("{path} expected {want}, got {got}")
    }
}

pub(super) fn differences(row: &ExampleResult) -> Vec<String> {
    let mut changes = vec![];
    if row.actual != row.expected {
        changes.push(describe("result".into(), &row.expected, &row.actual));
    }
    if let (Some(Value::Record(_, expected)), Some(Value::Record(_, actual))) =
        (&row.expected_receiver, &row.actual_receiver)
    {
        for ((key, want), (_, got)) in expected.iter().zip(actual) {
            if want != got {
                changes.push(describe(format!("after.{key}"), want, got));
            }
        }
    }
    changes
}

pub(super) fn mismatch(file: &str, row: &ExampleResult) {
    eprintln!("{file}:{} example.mismatch {}", row.line, row.function);
    for message in differences(row) {
        eprintln!("  {message}");
    }
}

pub(super) fn failure(row: &ExampleResult) -> String {
    let mut changes = vec![];
    if let (
        Some(Value::Record(_, before)),
        Some(Value::Record(_, want)),
        Some(Value::Record(_, got)),
    ) = (&row.receiver, &row.expected_receiver, &row.actual_receiver)
    {
        // Field names and order have been checked against the same nominal type.
        for (((name, old), (_, expected)), (_, actual)) in before.iter().zip(want).zip(got) {
            if expected != actual {
                changes.push(format!(
                    r#"{{"field":{},"before":{},"expected":{},"actual":{}}}"#,
                    quoted(name),
                    json(old),
                    json(expected),
                    json(actual)
                ));
            }
        }
    }
    format!(
        concat!(
            r#"{{"function":{},"line":{},"inputs":[{}],"expected":{},"actual":{},"#,
            r#""state":[{}]}}"#
        ),
        quoted(&row.function),
        row.line,
        join(&row.inputs, json),
        json(&row.expected),
        json(&row.actual),
        changes.join(",")
    )
}

pub(super) fn run(file: &str, typed: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let source = read_source(file)?;
    let result = Script::parse(&source)
        .and_then(|script| {
            if typed {
                script.test_typed_all()
            } else {
                script.test()
            }
        })
        .and_then(|rows| {
            if rows.is_empty() {
                Err("example.none".to_owned())
            } else {
                Ok(rows)
            }
        });
    let rows = match result {
        Ok(rows) => rows,
        Err(message) => {
            println!(
                r#"{{"schema":"qwain.examples.v1","error":{}}}"#,
                quoted(&message)
            );
            return Err(format!("{file}:{message}").into());
        }
    };
    let failed = rows.iter().filter(|row| !row.passed());
    let passed = rows.len() - failed.clone().count();
    println!(
        r#"{{"schema":"qwain.examples.v1","passed":{},"total":{},"failures":[{}]}}"#,
        passed,
        rows.len(),
        join(failed, failure)
    );
    Ok(passed == rows.len())
}
