//! Explicit local export. No labels are sent to a model or a service.
use qwain_core::{
    Answer, BoundaryAnswer, ConfirmedExample, GroupAnswer, RepairRequest, RewriteRequest, Trial,
};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

pub(super) fn report(result: &ConfirmedExample) {
    println!("example.added {}  {}", result.function, result.example());
    for (side, trial) in [("A", &result.a), ("B", &result.b)] {
        let status = if trial.actual == result.expected {
            "kept"
        } else {
            "excluded"
        };
        println!(
            "{side}  {}/{} examples passed  {status}",
            trial.passed, trial.total
        );
    }
}

pub(super) fn summary(answer: &Answer) {
    let result = &answer.result;
    println!(
        "{} -> {}  answer {}  {}  A #{} {}  B #{} {}  excluded #{}",
        answer.base,
        answer.revision,
        result.function,
        result.example(),
        answer.a,
        result.a.actual,
        answer.b,
        result.b.actual,
        answer.excluded()
    );
    for (old, new) in &answer.rebased {
        println!("  candidate {old} -> {new}");
    }
}

// The CLI otherwise has no serialization dependencies. Escape the two source
// strings explicitly: a comment can contain quotes, controls, or Unicode.
pub(super) fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                write!(out, "\\u{:04x}", ch as u32).unwrap();
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn trial_json(trial: &Trial) -> String {
    format!(
        r#"{{"source":{},"actual":{},"passed":{},"total":{}}}"#,
        quoted(&trial.source),
        trial.actual,
        trial.passed,
        trial.total,
    )
}

pub(super) fn json(result: &ConfirmedExample, answer: Option<&Answer>) -> String {
    let session = answer.map_or_else(
        || "null".into(),
        |entry| {
            format!(
                r#"{{"base":{},"revision":{},"a":{},"b":{}}}"#,
                entry.base, entry.revision, entry.a, entry.b,
            )
        },
    );
    let args = result
        .args
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        concat!(
            r#"{{"schema":"qwain.decision.v1","function":{},"args":[{}],"expected":{},"#,
            r#""a":{},"b":{},"selected":"{:?}","session":{}}}"#
        ),
        quoted(&result.function),
        args,
        result.expected,
        trial_json(&result.a),
        trial_json(&result.b),
        result.selected(),
        session,
    )
}

