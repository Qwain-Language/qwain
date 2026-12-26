use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

struct Trial(PathBuf);

impl Trial {
    fn new(source: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("qwain-question-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("app.qw"), source).unwrap();
        Self(path)
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn error(&self, args: &[&str], code: &str) {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let msg = String::from_utf8(output.stderr).unwrap();
        assert!(!msg.trim().is_empty());
        assert!(msg.contains(code), "expected {code}, got {msg}");
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn broken() -> String {
    CUP.replace("\r\n", "\n")
        .replace("peak > other_peak", "peak < other_peak")
}

#[test]
fn ask_hides_candidates_and_both_answers_create_independent_full_previews() {
    let source = broken().replace('\n', "\r\n");
    let trial = Trial::new(&source);
    let output = trial.ok(&["ask", "app.qw", "leads", "--out", "query", "--json"]);
    assert_eq!(output, "{\"schema\":\"qwain.script-question.v1\",\"function\":\"leads\",\"args\":[183,92,183,94]}\n");
    assert_eq!(output, trial.read("query/question.json"));
    assert_eq!(source, trial.read("query/source.qw"));
    for (answer, op) in [("false", ">"), ("true", "!=")] {
        let response = trial.ok(&[
            "answer", "app.qw", "query", answer, "--out", answer, "--json",
        ]);
        assert_eq!(response, trial.read(&format!("{answer}/decision.json")));
        assert!(response.contains(&format!("\"answer\":{answer},")));
        assert!(
            response.contains("\"survivors\":1,\"candidates\":[\"candidate.qw\"],\"next\":null")
        );
        let ep = format!("(183, 92, 183, 94) => {answer}");
        assert!(response.contains(&format!("\"example\":\"{ep}\"")));
        let last = "(179, 95, 183, 92) => false\r\n";
        let expected = source.replace(last, &format!("{last}\t\t{ep}\r\n"));
        assert_eq!(expected, trial.read(&format!("{answer}/requirements.qw")));
        let path = format!("{answer}/candidate.qw");
        assert_eq!(
            expected.replace("peak < other_peak", &format!("peak {op} other_peak")),
            trial.read(&path)
        );
        assert!(trial.ok(&["test", &path]).contains("29/29 examples passed"));
        assert!(!trial.0.join(answer).join("question.json").exists());
    }
    assert_eq!(trial.read("app.qw"), source);
    assert_eq!(output, trial.read("query/question.json"));
}

#[test]
fn an_answer_can_leave_multiple_survivors_and_a_new_question() {
    let first = CUP.find("fn fits(").unwrap();
    let end = CUP.find("fn Team.revise!(").unwrap();
    let src = CUP[first..end].replace("rounds <= capacity", "rounds >= capacity");
    let t = Trial::new(&src);
    let ask = t.ok(&["ask", "app.qw", "fits", "--out", "query"]);
    assert_eq!(ask.trim(), "fits(3, 1) => ?");
    let first = t.ok(&[
        "answer", "app.qw", "query", "true", "--out", "step1", "--json",
    ]);
    let next = t.read("step1/question.json");
    assert!(first.contains(&format!("\"next\":{}", next.trim())));
    assert!(next.contains("\"args\":[1,2]"));
    assert!(
        first.contains("\"survivors\":2,\"candidates\":[\"candidate-1.qw\",\"candidate-2.qw\"]")
    );
    assert!(!t.0.join("step1/candidate.qw").exists());
    assert_eq!(t.read("step1/requirements.qw"), t.read("step1/source.qw"));
    for path in ["step1/candidate-1.qw", "step1/candidate-2.qw"] {
        assert!(t
            .ok(&["test", path, "--typed", "fits"])
            .contains("6/6 examples passed"));
    }
    t.error(
        &["answer", "app.qw", "step1", "true", "--out", "step2"],
        "question.stale_revision",
    );
    let second = t.ok(&[
        "answer",
        "step1/requirements.qw",
        "step1",
        "true",
        "--out",
        "step2",
    ]);
    assert!(second.contains("example.added fits  (1, 2) => true"));
    let fixed = t.read("step2/candidate.qw");
    assert!(fixed.contains("(3, 1) => true") && fixed.contains("(1, 2) => true"));
    assert!(fixed.contains("rounds <= capacity"));
    assert!(t
        .ok(&["test", "step2/candidate.qw", "--typed", "fits"])
        .contains("7/7 examples passed"));
}

#[test]
fn changed_source_altered_question_and_invalid_answers_do_not_write() {
    let src = broken();
    let t = Trial::new(&src);
    t.ok(&["ask", "app.qw", "leads", "--out", "query"]);
    let answer = ["answer", "app.qw", "query", "false", "--out", "result"];
    for invalid in ["0", "True", "yes"] {
        let mut args = answer;
        args[3] = invalid;
        t.error(&args, "question.expected_boolean");
    }
    fs::write(t.0.join("app.qw"), format!("{src}\n# unrelated\n")).unwrap();
    t.error(&answer, "question.stale_revision");
    fs::write(t.0.join("app.qw"), "incomplete editor draft").unwrap();
    t.error(&answer, "question.stale_revision");
    fs::write(t.0.join("app.qw"), &src).unwrap();
    let record = t.read("query/question.json");
    for corrupt in [
        record.replace("92", "93"),
        record.replace("leads", "../app.qw"),
        record.replace(".v1", ".v2"),
        record.replace('{', "{\"source\":\"../target\","),
    ] {
        fs::write(t.0.join("query/question.json"), corrupt).unwrap();
        t.error(&answer, "question.invalid_record");
    }
    assert!(!t.0.join("result").exists());
    assert_eq!(t.read("app.qw"), src);
}

#[test]
fn existing_directories_are_never_reused_and_no_witness_means_no_export() {
    let t = Trial::new(&broken());
    let ask = ["ask", "app.qw", "leads", "--out", "query"];
    t.ok(&ask);
    let saved = t.read("query/question.json");
    t.error(&ask, "");
    t.error(&["answer", "app.qw", "query", "true", "--out", "query"], "");
    assert_eq!(t.read("query/question.json"), saved);
    assert_eq!(fs::read_dir(t.0.join("query")).unwrap().count(), 2);
    t.error(
        &["ask", "app.qw", "fits", "--out", "empty"],
        "preview.no_failing_predicate",
    );
    assert!(!t.0.join("empty").exists());
    let ambiguous = CUP.replace("total == other_total", "total < other_total");
    fs::write(t.0.join("app.qw"), ambiguous).unwrap();
    t.error(
        &["ask", "app.qw", "leads", "--out", "empty"],
        "question.no_witness",
    );
    assert!(!t.0.join("empty").exists());
}
