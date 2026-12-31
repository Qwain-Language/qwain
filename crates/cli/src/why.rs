//! Render the same recorded execution for humans and for editor clients.
use super::{
    answer::quoted,
    diagnose::join,
    examples::json,
    question::{require_current, save},
    read_source, script, start, USAGE,
};
use qwain_core::script::{Explanation, Script, Value, WhyAction, WhyStep};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
pub(super) mod graph;
mod rank;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn label(action: &WhyAction) -> (&'static str, Option<&str>) {
    match action {
        WhyAction::Input(k) => ("input", Some(k)),
        WhyAction::Write(k) => ("write", Some(k)),
        WhyAction::After(field) => ("after", Some(&field.name)),
        WhyAction::Branch => ("branch", None),
        WhyAction::Edit(k) => ("edit", Some(k)),
        WhyAction::Update(k) => ("update", Some(k)),
        WhyAction::Select => ("select", None),
        WhyAction::Match(_) => ("match", None),
        WhyAction::Return => ("return", None),
        WhyAction::BlockValue => ("block_value", None),
        WhyAction::Compute => ("compute", None),
        WhyAction::Bind(k) => ("bind", Some(k)),
        WhyAction::Assign(k) => ("assign", Some(k)),
        WhyAction::SkipRight(op) => ("skip_right", Some(op)),
    }
}

