//! Host policy for an explicit, bounded comparison. A ticket identifies the
//! question a person saw. It grants no permissions and contains no answer.
use super::{
    lock, manifest, output, quoted, script::Sources, sha256, Lock, Package, Project, Result, USAGE,
};
use qwain_core::script::project::{
    CheckedPair, FileTests, ProbeDecision, ProbeOutcome, ProbeQuestion, ProbeSpec, ProbeVerdict,
    Snapshot, MAX_PROBE_ANSWER, MAX_PROBE_PAIRS,
};
use qwain_core::script::BehaviorSide;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::Path;

const STALE: &str = "question.stale_revision: compare the saved versions again";

pub(super) struct Request<'a> {
    query: &'a str,
    spec: ProbeSpec,
    mode: Mode<'a>,
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Plan,
    Inspect,
    Ask,
    Expect(&'a str),
    Answer(&'a str),
}

pub(super) fn parse(options: &[String], json: bool) -> Result<(Option<Request<'_>>, &[String])> {
    let [flag, query, rest @ ..] = options else {
        return Ok((None, options));
    };
    if flag != "--probe" {
        return Ok((None, options));
    }
    let spec = query.parse()?;
    let (mode, rest) = match rest {
        [flag, tail @ ..] if flag == "--plan" => (Mode::Plan, tail),
        [flag, tail @ ..] if flag == "--ask" && !json => (Mode::Ask, tail),
        [flag, token, tail @ ..] if flag == "--expect" => (Mode::Expect(token), tail),
        [flag, token, tail @ ..] if flag == "--answer" => (Mode::Answer(token), tail),
        _ if !json && io::stdin().is_terminal() && io::stdout().is_terminal() => (Mode::Ask, rest),
        _ => (Mode::Inspect, rest),
    };
    Ok((Some(Request { query, spec, mode }), rest))
}

pub(super) struct Review<'a> {
    request: Request<'a>,
    project: &'a Project,
    name: &'a str,
    original: &'a Lock,
    candidate: &'a Lock,
    installed: Sources,
    others: Sources,
    lock_bytes: String,
    revision: String,
}

impl<'a> Request<'a> {
    pub(super) fn plan(&self) -> bool {
        matches!(self.mode, Mode::Plan)
    }

    pub(super) fn bind(
        self,
        project: &'a Project,
        name: &'a str,
        original: &'a Lock,
        candidate: &'a Lock,
        installed: &Sources,
    ) -> Result<Review<'a>> {
        let others = output::other_entries(project, &installed[0].0)?;
        let lock_bytes = manifest::read(&project.root, lock::NAME)?;
        // Length prefixes distinguish adjacent fields even when a file contains
        // newlines or NUL. The candidate lock covers its source path and hashes.
        let mut bytes = Vec::new();
        let mut add = |s: &str| {
            bytes.extend_from_slice(&(s.len() as u64).to_be_bytes());
            bytes.extend_from_slice(s.as_bytes());
        };
        for s in [
            "qwain.deps.probe.v1",
            name,
            self.query,
            &project.config,
            &lock_bytes,
            &original.text(),
            &candidate.text(),
        ] {
            add(s);
        }
        // The selected entry is first. Bind even uncalled files and other
        // entries because an exported review contains them too.
        for (path, text) in installed.iter().chain(&others) {
            add(path);
            add(text);
        }
        let revision = sha256(&bytes);
        match self.mode {
            Mode::Expect(expected) if revision != expected => return Err(STALE.into()),
            Mode::Answer(ticket) => {
                let (expected, input) = ticket.split_once('.').ok_or(STALE)?;
                if expected != revision || input.parse::<i64>().is_err() {
                    return Err(STALE.into());
                }
            }
            _ => {}
        }
        Ok(Review {
            request: self,
            project,
            name,
            original,
            candidate,
            installed: installed.clone(),
            others,
            lock_bytes,
            revision,
        })
    }
}

pub(super) struct Outcome {
    pub ok: bool,
    pub message: String,
    pub incomplete: Option<String>,
    pub choice: Option<Choice>,
}

pub(super) struct Choice {
    side: BehaviorSide,
    path: String,
    source: String,
}

