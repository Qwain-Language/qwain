//! Review one package against a verified project snapshot. A preview never
//! writes over the lock or the installed tree, even if every example passes.
use super::{join, manifest, output, probe, quoted, Lock, Package, Project, Result, USAGE};
use crate::{examples, project, why};
use qwain_core::script::project::{CheckedPair, FileTests, Snapshot};
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

const MAX_REPORT: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Impact {
    lines: Vec<String>,
    incomplete: Vec<String>,
}

fn impact(before: &Snapshot, after: &Snapshot, json: bool) -> Result<Impact> {
    let mut result = Impact::default();
    let Some(roots) = after.changes_since(before) else {
        result.incomplete.push("project.structure_changed".into());
        return Ok(result);
    };
    let index = after.index();
    if !index.complete() || !before.index().complete() {
        result.incomplete.push("project.incomplete".into());
        return Ok(result);
    }
    let mut remaining = MAX_REPORT;
    for root in roots {
        let default = root.default.as_deref();
        let mut rows = index.impact(&root.id, default)?;
        let mut covered = BTreeSet::new();
        if !json {
            // Show complete paths first. Each shorter suffix already occurs
            // in a longer path. Keep the example locations along the way.
            rows.reverse();
            covered.extend(rows.iter().filter_map(|row| row.chain.get(1).copied()));
        }
        for row in rows {
            let line = if json {
                format!(
                    r#"{{"path":{},"line":{},"chain":[{}],"default":{},"examples":[{}]}}"#,
                    quoted(row.path),
                    row.line,
                    join(row.chain, quoted),
                    default.map(quoted).unwrap_or_else(|| "null".into()),
                    join(row.examples, usize::to_string)
                )
            } else {
                let param = default
                    .map(|p| format!(" (default {p})"))
                    .unwrap_or_default();
                let cases = if row.examples.is_empty() {
                    String::new()
                } else {
                    format!("  examples at {}", join(row.examples, usize::to_string))
                };
                let id = row.chain[0];
                if covered.contains(id) {
                    if row.examples.is_empty() {
                        continue;
                    }
                    format!("  {}:{}  {id}{cases}", row.path, row.line)
                } else {
                    format!(
                        "  {}:{}  {}{param}{cases}",
                        row.path,
                        row.line,
                        row.chain.join(" -> ")
                    )
                }
            };
            let Some(left) = remaining.checked_sub(line.len() + 1) else {
                result.incomplete.push("limit.project_output".into());
                return Ok(result);
            };
            remaining = left;
            result.lines.push(line);
        }
    }
    Ok(result)
}

fn examples_label(report: &[FileTests], entry: &str, json: bool) -> (bool, String) {
    let (ok, mut text) = project::test_summary(report, entry, json);
    if !json {
        for file in report {
            for fail in &file.failures {
                let args = join(&fail.inputs, why::display);
                write!(
                    text,
                    "\n  {}:{}  {}({args})  {}",
                    file.path,
                    fail.line,
                    fail.function,
                    examples::differences(fail).join(", ")
                )
                .unwrap();
            }
        }
    }
    (ok, text)
}

fn tests(
    pair: &CheckedPair<'_>,
    entry: &str,
    json: bool,
    probing: bool,
    result: &mut Impact,
) -> (bool, String) {
    let mut passed = true;
    let mut sides = Vec::new();
    for (label, report) in ["before", "after"].into_iter().zip(pair.reports()) {
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                result.incomplete.push(format!("{label}: {error}"));
                passed = false;
                sides.push(if json {
                    format!(r#""{label}":null"#)
                } else {
                    format!("{label}  not checked")
                });
                continue;
            }
        };
        let empty = report
            .iter()
            .all(|r| r.executed.is_empty() && r.reused.is_empty());
        if empty && !probing {
            result.incomplete.push(format!("{label}: example.none"));
        }
        let (ok, summary) = examples_label(report, entry, json);
        passed &= ok || (probing && empty);
        sides.push(if json {
            format!(r#""{label}":{summary}"#)
        } else {
            format!("{label}  {summary}")
        });
    }
    (
        passed,
        if json {
            format!("{{{}}}", sides.join(","))
        } else {
            sides.join("\n")
        },
    )
}

