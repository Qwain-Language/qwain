//! Run a local, read-only search over one file or the selected manifest entry.
use super::{
    answer::quoted, diagnose::join, examples::json, manifest, project, read_source, start,
};
use qwain_core::script::{AuditReport, AuditedFunction, Finding, ObservedCall, Script, Value};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SCHEMA: &str = "qwain.audit.v1";

pub(super) mod shared;
mod suggest;

fn collect(args: &[String]) -> Result<AuditReport> {
    let (path, options) = match args {
        [file, rest @ ..] if !file.starts_with('-') => (file.as_str(), rest),
        _ => (start::entry()?, args),
    };
    let (entry, rest) = manifest::select(options)?;
    if !rest.is_empty() {
        return Err("audit.options".into());
    }
    if let Some(root) = manifest::root(path) {
        let snapshot = project::parse(&manifest::Project::open(root)?.sources(entry)?)?;
        return Ok(snapshot.audit()?);
    }
    if entry.is_some() {
        return Err("audit.manifest_required".into());
    }
    let script = Script::parse(&read_source(path)?).map_err(|e| format!("{path}:{e}"))?;
    let mut report = script.audit()?;
    for f in &mut report.functions {
        f.path = path.into();
    }
    Ok(report)
}

fn literal(value: &Value) -> String {
    match value {
        Value::Record(name, fields) => format!(
            "{}({})",
            name,
            fields
                .iter()
                .map(|(_, v)| json(v))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => json(value),
    }
}

fn call(name: &str, args: &[Value]) -> String {
    format!(
        "{}({})",
        name,
        args.iter().map(literal).collect::<Vec<_>>().join(", ")
    )
}

fn observation(name: &str, row: &ObservedCall) -> String {
    format!(
        r#"{{"call":{},"inputs":[{}],"actual":{}}}"#,
        quoted(&call(name, &row.args)),
        join(&row.args, json),
        json(&row.actual)
    )
}

fn finding_json(name: &str, finding: &Finding) -> String {
    let observed = |row| observation(name, row);
    let details = match finding {
        Finding::Property {
            rule,
            reason,
            first,
            second,
        } => format!(
            r#""rule":{},"reason":{},"observations":[{},{}]"#,
            quoted(rule),
            quoted(reason),
            observed(first),
            observed(second)
        ),
        Finding::Example {
            line,
            expected,
            call,
        } => format!(
            r#""line":{line},"expected":{},"observations":[{}]"#,
            json(expected),
            observed(call)
        ),
        Finding::Contract {
            args,
            error,
            rejected,
        } => {
            let detail = rejected
                .as_ref()
                .map_or_else(String::new, |r| format!(",{}", shared::rejection_json(r)));
            format!(
                r#""call":{},"inputs":[{}],"error":{}{detail}"#,
                quoted(&call(name, args)),
                join(args, json),
                quoted(error)
            )
        }
        Finding::Incomplete {
            args: Some(args),
            error,
        } => format!(
            r#""call":{},"inputs":[{}],"error":{}"#,
            quoted(&call(name, args)),
            join(args, json),
            quoted(error)
        ),
        Finding::Incomplete { args: None, error } => format!(r#""error":{}"#, quoted(error)),
    };
    format!(r#"{{"code":{},{details}}}"#, quoted(finding.code()))
}

fn function_json(f: &AuditedFunction) -> String {
    let finding = f
        .finding
        .as_ref()
        .map_or_else(|| "null".to_owned(), |v| finding_json(&f.name, v));
    let line = f
        .property_line
        .map_or_else(|| "null".to_owned(), |n| n.to_string());
    format!(
        concat!(
            r#"{{"path":{},"function":{},"line":{},"property_line":{},"rules":[{}],"contracts":{},"#,
            r#""probes":{},"exhaustive":{},"finding":{}}}"#
        ),
        quoted(&f.path),
        quoted(&f.name),
        f.line,
        line,
        join(&f.rules, |r| quoted(r)),
        f.contracts,
        f.probes,
        f.exhaustive,
        finding
    )
}

fn show(f: &AuditedFunction) {
    let name = &f.name;
    let observed =
        |row: &ObservedCall| format!("{} => {}", call(name, &row.args), json(&row.actual));
    let line = match &f.finding {
        Some(Finding::Property { .. }) => f.property_line.unwrap_or(f.line),
        Some(Finding::Example { line, .. }) => *line,
        _ => f.line,
    };
    print!("{}:{line} {name}  ", f.path);
    match &f.finding {
        Some(Finding::Property {
            rule,
            reason,
            first,
            second,
        }) => {
            println!(
                "{rule}\n    {}\n    {}\n    {reason}",
                observed(first),
                observed(second)
            );
        }
        Some(Finding::Example { expected, call, .. }) => {
            println!("{}  expected {}", observed(call), json(expected))
        }
        Some(Finding::Contract {
            args,
            error,
            rejected,
        }) => {
            println!("{}  {error}", call(name, args));
            if let Some(r) = rejected {
                println!("    {}", shared::rejection(r));
            }
        }
        Some(Finding::Incomplete { args, error }) => {
            if let Some(args) = args {
                print!("{}  ", call(name, args));
            }
            println!("incomplete  {error}");
        }
        None => {
            let scope = if f.exhaustive {
                "all inputs"
            } else {
                "sampled"
            };
            println!(
                "no counterexample found ({scope}, inputs checked: {})",
                f.probes
            );
        }
    }
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    if args.get(1).is_some_and(|s| s == "--suggest") {
        return suggest::run(args);
    }
    if args.get(1).is_some_and(|s| s == "--shared") {
        return shared::run(args);
    }
    if args.iter().any(|a| a == "--mutations") {
        return super::mutations::run(args);
    }
    if let [file, flag, name, rest @ ..] = args {
        if flag == "--ask" && !file.starts_with('-') {
            return super::gaps::decide(file, name, rest, true);
        }
    }
    let as_json = args.iter().any(|a| a == "--json");
    let args = match args {
        [rest @ .., flag] if flag == "--json" => rest,
        _ => args,
    };
    let report = collect(args).inspect_err(|err| {
        if as_json {
            println!(
                r#"{{"schema":"{SCHEMA}","status":"error","error":{}}}"#,
                quoted(&err.to_string())
            );
        }
    })?;
    let status = report.status();
    let probes: usize = report.functions.iter().map(|f| f.probes).sum();
    let findings = report
        .functions
        .iter()
        .filter(|f| !matches!(&f.finding, None | Some(Finding::Incomplete { .. })))
        .count();
    if as_json {
        println!(
            concat!(
                r#"{{"schema":"{}","status":"{}","probes":{},"violations":{},"#,
                r#""unannotated":{},"functions":[{}]}}"#
            ),
            SCHEMA,
            status,
            probes,
            findings,
            report.unannotated,
            join(&report.functions, function_json)
        );
    } else {
        for f in &report.functions {
            show(f);
        }
        println!(
            "Functions with rules: {}    Without rules: {}    Inputs checked: {probes}    Violations: {findings}",
            report.functions.len(),
            report.unannotated
        );
    }
    match status {
        "no_rules" => {
            Err("audit.no_rules Declare a function contract or an examples where rule.".into())
        }
        "incomplete" => Err("audit.incomplete Some rules could not be checked.".into()),
        "counterexample" => Ok(false),
        _ => Ok(true),
    }
}
