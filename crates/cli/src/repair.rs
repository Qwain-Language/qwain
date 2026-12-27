//! A repair is a local review. Only an explicit --out writes a new directory.
//! The stdin adapter never opens a path supplied in a proposal.
use super::{
    answer::quoted, diagnose::join, examples, ide, manifest, project, question, read_source,
    script::Sources, why, USAGE,
};
use qwain_core::{
    script::{ExampleResult, Repair, RepairMode, RepairSite, Script, Value, MAX_MODULE_FILES},
    MAX_SOURCE,
};
use std::io::{self, Read};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn address(text: &str) -> (&str, &str) {
    text.rsplit_once(':').unwrap_or(("", text))
}

fn proposal<'a>(addressed: &'a str, replacement: &'a str) -> RepairMode<'a> {
    let (path, target) = address(addressed);
    RepairMode::Check {
        path,
        target,
        replacement,
    }
}

fn site_json(s: &RepairSite) -> String {
    let parent = s
        .parent
        .as_ref()
        .map_or_else(String::new, |id| format!(r#","parent":{}"#, quoted(id)));
    let replacement = s.replacement.as_ref().map_or_else(String::new, |text| {
        let trace = s.trace.as_ref().map_or_else(|| "null".into(), |diff| {
            format!(
                r#"{{"before_events":{},"after_events":{},"removed_inputs":[{}],"added_inputs":[{}]}}"#,
                diff.before_events,
                diff.after_events,
                join(&diff.removed_inputs, |name| quoted(name)),
                join(&diff.added_inputs, |name| quoted(name))
            )
        });
        format!(r#","replacement":{},"trace":{trace}"#, quoted(text))
    });
    format!(
        concat!(
            r#"{{"path":{},"target":{},"function":{},"line":{},"offset":{},"original":{},"type":{},"#,
            r#""event":{},"action":"{}","hits":{},"tried":{}{}{}{}}}"#
        ),
        quoted(&s.path),
        quoted(&s.target),
        quoted(&s.function),
        s.line,
        s.offset,
        quoted(&s.original),
        quoted(&s.expected),
        s.event,
        why::label(&s.action).0,
        s.hits,
        s.tried,
        parent,
        why::preview("value", &s.value),
        replacement
    )
}

// Keep a large input list or receiver out of the editor response. The full
// example is already available by line via 'test' and 'why'.
fn brief(v: &Value) -> Option<String> {
    match v {
        Value::Unit | Value::Int(_) | Value::Bool(_) => Some(examples::json(v)),
        Value::Str(s) if s.len() <= 128 => Some(quoted(s)),
        _ => None,
    }
}

fn difference(row: &ExampleResult) -> String {
    let mut fields = vec![];
    if let (Some(Value::Record(_, expected)), Some(Value::Record(_, actual))) =
        (&row.expected_receiver, &row.actual_receiver)
    {
        for ((key, want), (_, got)) in expected.iter().zip(actual) {
            if want != got {
                fields.push(key.as_str());
            }
        }
    }
    let values = match (brief(&row.expected), brief(&row.actual)) {
        (Some(want), Some(got)) => format!(r#","expected":{want},"actual":{got}"#),
        _ => String::new(),
    };
    format!(
        r#"{{"function":{},"line":{},"wrong_result":{},"fields":[{}]{values}}}"#,
        quoted(&row.function),
        row.line,
        row.actual != row.expected,
        join(fields, quoted)
    )
}

fn verified(report: &Repair) -> impl Iterator<Item = &RepairSite> {
    report.sites.iter().filter(|s| s.replacement.is_some())
}

fn json(path: &str, mode: RepairMode<'_>, report: &Repair) -> Result<String> {
    let status = match mode {
        RepairMode::Inspect => "inspected",
        _ if verified(report).next().is_some() => "verified",
        _ => "no_match",
    };
    let text = format!(
        concat!(
            r#"{{"schema":"qwain.repair.v1","status":"{}","path":{},"failure":{},"#,
            r#""files":{},"total":{},"failures":{},"probes":{},"limited":{},"sites":[{}]}}"#
        ),
        status,
        quoted(path),
        difference(&report.failure),
        report.files,
        report.total,
        report.failures,
        report.probes,
        report.limited,
        join(&report.sites, site_json)
    );
    if text.len() > 1024 * 1024 {
        return Err("repair.reply_limit".into());
    }
    Ok(text)
}

pub(super) fn ide(args: &[String], project: bool) -> Result<String> {
    let (path, args) = if project {
        let (p, rest) = args.split_first().ok_or(USAGE)?;
        (p.as_str(), rest)
    } else {
        ("", args)
    };
    let (n, opts) = args.split_first().ok_or(USAGE)?;
    let line = n.parse()?;
    let op = if matches!(opts, [flag, _] if flag == "--replace") {
        "replace"
    } else {
        "repair"
    };
    let limit = if project {
        (MAX_SOURCE + 270) * MAX_MODULE_FILES
    } else {
        MAX_SOURCE
    } + ide::query_bytes(op);
    let mut data = String::new();
    io::stdin()
        .take(limit as u64 + 1)
        .read_to_string(&mut data)?;
    if data.len() > limit {
        return Err(if project {
            "limit.project"
        } else {
            "limit.source"
        }
        .into());
    }
    let (text, source) = ide::split_query(&data, op)?;
    let mode = match opts {
        [] => RepairMode::Probe,
        [flag] if flag == "--sites" => RepairMode::Inspect,
        [flag, target] if flag == "--replace" => proposal(target, text),
        _ => return Err(USAGE.into()),
    };
    let report = if project {
        project::snapshot(source, None)?.repair(path, line, mode)?
    } else {
        Script::parse(source)?.repair(line, mode)?
    };
    json(path, mode, &report)
}

fn display(path: &str, id: impl std::fmt::Display) -> String {
    if path.is_empty() {
        id.to_string()
    } else {
        format!("{path}:{id}")
    }
}

fn show(path: &str, mode: RepairMode<'_>, report: &Repair) {
    let row = &report.failure;
    println!(
        "{}  {} failed  ({} of {} examples failed)",
        display(path, row.line),
        row.function,
        report.failures,
        report.total
    );
    if row.actual != row.expected {
        if let (Some(want), Some(got)) = (brief(&row.expected), brief(&row.actual)) {
            println!("  Expected {want}, got {got}");
        } else {
            println!("  The return value differs.");
        }
    }
    if row.expected_receiver != row.actual_receiver {
        println!("  The receiver differs after the call.");
    }
    for s in &report.sites {
        println!(
            "  {}  {}:{}  {} -> {}",
            display(&s.path, &s.target),
            s.function,
            s.line,
            s.original,
            s.expected
        );
        if let Some(text) = &s.replacement {
            println!(
                "    {text}  ({} examples passed in both interpreters)",
                report.total
            );
            if let Some(diff) = &s.trace {
                if !diff.removed_inputs.is_empty() {
                    println!(
                        "    Review this example. The result path no longer includes {} ({} to {} events).",
                        diff.removed_inputs.join(", "), diff.before_events, diff.after_events
                    );
                }
                if !diff.added_inputs.is_empty() {
                    println!(
                        "    The result path now includes {}.",
                        diff.added_inputs.join(", ")
                    );
                }
            } else {
                println!("    The edited trace exceeded the recording limit. Result paths could not be compared.");
            }
        }
    }
    if report.sites.is_empty() {
        println!("No editable expression contributed to this mismatch.");
    } else if verified(report).next().is_none() && !matches!(mode, RepairMode::Inspect) {
        println!(
            "No match in {} trials. Try a proposal with --replace.",
            report.probes
        );
    }
    if report.limited {
        println!("Search budget reached.");
    }
}

fn sources(file: &str, name: Option<&str>) -> Result<Sources> {
    if let Some(root) = manifest::root(file) {
        manifest::Project::open(root)?.sources(name)
    } else {
        if name.is_some() {
            return Err(USAGE.into());
        }
        Ok(vec![(String::new(), read_source(file)?)])
    }
}

fn process(args: &[String], machine: bool) -> Result<bool> {
    let (file, rest) = args.split_first().ok_or(USAGE)?;
    let (name, rest) = manifest::select(rest)?;
    let (at, rest) = rest.split_first().ok_or(USAGE)?;
    let (path, n) = address(at.strip_prefix('@').unwrap_or(at));
    let line = n.parse::<usize>()?;
    let (rest, out) = match rest {
        [opts @ .., flag, dir] if flag == "--out" && !dir.is_empty() && !dir.starts_with('-') => {
            (opts, Some(Path::new(dir)))
        }
        _ => (rest, None),
    };
    let (mode, review) = match rest {
        [] => (RepairMode::Probe, None),
        [flag] if flag == "--sites" => (RepairMode::Inspect, None),
        [flag, target, text, guard, dir]
            if flag == "--replace"
                && guard == "--snapshot"
                && !dir.is_empty()
                && !dir.starts_with('-') =>
        {
            (proposal(target, text), Some(Path::new(dir)))
        }
        _ => return Err(USAGE.into()),
    };
    let files = sources(file, name)?;
    let project = !files[0].0.is_empty();
    if project == path.is_empty() {
        return Err("repair.example_path Use PATH:LINE in a project and LINE for one file.".into());
    }
    let snapshot = || {
        format!(
            concat!(
                r#"{{"schema":"qwain.repair.snapshot.v1","path":{},"line":{},"files":[{}]}}"#,
                "\n"
            ),
            quoted(path),
            line,
            manifest::source_json(&files)
        )
    };
    if let Some(dir) = review {
        let expected = snapshot();
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            || question::read_limited(&dir.join("snapshot.json"), expected.len())
                .ok()
                .as_ref()
                != Some(&expected)
        {
            return Err("edit.stale_revision".into());
        }
    }
    let report = if project {
        project::parse(&files)?.repair(path, line, mode)?
    } else {
        Script::parse(&files[0].1)?.repair(line, mode)?
    };
    let text = json(path, mode, &report)?;
    // Keep an ID bound to its old location even if a newer build enumerates
    // the same source differently. Never read a path out of a saved review.
    let sites = join(&report.sites, |s| {
        format!(
            "{} {} {}",
            display(&s.path, &s.target),
            s.offset,
            s.original.len()
        )
    });
    if let Some(dir) = review {
        if question::read_record(&dir.join("sites.txt")).ok().as_ref() != Some(&sites) {
            return Err("edit.stale_revision".into());
        }
    }
    if sources(file, name)? != files {
        return Err("edit.stale_revision".into());
    }
    if let Some(dir) = out {
        let snapshot = snapshot();
        // A review can contain private project sources. Keep it out of an
        // ordinary git add, including while the remaining files are written.
        let mut output = vec![
            (".gitignore".into(), "*\n"),
            ("snapshot.json".into(), snapshot.as_str()),
        ];
        let mut candidate;
        let mut edits = verified(&report);
        if let (Some(site), None) = (edits.next(), edits.next()) {
            candidate = files
                .iter()
                .find(|(p, _)| p == &site.path)
                .ok_or("edit.location")?
                .1
                .clone();
            candidate.replace_range(
                site.offset..site.offset + site.original.len(),
                site.replacement.as_deref().ok_or("edit.location")?,
            );
            output.push(("candidate.qw".into(), candidate.as_str()));
        }
        output.push(("review.json".into(), &text));
        output.push(("sites.txt".into(), &sites));
        question::save(dir, output)?;
    }
    if machine {
        println!("{text}");
    } else {
        show(path, mode, &report);
        if let Some(dir) = out {
            println!("Private review saved to {}", dir.display());
        }
    }
    Ok(matches!(mode, RepairMode::Inspect) || verified(&report).next().is_some())
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let (args, machine) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let result = process(args, machine);
    if let Err(e) = &result {
        if machine {
            println!(
                r#"{{"schema":"qwain.repair.v1","status":"error","error":{}}}"#,
                quoted(&e.to_string())
            );
        }
    }
    result
}