impl Review<'_> {
    pub(super) fn validate(
        &self,
        before: &Snapshot,
        after: &Snapshot,
    ) -> std::result::Result<(), String> {
        self.request.spec.validate(before, after)
    }

    fn unchanged(&self) -> Result<()> {
        output::unchanged(self.project)?;
        let root = &self.project.root;
        if manifest::read(root, lock::NAME)? != self.lock_bytes
            || Lock::read(self.project)? != *self.original
        {
            return Err(STALE.into());
        }
        for (path, text) in self.installed.iter().chain(&self.others) {
            if manifest::read(root, path)? != *text {
                return Err(STALE.into());
            }
        }
        let package = &self.candidate.0[self.name];
        let (now, _) =
            Package::snapshot(self.project, self.name, &package.version, &package.source)?;
        if now != *package {
            return Err(STALE.into());
        }
        Ok(())
    }

    pub(super) fn export(self, proposed: Sources, choice: Choice, dir: &Path) -> Result<()> {
        self.unchanged()?;
        let (lock, mut files) = if choice.side == BehaviorSide::Left {
            (self.original, self.installed)
        } else {
            (self.candidate, proposed)
        };
        let row = files
            .iter_mut()
            .find(|(path, _)| path == &choice.path)
            .ok_or("probe.caller")?;
        row.1 = choice.source;
        output::export(self.project, self.original, lock, &files, self.others, dir)
    }

    fn read_value(
        &self,
        pair: &CheckedPair<'_>,
        q: &ProbeQuestion<'_>,
        call: &str,
        checked: usize,
    ) -> Result<Option<String>> {
        match self.request.mode {
            Mode::Ask => {
                if let [Ok(before), Ok(after)] = pair.reports() {
                    let count =
                        |files: &[FileTests]| files.iter().map(|f| f.passed.len()).sum::<usize>();
                    println!(
                        "{}  {} -> {}  ({} examples passed before, {} after)",
                        self.name,
                        self.original.0[self.name].version,
                        self.candidate.0[self.name].version,
                        count(before),
                        count(after)
                    );
                }
                let hint = match q.answer_type() {
                    "str" => "Enter text without quotes.",
                    "bool" => "Enter true or false.",
                    _ => "Enter a signed 64-bit integer.",
                };
                println!("{}  {checked} pairs checked. {hint}", q.path());
                print!("{call} => ? ");
                io::stdout().flush()?;
                read_answer(false)
            }
            Mode::Answer(_) => Ok(Some(read_answer(true)?.ok_or("probe.answer_missing")?)),
            _ => Ok(None),
        }
    }

    pub(super) fn run(
        &self,
        pair: Option<&CheckedPair<'_>>,
        ready: bool,
        json: bool,
    ) -> Result<Outcome> {
        let query = self.request.query;
        if self.request.plan() {
            self.unchanged()?;
            let status = if ready { "ready" } else { "incomplete" };
            let message = if json {
                format!(
                    r#","probe":{{"query":{},"status":"{status}","checked":0,"limit":{MAX_PROBE_PAIRS},"revision":{},"question":null,"decision":null,"remaining":null}}"#,
                    quoted(query),
                    quoted(&self.revision)
                )
            } else {
                format!("Plan for {query}  {status}\nRevision  {}", self.revision)
            };
            return Ok(Outcome {
                ok: ready,
                message,
                incomplete: None,
                choice: None,
            });
        }
        let (checked, remaining, outcome) = if ready {
            let pair = pair.ok_or(USAGE)?;
            let report = pair.probe(&self.request.spec);
            (report.checked, report.remaining, report.outcome)
        } else {
            (
                0,
                None,
                ProbeOutcome::Incomplete("probe.incomplete_analysis".into()),
            )
        };
        if matches!(self.request.mode, Mode::Answer(_))
            && !matches!(&outcome, ProbeOutcome::Question(_))
        {
            return Err(STALE.into());
        }
        // Even a report with no difference describes these exact files.
        // Refuse to return a clean result about a superseded project.
        self.unchanged()?;
        let mut question = "null".to_owned();
        let mut decision = "null".to_owned();
        let mut incomplete = None;
        let mut choice = None;
        let (status, message, ok) = match outcome {
            ProbeOutcome::NoDifference => (
                "no_difference",
                format!(
                    "No difference in {checked} pairs for {query}. \
                     Inputs outside this range were not checked."
                ),
                true,
            ),
            ProbeOutcome::Incomplete(reason) => {
                let mut message = format!("Comparison stopped after {checked} complete pairs.");
                if let Some(next) = &remaining {
                    message.push_str(&format!("\nUnchecked range  {next}"));
                }
                if ready {
                    incomplete = Some(reason);
                }
                ("incomplete", message, false)
            }
            ProbeOutcome::Question(q) => {
                let target = query.split_once('(').ok_or(USAGE)?.0.trim();
                let call = format!("{target}({})", q.input());
                let ticket = format!("{}.{}", self.revision, q.input());
                if matches!(self.request.mode, Mode::Answer(t) if t != ticket) {
                    return Err(STALE.into());
                }
                question = question_json(&q, &call, &ticket);
                let answer = self.read_value(pair.ok_or(USAGE)?, &q, &call, checked)?;
                if let Some(text) = answer {
                    self.unchanged()?;
                    let answer = q.confirm(&text)?;
                    self.unchanged()?;
                    let selected = answer.selected();
                    decision = decision_json(&answer);
                    let message = decision_text(q.path(), &answer);
                    choice = selected.map(|side| Choice {
                        side,
                        path: q.path().into(),
                        source: answer.source,
                    });
                    ("answered", message, choice.is_some())
                } else {
                    let message = format!(
                        "{call} => ?  [{}]  ({checked} pairs checked)\n\
                         Run again with --answer {ticket} and supply one line on stdin.",
                        q.answer_type()
                    );
                    ("question", message, false)
                }
            }
        };
        let message = if json {
            format!(
                r#","probe":{{"query":{},"status":"{status}","checked":{checked},"limit":{MAX_PROBE_PAIRS},"question":{question},"decision":{decision},"remaining":{}}}"#,
                quoted(query),
                remaining
                    .as_deref()
                    .map(quoted)
                    .unwrap_or_else(|| "null".into())
            )
        } else {
            message
        };
        Ok(Outcome {
            ok,
            message,
            incomplete,
            choice,
        })
    }
}

