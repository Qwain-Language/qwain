//! Snapshot-bound questions for comparison edits in scripts.
use super::{answer::quoted, read_source, USAGE};
use qwain_core::script::{ComparisonDecision, ComparisonQuestion, Script};
use qwain_core::MAX_SOURCE;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn arguments(q: &ComparisonQuestion, sep: &str) -> String {
    q.args()
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(sep)
}

fn question_json(q: &ComparisonQuestion) -> String {
    format!(
        r#"{{"schema":"qwain.script-question.v1","function":{},"args":[{}]}}"#,
        quoted(q.function()),
        arguments(q, ",")
    )
}

fn show(q: &ComparisonQuestion) {
    println!("{}({}) => ?", q.function(), arguments(q, ", "));
}

/// Use only fixed filenames. Never load a path from a question or decision.
pub(super) fn read_record(path: &Path) -> Result<String> {
    // A JSON list of decimal i64s may be longer than a source line.
    read_limited(path, 4 * MAX_SOURCE)
}

pub(super) fn read_limited(path: &Path, limit: usize) -> Result<String> {
    if !path.symlink_metadata()?.is_file() {
        return Err("question.invalid_record".into());
    }
    let mut text = String::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() > limit {
        return Err("question.invalid_record".into());
    }
    Ok(text)
}

fn restore(dir: &Path, source: &str) -> Result<(Script, ComparisonQuestion)> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err("question.invalid_record".into());
    }
    if read_record(&dir.join("source.qw"))? != source {
        return Err("question.stale_revision".into());
    }
    let record = read_record(&dir.join("question.json"))?;
    // Only use the name as a lookup hint. The core recomputes the question,
    // including the arguments. Require the entire canonical record to match.
    let name = record
        .split_once(r#""function":""#)
        .and_then(|(_, tail)| tail.split_once('"'))
        .map(|(name, _)| name)
        .ok_or("question.invalid_record")?;
    let program = Script::parse(source)?;
    let question = program
        .ask_comparison(name)
        .map_err(|e| format!("question.invalid_record {e}"))?;
    if record != question_json(&question) + "\n" {
        return Err("question.invalid_record".into());
    }
    Ok((program, question))
}

// Searching and verifying all surviving edits can take time. If the editor
// changed the input during that work, publish no stale output.
pub(super) fn require_current(file: &str, source: &str) -> Result<()> {
    if read_source(file)? != source {
        return Err("question.stale_revision".into());
    }
    Ok(())
}

/// Write into a freshly reserved directory. The question is always last so an
/// incomplete export cannot be used to continue a conversation.
pub(super) fn save(dir: &Path, files: Vec<(String, &str)>) -> io::Result<()> {
    // A snapshot can include sources outside the public agent selection.
    // Restrict access when reserving the directory, before writing any file.
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let mut created = Vec::new();
    let result = files.into_iter().try_for_each(|(name, text)| {
        let path = dir.join(name);
        let mut file = File::create_new(&path)?;
        created.push(path);
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    if result.is_err() {
        for path in created.into_iter().rev() {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(dir);
    }
    result
}

fn save_answer(
    dir: &Path,
    q: &ComparisonQuestion,
    answer: bool,
    result: &ComparisonDecision,
) -> Result<String> {
    let count = result.candidates.len();
    let mut files = vec![("requirements.qw".into(), result.requirements.as_str())];
    let mut names = Vec::new();
    for (i, candidate) in result.candidates.iter().enumerate() {
        let name = if count == 1 {
            "candidate.qw".to_string()
        } else {
            format!("candidate-{}.qw", i + 1)
        };
        names.push(quoted(&name));
        files.push((name, candidate));
    }
    let next = result.next.as_ref().map(question_json);
    let decision = format!(
        concat!(
            r#"{{"schema":"qwain.script-decision.v1","function":{},"args":[{}],"answer":{},"#,
            r#""example":{},"survivors":{},"candidates":[{}],"next":{}}}"#,
            "\n"
        ),
        quoted(q.function()),
        arguments(q, ","),
        answer,
        quoted(&result.example),
        count,
        names.join(","),
        next.as_deref().unwrap_or("null")
    );
    files.push(("decision.json".into(), &decision));
    let pending;
    if let Some(record) = next {
        pending = record + "\n";
        // Keep a separate baseline even if requirements.qw is edited.
        files.push(("source.qw".into(), &result.requirements));
        files.push(("question.json".into(), &pending));
    }
    save(dir, files)?;
    Ok(decision)
}

pub(super) fn run(cmd: &str, file: &str, args: &[String]) -> Result<bool> {
    let (args, json) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    let [args @ .., flag, dir] = args else {
        return Err(USAGE.into());
    };
    if flag != "--out" || dir.starts_with("--") {
        return Err(USAGE.into());
    }
    let out = Path::new(dir);
    let source = read_source(file)?;
    match (cmd, args) {
        ("ask", [name]) => {
            let program = Script::parse(&source).map_err(|e| format!("{file}:{e}"))?;
            let q = program.ask_comparison(name)?;
            let record = question_json(&q) + "\n";
            require_current(file, &source)?;
            save(
                out,
                vec![
                    ("source.qw".into(), &source),
                    ("question.json".into(), &record),
                ],
            )?;
            if json {
                print!("{record}");
            } else {
                show(&q);
            }
        }
        ("answer", [pending, value]) => {
            let answer: bool = value.parse().map_err(|_| "question.expected_boolean")?;
            let (program, q) = restore(Path::new(pending), &source)?;
            let result = program.answer_comparison(&q, answer)?;
            require_current(file, &source)?;
            let decision = save_answer(out, &q, answer, &result)?;
            if json {
                print!("{decision}");
            } else {
                println!("example.added {}  {}", q.function(), result.example);
                println!(
                    "survivors: {}  saved {}",
                    result.candidates.len(),
                    out.display()
                );
                if let Some(next) = &result.next {
                    show(next);
                }
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_export_removes_only_the_files_it_created() {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("qwain-partial-{}-{id}", std::process::id()));
        // Trigger a create_new failure after the first file has been synced.
        let result = save(
            &dir,
            vec![
                ("source.qw".into(), "first"),
                ("source.qw".into(), "duplicate"),
                ("question.json".into(), "unreachable"),
            ],
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(!dir.exists());
    }

    #[test]
    fn a_changed_input_is_rejected_without_writing() {
        let root = std::env::temp_dir().join(format!("qwain-bundle-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("source.qw");
        fs::write(&file, "current").unwrap();
        assert_eq!(
            require_current(file.to_str().unwrap(), "previous")
                .unwrap_err()
                .to_string(),
            "question.stale_revision"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "current");
        fs::remove_dir_all(&root).unwrap();
    }
}
