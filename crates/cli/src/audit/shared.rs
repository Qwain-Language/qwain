//! Read-only contract checks over two scripts, also used after a blind pair.
use super::{call, join, json, quoted, read_source, Result, Script};
use qwain_core::script::{ContractWitness, RejectedResult, SharedAudit};

const SCHEMA: &str = "qwain.shared.v1";

pub(super) fn rejection_json(r: &RejectedResult) -> String {
    let expected = r.expected.map_or_else(|| "null".into(), |v| v.to_string());
    format!(
        r#""clause":{},"actual":{},"expected":{expected}"#,
        r.clause, r.actual
    )
}

pub(super) fn rejection(r: &RejectedResult) -> String {
    let suffix = r
        .expected
        .map_or_else(String::new, |v| format!(", expected {v}"));
    format!("Contract {} rejected {}{suffix}", r.clause, r.actual)
}

fn report_fields(report: &SharedAudit, name: &str) -> String {
    let observed = |w: &Option<ContractWitness>| match w {
        None => "null".into(),
        Some(w) => format!(
            r#"{{"call":{},"inputs":[{}],{}}}"#,
            quoted(&call(name, &w.args)),
            join(&w.args, json),
            rejection_json(&w.rejected)
        ),
    };
    format!(
        r#""status":"{}","probes":{},"exhaustive":{},"left":{},"right":{},"matching_rejection":{}"#,
        report.status(),
        report.probes,
        report.exhaustive,
        observed(&report.left),
        observed(&report.right),
        observed(&report.matching_rejection)
    )
}

pub(crate) fn report_json(report: &SharedAudit, name: &str) -> String {
    format!("{{{}}}", report_fields(report, name))
}

pub(crate) fn show(report: &SharedAudit, name: &str, labels: [&str; 2]) {
    if report.shared {
        let w = report.left.as_ref().expect("shared witness");
        println!(
            "Both versions computed {} for {}.",
            w.rejected.actual,
            call(name, &w.args)
        );
        println!("  {}", rejection(&w.rejected));
    } else {
        for (label, w) in labels.into_iter().zip([&report.left, &report.right]) {
            if let Some(w) = w {
                println!(
                    "{label}  {}  {}",
                    call(name, &w.args),
                    rejection(&w.rejected)
                );
            }
        }
        if let Some(w) = &report.matching_rejection {
            println!(
                "Both rejected {} for {} at clause {}. Rule equivalence is unconfirmed.",
                w.rejected.actual,
                call(name, &w.args),
                w.rejected.clause
            );
        }
        if report.left.is_none() && report.right.is_none() {
            println!("No contract violation found.");
        }
    }
    let scope = if report.exhaustive {
        "all inputs"
    } else {
        "partial search"
    };
    println!("Contract checks on {} inputs ({scope}).", report.probes);
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let as_json = args.last().is_some_and(|s| s == "--json");
    let search = || -> Result<SharedAudit> {
        let [left, _, right, name] = &args[..args.len() - usize::from(as_json)] else {
            return Err(
                "audit.shared_options Use audit LEFT --shared RIGHT FUNCTION [--json].".into(),
            );
        };
        if [left, right, name].iter().any(|s| s.starts_with('-')) {
            return Err("audit.shared_options".into());
        }
        let parse = |path: &str| -> Result<Script> {
            Ok(Script::parse(&read_source(path)?).map_err(|e| format!("{path}:{e}"))?)
        };
        Ok(parse(left)?.audit_shared(&parse(right)?, name)?)
    };
    let report = search().inspect_err(|err| {
        if as_json {
            println!(
                r#"{{"schema":"{SCHEMA}","status":"error","error":{}}}"#,
                quoted(&err.to_string())
            );
        }
    })?;
    let name = &args[3];
    if as_json {
        println!(
            r#"{{"schema":"{SCHEMA}","function":{},{}}}"#,
            quoted(name),
            report_fields(&report, name)
        );
    } else {
        show(&report, name, ["Left", "Right"]);
    }
    Ok(report.left.is_none() && report.right.is_none())
}
