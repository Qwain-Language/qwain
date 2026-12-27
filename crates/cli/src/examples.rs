//! Machine-readable evidence from local Script examples. Whenever a method
//! changes the wrong state, report the offending fields, not entire receivers.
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
