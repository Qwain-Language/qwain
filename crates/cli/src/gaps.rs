//! Questions about one trusted implementation. Never answer from the implementation.
use super::{answer::quoted, diagnose::join, examples::json, read_source, USAGE};
use qwain_core::script::{ExampleConflict, GapReport, Script};

mod requirement;
pub(super) use requirement::{ide_answer, run as decide};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn json_report(name: &str, report: &GapReport) -> String {
    let questions = join(&report.questions, |q| {
        format!(
            r#"{{"kind":{},"line":{},"inputs":[{}],"example":{},"reason":{}}}"#,
            quoted(q.kind),
            q.line,
            join(&q.inputs, json),
            quoted(&q.example),
            quoted(&q.reason)
        )
    });
    format!(
        r#"{{"schema":"qwain.gaps.v1","function":{},"examples":{},"probes":{},"skipped":{},"limited":{},"no_strategy":{},"questions":[{questions}]}}"#,
        quoted(name),
        report.examples,
        report.probes,
        report.skipped,
        report.limited,
        report.no_strategy
    )
}

fn search(file: &str, name: &str, problem: &mut Option<ExampleConflict>) -> Result<GapReport> {
    Ok(Script::parse_with_conflict(&read_source(file)?, problem)?.gaps(name)?)
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let [file, name, flags @ ..] = args else {
        return Err(USAGE.into());
    };
    if let [flag, rest @ ..] = flags {
        if flag == "--ask" {
            return requirement::run(file, name, rest, false);
        }
    }
    if flags == ["--json"] {
        let mut problem = None;
        let result = search(file, name, &mut problem);
        let report = result.inspect_err(|error| {
            println!(
                r#"{{"schema":"qwain.gaps.v1","error":{}{}}}"#,
                quoted(&error.to_string()),
                super::examples::conflict(problem.as_ref())
            );
        })?;
        println!("{}", json_report(name, &report));
        return Ok(true);
    }
    if !flags.is_empty() {
        return Err(USAGE.into());
    }
    let report = search(file, name, &mut None)?;
    println!(
        "{name} · {} examples · {} new inputs · {} skipped",
        report.examples, report.probes, report.skipped
    );
    for q in &report.questions {
        println!("\n    {}\n    L{} · {}", q.example, q.line, q.reason);
    }
    if report.no_strategy {
        println!("No search rule matched this function. Use --ask to supply an input.");
    } else if report.questions.is_empty() {
        println!("No missing example found within this search. Coverage is still unknown.");
    } else {
        println!("\nReplace ? with the result you expect before adding a row to examples.");
    }
    if report.limited {
        println!("Search limit reached. More questions may remain.");
    }
    Ok(true)
}