// Absence of a preview must be distinct from an observed Unit (JSON null).
pub(super) fn preview(key: &str, value: &Option<Value>) -> String {
    value
        .as_ref()
        .map_or_else(String::new, |v| format!(r#","{key}":{}"#, json(v)))
}

pub(super) fn operation(value: &Option<qwain_core::script::WhyOperation>) -> String {
    value.as_ref().map_or_else(String::new, |op| {
        format!(
            r#","operation":{{"operator":{}{}{}}}"#,
            quoted(&op.operator),
            preview("left", &op.left),
            preview("right", &op.right)
        )
    })
}

fn step_json(step: &WhyStep) -> String {
    let (kind, name) = label(&step.action);
    let name = match step.action {
        WhyAction::Match(arm) => format!(r#","arm":{arm}"#),
        _ => name.map_or_else(String::new, |v| format!(r#","name":{}"#, quoted(v))),
    };
    let site = step.site.as_ref().map_or_else(String::new, |(id, expr)| {
        format!(r#","target":{},"expression":{}"#, quoted(id), quoted(expr))
    });
    let op = operation(&step.operation);
    let node = step.node.as_ref().map_or_else(String::new, |node| {
        format!(
            r#","id":{},"call":{},"data":[{}],"control":[{}]"#,
            node.id,
            node.call,
            join(&node.data, usize::to_string),
            join(&node.control, usize::to_string)
        )
    });
    let state = if let WhyAction::After(field) = &step.action {
        format!(
            r#","changed":{},"written":{}{}"#,
            field.changed,
            field.written,
            preview("before", &field.before)
        )
    } else {
        String::new()
    };
    format!(
        r#"{{"module":{},"function":{},"depth":{},"line":{},"action":"{kind}"{name}{site}{op}{}{node}{state}}}"#,
        quoted(&step.module),
        quoted(&step.function),
        step.depth,
        step.line,
        preview("value", &step.value)
    )
}

fn status(report: &Explanation) -> &'static str {
    if report.failed() {
        "failed"
    } else if report.expectation.is_some() {
        "passed"
    } else {
        "observed"
    }
}

fn report_json(report: &Explanation) -> String {
    let status = status(report);
    let example = report.expectation.as_ref().map_or_else(
        || "null".into(),
        |(line, expected)| format!(r#"{{"line":{line},"expected":{}}}"#, json(expected)),
    );
    let edits = join(&report.suggestions, |edit| {
        format!(
            r#"{{"target":{},"line":{},"replacement":{},"examples":{}}}"#,
            quoted(&edit.target),
            edit.line,
            quoted(&edit.replacement),
            edit.examples
        )
    });
    format!(
        concat!(
            r#"{{"schema":"qwain.why.v1","function":{},"inputs":[{}],"actual":{},"#,
            r#""status":"{}","example":{},"steps":[{}],"truncated":{},"suggestions":[{}]}}"#
        ),
        quoted(&report.function),
        join(&report.inputs, json),
        json(&report.actual),
        status,
        example,
        join(&report.steps, step_json),
        report.truncated,
        edits
    )
}

pub(super) fn short(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars().take(140) {
        if ch.is_control() {
            out.extend(ch.escape_debug());
        } else {
            out.push(ch);
        }
    }
    if text.chars().nth(140).is_some() {
        out.push_str("...")
    }
    out
}

pub(super) fn display(value: &Value) -> String {
    match value {
        Value::Unit => "()".into(),
        Value::Variant(tag, values) if values.is_empty() => short(tag),
        Value::Variant(tag, values) => short(&format!("{tag}({})", join(values, display))),
        Value::Record(name, fields) => short(&format!(
            "{name}({})",
            fields
                .iter()
                .map(|(key, v)| format!("{key}: {}", display(v)))
                .collect::<Vec<_>>()
                .join(", ")
        )),
        _ => short(&json(value)),
    }
}

fn compact(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "...".into(), display)
}

fn headline(report: &Explanation) -> String {
    let name = match (&report.receiver, report.function.split_once('.')) {
        (Some(obj), Some((_, method))) => format!("{}.{method}", display(obj)),
        _ => report.function.clone(),
    };
    format!(
        "{}({}) => {}",
        name,
        join(&report.inputs, display),
        display(&report.actual)
    )
}

fn human(report: &Explanation) {
    println!("{}", headline(report));
    match &report.expectation {
        Some((line, value)) => println!(
            "  Expected {} (example line {line}, {})",
            display(value),
            if report.failed() { "failed" } else { "passed" }
        ),
        None => println!("  No matching literal example. Observed result only."),
    }
    for step in &report.steps {
        print_step(step);
    }
    if report.truncated {
        if report.steps.is_empty() {
            println!("  Recording limit reached. Try a smaller input or a helper function.");
        } else {
            println!("  Trace truncated. No edits checked.");
        }
    }
    for edit in &report.suggestions {
        println!(
            "  {}  {} passes all {} file examples in both interpreters.",
            edit.target,
            short(&edit.replacement),
            edit.examples
        );
    }
    if !report.suggestions.is_empty() {
        println!("  Source unchanged.")
    }
}

fn print_step(step: &WhyStep) {
    render_step(step, true);
}

fn render_step(step: &WhyStep, links: bool) {
    let (id, expr) = step.site.as_ref().map_or_else(
        || (String::new(), String::new()),
        |(id, expr)| (format!("{id} "), short(expr)),
    );
    let desc = match &step.action {
        WhyAction::Input(k) => format!("input {k}"),
        WhyAction::Write(k) => {
            if expr.is_empty() {
                format!("write {k}")
            } else {
                format!("write {k} = {expr}")
            }
        }
        WhyAction::After(field) => format!(
            "after.{} ({}) {}",
            field.name,
            if !field.written {
                "retained"
            } else if field.changed {
                "changed"
            } else {
                "written, unchanged"
            },
            compact(&field.before)
        ),
        WhyAction::Branch => format!("if {expr}"),
        WhyAction::Edit(k) => format!("edit found {k}"),
        WhyAction::Update(k) => format!("update {k}"),
        WhyAction::Select => "if".into(),
        WhyAction::Match(arm) => format!("match arm {arm}, input"),
        WhyAction::Return => format!("return {expr}"),
        WhyAction::BlockValue => "block value".to_owned(),
        WhyAction::Bind(k) | WhyAction::Assign(k) if expr.is_empty() => k.clone(),
        WhyAction::Bind(k) | WhyAction::Assign(k) => format!("{k} = {expr}"),
        WhyAction::Compute => String::new(),
        WhyAction::SkipRight(op) => format!("{op} skipped right operand"),
    };
    let details = step.operation.as_ref().map_or_else(String::new, |op| {
        format!(
            "  {} {} {}",
            compact(&op.left),
            op.operator,
            compact(&op.right)
        )
    });
    let scope = if step.depth == 0 && step.module.is_empty() {
        String::new()
    } else {
        let prefix = if step.module.is_empty() {
            String::new()
        } else {
            format!("{}.", step.module)
        };
        format!("{}{} ", prefix, step.function)
    };
    let value = compact(&step.value);
    let result = if details.is_empty() && value == expr && value != "..." {
        String::new()
    } else {
        format!(" => {value}")
    };
    if let Some(node) = &step.node {
        print!("#{:<3} ", node.id);
    }
    print!(
        "{}{:>3}  {scope}{id}{}{details}{result}",
        "  ".repeat(step.depth),
        step.line,
        desc.trim_end()
    );
    if let Some(node) = step.node.as_ref().filter(|_| links) {
        let show = |n: &usize| format!("#{n}");
        if !node.data.is_empty() {
            print!("  <- {}", join(&node.data, show));
        }
        if !node.control.is_empty() {
            print!("  if {}", join(&node.control, show));
        }
    }
    println!();
}

fn explain(args: &[String], machine: bool) -> Result<bool> {
    let (file, query, options) = match args {
        [call, rest @ ..] if rest.is_empty() || rest[0].starts_with("--") || rest[0] == "vs" => {
            (start::entry()?, call, rest)
        }
        [file, call, rest @ ..] => (file.as_str(), call, rest),
        _ => return Err(USAGE.into()),
    };
    if !matches!(options, [flag,..] if flag=="--review") {
        return graph::run(file, query, options, machine);
    }
    let (program, source, out) = match options {
        [flag, out]
            if flag == "--review" && !machine && !out.is_empty() && !out.starts_with('-') =>
        {
            let source = read_source(file)?;
            (
                Script::parse(&source).map_err(|e| format!("{file}:{e}"))?,
                source,
                out,
            )
        }
        _ => return Err(USAGE.into()),
    };
    let report = program.why(query).map_err(|e| format!("{file}:{e}"))?;
    if report.receiver.is_some() {
        return Err("why.review_function_only".into());
    }
    human(&report);
    for edit in &report.suggestions {
        print!(
            "Save {} as {}/candidate.qw with {}? [y/N] ",
            edit.target,
            short(out),
            short(&edit.replacement)
        );
        io::stdout().flush()?;
        let mut answer = String::new();
        let n = io::stdin().lock().take(32).read_line(&mut answer)?;
        if n == 0 || n == 32 {
            break;
        }
        if matches!(
            answer
                .trim_start_matches('\u{feff}')
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "y" | "yes"
        ) {
            let candidate = program
                .expression_targets()?
                .replace(&edit.target, &edit.replacement)?;
            require_current(file, &source)?;
            save(Path::new(out), vec![("candidate.qw".into(), &candidate)])?;
            println!("Saved {}/candidate.qw", short(out));
            break;
        }
    }
    Ok(!report.failed())
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let machine = args.last().is_some_and(|s| s == "--json");
    let args = if machine {
        &args[..args.len() - 1]
    } else {
        args
    };
    let ranking = matches!(args, [_, flag, ..] if flag=="--rank");
    let result = if ranking {
        rank::run(&args[0], &args[2..], machine)
    } else {
        explain(args, machine)
    };
    match result {
        Ok(passed) => Ok(passed),
        Err(e) => {
            if machine {
                let schema = if ranking {
                    "qwain.why.rank.v1"
                } else {
                    "qwain.why.v1"
                };
                println!(
                    r#"{{"schema":"{schema}","status":"error","error":{}}}"#,
                    quoted(&e.to_string())
                );
            }
            Err(e)
        }
    }
}
