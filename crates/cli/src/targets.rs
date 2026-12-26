//! Address one expression in a checked snapshot, with no writes to the original.
use super::{
    answer::quoted,
    diagnose::join,
    question::{read_record, require_current, save},
    read_source, USAGE,
};
use qwain_core::script::{ExpressionTarget, ExpressionTargets, Script};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn target_json(t: &ExpressionTarget) -> String {
    format!(
        concat!(
            r#"{{"id":{},"function":{},"line":{},"offset":{},"expression":{},"expected":{},"#,
            r#""variables":[{}],"examples":[{}]}}"#
        ),
        quoted(&t.id),
        quoted(&t.function),
        t.line,
        t.offset,
        quoted(&t.expression),
        quoted(&t.expected.to_string()),
        join(&t.variables, |s| quoted(s)),
        join(t.examples.iter(), usize::to_string)
    )
}

fn manifest(sites: &ExpressionTargets<'_>) -> String {
    use std::fmt::Write;
    let mut text = String::from("qwain.targets.v1\n");
    for t in sites.items() {
        writeln!(text, "{} {} {}", t.id, t.offset, t.expression.len()).unwrap();
    }
    text
}

pub(super) fn save_snapshot(
    file: &str,
    source: &str,
    sites: &ExpressionTargets<'_>,
    dir: &str,
) -> Result<()> {
    require_current(file, source)?;
    save(
        Path::new(dir),
        vec![
            ("source.qw".into(), source),
            ("sites.txt".into(), &manifest(sites)),
        ],
    )?;
    Ok(())
}

pub(super) fn run(cmd: &str, file: &str, args: &[String]) -> Result<bool> {
    let json = args.iter().any(|a| a == "--json");
    let schema = if cmd == "targets" {
        "qwain.targets.v1"
    } else {
        "qwain.replacement.v1"
    };
    let result = process(cmd, file, args, json, schema);
    if let Err(e) = &result {
        if json {
            println!(
                r#"{{"schema":"{schema}","error":{}}}"#,
                quoted(&e.to_string())
            );
        }
    }
    result
}

fn process(cmd: &str, file: &str, args: &[String], json: bool, schema: &str) -> Result<bool> {
    let mut args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(i) = args.iter().position(|a| *a == "--json") {
        args.remove(i);
    }
    let source = read_source(file)?;
    if let ("replace", [_, _, "--snapshot", dir, "--out", _]) = (cmd, args.as_slice()) {
        let dir = Path::new(dir);
        if !dir.symlink_metadata()?.is_dir() || read_record(&dir.join("source.qw"))? != source {
            return Err("edit.stale_revision".into());
        }
    }
    let program = Script::parse(&source)?;
    let sites = program.expression_targets()?;
    match (cmd, args.as_slice()) {
        ("targets", [] | ["--out", _]) => {
            if let ["--out", dir] = args.as_slice() {
                save_snapshot(file, &source, &sites, dir)?;
            }
            if json {
                let targets = join(sites.items(), target_json);
                let skipped = join(sites.unsupported(), |(name, error)| {
                    format!(
                        r#"{{"function":{},"error":{}}}"#,
                        quoted(name),
                        quoted(error)
                    )
                });
                println!(
                    r#"{{"schema":"{schema}","targets":[{targets}],"unsupported":[{skipped}]}}"#
                );
            } else {
                for t in sites.items() {
                    println!(
                        "{}  {}:{}  {}  -> {}",
                        t.id, t.function, t.line, t.expression, t.expected
                    );
                }
                for (name, error) in sites.unsupported() {
                    eprintln!("skipped {name}  {error}");
                }
            }
        }
        ("replace", [id, expression, "--snapshot", dir, "--out", out]) => {
            let dir = Path::new(dir);
            if read_record(&dir.join("sites.txt"))? != manifest(&sites) {
                return Err("edit.stale_revision".into());
            }
            let t = sites
                .items()
                .iter()
                .find(|t| t.id == *id)
                .ok_or("edit.unknown_target")?;
            let candidate = sites.replace(id, expression)?;
            let record = format!(
                concat!(
                    r#"{{"schema":"{}","id":{},"function":{},"line":{},"candidate":"candidate.qw"}}"#,
                    "\n"
                ),
                schema,
                quoted(id),
                quoted(&t.function),
                t.line
            );
            require_current(file, &source)?;
            save(
                Path::new(out),
                vec![
                    ("candidate.qw".into(), &candidate),
                    ("replacement.json".into(), &record),
                ],
            )?;
            if json {
                print!("{record}");
            } else {
                println!("{}  {}:{}  saved {out}", t.id, t.function, t.line);
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(true)
}
