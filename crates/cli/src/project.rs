//! Project files arrive through explicit CLI paths or one bounded stdin frame.
//! The editor path never consults the filesystem, even for a missing import.
use super::{
    answer::quoted,
    diagnose::join,
    examples::{failure, mismatch},
    ide, manifest, script, start, USAGE,
};
use qwain_core::{
    script::{project::Snapshot, MAX_MODULE_FILES},
    MAX_SOURCE,
};
use std::io::{self, Read};
mod session;
pub(super) use session::test_summary;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn unit_json(
    path: &str,
    script: &qwain_core::script::Script,
    functions: &[qwain_core::script::project::FunctionInfo<'_>],
) -> String {
    let imports = join(script.imported_symbols(), |(name, module)| {
        format!(r#"{{"name":{},"module":{}}}"#, quoted(name), quoted(module))
    });
    format!(
        r#"{{"path":{},"module":{},"imports":[{imports}],{}}}"#,
        quoted(path),
        quoted(script.module_name()),
        ide::inspect(script, functions, true)
    )
}

fn report(project: &Snapshot, options: &[String], json: bool) -> Result<bool> {
    let (target, default) = match options {
        [] => (None, None),
        [flag] if flag == "--test" => return tests(project, json, true),
        [flag, id] if flag == "--impact" => (Some(id), None),
        [flag, id, opt, param] if flag == "--impact" && opt == "--default" => {
            (Some(id), Some(param.as_str()))
        }
        _ => return Err(USAGE.into()),
    };
    let index = project.index();
    let impact = target.map(|id| index.impact(id, default)).transpose()?;
    if json {
        let files = join(&index.files, |u| unit_json(u.path, u.script, &u.functions));
        let effects = if let Some(rows) = impact {
            let entries = join(rows, |r| {
                format!(
                    r#"{{"path":{},"line":{},"chain":[{}],"examples":[{}]}}"#,
                    quoted(r.path),
                    r.line,
                    join(r.chain, quoted),
                    join(r.examples, usize::to_string)
                )
            });
            format!(
                r#","default":{},"impact":[{entries}]"#,
                default.map(quoted).unwrap_or_else(|| "null".into())
            )
        } else {
            String::new()
        };
        println!(
            r#"{{"schema":"qwain.project.v1","entry":{},"complete":{},"files":[{files}]{effects}}}"#,
            quoted(project.entry()),
            index.complete()
        );
    } else if let Some(rows) = impact {
        if let Some(p) = default {
            println!("Default parameter: {p}");
        }
        for row in rows {
            let count = row.examples.len();
            let noun = if count == 1 { "example" } else { "examples" };
            println!(
                "{}:{}  {}  ({count} {noun})",
                row.path,
                row.line,
                row.chain.join(" -> ")
            );
        }
    } else {
        for u in &index.files {
            println!("{}", u.path);
            for (name, module) in u.script.imported_symbols() {
                println!("  import {module}.{name}");
            }
            for f in &u.functions {
                println!("  {}  (line {})", f.id, f.declaration.line);
                if let Err(message) = &f.slots {
                    println!("    unavailable: {message}");
                }
                for (id, omitted) in &f.calls {
                    let defaults = omitted
                        .iter()
                        .map(|name| format!("  default {name}"))
                        .collect::<String>();
                    println!("    -> {id}{defaults}");
                }
            }
        }
        if !index.complete() {
            println!("Incomplete call graph. Impact queries require all functions to type check.");
        }
    }
    Ok(true)
}

fn tests(project: &Snapshot, json: bool, typed: bool) -> Result<bool> {
    let mut total = 0;
    let mut passed = 0;
    let mut files = Vec::new();
    for (path, script) in project.files() {
        let rows = (if typed {
            script.test_typed_all()
        } else {
            script.test()
        })
        .map_err(|e| format!("{path}:{e}"))?;
        let count = rows.iter().filter(|r| r.passed()).count();
        passed += count;
        total += rows.len();
        if json {
            files.push(format!(
                r#"{{"path":{},"passed":[{}],"failures":[{}]}}"#,
                quoted(path),
                join(rows.iter().filter(|r| r.passed()), |r| r.line.to_string()),
                join(rows.iter().filter(|r| !r.passed()), failure)
            ));
        } else {
            for r in rows.iter().filter(|r| !r.passed()) {
                mismatch(path, r);
            }
            println!("{path}  {count}/{}", rows.len());
        }
    }
    if total == 0 {
        return Err("example.none".into());
    }
    if json {
        println!(
            r#"{{"schema":"qwain.project.tests.v1","entry":{},"passed":{passed},"total":{total},"files":[{}]}}"#,
            quoted(project.entry()),
            files.join(",")
        );
    } else {
        println!("{passed}/{total} examples passed");
    }
    Ok(passed == total)
}

fn result(res: Result<bool>, json: bool) -> Result<bool> {
    if let Err(e) = &res {
        if json {
            println!(
                r#"{{"schema":"qwain.project.v1","error":{}{}}}"#,
                quoted(&e.to_string()),
                ide::example_context(e.as_ref())
            );
        }
    }
    res
}

pub(super) fn parse(sources: &script::Sources) -> Result<Snapshot> {
    let files: Vec<_> = sources
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    Ok(Snapshot::parse(files[0].0, &files)?)
}

pub(super) fn check(root: &std::path::Path, cmd: &str, args: &[String]) -> Result<bool> {
    let (args, json) = match args {
        [rest @ .., flag] if cmd == "test" && flag == "--json" => (rest, true),
        _ => (args, false),
    };
    result(
        (|| {
            let (name, rest) = manifest::select(args)?;
            let project = parse(&manifest::Project::open(root)?.sources(name)?)?;
            match (cmd, rest) {
                ("check", []) => {
                    let count: usize = project.files().map(|(_, s)| s.function_count()).sum();
                    println!(
                        "checked: {count} functions in {} files",
                        project.files().count()
                    );
                    Ok(true)
                }
                ("test", []) => tests(&project, json, false),
                ("test", [flag]) if flag == "--typed" => tests(&project, json, true),
                _ => Err(USAGE.into()),
            }
        })(),
        json,
    )
}

fn agent(args: &[String]) -> Result<bool> {
    let dir = match args {
        [flag] if flag == "--agent" => ".",
        [dir, flag] if flag == "--agent" && !dir.starts_with('-') => dir,
        _ => return Err("agent.scope".into()),
    };
    manifest::Project::open(manifest::root(dir).ok_or("agent.scope")?)?.agent()
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let (args, json) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    // Never fall back to a normal index or disclose details of other modules.
    if args.iter().any(|a| a == "--agent") {
        return agent(args).map_err(|_| {
            println!(r#"{{"schema":"qwain.agent.v1","error":"agent.scope"}}"#);
            "agent.scope".into()
        });
    }
    result(
        (|| {
            let (file, rest) = match args {
                [file, rest @ ..] if !file.starts_with('-') => (file.as_str(), rest),
                _ => (start::entry()?, args),
            };
            if let Some(root) = manifest::root(file) {
                let (name, options) = manifest::select(rest)?;
                if options == ["--test", "--session"] {
                    return session::interactive(root, name, json);
                }
                let project = manifest::Project::open(root)?;
                if rest == ["--list"] {
                    return project.list(json);
                }
                if options == ["--sources"] {
                    return project.workspace(name);
                }
                if options
                    .iter()
                    .any(|s| matches!(s.as_str(), "--module" | "--module-root"))
                {
                    return Err("manifest.closed_modules".into());
                }
                return report(&parse(&project.sources(name)?)?, options, json);
            }
            let (sources, options) = script::sources(file, rest)?;
            report(&parse(&sources)?, options, json)
        })(),
        json,
    )
}

pub(super) fn snapshot(mut input: &str, prior: Option<&Snapshot>) -> Result<Snapshot> {
    let mut files = Vec::new();
    while !input.is_empty() {
        if files.len() >= MAX_MODULE_FILES {
            return Err("limit.modules".into());
        }
        let (header, rest) = input.split_once('\n').ok_or("project.frame")?;
        let (path, size) = header.split_once(' ').ok_or("project.frame")?;
        if path.len() > 262
            || size.is_empty()
            || size.len() > 5
            || !size.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("project.frame".into());
        }
        let n = size.parse::<usize>()?;
        if n > MAX_SOURCE {
            return Err("limit.source".into());
        }
        let (source, tail) = rest.split_at_checked(n).ok_or("project.frame")?;
        files.push((path, source));
        input = tail;
    }
    let &(entry, _) = files.first().ok_or("project.frame")?;
    Ok(Snapshot::refresh(prior, entry, &files)?)
}

pub(super) fn ide(args: &[String]) -> Result<bool> {
    if args.first().is_some_and(|s| s == "session") {
        return session::serve(&args[1..]);
    }
    result(
        (|| {
            if let [cmd, path, line] = args {
                if cmd == "narrow" {
                    println!("{}", super::behavior::narrow(Some(path), line.parse()?)?);
                    return Ok(true);
                }
                if matches!(cmd.as_str(), "distinguish" | "confirm") {
                    println!(
                        "{}",
                        super::behavior::project_ide(path, line.parse()?, cmd == "confirm")?
                    );
                    return Ok(true);
                }
            }
            if let [cmd, rest @ ..] = args {
                if cmd == "repair" {
                    println!("{}", super::repair::ide(rest, true)?);
                    return Ok(true);
                }
            }
            let mut input = String::new();
            let op = args.first().map_or("", String::as_str);
            let limit = (MAX_SOURCE + 270) * MAX_MODULE_FILES + ide::query_bytes(op);
            io::stdin()
                .take(limit as u64 + 1)
                .read_to_string(&mut input)?;
            if input.len() > limit {
                return Err("limit.project".into());
            }
            let (query, data) = ide::split_query(&input, op)?;
            let project = snapshot(data, None)?;
            if let [cmd, path] = args {
                if cmd == "answer-gap" {
                    let reply = super::gaps::ide_answer(
                        query,
                        |name, input| project.ask_example(path, name, input),
                        &mut None,
                    )?;
                    println!("{reply}");
                    return Ok(true);
                }
            }
            if args == ["verify"] {
                tests(&project, true, true)?;
                return Ok(true);
            }
            let (mode, path, line) = match args {
                [] => return report(&project, args, true),
                [flag, ..] if flag == "--impact" => return report(&project, args, true),
                [cmd, path]
                    if matches!(cmd.as_str(), "test" | "call" | "views" | "compare" | "gaps") =>
                {
                    (cmd, path, None)
                }
                [cmd, path, n] if matches!(cmd.as_str(), "test" | "why") => {
                    (cmd, path, Some(n.parse()?))
                }
                _ => return Err(USAGE.into()),
            };
            println!("{}", ide::execute(project.file(path)?, mode, line, query)?);
            Ok(true)
        })(),
        true,
    )
}