fn question_json(q: &ProbeQuestion<'_>, call: &str, ticket: &str) -> String {
    format!(
        r#"{{"path":{},"function":{},"input":{},"call":{},"type":{},"ticket":{}}}"#,
        quoted(q.path()),
        quoted(q.function()),
        q.input(),
        quoted(call),
        quoted(q.answer_type()),
        quoted(ticket)
    )
}

fn decision_text(path: &str, answer: &ProbeDecision) -> String {
    let verdict = match answer.selected() {
        Some(BehaviorSide::Left) => "Only the installed version meets this requirement.",
        Some(BehaviorSide::Right) => "Only the candidate meets this requirement.",
        None => "Neither version meets this requirement. Keep the example for the next revision.",
    };
    format!(
        "{path}  {}\n  installed {}/{}   candidate {}/{}\n  {verdict}",
        answer.example,
        answer.before.passed,
        answer.before.total,
        answer.after.passed,
        answer.after.total,
    )
}

fn decision_json(d: &ProbeDecision) -> String {
    let selected = d.selected().map(|side| match side {
        BehaviorSide::Left => "installed",
        BehaviorSide::Right => "candidate",
    });
    let counts = |r: &ProbeVerdict| format!(r#"{{"passed":{},"total":{}}}"#, r.passed, r.total);
    format!(
        r#"{{"example":{},"selected":{},"before":{},"after":{}}}"#,
        quoted(&d.example),
        selected.map(quoted).unwrap_or_else(|| "null".into()),
        counts(&d.before),
        counts(&d.after)
    )
}

// An empty line is an empty string. EOF without a line cancels a prompt.
// Preserve spaces and never evaluate the input as a Qwain expression.
fn read_answer(replay: bool) -> Result<Option<String>> {
    let stdin = io::stdin();
    let mut input = stdin.lock().take((MAX_PROBE_ANSWER + 3) as u64);
    let mut bytes = Vec::new();
    if replay && !stdin.is_terminal() {
        input.read_to_end(&mut bytes)?;
    } else {
        input.read_until(b'\n', &mut bytes)?;
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.len() > MAX_PROBE_ANSWER {
        return Err("limit.probe_answer".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "probe.answer_utf8")?;
    Ok(Some(text))
}
