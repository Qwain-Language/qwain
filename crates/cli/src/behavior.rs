//! Two-snapshot questions about a result or one changed field.
use super::{
    answer::quoted,
    diagnose::join,
    examples::json,
    question::{read_record, require_current, save},
    read_source, USAGE,
};
use qwain_core::{
    script::{
        BehaviorDecision, BehaviorQuestion, BehaviorSide, RepairMode, Script, MAX_MODULE_FILES,
    },
    MAX_SOURCE,
};
use std::{
    io::{self, Read},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn question_json(q: &BehaviorQuestion) -> String {
    format!(
        concat!(
            r#"{{"schema":"qwain.behavior-question.v1","scope":"example","function":{},"args":[{}],"#,
            r#""receiver":{},"field":{},"example":{}}}"#,
            "\n"
        ),
        quoted(q.function()),
        join(q.args(), json),
        q.receiver().map_or_else(|| "null".into(), json),
        q.field().map_or_else(|| "null".into(), quoted),
        quoted(q.example())
    )
}

// UTF-8 byte lengths keep CRLF, embedded newlines and a missing final
// newline unambiguous. Neither source nor the answer goes into argv.
pub(super) fn ide(confirm: bool) -> Result<String> {
    let mut input = String::new();
    let limit = 3 * MAX_SOURCE + 4096 + 64;
    io::stdin()
        .take(limit as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > limit {
        return Err("limit.source".into());
    }
    let invalid = "behavior.invalid_frame";
    let (name, rest) = input.split_once('\n').ok_or(invalid)?;
    let (lengths, rest) = rest.split_once('\n').ok_or(invalid)?;
    let (first, second) = lengths.split_once(' ').ok_or(invalid)?;
    let size = |s: &str| {
        s.parse::<usize>()
            .ok()
            .filter(|n| (1..=MAX_SOURCE).contains(n))
            .ok_or(invalid)
    };
    if name.is_empty() || name.len() > 4096 || name.contains(['\r', '\0']) {
        return Err(invalid.into());
    }
    let (answer, pair) = if confirm {
        let (answer, tail) = rest.split_once('\n').ok_or(invalid)?;
        (
            Some(
                answer
                    .parse::<i64>()
                    .map_err(|_| "behavior.expected_integer")?,
            ),
            tail,
        )
    } else {
        (None, rest)
    };
    let (a, rest) = pair.split_at_checked(size(first)?).ok_or(invalid)?;
    let (b, shown) = rest.split_at_checked(size(second)?).ok_or(invalid)?;
    if shown.len() > MAX_SOURCE || shown.is_empty() == confirm {
        return Err(invalid.into());
    }
    let (left, right) = (Script::parse(a)?, Script::parse(b)?);
    let question = left.distinguish(&right, name)?;
    let Some(answer) = answer else {
        return Ok(question_json(&question).trim_end().to_owned());
    };
    if shown != question.example() {
        return Err("question.stale_revision".into());
    }
    let decision = left.confirm(&right, &question, answer)?;
    decision_json(decision, None)
}

fn decision_json(decision: BehaviorDecision, project_total: Option<usize>) -> Result<String> {
    let (selected, source, total) = match decision.candidate {
        None => ("null", "null".to_owned(), 0),
        Some((side, source)) => {
            let total = if let Some(total) = project_total {
                total
            } else {
                let rows = Script::parse(&source)?.test_typed_all()?;
                if rows.iter().any(|r| !r.passed()) {
                    return Err("question.survivors_changed".into());
                }
                rows.len()
            };
            let selected = match side {
                BehaviorSide::Left => r#""left""#,
                BehaviorSide::Right => r#""right""#,
            };
            (selected, quoted(&source), total)
        }
    };
    Ok(format!(
        r#"{{"schema":"qwain.ide.decision.v1","example":{},"selected":{selected},"source":{source},"total":{total}}}"#,
        quoted(&decision.example)
    ))
}

// One local snapshot, two addresses and expressions. Do not accept candidate
// files, module lists or pass counts from a saved review.
pub(super) fn project_ide(path: &str, line: usize, confirm: bool) -> Result<String> {
    let limit = (MAX_SOURCE + 270) * MAX_MODULE_FILES + MAX_SOURCE + 3 * 4096 + 640;
    let mut input = String::new();
    io::stdin()
        .take(limit as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > limit {
        return Err("limit.project".into());
    }
    let invalid = "behavior.invalid_frame";
    let (name, rest) = super::ide::split_query(&input, "call")?;
    let (a, rest) = rest.split_once('\n').ok_or(invalid)?;
    let (b, rest) = rest.split_once('\n').ok_or(invalid)?;
    let (answer, data) = if confirm {
        let (header, tail) = rest.split_once('\n').ok_or(invalid)?;
        let (value, size) = header.split_once(' ').ok_or(invalid)?;
        let value = value
            .parse::<i64>()
            .map_err(|_| "behavior.expected_integer")?;
        let size = size
            .parse::<usize>()
            .ok()
            .filter(|s| (1..=MAX_SOURCE).contains(s))
            .ok_or(invalid)?;
        let (shown, data) = tail.split_at_checked(size).ok_or(invalid)?;
        (Some((value, shown)), data)
    } else {
        (None, rest)
    };
    let proposals = [proposal(a)?, proposal(b)?];
    let base = super::project::snapshot(data, None)?;
    let pair = base.compare_repairs(path, line, name, proposals)?;
    let Some((value, shown)) = answer else {
        return Ok(question_json(pair.question()).trim_end().to_owned());
    };
    if pair.question().example() != shown {
        return Err("question.stale_revision".into());
    }
    let (decision, total) = pair.confirm(value)?;
    decision_json(decision, Some(total))
}

fn proposal(text: &str) -> Result<RepairMode<'_>> {
    let invalid = "behavior.invalid_frame";
    let (address, replacement) = text.split_once(' ').ok_or(invalid)?;
    let (path, target) = address.split_once(':').ok_or(invalid)?;
    if path.len() > 262
        || target.len() > 8
        || replacement.is_empty()
        || replacement.len() > 4096
        || text.contains(['\0', '\r'])
    {
        return Err(invalid.into());
    }
    Ok(RepairMode::Check {
        path,
        target,
        replacement,
    })
}

fn show(q: &BehaviorQuestion) {
    if q.receiver().is_some() {
        println!("Confirm the entire example by filling in the missing number.");
        println!("{}\n{}", q.function(), q.example());
    } else {
        println!(
            "{}({}) => ?",
            q.function(),
            q.args().iter().map(json).collect::<Vec<_>>().join(", ")
        );
    }
}

fn save_decision(
    out: &Path,
    question: &BehaviorQuestion,
    answer: i64,
    result: &BehaviorDecision,
) -> Result<String> {
    let mut files = vec![("requirements.qw".into(), result.requirements.as_str())];
    let (selected, candidate) = if let Some((side, source)) = &result.candidate {
        files.push(("candidate.qw".into(), source));
        let which = match side {
            BehaviorSide::Left => r#""left""#,
            BehaviorSide::Right => r#""right""#,
        };
        (which, r#""candidate.qw""#)
    } else {
        ("null", "null")
    };
    let record = format!(
        concat!(
            r#"{{"schema":"qwain.behavior-decision.v1","function":{},"field":{},"answer":{},"#,
            r#""example":{},"survivors":{},"selected":{},"candidate":{}}}"#,
            "\n"
        ),
        quoted(question.function()),
        question.field().map_or_else(|| "null".into(), quoted),
        answer,
        quoted(&result.example),
        usize::from(result.candidate.is_some()),
        selected,
        candidate
    );
    files.push(("decision.json".into(), &record));
    save(out, files)?;
    Ok(record)
}

pub(super) fn run(cmd: &str, left: &str, args: &[String]) -> Result<bool> {
    let (args, as_json) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let [right, rest @ .., flag, dir] = args else {
        return Err(USAGE.into());
    };
    if flag != "--out" || dir.starts_with("--") {
        return Err(USAGE.into());
    }
    let out = Path::new(dir);
    let a = read_source(left)?;
    let b = read_source(right)?;
    let check = || -> Result<()> {
        require_current(left, &a)?;
        require_current(right, &b)
    };
    match (cmd, rest) {
        ("distinguish", [name]) => {
            let question = Script::parse(&a)?.distinguish(&Script::parse(&b)?, name)?;
            let record = question_json(&question);
            check()?;
            save(
                out,
                vec![
                    ("left.qw".into(), &a),
                    ("right.qw".into(), &b),
                    ("question.json".into(), &record),
                ],
            )?;
            if as_json {
                print!("{record}");
            } else {
                show(&question);
            }
            Ok(true)
        }
        ("confirm", [pending, value]) => {
            let answer: i64 = value.parse().map_err(|_| "behavior.expected_integer")?;
            let saved = Path::new(pending);
            if !saved.symlink_metadata()?.is_dir() {
                return Err("question.invalid_record".into());
            }
            if read_record(&saved.join("left.qw"))? != a
                || read_record(&saved.join("right.qw"))? != b
            {
                return Err("question.stale_revision".into());
            }
            let record = read_record(&saved.join("question.json"))?;
            // The name is only a lookup hint. Recompute the entire canonical question.
            let name = record
                .split_once(r#""function":""#)
                .and_then(|(_, tail)| tail.split_once('"'))
                .map(|(name, _)| name)
                .ok_or("question.invalid_record")?;
            let (left, right) = (Script::parse(&a)?, Script::parse(&b)?);
            let question = left
                .distinguish(&right, name)
                .map_err(|_| "question.invalid_record")?;
            if record != question_json(&question) {
                return Err("question.invalid_record".into());
            }
            let result = left.confirm(&right, &question, answer)?;
            check()?;
            let decision = save_decision(out, &question, answer, &result)?;
            if as_json {
                print!("{decision}");
            } else {
                println!("example.added {}\n{}", question.function(), result.example);
                println!(
                    "survivors: {}  saved {}",
                    usize::from(result.candidate.is_some()),
                    out.display()
                );
            }
            Ok(result.candidate.is_some())
        }
        _ => Err(USAGE.into()),
    }
}
