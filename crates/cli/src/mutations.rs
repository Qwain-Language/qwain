//! Explicit opt-in. The ordinary audit checks declared rules without
//! evaluating arbitrary examples for seeds.
use super::{answer::quoted, diagnose::join, manifest, project, read_source, start};
use qwain_core::script::{
    project::Snapshot, Mutation, MutationCaller, MutationCounts, MutationOutcome, MutationReport,
    MutationSearch,
};

const SCHEMA: &str = "qwain.mutations.v2";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

mod pair;

struct Selection<'a> {
    path: &'a str,
    entry: Option<&'a str>,
    name: Option<&'a str>,
}

fn select(args: &[String]) -> Result<Selection<'_>> {
    let (path, options) = match args {
        [file, rest @ ..] if !file.starts_with('-') => (file.as_str(), rest),
        _ => (start::entry()?, args),
    };
    let (entry, rest) = manifest::select(options)?;
    let name = match rest {
        [flag] if flag == "--mutations" => None,
        [flag, opt, name]
            if flag == "--mutations" && opt == "--function" && !name.starts_with('-') =>
        {
            Some(name.as_str())
        }
        _ => return Err("mutations.options".into()),
    };
    Ok(Selection { path, entry, name })
}

fn collect(args: &[String]) -> Result<MutationReport> {
    let Selection { path, entry, name } = select(args)?;
    if let Some(root) = manifest::root(path) {
        let snapshot = project::parse(&manifest::Project::open(root)?.sources(entry)?)?;
        return Ok(snapshot.mutation_audit(name)?);
    }
    if entry.is_some() {
        return Err("audit.manifest_required".into());
    }
    let source = read_source(path)?;
    let mut report = Snapshot::parse("main.qw", &[("main.qw", &source)])
        .and_then(|s| s.mutation_audit(name))
        .map_err(|e| {
            if let Some(line) = e.strip_prefix("mutations.baseline_failed main.qw:") {
                format!("mutations.baseline_failed {path}:{line}")
            } else {
                format!("{path} {}", e.strip_prefix("main.qw ").unwrap_or(&e))
            }
        })?;
    for m in &mut report.changes {
        m.path = path.into();
        if let Some(via) = &mut m.via {
            via.path = path.into();
        }
        for check in &mut m.callers {
            check.caller.path = path.into();
        }
        if let MutationOutcome::Detected { path: origin, .. } = &mut m.outcome {
            *origin = path.into();
        } else if let MutationOutcome::Incomplete(error) = &mut m.outcome {
            if let Some(tail) = error.strip_prefix("main.qw ") {
                *error = format!("{path} {tail}");
            }
        }
    }
    Ok(report)
}

fn caller_location(v: &MutationCaller) -> String {
    format!(
        r#""path":{},"function":{},"line":{}"#,
        quoted(&v.path),
        quoted(&v.function),
        v.line
    )
}

