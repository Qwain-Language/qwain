mod common;

use std::{fs, path::PathBuf, process::Command};

const SOURCE: &str = include_str!("../../../examples/quasimodo/repairs.qw");

struct Pair(PathBuf);

impl Pair {
    fn new() -> Self {
        let dir = common::temp_dir("behavior");
        fs::write(dir.join("a.qw"), SOURCE).unwrap();
        fs::write(
            dir.join("b.qw"),
            SOURCE
                .replace("hour >= 18", "hour > 18")
                .replace("self.held + amount", "self.held + 3"),
        )
        .unwrap();
        Self(dir)
    }

    fn run(&self, args: &[&str], status: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        if status == 2 {
            assert!(output.stdout.is_empty());
            String::from_utf8(output.stderr).unwrap()
        } else {
            assert!(output.stderr.is_empty());
            String::from_utf8(output.stdout).unwrap()
        }
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn one_question_two_possible_answers_and_a_new_requirement() {
    let pair = Pair::new();
    let question = pair.run(
        &["distinguish", "a.qw", "b.qw", "overtime", "--out", "q"],
        0,
    );
    assert_eq!(question.trim(), "overtime(18, false) => ?");
    let record = pair.read("q/question.json");
    assert!(record.contains(r#""args":[18,false],"receiver":null,"field":null"#));
    for (answer, side) in [("2", "left"), ("1", "right")] {
        let result = pair.run(
            &[
                "confirm", "a.qw", "b.qw", "q", answer, "--out", side, "--json",
            ],
            0,
        );
        assert!(result.contains(&format!(r#""selected":"{side}""#)));
        assert_eq!(result, pair.read(&format!("{side}/decision.json")));
        let file = format!("{side}/candidate.qw");
        assert!(pair
            .run(&["test", &file], 0)
            .contains("27/27 examples passed"));
        assert!(pair
            .read(&file)
            .contains(&format!("(18, false) => {answer}")));
    }
    let unsupported = pair.run(
        &[
            "confirm", "a.qw", "b.qw", "q", "3", "--out", "new", "--json",
        ],
        1,
    );
    assert!(unsupported.contains(r#""survivors":0,"selected":null,"candidate":null"#));
    assert!(!pair.0.join("new/candidate.qw").exists());
    assert!(pair
        .run(&["test", "new/requirements.qw", "--json"], 1)
        .contains(r#""passed":26,"total":27"#));
    assert_eq!(pair.read("a.qw"), SOURCE);
    assert_eq!(pair.read("b.qw"), pair.read("q/right.qw"));
}

#[test]
fn field_question_preserves_context_and_seals_the_snapshot() {
    let pair = Pair::new();
    let ask = [
        "distinguish",
        "a.qw",
        "b.qw",
        "Stock.reserve!",
        "--out",
        "q",
        "--json",
    ];
    let record = pair.run(&ask, 0);
    assert_eq!(pair.read("q/question.json"), record);
    assert!(record.contains(r#""scope":"example""#));
    assert!(!record.contains("held: 3") && !record.contains("held: 5"));
    assert!(record.contains(r#""field":"held""#));
    assert!(record.contains(r#""receiver":{"record":"Stock","fields":{"free":10,"held":2}}"#));
    assert!(record.contains(r#"1 => true\n\t\tfree: 9\n\t\theld: ?"#));
    pair.run(&ask, 2);
    let confirm = ["confirm", "a.qw", "b.qw", "q", "3", "--out", "decision"];
    let output = pair.run(&confirm, 0);
    assert!(output.contains("held: 3"));
    assert!(pair
        .run(&["test", "decision/candidate.qw"], 0)
        .contains("27/27 examples passed"));
    let retry = ["confirm", "a.qw", "b.qw", "q", "3", "--out", "retry"];
    fs::write(
        pair.0.join("q/question.json"),
        record.replace("free: 9", "free: 8"),
    )
    .unwrap();
    assert!(pair.run(&retry, 2).contains("question.invalid_record"));
    fs::write(pair.0.join("q/question.json"), record).unwrap();
    fs::write(pair.0.join("b.qw"), SOURCE).unwrap();
    assert!(pair.run(&retry, 2).contains("question.stale_revision"));
    assert!(!pair.0.join("retry").exists());
}

#[test]
fn no_difference_does_not_export() {
    let pair = Pair::new();
    let result = pair.run(
        &["distinguish", "a.qw", "b.qw", "pages", "--out", "query"],
        2,
    );
    assert!(result.contains("behavior.no_witness"));
    assert!(!pair.0.join("query").exists());
}

#[test]
fn boolean_answers_select_a_version_without_integer_coercion() {
    let dir = common::temp_dir("bool-answer");
    let left = "fn active(age: int) -> bool:\n\texamples:\n\t\t0 => true\n\t\t59 => true\n\t\t61 => false\n\t\t-1 => false\n\treturn age >= 0 and age < 60\n";
    fs::write(dir.join("a.qw"), left).unwrap();
    fs::write(dir.join("b.qw"), left.replace("< 60", "<= 60")).unwrap();
    let pair = Pair(dir);
    let q = pair.run(
        &[
            "distinguish",
            "a.qw",
            "b.qw",
            "active",
            "--out",
            "q",
            "--json",
        ],
        0,
    );
    assert!(q.contains("60 => ?"));
    assert!(!q.contains("true") && !q.contains("false"));
    for (answer, side) in [("false", "left"), ("true", "right")] {
        let reply = pair.run(
            &[
                "confirm", "a.qw", "b.qw", "q", answer, "--out", side, "--json",
            ],
            0,
        );
        assert!(reply.contains(&format!(r#""answer":{answer},"example":"60 => {answer}""#)));
        assert!(reply.contains(&format!(r#""selected":"{side}""#)));
        let file = format!("{side}/candidate.qw");
        assert!(pair.run(&["test", &file, "--typed"], 0).contains("5/5"));
    }
    for value in ["1", "0", "True", "false or true"] {
        pair.run(&["confirm", "a.qw", "b.qw", "q", value, "--out", "bad"], 2);
        assert!(!pair.0.join("bad").exists());
    }
    assert_eq!(pair.read("a.qw"), left);
}
