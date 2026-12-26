//! Command-line driver. Only session commands write a journal.
mod answer;
mod behavior;
mod compare;
mod diagnose;
mod examples;
mod question;
mod script;
mod session;
mod targets;
use qwain_core::{analyze, Analysis, Operator, Outcome, DEFAULT_STEPS, MAX_SOURCE};
use std::io::Read;
use std::process::ExitCode;

const USAGE: &str = "qwain check|test|fmt FILE\nqwain check FILE [--module PATH]...\nqwain run FILE [--typed] [--module PATH]... [--allow-read PATH] [--] [ARGS...]\nqwain ir FILE FUNCTION [--module PATH]...\nqwain test FILE --json\nqwain test FILE [--typed] [--module PATH]... [FUNCTION]\nqwain targets FILE [--out NEW_DIR] [--json]\nqwain replace FILE ID EXPRESSION --snapshot SNAPSHOT_DIR --out NEW_DIR [--json]\nqwain diagnose FILE [--json]\nqwain choices FILE FUNCTION [--json]\nqwain ask FILE FUNCTION --out NEW_DIR [--json]\nqwain answer FILE QUESTION_DIR true|false --out NEW_DIR [--json]\nqwain distinguish LEFT RIGHT FUNCTION --out NEW_DIR [--json]\nqwain confirm LEFT RIGHT QUESTION_DIR INT --out NEW_DIR [--json]\nqwain preview FILE FUNCTION ORDINAL OLD NEW [--json]\nqwain fmt FILE --comparisons FUNCTION\nqwain impact FILE FUNCTION ORDINAL OP\nqwain compare A B FUNCTION [--limit N] [--steps N] [--ask --out NEW_DIR]\nqwain session FILE JOURNAL ACTION [ARGS]";

fn read_source(file: &str) -> std::io::Result<String> {
    let mut source = String::new();
    std::fs::File::open(file)?
        .take(MAX_SOURCE as u64 + 1)
        .read_to_string(&mut source)?;
    Ok(source)
}

fn call(row: &Outcome) -> String {
    let args: Vec<_> = row.args.iter().map(ToString::to_string).collect();
    format!("{}({})", row.function, args.join(", "))
}

fn run() -> Result<bool, Box<dyn std::error::Error>> {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| USAGE))
        .collect::<Result<Vec<_>, _>>()?;
    if let [cmd, rest @ ..] = args.as_slice() {
        if cmd == "compare" {
            return compare::files(rest);
        }
        if cmd == "session" {
            return session::run(rest);
        }
    }
    let [cmd, file, options @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if matches!(cmd.as_str(), "distinguish" | "confirm") {
        return behavior::run(cmd, file, options);
    }
    if matches!(cmd.as_str(), "targets" | "replace") {
        return targets::run(cmd, file, options);
    }
    if matches!(cmd.as_str(), "ask" | "answer") {
        return question::run(cmd, file, options);
    }
    if cmd == "run" {
        return script::run(file, options);
    }
    if cmd == "test" && options == ["--json"] {
        return examples::run(file);
    }
    if cmd == "ir" || (matches!(cmd.as_str(), "test" | "check") && !options.is_empty()) {
        return script::typed(cmd, file, options);
    }
    if matches!(cmd.as_str(), "diagnose" | "choices" | "preview")
        || (cmd == "fmt" && !options.is_empty())
    {
        return diagnose::run(cmd, file, options);
    }
    match (cmd.as_str(), options.len()) {
        ("impact", 3) | ("check" | "test" | "fmt", 0) => (),
        _ => return Err(USAGE.into()),
    }
    let source = read_source(file)?;
    let checked = match analyze(&source) {
        Ok(checked) => checked,
        Err(error)
            if matches!(cmd.as_str(), "check" | "test") && error.code.starts_with("syntax.") =>
        {
            return script::check(&source, file, cmd == "test")
        }
        Err(error) => return Err(format!("{file}:{error}").into()),
    };
    let program = match checked {
        Analysis::Draft(goals) => {
            for goal in goals {
                eprintln!(
                    "{file}:{}:{} draft.goal {} ?{} -> {} [{}]",
                    goal.at.line,
                    goal.at.column,
                    goal.function,
                    goal.name,
                    goal.expected,
                    goal.parameters.join(", ")
                );
            }
            return Ok(false);
        }
        Analysis::Ready(program) => program,
    };
    match cmd.as_str() {
        "check" => println!("checked: {} functions", program.function_count()),
        "fmt" => print!("{}", program.formatted()),
        "test" => {
            let results = program.test(DEFAULT_STEPS)?;
            if results.is_empty() {
                return Err("example.none".into());
            }
            let mut failed = 0;
            for row in &results {
                if !row.passed() {
                    failed += 1;
                    println!(
                        "{file}:{} example.mismatch {} expected {} got {}",
                        row.at.line,
                        call(row),
                        row.expected,
                        row.actual
                    );
                }
            }
            println!(
                "{}/{} examples passed",
                results.len() - failed,
                results.len()
            );
            return Ok(failed == 0);
        }
        "impact" => {
            let op = Operator::parse(&options[2]).ok_or("edit.unknown_operator")?;
            let target = program.comparison(&options[0], options[1].parse()?)?;
            let diff = program.preview(&target, op, DEFAULT_STEPS)?;
            println!(
                "{file}:{}:{} {} -> {}",
                target.site().line,
                target.site().column,
                target.operator().spelling(),
                op.spelling()
            );
            println!("affected: {}", diff.affected.join(", "));
            println!(
                "changed: {} of {} examples",
                diff.changes.len(),
                diff.checked_examples
            );
            for change in diff.changes {
                let route = change
                    .path
                    .iter()
                    .map(|s| format!("{}:{}", s.line, s.column))
                    .collect::<Vec<_>>();
                println!(
                    "{}  {} -> {}  [{}]",
                    call(&change.before),
                    change.before.actual,
                    change.after,
                    route.join(" -> ")
                );
            }
        }
        _ => unreachable!(),
    }
    Ok(true)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
