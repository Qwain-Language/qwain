use super::{answer::quoted, read_source};
use qwain_core::script::{compare_contracts, Compatibility};

const SCHEMA: &str = "qwain.contracts.v1";

fn optional(value: Option<&str>) -> String {
    value.map_or_else(|| "null".into(), quoted)
}

pub(super) fn run(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    let [file, from, to, rest @ ..] = args else {
        return Err("contracts.options".into());
    };
    let json = rest == ["--json"];
    if !rest.is_empty() && !json {
        return Err("contracts.options".into());
    }
    let report = read_source(file)
        .map_err(|e| e.to_string())
        .and_then(|source| compare_contracts(&source, from, to));
    let r = match report {
        Ok(r) => r,
        Err(e) => {
            if json {
                println!(r#"{{"schema":"{SCHEMA}","error":{}}}"#, quoted(&e));
            }
            return Err(format!("{file}:{e}").into());
        }
    };
    if json {
        println!(
            r#"{{"schema":"{SCHEMA}","status":"{:?}","producer":{},"producer_line":{},"output":{},"consumer":{},"consumer_line":{},"input":{},"accepted":{},"rejected":{},"reason":{}}}"#,
            r.status,
            quoted(from),
            r.producer_line,
            quoted(&r.output),
            quoted(to),
            r.consumer_line,
            quoted(&r.input),
            optional(r.accepted.as_deref()),
            optional(r.rejected.as_deref()),
            optional(r.reason)
        );
    } else {
        println!("{:?}  {from} -> {to}", r.status);
        println!("  L{}  {from} returns {}", r.producer_line, r.output);
        println!("  L{}  {to} requires {}", r.consumer_line, r.input);
        if let Some(value) = r.accepted {
            println!("  Accepted by both contracts    {value}");
        }
        if let Some(value) = r.rejected {
            println!("  Rejected by {to}    {value}");
        }
        if let Some(reason) = r.reason {
            println!("  {reason}");
        }
    }
    Ok(r.status == Compatibility::Guaranteed)
}