fn outcome_json(outcome: &MutationOutcome) -> String {
    match outcome {
        MutationOutcome::Detected { path, line } => format!(
            r#""status":"detected","caught_by":{{"path":{},"line":{line}}}"#,
            quoted(path)
        ),
        MutationOutcome::Incomplete(e) => format!(r#""status":"incomplete","error":{}"#, quoted(e)),
        MutationOutcome::Equivalent { inputs } => format!(
            r#""status":"equivalent","probes":{inputs},"compared":{inputs},"domain_size":{inputs},"exhaustive":true"#
        ),
        MutationOutcome::Uncovered { search, witness } => {
            let same = witness
                .same_input
                .map_or_else(String::new, |same| format!(r#","same_input":{same}"#));
            let varied = witness.varied.as_ref().map_or_else(String::new, |field| {
                format!(r#","varied":{}"#, quoted(field))
            });
            let origin = if witness.from_result {
                r#","from_result":true"#
            } else {
                ""
            };
            format!(
                r#""status":"uncovered",{}{same}{varied}{origin},"suggestion":{{"example":{},"changed_result":{}}}"#,
                stats(search),
                quoted(&witness.example),
                quoted(&witness.changed_result)
            )
        }
        MutationOutcome::Unknown { search, reason } => format!(
            r#""status":"unknown",{},"reason":{},"suggestion":null"#,
            stats(search),
            quoted(reason)
        ),
    }
}

fn contrast_json(contrast: Option<&MutationOutcome>) -> String {
    contrast.map_or_else(String::new, |result| {
        format!(r#","contrast":{{{}}}"#, outcome_json(result))
    })
}

fn change_json(m: &Mutation) -> String {
    let via = m.via.as_ref().map_or_else(String::new, |v| {
        format!(r#","via":{{{}}}"#, caller_location(v))
    });
    let outcome = outcome_json(&m.outcome);
    let contrast = contrast_json(m.contrast.as_ref());
    let callers = if m.callers.is_empty() {
        String::new()
    } else {
        let checks = join(&m.callers, |c| {
            let contrast = contrast_json(c.contrast.as_ref());
            format!(
                "{{{},{}{contrast}}}",
                caller_location(&c.caller),
                outcome_json(&c.outcome)
            )
        });
        format!(r#","callers":[{checks}]"#)
    };
    format!(
        r#"{{"path":{},"function":{},"line":{},"offset":{},"before":{},"after":{}{via},{outcome}{contrast}{callers}}}"#,
        quoted(&m.path),
        quoted(&m.function),
        m.line,
        m.offset,
        quoted(&m.before),
        quoted(&m.after)
    )
}

fn stats(s: &MutationSearch) -> String {
    let size = s
        .domain_size
        .map_or_else(|| "null".into(), |n| n.to_string());
    format!(
        r#""probes":{},"compared":{},"domain_size":{size},"exhaustive":{}"#,
        s.probes,
        s.compared,
        s.domain_size == Some(s.compared)
    )
}

fn explain(reason: &str) -> &str {
    match reason {
        "domain_too_large" => "The input domain exceeds 256 combinations.",
        "unsupported_domain" => "This signature does not support full enumeration.",
        "unsupported_caller" => "Direct probes are unavailable for this caller.",
        "no_sample" => "No caller input was available for a direct probe.",
        "pair_limit" => "The audit reached its total input limit.",
        "execution_limit" => "A probe reached an execution limit.",
        "evaluation_failed" => "At least one call failed.",
        "unrenderable_difference" => {
            "The results differ, but Qwain could not express them as an example."
        }
        _ => reason,
    }
}

fn show_contrast(contrast: Option<&MutationOutcome>) {
    match contrast {
        Some(MutationOutcome::Uncovered { witness, .. }) => {
            if let Some(field) = &witness.varied {
                if witness.from_result {
                    println!("      Use the original result for {field} in both versions");
                } else {
                    println!("      Change only {field}");
                }
            }
            println!("      {}", witness.example);
            println!("      Changed result  {}", witness.changed_result);
            if witness.same_input == Some(false) {
                println!("      This example exposes the edit on a different helper input.");
            }
            println!("      Both rows show the original. What should each call return?");
        }
        Some(MutationOutcome::Incomplete(e)) => {
            println!("      Second example incomplete  {e}");
        }
        _ => {}
    }
}

fn show(group: &[Mutation]) {
    let mut examples = std::collections::BTreeMap::new();
    let first = &group[0];
    if first.via.is_none()
        && group
            .iter()
            .all(|m| matches!(m.outcome, MutationOutcome::Detected { .. }))
    {
        return;
    }
    println!("{}  {}", first.path, first.function);
    if let Some(via) = &first.via {
        println!(
            "  Reached by an example of {} at {}:{}",
            via.function, via.path, via.line
        );
    }
    for m in group {
        if m.via.is_none() && matches!(m.outcome, MutationOutcome::Detected { .. }) {
            continue;
        }
        println!("  L{}  {}  ->  {}", m.line, m.before, m.after);
        match &m.outcome {
            MutationOutcome::Equivalent { inputs: 1 } => {
                println!("    Equivalent  Both versions agree on the only declared input.");
            }
            MutationOutcome::Equivalent { inputs } => {
                println!("    Equivalent  Both versions agree on all {inputs} declared inputs.");
            }
            MutationOutcome::Uncovered { witness: w, .. } => {
                let next = examples.len() + 1;
                let id = *examples.entry(&w.example).or_insert(next);
                if id == next {
                    if m.via.is_some() {
                        println!(
                            "    Uncovered  Caller examples pass. Review example {id} for {}",
                            m.function
                        );
                    } else {
                        println!("    Uncovered  Review example {id} from the original");
                    }
                    println!("      {}", w.example);
                } else {
                    println!("    Uncovered  Example {id} also catches this change.");
                }
                println!("    Changed result  {}", w.changed_result);
                show_contrast(m.contrast.as_ref());
                for check in &m.callers {
                    let caller = &check.caller;
                    println!("    Caller  {} in {}", caller.function, caller.path);
                    match &check.outcome {
                        MutationOutcome::Uncovered { witness, .. } => {
                            println!("      {}", witness.example);
                            println!("      Changed result  {}", witness.changed_result);
                            if witness.same_input == Some(false) {
                                println!("      This example exposes the edit on a different helper input.");
                            }
                            show_contrast(check.contrast.as_ref());
                        }
                        MutationOutcome::Equivalent { inputs } => {
                            println!("      Same return value on all {inputs} declared inputs.");
                        }
                        MutationOutcome::Unknown { search, reason } => {
                            println!(
                                "      Unknown  Compared {} inputs. {}",
                                search.compared,
                                explain(reason)
                            );
                        }
                        MutationOutcome::Incomplete(e) => println!("      Incomplete  {e}"),
                        MutationOutcome::Detected { .. } => unreachable!(),
                    }
                }
            }
            MutationOutcome::Unknown { search, reason } => {
                let size = search
                    .domain_size
                    .map_or_else(String::new, |n| format!(" of {n}"));
                println!(
                    "    Unknown  Compared {}{size} inputs in {} probes. {}",
                    search.compared,
                    search.probes,
                    explain(reason)
                );
            }
            MutationOutcome::Incomplete(e) => println!("    Incomplete  {e}"),
            MutationOutcome::Detected { path, line } => {
                println!("    Detected  Caught by the example at {path}:{line}");
            }
        }
    }
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    if let Some(i) = args.iter().position(|a| a == "--ask-pair") {
        let right = &args[i + 1..];
        return match right {
            [rest @ .., flag] if flag == "--json" => pair::run(&args[..i], rest, true),
            _ => pair::run(&args[..i], right, false),
        };
    }
    let json = args.iter().any(|a| a == "--json");
    let args = match args {
        [rest @ .., flag] if flag == "--json" => rest,
        _ => args,
    };
    let report = collect(args).inspect_err(|err| {
        if json {
            println!(
                r#"{{"schema":"{SCHEMA}","status":"error","error":{}}}"#,
                quoted(&err.to_string())
            );
        }
    })?;
    let status = report.status();
    let MutationCounts {
        detected,
        equivalent,
        uncovered,
        unknown,
        incomplete,
    } = report.counts();
    if json {
        println!(
            r#"{{"schema":"{SCHEMA}","status":"{status}","examples":{},"detected":{detected},"equivalent":{equivalent},"uncovered":{uncovered},"unknown":{unknown},"incomplete":{incomplete},"truncated":{},"changes":[{}]}}"#,
            report.examples,
            report.truncated,
            join(&report.changes, change_json)
        );
    } else {
        for group in report
            .changes
            .chunk_by(|a, b| a.path == b.path && a.function == b.function)
        {
            show(group);
        }
        println!(
            "{} examples | {detected} detected | {equivalent} equivalent | {uncovered} uncovered | {unknown} unknown | {incomplete} incomplete",
            report.examples
        );
        if report.truncated {
            println!("Reached the replay or change limit. Try --function NAME.");
        }
    }
    match status {
        "no_changes" => {
            Err("mutations.no_changes No supported edits in functions reached by examples.".into())
        }
        "incomplete" => Err("mutations.incomplete Some changes could not be checked.".into()),
        "uncovered" => Ok(false),
        "unknown" => {
            Err("mutations.unknown No verified example or complete proof for some changes.".into())
        }
        "detected" | "resolved" | "equivalent" => Ok(true),
        _ => Err("mutations.invalid_status".into()),
    }
}
