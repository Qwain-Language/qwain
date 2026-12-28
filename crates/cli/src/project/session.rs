//! One local project per process. The host chooses analysis or execution at
//! startup. A source frame cannot switch modes, name disk files or grant I/O.
use super::{
    failure, io, join, manifest, quoted, snapshot, unit_json, Read, Result, Snapshot,
    MAX_MODULE_FILES, MAX_SOURCE,
};
use qwain_core::script::project::{FileTests, TestSession};
use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

#[derive(Default)]
struct IndexCache {
    units: BTreeMap<String, Unit>,
}

struct Unit {
    complete: bool,
    bytes: usize,
    // Delta sessions discard the JSON after sending it, retaining its size
    // and typing status for the next assembled project.
    body: Option<String>,
}

impl IndexCache {
    fn index(
        &mut self,
        current: &Snapshot,
        prior: Option<&Snapshot>,
        delta: bool,
    ) -> Result<String> {
        let mut complete = true;
        let mut next = Vec::new();
        let mut reused = vec![];
        let mut bytes = 0;
        for (path, script) in current.files() {
            let item = match self.units.remove(path) {
                Some(unit) if prior.is_some_and(|p| current.shares(p, path)) => {
                    reused.push(quoted(path));
                    unit
                }
                _ => {
                    let info = script.function_info();
                    let body = unit_json(path, script, &info);
                    Unit {
                        complete: info.iter().all(|f| f.slots.is_ok()),
                        bytes: body.len(),
                        body: Some(body),
                    }
                }
            };
            bytes += item.bytes + usize::from(!next.is_empty());
            if bytes > MAX_REPLY {
                return Err("limit.project_output".into());
            }
            complete &= item.complete;
            next.push((path, item));
        }
        let schema = if delta {
            "qwain.project.delta.v1"
        } else {
            "qwain.project.v1"
        };
        let mut reply = format!(
            r#"{{"schema":"{schema}","entry":{},"complete":{complete},"files":["#,
            quoted(current.entry())
        );
        let tail = format!(r#"],"reused":[{}]}}"#, reused.join(","));
        // Bound the whole index, including omitted modules, before publishing a delta.
        if reply.len() + bytes + tail.len() > MAX_REPLY {
            return Err("limit.project_output".into());
        }
        self.units.clear();
        let mut separator = "";
        for (path, mut item) in next {
            if let Some(body) = &item.body {
                reply.push_str(separator);
                reply.push_str(body);
                separator = ",";
                if delta {
                    item.body = None;
                }
            }
            self.units.insert(path.to_owned(), item);
        }
        reply.push_str(&tail);
        Ok(reply)
    }
}

fn check(tests: &mut TestSession, current: &Snapshot, json: bool) -> Result<(bool, String)> {
    let report = tests.check(current)?;
    if report
        .iter()
        .all(|r| r.passed.is_empty() && r.failures.is_empty())
    {
        return Err("example.none".into());
    }
    if !json {
        for r in &report {
            for fail in &r.failures {
                super::mismatch(&r.path, fail);
            }
        }
    }
    Ok(test_summary(&report, current.entry(), json))
}

pub(crate) fn test_summary(report: &[FileTests], entry: &str, json: bool) -> (bool, String) {
    let passed: usize = report.iter().map(|r| r.passed.len()).sum();
    let reused: usize = report.iter().map(|r| r.reused.len()).sum();
    let total = passed + report.iter().map(|r| r.failures.len()).sum::<usize>();
    let executed = total - reused;
    let summary = if json {
        let numbers = |v: &[usize]| join(v, usize::to_string);
        let files = join(report, |r| {
            format!(
                r#"{{"path":{},"passed":[{}],"failures":[{}],"executed":[{}],"reused":[{}],"checked":[{}]}}"#,
                quoted(&r.path),
                numbers(&r.passed),
                join(&r.failures, failure),
                numbers(&r.executed),
                numbers(&r.reused),
                join(&r.checked, |name| quoted(name))
            )
        });
        format!(
            r#"{{"schema":"qwain.project.tests.v1","entry":{},"passed":{passed},"total":{total},"files":[{files}],"executed":{executed},"reused":{reused}}}"#,
            quoted(entry)
        )
    } else {
        format!("{passed}/{total} examples passed ({executed} executed, {reused} reused)")
    };
    (total > 0 && passed == total, summary)
}

fn error(e: &dyn std::fmt::Display) -> String {
    format!(
        r#"{{"schema":"qwain.project.v1","error":{}}}"#,
        quoted(&e.to_string())
    )
}

// Reload the manifest on every explicit request. No watcher runs tests on save.
pub(super) fn interactive(root: &Path, name: Option<&str>, json: bool) -> Result<bool> {
    let mut previous = None;
    let mut tests = TestSession::default();
    let mut input = io::stdin().lock();
    loop {
        let attempt = (|| -> Result<_> {
            let sources = manifest::Project::open(root)?.sources(name)?;
            let files: Vec<_> = sources
                .iter()
                .map(|(p, s)| (p.as_str(), s.as_str()))
                .collect();
            let current = Snapshot::refresh(previous.as_ref(), files[0].0, &files)?;
            let verdict = check(&mut tests, &current, json)?;
            previous = Some(current);
            Ok(verdict)
        })();
        let (passed, output) = match attempt {
            Ok(x) => x,
            Err(e) if input.is_terminal() && !json => {
                eprintln!("{e}");
                previous = None;
                tests = TestSession::default();
                (false, "Check failed.".into())
            }
            Err(e) => return Err(e),
        };
        println!("{output}");
        io::stdout().flush()?;
        if input.is_terminal() && !json {
            eprintln!("Enter to check again, q to quit.");
        }
        let mut command = String::new();
        let n = input.by_ref().take(8).read_line(&mut command)?;
        let command = command.strip_prefix('\u{feff}').unwrap_or(&command);
        if n == 0 || command.trim() == "q" {
            return Ok(passed);
        }
        if !matches!(command, "\n" | "\r\n") {
            return Err("project.command".into());
        }
    }
}

const MAX_REPLY: usize = 4 * 1024 * 1024;
const MAX_INPUT: usize = (MAX_SOURCE + 270) * MAX_MODULE_FILES;

pub(super) fn serve(options: &[String]) -> Result<bool> {
    let test = options == ["--test"];
    let delta = options == ["--delta"];
    if !options.is_empty() && !test && !delta {
        return Err(super::USAGE.into());
    }
    let mut cache = IndexCache::default();
    let mut tests = TestSession::default();
    let mut prior = None;
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    loop {
        let mut header = String::new();
        if input.by_ref().take(12).read_line(&mut header)? == 0 {
            return Ok(true);
        }
        let n = header
            .strip_suffix('\n')
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0 && n <= MAX_INPUT)
            .ok_or("project.length")?;
        let mut data = vec![0u8; n];
        input.read_exact(&mut data)?;
        let result = (|| -> Result<_> {
            let current = snapshot(std::str::from_utf8(&data)?, prior.as_ref())?;
            let reply = if test {
                check(&mut tests, &current, true)?.1
            } else {
                cache.index(&current, prior.as_ref(), delta)?
            };
            if reply.len() > MAX_REPLY {
                return Err("limit.project_output".into());
            }
            prior = Some(current);
            Ok(reply)
        })();
        let reply = result.unwrap_or_else(|e| {
            prior = None;
            cache = IndexCache::default();
            tests = TestSession::default();
            error(&e)
        });
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
}
