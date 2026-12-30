//! Command-line driver.
mod answer;
mod audit;
mod behavior;
mod budget;
mod compare;
mod contracts;
mod deps;
mod diagnose;
mod digest;
mod examples;
mod gaps;
mod host;
mod ide;
mod install;
mod manifest;
mod mutations;
mod project;
mod question;
mod repair;
mod script;
mod session;
mod start;
mod targets;
mod why;
use qwain_core::{analyze, Analysis, Operator, Outcome, DEFAULT_STEPS, MAX_SOURCE};
use start::USAGE;
use std::io::Read;
use std::process::ExitCode;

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
    let Some((cmd, rest)) = args.split_first() else {
        return start::help(None);
    };
    if rest == ["--help"] || rest == ["-h"] {
        return start::help(Some(cmd));
    }
    match cmd.as_str() {
        "help" | "--help" | "-h" if rest.is_empty() => return start::help(None),
        "help" if rest.len() == 1 => return start::help(Some(&rest[0])),
        "--version" | "-V" if rest.is_empty() => {
            println!("qwain {}", env!("CARGO_PKG_VERSION"));
            return Ok(true);
        }
        "install" => return install::run(rest),
        "new" => return start::new_project(rest),
        "demo" => return start::demo(rest),
        "why" => return why::run(rest),
        "repair" => return repair::run(rest),
        "ide" => return ide::run(rest),
        "project" => return project::run(rest),
        "deps" => return deps::run(rest),
        "host" => return host::run(rest),
        "audit" => return audit::run(rest),
        "gaps" => return gaps::run(rest),
        "compare" => return compare::files(rest),
        "contracts" => return contracts::run(rest),
        "session" => return session::run(rest),
        _ => {}
    }
    let json_test =
        |args: &[String]| cmd == "test" && (args == ["--json"] || args == ["--typed", "--json"]);
    let (file, options) = match rest {
        [flag, ..]
            if matches!(cmd.as_str(), "run" | "check" | "test")
                && flag.starts_with("--")
                && manifest::present() =>
        {
            (manifest::NAME, rest)
        }
        [] if matches!(cmd.as_str(), "run" | "test" | "check") => (start::entry()?, rest),
        flags if json_test(flags) => (start::entry()?, rest),
        [flag] if flag == "--typed" && cmd == "test" => (start::entry()?, rest),
        [flag, ..]
            if cmd == "run"
                && matches!(flag.as_str(), "--typed" | "--budget" | "--profile")
                && rest
                    .iter()
                    .take_while(|s| *s != "--")
                    .all(|s| matches!(s.as_str(), "--typed" | "--budget" | "--profile")) =>
        {
            (start::entry()?, rest)
        }
        [file, options @ ..] => (file.as_str(), options),
        _ => return Err(USAGE.into()),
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
    if matches!(cmd.as_str(), "check" | "test") {
        if let Some(root) = manifest::root(file) {
            return project::check(root, cmd, options);
        }
    }
    if cmd == "check" && options == ["--json"] {
        return examples::check(file);
    }
    if json_test(options) {
        return examples::run(file, options[0] == "--typed");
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
            if error.to_string().ends_with("limit.memory") {
                eprintln!("Qwain exhausted its cumulative value budget. This counter measures work across the run. Use `qwain run FILE --budget` to inspect charges. Measure peak RAM separately.");
            }
            ExitCode::from(2)
        }
    }
}
