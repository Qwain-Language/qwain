//! Proposals stay separate from the source. Accepting one exports a new file.
use super::{join, quoted, read_source, Result, Script};
use crate::{digest::sha256, question};
use std::path::Path;

const SCHEMA: &str = "qwain.suggestions.v1";
const OPTIONS: &str = "suggest.options Use audit FILE --suggest FUNCTION [--rule CONDITION] [--expect REV --accept N --out NEW_DIR | --expect REV --reject N | --expect REV --probe N] [--json].";

#[derive(Clone, Copy)]
enum Action<'a> {
    Export(&'a Path),
    Reject,
    Probe,
}

fn decide(args: &[String], machine: bool) -> Result<bool> {
    let [file, _, name, rest @ ..] = args else {
        return Err(OPTIONS.into());
    };
    if file.starts_with('-') || name.starts_with('-') {
        return Err(OPTIONS.into());
    }
    let (manual, rest) = match rest {
        [flag, rule, tail @ ..] if flag == "--rule" => (Some(rule.as_str()), tail),
        _ => (None, rest),
    };
    let choice = match rest {
        [] => None,
        [guard, rev, action, index, out, dir]
            if guard == "--expect"
                && action == "--accept"
                && out == "--out"
                && !dir.is_empty()
                && !dir.starts_with('-') =>
        {
            Some((rev, index, Action::Export(Path::new(dir))))
        }
        [guard, rev, action, index] if guard == "--expect" && action == "--reject" => {
            Some((rev, index, Action::Reject))
        }
        [guard, rev, action, index] if guard == "--expect" && action == "--probe" => {
            Some((rev, index, Action::Probe))
        }
        _ => return Err(OPTIONS.into()),
    };
    let source = read_source(file)?;
    let script = Script::parse(&source)?;
    let report = script.suggest_contracts(name, manual)?;
    let origin = if manual.is_some() {
        "supplied"
    } else {
        "examples"
    };
    let rules = join(report.rules.iter().enumerate(), |(i, rule)| {
        format!(r#"{{"id":{},"rule":{}}}"#, i + 1, quoted(rule))
    });
    let revision = sha256(
        format!(
            "{SCHEMA} {}\n{}\n{origin}\n[{rules}]\n{source}",
            env!("CARGO_PKG_VERSION"),
            quoted(name)
        )
        .as_bytes(),
    );
    let mut status = if report.rules.is_empty() {
        "no_suggestion"
    } else {
        "review"
    };
    let mut selected = None;
    let mut probe = None;
    if let Some((rev, index, action)) = choice {
        if rev != &revision {
            return Err("question.stale_revision".into());
        }
        let id = index.parse::<usize>().map_err(|_| "suggest.choice")?;
        let rule = id
            .checked_sub(1)
            .and_then(|i| report.rules.get(i))
            .ok_or("suggest.choice")?;
        selected = Some(id);
        match action {
            Action::Export(dir) => {
                let revised = script.preview_contract(name, rule)?;
                question::require_current(file, &source)?;
                question::save(dir, vec![("requirements.qw".into(), &revised)])?;
                status = "exported";
            }
            Action::Reject => status = "rejected",
            Action::Probe => {
                let mut item = script.probe_contract(name, rule)?;
                item.path = file.into();
                status = match &item.finding {
                    Some(super::Finding::Incomplete { error, .. }) => {
                        return Err(format!("suggest.incomplete {error}").into())
                    }
                    Some(super::Finding::Contract {
                        rejected: Some(_), ..
                    }) => "counterexample",
                    Some(_) => return Err("suggest.incomplete".into()),
                    None => "no_counterexample",
                };
                probe = Some(item);
            }
        }
    }
    if machine {
        let probe_json = probe
            .as_ref()
            .map_or_else(|| "null".to_owned(), super::function_json);
        let id = selected.map_or_else(|| "null".to_owned(), |v| v.to_string());
        println!(
            r#"{{"schema":"{SCHEMA}","function":{},"line":{},"status":"{status}","origin":"{origin}","examples":{},"revision":"{revision}","rules":[{rules}],"selected":{id},"probe":{probe_json}}}"#,
            quoted(name),
            report.line,
            report.examples
        );
    } else if let Some(item) = &probe {
        super::show(item);
        println!("Review the rule and the implementation. No files written.");
    } else if let Some((_, _, action)) = choice {
        if let Action::Export(dir) = action {
            println!(
                "Saved {}. Run test and audit on this copy.",
                dir.join("requirements.qw").display()
            );
        } else {
            println!("Rejected. No files written.");
        }
    } else if report.rules.is_empty() {
        println!("No suggestion for {name}. Try --rule with a condition from the requirements.");
    } else {
        println!(
            "{} distinct examples for {name}. Should these rules hold for every call?",
            report.examples
        );
        for (i, rule) in report.rules.iter().enumerate() {
            println!("  {}  where {rule}", i + 1);
        }
        println!("The implementation has not run. Review each rule before saving a copy.");
        println!("Append --expect {revision} and one action below.");
        println!("  --probe N    Run trusted code against a proposed rule.");
        println!("  --accept N --out NEW_DIR    Save a copy.");
        println!("  --reject N   Discard the proposal.");
    }
    Ok(status != "counterexample")
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let machine = args.iter().any(|a| a == "--json");
    let args = match args {
        [args @ .., flag] if flag == "--json" => args,
        _ => args,
    };
    decide(args, machine).inspect_err(|err| {
        if machine {
            println!(
                r#"{{"schema":"{SCHEMA}","status":"error","error":{}}}"#,
                quoted(&err.to_string())
            );
        }
    })
}
