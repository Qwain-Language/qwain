use super::{join, quoted, read_source, Result, Script, USAGE};
use crate::targets::save_snapshot;

pub(super) fn run(file: &str, args: &[String], machine: bool) -> Result<bool> {
    let probe = args.first().is_some_and(|s| s == "--probe");
    let out = match &args[usize::from(probe)..] {
        [] => None,
        [flag, dir] if flag == "--out" && !dir.is_empty() && !dir.starts_with('-') => Some(dir),
        _ => return Err(USAGE.into()),
    };
    let source = read_source(file)?;
    let program = Script::parse(&source)?;
    let map = program.expression_targets()?;
    let result = map.rank_examples(probe)?;
    if let Some(dir) = out {
        save_snapshot(file, &source, &map, dir)?;
    }
    let status = match (result.total, result.failures) {
        (0, _) => "empty",
        (_, 0) => "passed",
        _ => "failed",
    };
    if machine {
        let sites = join(&result.sites, |s| {
            format!(
                concat!(
                    r#"{{"function":{},"line":{},"target":{},"rank":[{},{}],"#,
                    r#""failing":{},"passing":{},"tried":{},"witness":{}}}"#
                ),
                quoted(&s.function),
                s.line,
                s.target.as_deref().map_or_else(|| "null".into(), quoted),
                s.first,
                s.last,
                s.failing,
                s.passing,
                s.tried,
                s.witness.as_deref().map_or_else(|| "null".into(), quoted)
            )
        });
        println!(
            r#"{{"schema":"qwain.why.rank.v1","status":"{status}","total":{},"failures":{},"probe":{probe},"probes":{},"limited":{},"sites":[{sites}]}}"#,
            result.total, result.failures, result.probes, result.limited
        );
    } else {
        println!("{}/{} examples failed", result.failures, result.total);
        for s in &result.sites {
            let span = if s.first == s.last {
                s.first.to_string()
            } else {
                format!("{}-{}", s.first, s.last)
            };
            let id = s.target.as_deref().unwrap_or("read only");
            let hint = s.witness.as_deref().map_or_else(String::new, |value| {
                format!("  {} passes all examples", super::short(value))
            });
            println!(
                "  {span}  {}:{}  {id}  failing {}  passing {}{hint}",
                s.function, s.line, s.failing, s.passing
            );
        }
        if result.failures > 0 && result.sites.is_empty() {
            println!("  No local expression found on the failing paths.");
        }
        if probe {
            println!("{} trial edits checked. Source unchanged.", result.probes);
            if result.limited {
                println!("Probe budget reached.");
            }
        }
    }
    Ok(result.failures == 0)
}