pub(super) fn group_json(entry: &GroupAnswer) -> String {
    let candidates = entry
        .trials
        .iter()
        .map(|(id, trial)| format!(r#"{{"id":{id},"trial":{}}}"#, trial_json(trial)))
        .collect::<Vec<_>>()
        .join(",");
    let rebased = entry
        .rebased
        .iter()
        .map(|(old, new)| format!("[{old},{new}]"))
        .collect::<Vec<_>>()
        .join(",");
    let args = entry
        .args
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        concat!(
            r#"{{"schema":"qwain.group.v1","function":{},"args":[{}],"expected":{},"#,
            r#""base":{},"revision":{},"candidates":[{}],"rebased":[{}]}}"#
        ),
        quoted(&entry.function),
        args,
        entry.expected,
        entry.base,
        entry.revision,
        candidates,
        rebased
    )
}

pub(super) fn boundary_summary(entry: &BoundaryAnswer) {
    let b = &entry.boundary;
    let status = if entry.rejected() { "excluded" } else { "kept" };
    println!(
        "{} -> {}  boundary {}  {}  candidate {} got {}  {status}  {}/{} examples passed",
        entry.base,
        entry.revision,
        b.function,
        entry.example(),
        b.candidate,
        entry.trial.actual,
        entry.trial.passed,
        entry.trial.total
    );
    for (old, new) in &entry.rebased {
        println!("  candidate {old} -> {new}");
    }
}

pub(super) fn boundary_json(entry: &BoundaryAnswer) -> String {
    let b = &entry.boundary;
    let args = |ns: &[i64]| ns.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    format!(
        concat!(
            r#"{{"schema":"qwain.boundary.v1","base":{},"revision":{},"candidate":{},"value":{},"#,
            r#""function":{},"args":[{}],"neighbor":[{}],"expected":{},"trial":{},"rejected":{}}}"#
        ),
        entry.base,
        entry.revision,
        b.candidate,
        quoted(&entry.edit.text),
        quoted(&b.function),
        args(&b.args),
        args(&b.neighbor),
        entry.expected,
        trial_json(&entry.trial),
        entry.rejected(),
    )
}

fn examples_json(examples: &[(Vec<i64>, bool)]) -> String {
    examples
        .iter()
        .map(|(args, expected)| {
            let args = args
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            format!(r#"{{"args":[{args}],"expected":{expected}}}"#)
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn parameters_json(parameters: &[String]) -> String {
    parameters
        .iter()
        .map(|name| quoted(name))
        .collect::<Vec<_>>()
        .join(",")
}

pub(super) fn rewrite_json(request: &RewriteRequest<'_>, proposals: Option<usize>) -> String {
    let goal = request.goal;
    let schema = match proposals {
        None => r#""schema":"qwain.rewrite.v1""#.into(),
        Some(n) => format!(r#""schema":"qwain.rewrite.v2","max_proposals":{n}"#),
    };
    format!(
        concat!(
            r#"{{{},"revision":{},"source":{},"#,
            r#""function":{},"parameters":[{}],"expression":{},"type":"bool","hole":{},"#,
            r#""examples":[{}],"literal_conflict":{:?},"parameter_conflicts":{:?},"failure":{}}}"#
        ),
        schema,
        request.revision,
        quoted(request.source),
        quoted(&goal.function),
        parameters_json(&goal.parameters),
        quoted(request.expression),
        quoted(&goal.name),
        examples_json(&request.examples),
        request.literal_conflict,
        request.parameter_conflicts,
        request.failure.map_or_else(|| "null".into(), boundary_json),
    )
}

pub(super) fn rewrite_summary(request: &RewriteRequest<'_>) {
    let function = &request.goal.function;
    println!(
        "rewrite.required  {}  '{}'  (rewrite {} {function})",
        function, request.expression, request.revision
    );
    for &i in &request.literal_conflict {
        let (args, expected) = &request.examples[i];
        let values = args
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        println!("  literal conflict  {function}({values}) => {expected}");
    }
    for (name, &i) in request
        .goal
        .parameters
        .iter()
        .zip(&request.parameter_conflicts)
    {
        println!("  parameter {name} fails example {}", i + 1);
    }
}

pub(super) fn repair_json(request: &RepairRequest<'_>) -> String {
    let goal = request.goal;
    format!(
        concat!(
            r#"{{"schema":"qwain.repair.v1","revision":{},"source":{},"#,
            r#""goal":{{"ordinal":{},"function":{},"name":{},"type":{},"parameters":[{}]}},"#,
            r#""examples":[{}],"failure":{}}}"#
        ),
        request.revision,
        quoted(request.source),
        request.ordinal,
        quoted(&goal.function),
        quoted(&goal.name),
        quoted(goal.expected),
        parameters_json(&goal.parameters),
        examples_json(&request.examples),
        boundary_json(request.failure),
    )
}

fn create(path: &Path, contents: &str) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    if let Err(e) = file
        .write_all(contents.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

pub(super) fn save(
    dir: &Path,
    result: &ConfirmedExample,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = result.selected_source()?;
    let record = json(result, None) + "\n";
    fs::create_dir(dir)?;
    let history = dir.join("decision.jsonl");
    let selected = dir.join("selected.qw");
    if let Err(e) = create(&history, &record).and_then(|()| {
        create(&selected, &source).inspect_err(|_| {
            let _ = fs::remove_file(&history);
        })
    }) {
        let _ = fs::remove_dir(dir);
        return Err(e.into());
    }
    report(result);
    println!("saved {}", selected.display());
    println!("saved {}", history.display());
    Ok(())
}
