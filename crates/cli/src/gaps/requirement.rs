//! An answer creates at most one new example. No candidate edit is accepted here.
use super::{json, quoted, ExampleConflict, Result, Script};
use crate::{digest::sha256, examples, question, read_source};
use qwain_core::script::{ExampleQuestion, Requirement};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

const USAGE: &str =
    "qwain gaps FILE FUNCTION --ask INPUT [--prediction VALUE | --expect REV --answer VALUE] [--out NEW_DIR] [--json]";
const SCHEMA: &str = "qwain.requirement.v1";

fn report(r: &Requirement, exported: bool) -> Result<String> {
    let line = r.row.line;
    let insert = r
        .source
        .split_inclusive('\n')
        .nth(line - 1)
        .ok_or("question.location")?;
    let status = if r.row.passed() { "passes" } else { "fails" };
    Ok(format!(
        r#"{{"schema":"{SCHEMA}","function":{},"status":"{status}","line":{line},"example":{},"actual":{},"insert":{},"exported":{exported}}}"#,
        quoted(&r.row.function),
        quoted(&r.example),
        quoted(&json(&r.row.actual)),
        quoted(insert)
    ))
}

pub(crate) fn ide_answer<'a>(
    query: &str,
    ask: impl FnOnce(&str, &str) -> std::result::Result<ExampleQuestion<'a>, String>,
    conflict: &mut Option<ExampleConflict>,
) -> Result<String> {
    let mut parts = query.lines();
    let name = parts.next().ok_or(USAGE)?;
    let input = parts.next().ok_or(USAGE)?;
    let answer = parts.next().ok_or(USAGE)?;
    report(&ask(name, input)?.answer(answer, conflict)?, false)
}

fn prompt(name: &str, question: &str) -> Result<Option<String>> {
    println!("{name} · {question}");
    print!("Expected result (blank to cancel) > ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().take(134).read_line(&mut line)?;
    // Windows PowerShell may prefix piped UTF-8 input with a BOM.
    let line = line.strip_prefix('\u{feff}').unwrap_or(&line);
    let value = line.strip_suffix('\n').unwrap_or(line);
    let value = value.strip_suffix('\r').unwrap_or(value);
    if value.len() > 128 {
        return Err("gaps.literal".into());
    }
    Ok((!matches!(value.trim(), "" | "cancel")).then(|| value.to_owned()))
}

fn decide(
    file: &str,
    name: &str,
    options: &[String],
    audit: bool,
    machine: bool,
    conflict: &mut Option<ExampleConflict>,
) -> Result<()> {
    let (input, rest) = if audit {
        (None, options)
    } else {
        let (input, rest) = options.split_first().ok_or(USAGE)?;
        (Some(input), rest)
    };
    let (flags, out) = match rest {
        [flags @ .., flag, dir] if flag == "--out" && !dir.is_empty() && !dir.starts_with('-') => {
            (flags, Some(Path::new(dir)))
        }
        _ => (rest, None),
    };
    let (supplied, prediction) = match flags {
        [] if !machine || out.is_none() => (None, None),
        [flag, value] if !audit && flag == "--prediction" && machine && out.is_none() => {
            (None, Some(value))
        }
        [guard, rev, flag, answer] if guard == "--expect" && flag == "--answer" => {
            (Some((rev, answer)), None)
        }
        _ => return Err(USAGE.into()),
    };
    let source = read_source(file)?;
    // Bind even a custom input to this version, function and original file
    // before running any examples. A revision is not proof of human consent.
    let mut revision = sha256(
        format!(
            "{SCHEMA} {}\n{}\n{}\n{source}",
            env!("CARGO_PKG_VERSION"),
            quoted(name),
            input.map_or_else(|| "audit".into(), |text| quoted(text))
        )
        .as_bytes(),
    );
    if supplied.is_some_and(|(rev, _)| {
        if audit {
            rev.split_once('.').map(|pair| pair.0) != Some(&revision)
        } else {
            rev != &revision
        }
    }) {
        return Err("question.stale_revision".into());
    }
    let script = Script::parse_with_conflict(&source, conflict)?;
    let q = if let Some(input) = input {
        script.ask_example(name, input)?
    } else {
        let q = script.ask_counterexample(name)?;
        // Bind a replay to the exact question, even across a search change.
        revision.push('.');
        revision.push_str(&sha256(q.example().as_bytes()));
        if supplied.is_some_and(|(rev, _)| rev != &revision) {
            return Err("question.stale_revision".into());
        }
        q
    };
    let answer = match supplied {
        Some((_, answer)) => answer.clone(),
        None if machine => {
            // Agreement can change the priority, never eliminate an input.
            // Neither the prediction nor the observed value goes in the prompt.
            let status = match prediction {
                Some(value) if q.answer(value, conflict)?.row.passed() => "agrees",
                _ => "question",
            };
            println!(
                r#"{{"schema":"{SCHEMA}","function":{},"status":"{status}","revision":"{revision}","example":{}}}"#,
                quoted(name),
                quoted(&q.example())
            );
            return Ok(());
        }
        None => {
            let Some(answer) = prompt(name, &q.example())? else {
                println!("Cancelled. No files written.");
                return Ok(());
            };
            question::require_current(file, &source)?;
            answer
        }
    };
    let r = q.answer(&answer, conflict)?;
    let reply = report(&r, out.is_some())?;
    question::require_current(file, &source)?;
    if let Some(dir) = out {
        question::save(dir, vec![("requirements.qw".into(), &r.source)])?;
    }
    if machine {
        println!("{reply}");
    } else {
        println!("L{} · {}", r.row.line, r.example);
        if r.row.passed() {
            println!("The current code passes this example.");
        } else {
            println!(
                "The current code returns {}. Earlier examples still pass.",
                json(&r.row.actual)
            );
        }
        if let Some(dir) = out {
            let path = dir.join("requirements.qw");
            println!("Saved {}", path.display());
            if !r.row.passed() {
                println!(
                    "Review fixes with qwain repair \"{}\" {} --explain",
                    path.display(),
                    r.row.line
                );
            }
        } else {
            println!("Preview only. No files written.");
        }
    }
    Ok(())
}

pub(crate) fn run(file: &str, name: &str, args: &[String], audit: bool) -> Result<bool> {
    let (options, machine) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let mut conflict = None;
    decide(file, name, options, audit, machine, &mut conflict).inspect_err(|err| {
        if machine {
            println!(
                r#"{{"schema":"{SCHEMA}","error":{}{}}}"#,
                quoted(&err.to_string()),
                examples::conflict(conflict.as_ref())
            );
        }
    })?;
    Ok(true)
}
