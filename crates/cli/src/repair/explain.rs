//! Render observations only. An explained trial is never an edit to apply.
use super::{display, examples, join, quoted, why, Result, USAGE};
use qwain_core::script::{Repair, RepairObservation, RepairProposal, RepairTrial, MAX_REPAIRS};

pub(super) fn proposals(args: &[String]) -> Result<(Option<&str>, Vec<RepairProposal<'_>>)> {
    if args.is_empty() {
        return Ok((None, vec![]));
    }
    let [flag, revision, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    if flag != "--expect" || rest.is_empty() || rest.len() % 3 != 0 {
        return Err(USAGE.into());
    }
    if rest.len() / 3 > MAX_REPAIRS {
        return Err("repair.proposal_limit".into());
    }
    let mut list = Vec::new();
    for triple in rest.chunks_exact(3) {
        if triple[0] != "--replace" {
            return Err(USAGE.into());
        }
        let (path, target) = super::address(&triple[1]);
        list.push(RepairProposal {
            path,
            target,
            replacement: &triple[2],
        });
    }
    Ok((Some(revision), list))
}

fn observation(row: &Option<RepairObservation>) -> String {
    let Some(row) = row else { return "null".into() };
    let inputs = row.inputs.as_ref().map_or_else(String::new, |args| {
        format!(r#","inputs":[{}]"#, join(args, examples::json))
    });
    let field = row
        .field
        .as_ref()
        .map_or_else(String::new, |name| format!(r#","field":{}"#, quoted(name)));
    format!(
        r#"{{"path":{},"line":{},"function":{},"passed":{}{inputs}{field}{}{}{}}}"#,
        quoted(&row.path),
        row.line,
        quoted(&row.function),
        row.passed,
        why::preview("before", &row.before),
        why::preview("after", &row.after),
        why::preview("expected", &row.expected)
    )
}

pub(super) fn json(trial: &RepairTrial) -> String {
    let fields = match &trial.outcome {
        Err(err) => format!(r#""status":"error","error":{}"#, quoted(err)),
        Ok(effect) => format!(
            concat!(
                r#""status":"{}","fixed":{},"regressed":{},"remaining":{},"#,
                r#""selected":{},"regression":{},"unresolved":{},"trace":{}"#
            ),
            if effect.verified() {
                "verified"
            } else {
                "rejected"
            },
            effect.fixed,
            effect.regressed,
            effect.remaining,
            observation(&effect.selected),
            observation(&effect.regression),
            observation(&effect.unresolved),
            super::trace_json(&effect.trace)
        ),
    };
    format!(
        r#"{{"path":{},"target":{},"replacement":{},{fields}}}"#,
        quoted(&trial.path),
        quoted(&trial.target),
        quoted(&trial.replacement)
    )
}

fn show_observation(label: &str, row: &RepairObservation) {
    let input = row
        .inputs
        .as_ref()
        .map_or_else(|| "...".into(), |items| join(items, why::display));
    let field = row
        .field
        .as_ref()
        .map_or_else(String::new, |key| format!(" after.{key}"));
    let value = |v: &Option<_>| v.as_ref().map_or_else(|| "...".into(), why::display);
    println!(
        "    {label}  {}  {}({input}){field}  {} -> {}  (expected {})",
        display(&row.path, row.line),
        row.function,
        value(&row.before),
        value(&row.after),
        value(&row.expected)
    );
}

pub(super) fn show(report: &Repair) {
    for trial in &report.trials {
        let id = display(&trial.path, &trial.target);
        let text = why::short(&trial.replacement);
        match &trial.outcome {
            Err(error) => println!("  {id}  {text}  [error] {}", why::short(error)),
            Ok(effect) => {
                let status = if effect.verified() {
                    "verified"
                } else {
                    "rejected"
                };
                println!(
                    "  {id}  {text}  [{status}]  {} fixed, {} regressed, {} still failing",
                    effect.fixed, effect.regressed, effect.remaining
                );
                if let Some(selected) = &effect.selected {
                    show_observation(
                        if selected.passed {
                            "Fixed"
                        } else {
                            "Still failing"
                        },
                        selected,
                    );
                }
                if let Some(row) = &effect.regression {
                    show_observation("Regression", row)
                }
                if let Some(row) = &effect.unresolved {
                    show_observation("Still failing", row)
                }
                if effect.verified() {
                    super::show_trace(&effect.trace);
                }
            }
        }
    }
    if report.trials.is_empty() {
        println!("No built-in alternatives tried.");
    }
    if report.limited {
        println!("Search budget reached. Some alternatives were not checked.");
    }
}