pub(super) fn run(
    project: &Project,
    name: &str,
    version: &str,
    dir: &str,
    options: &[String],
    json: bool,
) -> Result<bool> {
    let (entry, options) = manifest::select(options)?;
    let (test, options) = match options {
        [flag, rest @ ..] if flag == "--test" => (true, rest),
        _ => (false, options),
    };
    let (request, options) = probe::parse(options, json)?;
    let out = match options {
        [] => None,
        [flag, dest] if flag == "--out" && !dest.starts_with('-') && !dest.is_empty() => {
            Some(Path::new(dest))
        }
        _ => return Err(USAGE.into()),
    };

    let plan = request.as_ref().is_some_and(probe::Request::plan);
    if plan && (test || out.is_some()) {
        return Err(USAGE.into());
    }
    let original = Lock::read(project)?;
    let old = original.0.get(name).ok_or("deps.unknown_package")?;
    let mut sources = project.locked_sources(entry, &original)?;
    let before = project::parse(&sources).map_err(|e| format!("deps.before {e}"))?;
    let (package, replacements) = Package::snapshot(project, name, version, dir)?;
    if old.version == version && old.hashes != package.hashes {
        return Err(format!("deps.version_conflict {name} {version}").into());
    }
    let mut candidate = original.clone();
    candidate.0.insert(name.into(), package);
    candidate.validate(project)?;
    let review = request
        .map(|r| r.bind(project, name, &original, &candidate, &sources))
        .transpose()?;
    for (path, text) in replacements {
        let (_, slot) = sources
            .iter_mut()
            .find(|(p, _)| p == &path)
            .ok_or("deps.unpinned")?;
        *slot = text;
    }
    let files: Vec<_> = sources
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let after = Snapshot::refresh(Some(&before), before.entry(), &files)
        .map_err(|e| format!("deps.after {e}"))?;

    let mut result = impact(&before, &after, json)?;
    let mut changed = Vec::new();
    let mut unreachable = Vec::new();
    for (file, hash) in &candidate.0[name].hashes {
        let path = format!("vendor/{name}/{file}");
        if after.file(&path).is_err() {
            unreachable.push(path.clone());
        }
        if *hash != old.hashes[file] {
            changed.push(if json {
                format!(
                    r#"{{"path":{},"before":{},"after":{}}}"#,
                    quoted(&path),
                    quoted(&old.hashes[file]),
                    quoted(hash)
                )
            } else {
                path
            });
        }
    }
    let other_entries: Vec<_> = project
        .manifest
        .entries()
        .filter_map(|(name, path)| (path != before.entry()).then_some(name))
        .collect();
    let cases = after.changed_examples(&before);
    if let Some(review) = &review {
        if let Err(reason) = review.validate(&before, &after) {
            result.incomplete.push(reason);
        }
    }
    // A malformed or incomplete review cannot justify running either library.
    let run_examples = if review.is_some() {
        !plan && result.incomplete.is_empty()
    } else {
        test
    };
    let pair = run_examples.then(|| CheckedPair::new(&before, &after));
    let (passed, summary) = if let Some(pair) = &pair {
        tests(pair, before.entry(), json, review.is_some(), &mut result)
    } else {
        (
            true,
            if json {
                "null"
            } else if plan {
                "Static plan. No examples or calls ran."
            } else if review.is_some() {
                "This request stopped before executing any code."
            } else {
                "Examples not run. Use --test with trusted sources."
            }
            .into(),
        )
    };
    let probe = if let Some(review) = &review {
        let mut outcome = review.run(pair.as_ref(), result.incomplete.is_empty(), json)?;
        if let Some(reason) = outcome.incomplete.take() {
            result.incomplete.push(reason);
        }
        Some(outcome)
    } else {
        None
    };
    let complete = result.incomplete.is_empty();
    let ok = complete && passed && probe.as_ref().is_none_or(|p| p.ok);
    let exported = out.is_some() && ok && probe.as_ref().is_none_or(|p| p.choice.is_some());
    let report = if json {
        format!(
            concat!(
                r#"{{"schema":"qwain.deps.preview.v1","ok":{ok},"entry":{entry},"name":{name},"from":{old},"from_source":{prev},"to":{new},"source":{dir},"#,
                r#""changed":[{changed}],"complete":{complete},"incomplete":[{issues}],"unreachable":[{unreachable}],"other_entries":[{others}],"#,
                r#""impact":[{impact}],"changed_examples":[{cases}],"tests":{tests}{probe},"exported":{exported}}}"#
            ),
            ok = ok,
            entry = quoted(before.entry()),
            name = quoted(name),
            old = quoted(&old.version),
            prev = quoted(&old.source),
            new = quoted(version),
            dir = quoted(dir),
            changed = changed.join(","),
            complete = complete,
            issues = join(&result.incomplete, |s| quoted(s)),
            unreachable = join(&unreachable, |s| quoted(s)),
            others = join(&other_entries, |s| quoted(s)),
            impact = result.lines.join(","),
            cases = join(&cases, |s| quoted(s)),
            tests = summary,
            probe = probe.as_ref().map_or("", |p| p.message.as_str()),
            exported = exported
        )
    } else {
        let mut lines = vec![format!(
            "{name} {} -> {version}  ({dir})  entry {}",
            old.version,
            before.entry()
        )];
        for path in changed {
            lines.push(format!("Changed  {path}"));
        }
        if !result.lines.is_empty() {
            lines.push("Callers that may be affected".into());
            lines.extend(result.lines);
        }
        for id in cases {
            lines.push(format!("Examples changed or moved  {id}"));
        }
        for path in unreachable {
            lines.push(format!("Outside this entry's imports  {path}"));
        }
        if !other_entries.is_empty() {
            lines.push(format!(
                "Other entries not checked  {}",
                other_entries.join(", ")
            ));
        }
        for reason in result.incomplete {
            lines.push(format!("Incomplete  {reason}"));
        }
        lines.push(summary);
        if let Some(outcome) = &probe {
            lines.push(outcome.message.clone());
        }
        if let Some(dir) = out {
            lines.push(if exported {
                format!("Review project  {}", dir.display())
            } else {
                "Review project not written.".into()
            });
        }
        lines.join("\n")
    };
    if report.len() > MAX_REPORT {
        return Err("limit.project_output".into());
    }
    if let Some(dir) = out.filter(|_| exported) {
        if let Some(review) = review {
            let choice = probe.and_then(|p| p.choice).ok_or("probe.answer_missing")?;
            review.export(sources, choice, dir)?;
        } else {
            let others = output::other_entries(project, before.entry())?;
            output::export(project, &original, &candidate, &sources, others, dir)?;
        }
    }
    println!("{report}");
    Ok(ok)
}
