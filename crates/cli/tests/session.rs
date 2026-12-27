mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

const DRAFT: &[u8] = include_bytes!("../../../examples/drafts/ballot.qw");
const PREDICATE: &[u8] = include_bytes!("../../../examples/drafts/ballot-predicate.qw");
const ROOTS: &[u8] = include_bytes!("../../../examples/drafts/ballot-roots.qw");

#[test]
fn parallel_sessions_own_distinct_directories() {
    let ready = std::sync::Barrier::new(16);
    let paths = std::thread::scope(|workers| {
        let handles: Vec<_> = (0..16)
            .map(|_| {
                workers.spawn(|| {
                    ready.wait();
                    common::temp_dir("session")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        paths
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        paths.len()
    );
    for path in paths {
        fs::remove_dir(path).unwrap();
    }
}

struct Fixture {
    source: PathBuf,
    journal: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::with_source(DRAFT, "goal 1  9:23 valid_score ?max -> int [score]")
    }

    fn with_source(source_bytes: &[u8], expected: &str) -> Self {
        let dir = common::temp_dir("session");
        let source = dir.join("бюллетень.qw");
        fs::write(&source, source_bytes).unwrap();
        let f = Self {
            source,
            journal: dir.join("session.qws"),
        };
        assert!(f.ok(&["new"]).contains(expected));
        f
    }

    fn spawn(&self, args: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_qwain"))
            .arg("session")
            .arg(&self.source)
            .arg(&self.journal)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.spawn(args).wait_with_output().unwrap()
    }

    fn answer(&self, args: &[&str], text: &str) -> Output {
        let mut child = self.spawn(args);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let result = self.run(args);
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    }

    fn error(&self, args: &[&str], code: &str) {
        let result = self.run(args);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(String::from_utf8(result.stderr).unwrap().contains(code));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.source);
        let _ = fs::remove_file(&self.journal);
        let _ = fs::remove_dir(self.source.parent().unwrap());
    }
}

#[test]
fn counterexamples_between_pending_or_restored_edits_are_read_only() {
    let a = Fixture::new();
    let b = Fixture::new();
    let other = b.journal.to_str().unwrap();
    a.ok(&["expand", "0", "1", "100", "101"]);
    let pending = fs::read(&a.journal).unwrap();
    let diff = a.run(&["compare", "0", "1", "2", "valid_score"]);
    assert_eq!(diff.status.code(), Some(1));
    let report = String::from_utf8(diff.stdout).unwrap();
    assert!(report.contains("A candidate 1  B candidate 2"));
    assert!(report.contains("valid_score(101)  [public]"));
    a.error(
        &["compare", "0", "1", "2", "valid_score", "--limit", "1"],
        "limit.inputs",
    );
    a.error(
        &["compare", "1", "1", "2", "valid_score"],
        "edit.stale_revision",
    );
    assert_eq!(fs::read(&a.journal).unwrap(), pending);
    a.ok(&["accept", "0", "1"]);
    a.error(
        &["compare", "--with", other, "valid_score"],
        "edit.incomplete",
    );
    b.ok(&["expand", "0", "1", "101"]);
    b.ok(&["accept", "0", "1"]);
    let journals = || [fs::read(&a.journal).unwrap(), fs::read(&b.journal).unwrap()];
    let before = journals();
    let diff = a.run(&["compare", "--with", other, "valid_score"]);
    assert_eq!(diff.status.code(), Some(1));
    let output = String::from_utf8(diff.stdout).unwrap();
    assert!(output.contains("A revision 1  B revision 1"));
    assert_eq!(
        output.lines().skip(1).collect::<Vec<_>>(),
        report.lines().skip(1).collect::<Vec<_>>()
    );
    let unrelated = Fixture::with_source(ROOTS, "2 open");
    a.error(
        &[
            "compare",
            "--with",
            unrelated.journal.to_str().unwrap(),
            "valid_score",
        ],
        "edit.source_changed",
    );
    assert_eq!(journals(), before);
}

#[test]
fn grow_both_returns_and_replay_each_checkpoint() {
    let f = Fixture::with_source(ROOTS, "fn valid_score(score: int) -> bool");
    let steps: &[&[&str]] = &[
        &["expand", "0", "1", "--bounds", "score"],
        &["expand", "1", "1", "0"],
        &["expand", "2", "1", "100"],
        &["expand", "3", "1", "--call", "valid_score"],
        &["expand", "4", "1", "a"],
        &["extend", "5", "valid_ballot", "and"],
        &["expand", "6", "1", "--call", "valid_score"],
        &["expand", "7", "1", "b"],
        &["extend", "8", "valid_ballot", "and"],
        &["expand", "9", "1", "--call", "valid_score"],
        &["expand", "10", "1", "c"],
    ];
    for (i, step) in steps.iter().enumerate() {
        let base = i.to_string();
        let id = (i + 1).to_string();
        let pending = f.ok(step);
        if i == 3 {
            assert!(pending.contains("goal 1 = valid_score(?score)"));
            let preview = f.ok(&["inspect", &base, &id]);
            assert!(preview.contains("valid_ballot ?score -> int [a, b, c]"));
        }
        let accepted = f.ok(&["accept", &base, &id]);
        match i + 1 {
            5 => assert!(accepted.contains("8/10 examples passed")),
            8 => assert!(accepted.contains("9/10 examples passed")),
            11 => assert!(accepted.contains("10/10 examples passed")),
            _ => assert!(accepted.contains("draft:")),
        }
    }
    assert_eq!(f.ok(&["show"]), include_str!("../../../examples/ballot.qw"));
    assert_eq!(fs::read(&f.source).unwrap(), ROOTS);
    assert!(f
        .ok(&["review", "6"])
        .contains("valid_ballot append 'and ?'  draft: 1 open"));
    assert!(f.ok(&["review", "5"]).contains("valid_ballot(90, 101, 80)"));
    assert!(f
        .ok(&["history"])
        .contains("valid_ballot ?valid = valid_score(?score)"));
    assert_eq!(f.ok(&["inspect"]), "revision 11  10/10 examples passed\n");
}

#[test]
fn logic_branches_have_separate_masks_and_cycles_never_reach_disk() {
    let f = Fixture::with_source(ROOTS, "fn valid_ballot(a: int, b: int, c: int) -> bool");
    f.ok(&["expand", "0", "2", "--and"]);
    f.ok(&["expand", "0", "2", "--or"]);
    for (id, allowed, excluded) in [("1", "--and", "--or"), ("2", "--or", "--and")] {
        let preview = f.ok(&["inspect", "0", id]);
        let ballot = preview.split_once("goal 2 ").unwrap().1;
        assert!(ballot.contains(allowed));
        assert!(!ballot.contains(excluded));
        assert_eq!(ballot.matches("fn valid_score").count(), 1);
    }
    f.ok(&["accept", "0", "2"]);
    f.ok(&["expand", "2", "2", "--call", "valid_score"]);
    let accepted = f.ok(&["accept", "2", "3"]);
    assert!(!accepted.contains("fn valid_ballot"));
    let saved = fs::read(&f.journal).unwrap();
    f.error(
        &["expand", "3", "1", "--call", "valid_ballot"],
        "call.recursion",
    );
    f.error(
        &["expand", "3", "1", "--call", "valid_score"],
        "call.recursion",
    );
    f.error(&["expand", "3", "2", "--or"], "edit.type_mismatch");
    f.error(&["expand", "3", "3", "--and"], "syntax.mixed_logic");
    f.error(
        &["extend", "3", "valid_ballot", "and"],
        "syntax.mixed_logic",
    );
    f.error(&["extend", "3", "valid_score", "or"], "edit.no_root");
    f.error(
        &["extend", "2", "valid_ballot", "or"],
        "edit.stale_revision",
    );
    f.error(
        &["expand", "3", "3", "--call", "valid_score(a) #"],
        "name.unknown_function",
    );
    f.error(
        &["expand", "3", "3", "--call", "valid_score", "a"],
        "qwain session",
    );
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
}

#[test]
fn grow_a_predicate_across_processes_in_either_order() {
    for (first, value, last) in [("1", "0", "100"), ("2", "100", "0")] {
        let f = Fixture::with_source(
            PREDICATE,
            "allowed: true, false, chain (--bounds PARAMETER)",
        );
        f.ok(&["expand", "0", "1", "--bounds", "score"]);
        let comparison = f.ok(&["compare"]);
        assert!(comparison.contains("?valid = ?min <= score <= ?max  draft: 2 open"));
        let preview = f.ok(&["inspect", "0", "1"]);
        assert!(preview.contains("goal 1  9:9 valid_score ?min -> int [score]"));
        assert!(preview.contains("goal 2  9:26 valid_score ?max -> int [score]"));
        assert!(preview.contains("allowed: int, parameter"));
        assert_eq!(f.ok(&["show"]).as_bytes(), PREDICATE);
        f.ok(&["accept", "0", "1"]);
        f.error(&["inspect", "0", "1"], "edit.stale_revision");
        f.ok(&["expand", "1", first, value]);
        f.ok(&["accept", "1", "2"]);
        f.ok(&["expand", "2", "1", last]);
        assert_eq!(
            f.ok(&["accept", "2", "3"]),
            "revision 3  10/10 examples passed\n"
        );
        assert_eq!(f.ok(&["show"]), include_str!("../../../examples/ballot.qw"));
        assert!(f
            .ok(&["history"])
            .contains("?valid = ?min <= score <= ?max"));
        assert!(f.ok(&["review", "1"]).ends_with(&comparison));
        assert_eq!(fs::read(&f.source).unwrap(), PREDICATE);
    }
}

#[test]
fn rejected_expansions_do_not_consume_ids_or_partially_append() {
    let f = Fixture::with_source(PREDICATE, "?valid -> bool");
    let original = fs::read(&f.journal).unwrap();
    f.error(
        &["expand", "0", "1", "--bounds", "a"],
        "name.unknown_parameter",
    );
    f.error(
        &["expand", "0", "1", "true", "?lo <= score < ?hi #"],
        "edit.invalid_expansion",
    );
    f.error(&["expand", "0", "1", "score"], "edit.type_mismatch");
    f.error(
        &["expand", "0", "1", "--bounds", "score", "true"],
        "qwain session",
    );
    assert_eq!(fs::read(&f.journal).unwrap(), original);
    f.ok(&["expand", "0", "1", "?lo<=score<?hi", "false"]);
    assert!(f.ok(&["inspect", "0", "1"]).contains("?hi -> int"));
    f.ok(&["accept", "0", "1"]);
    f.error(
        &["expand", "1", "1", "--bounds", "score"],
        "edit.type_mismatch",
    );
    f.ok(&["expand", "1", "1", "score"]);
    f.ok(&["accept", "1", "3"]);
    assert!(f.ok(&["show"]).contains("return score <= score < ?hi"));
}

#[test]
fn separate_processes_reproduce_the_decision_after_restart() {
    let f = Fixture::new();
    f.ok(&["expand", "0", "1", "99", "100", "101"]);
    assert_eq!(f.ok(&["show"]).as_bytes(), DRAFT);
    let comparison = f.ok(&["compare"]);
    for line in [
        "?max = 99  8/10",
        "?max = 100  10/10",
        "?max = 101  7/10",
        "valid_ballot(94, 100, 93) expected true got false",
    ] {
        assert!(comparison.contains(line));
    }
    f.ok(&["accept", "0", "2"]);
    let saved = fs::read(&f.journal).unwrap();
    assert_eq!(
        f.ok(&["history"]),
        "revision 2\n0 -> 2  9:23 valid_score ?max = 100\n"
    );
    f.error(&["accept", "0", "1"], "edit.stale_revision");
    f.error(&["expand", "0", "1", "99"], "edit.stale_revision");
    assert_eq!(
        f.ok(&["review", "2"]),
        format!("accepted candidate 2\n{comparison}")
    );
    assert_eq!(f.ok(&["inspect"]), "revision 2  10/10 examples passed\n");
    assert_eq!(f.ok(&["show"]), include_str!("../../../examples/ballot.qw"));
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
    assert_eq!(fs::read(&f.source).unwrap(), DRAFT);
}

#[test]
fn failed_batches_and_external_changes_never_append_to_the_journal() {
    let f = Fixture::new();
    let initial = fs::read(&f.journal).unwrap();
    assert!(!f.run(&["new"]).status.success());
    f.error(&["expand", "0", "1", "100", "false"], "edit.type_mismatch");
    assert_eq!(fs::read(&f.journal).unwrap(), initial);
    f.ok(&["expand", "0", "1", "99", "100"]);
    f.ok(&["discard", "0", "1"]);
    f.error(&["accept", "0", "1"], "edit.unknown_candidate");
    let saved = fs::read(&f.journal).unwrap();
    fs::write(&f.source, [DRAFT, b"\n# changed"].concat()).unwrap();
    f.error(&["accept", "0", "2"], "edit.source_changed");
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
    fs::write(&f.source, DRAFT).unwrap();
    let truncated = &saved[..saved.len() - 1];
    fs::write(&f.journal, truncated).unwrap();
    f.error(&["accept", "0", "2"], "session.invalid_journal");
    assert_eq!(fs::read(&f.journal).unwrap(), truncated);
}

#[test]
fn concurrent_clients_keep_all_branches_and_only_one_accept_wins() {
    let f = Fixture::new();
    let writers = ["99", "100", "101"].map(|v| f.spawn(&["expand", "0", "1", v]));
    for writer in writers {
        let result = writer.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    let comparison = f.ok(&["compare"]);
    assert!(comparison.contains("revision 0  pending 3"));
    for n in 99..=101 {
        assert!(comparison.contains(&format!("?max = {n} ")));
    }

    let contenders = ["1", "2"].map(|id| f.spawn(&["accept", "0", id]));
    let results = contenders.map(|child| child.wait_with_output().unwrap());
    let winner = results
        .iter()
        .position(|o| o.status.success())
        .expect("one accepted revision");
    let other = &results[1 - winner];
    assert_eq!(other.status.code(), Some(2), "{results:?}");
    assert!(String::from_utf8_lossy(&other.stderr).contains("edit.stale_revision"));
    assert_eq!(f.ok(&["inspect"]).as_bytes(), results[winner].stdout);
    assert!(f
        .ok(&["review", &(winner + 1).to_string()])
        .ends_with(&comparison));
    assert_eq!(fs::read(&f.source).unwrap(), DRAFT);
}

const ASK: &[&str] = &["compare", "0", "1", "2", "valid_ballot", "--ask"];

fn ballot_pair() -> Fixture {
    let source = include_bytes!("../../../examples/drafts/ballot-first.qw");
    let f = Fixture::with_source(source, "?max");
    f.ok(&["expand", "0", "1", "100", "101"]);
    f
}

#[test]
fn ask_keeps_the_choice_separate_from_accept_and_exports_both_original_sources() {
    let f = ballot_pair();
    let start = fs::read(&f.source).unwrap();
    let output = f.answer(ASK, "false\r\n");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("A  11/11 examples passed  kept"));
    assert!(text.contains("B  10/11 examples passed  excluded"));
    assert!(text.contains("candidate 1 -> 4"));
    let draft = f.ok(&["show"]);
    assert!(draft.contains("(101, 80, 80) => false"));
    assert!(draft.contains("?max"));
    f.error(&["accept", "0", "1"], "edit.stale_revision");
    f.error(&["accept", "3", "2"], "edit.unknown_candidate");
    assert!(f.ok(&["compare"]).contains("revision 3  pending 1"));
    f.ok(&["accept", "3", "4"]);
    assert!(f.ok(&["inspect"]).contains("11/11"));
    assert_eq!(f.ok(&["review", "3"]).matches("10/10").count(), 2);
    let history = f.ok(&["history"]);
    assert!(history.find("0 -> 3  answer").unwrap() < history.find("3 -> 4").unwrap());
    let json = f.ok(&["history", "--jsonl"]);
    assert_eq!(json.lines().count(), 1);
    assert!(json.contains(r#""args":[101,80,80],"expected":false"#));
    assert!(json.contains(r#""selected":"A","session":{"base":0,"revision":3,"a":1,"b":2}"#));
    assert!(json.contains("a <= 100") && json.contains("a <= 101"));
    assert!(!json.contains("(101, 80, 80) =>"));
    assert_eq!(fs::read(&f.source).unwrap(), start);
}

#[test]
fn eof_cancel_invalid_answers_old_labels_and_limits_do_not_write() {
    let f = ballot_pair();
    let initial = fs::read(&f.journal).unwrap();
    for (answer, code) in [
        ("", 1),
        ("\n", 1),
        ("cancel\n", 1),
        ("yes\n", 2),
        ("A\n", 2),
    ] {
        let response = f.answer(ASK, answer);
        assert_eq!(response.status.code(), Some(code));
        if code == 1 {
            assert!(String::from_utf8(response.stdout)
                .unwrap()
                .contains("answer.cancelled"));
        } else {
            assert!(String::from_utf8(response.stderr)
                .unwrap()
                .contains("example.invalid_answer"));
        }
    }
    f.error(&[ASK, &["--limit", "21"]].concat(), "limit.inputs");
    assert_eq!(fs::read(&f.journal).unwrap(), initial);
    assert!(f.ok(&["history", "--jsonl"]).is_empty());

    let other = Fixture::new();
    other.ok(&["expand", "0", "1", "100", "101"]);
    let initial = fs::read(&other.journal).unwrap();
    other.error(
        &["compare", "0", "1", "2", "valid_score", "--ask"],
        "example.duplicate",
    );
    assert_eq!(fs::read(&other.journal).unwrap(), initial);
}

#[test]
fn another_client_can_edit_during_the_prompt_and_the_old_answer_is_rejected() {
    for change_journal in [true, false] {
        let f = ballot_pair();
        let mut child = f.spawn(ASK);
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert!(stdout.read_line(&mut line).unwrap() > 0);
            if line.contains("true / false") {
                break;
            }
        }
        // Check the lock first, so a regression fails without blocking the test.
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&f.journal)
            .unwrap();
        lock.try_lock().unwrap();
        drop(lock);
        let error = if change_journal {
            f.ok(&["expand", "0", "1", "102"]);
            "edit.stale_revision"
        } else {
            fs::write(&f.source, DRAFT).unwrap();
            "edit.source_changed"
        };
        let saved = fs::read(&f.journal).unwrap();
        child.stdin.take().unwrap().write_all(b"false\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8(output.stderr).unwrap().contains(error));
        assert_eq!(fs::read(&f.journal).unwrap(), saved);
    }
}

#[test]
fn independent_journals_export_only_to_a_fresh_directory() {
    let a = ballot_pair();
    let b = ballot_pair();
    a.ok(&["accept", "0", "1"]);
    b.ok(&["accept", "0", "2"]);
    let contents = || [fs::read(&a.journal).unwrap(), fs::read(&b.journal).unwrap()];
    let saved = contents();
    let dir = a.source.with_file_name("decision");
    let args = [
        "compare",
        "--with",
        b.journal.to_str().unwrap(),
        "valid_ballot",
        "--ask",
        "--out",
        dir.to_str().unwrap(),
    ];
    let result = a.answer(&args, "true\n");
    assert!(result.status.success(), "{result:?}");
    let path = dir.join("selected.qw");
    let record = dir.join("decision.jsonl");
    let chosen = fs::read_to_string(&path).unwrap();
    assert!(chosen.contains("(101, 80, 80) => true"));
    assert!(chosen.contains("a <= 101"));
    assert!(fs::read_to_string(&record)
        .unwrap()
        .contains(r#""selected":"B","session":null"#));
    a.error(&args, "compare.output_exists");
    assert_eq!(fs::read_to_string(&path).unwrap(), chosen);
    assert_eq!(contents(), saved);
    fs::remove_file(path).unwrap();
    fs::remove_file(record).unwrap();
    fs::remove_dir(dir).unwrap();
}

const ALL: &[&str] = &["compare", "0", "--all", "passed", "--ask"];

#[test]
fn matching_predicates_remain_available_without_a_spurious_question_or_decision() {
    let f = Fixture::with_source(
        include_bytes!("../../../examples/drafts/score-range.qw"),
        "rewrite.required",
    );
    let range = "60 <= score <= 100";
    let joined = "score >= 60 and score <= 100";
    f.ok(&["rewrite", "0", "passed", range, joined]);
    let before = fs::read(&f.journal).unwrap();
    let out = f.ok(ALL);
    assert!(out.contains("behavior.no_difference_found"));
    assert!(out.contains(range) && out.contains(joined));
    assert!(!out.contains("true / false"));
    assert_eq!(fs::read(&f.journal).unwrap(), before);
    assert!(f.ok(&["show"]).contains("?cutoff"));
}

fn scores() -> Fixture {
    let source = include_bytes!("../../../examples/drafts/pass-score.qw");
    let f = Fixture::with_source(source, "?cutoff");
    let mut args = vec!["expand", "0", "1"];
    let values = (50..=65).map(|n| n.to_string()).collect::<Vec<_>>();
    args.extend(values.iter().map(String::as_str));
    f.ok(&args);
    f
}

#[test]
fn preview_then_resolve_sixteen_branches_without_automatically_accepting() {
    let f = scores();
    let before = fs::read(&f.journal).unwrap();
    let preview = f.run(&ALL[..4]);
    assert_eq!(preview.status.code(), Some(1));
    let preview = String::from_utf8(preview.stdout).unwrap();
    assert!(preview.contains("question.balanced  passed(57)"));
    assert!(preview.contains("true  8 candidates [1, 2, 3, 4, 5, 6, 7, 8]"));
    assert!(!preview.contains("true / false"));
    f.error(&[ALL, &["--limit", "7"]].concat(), "limit.inputs");
    f.error(
        &[ALL, &["--steps", "0"]].concat(),
        "limit.steps candidate 1",
    );
    assert_eq!(fs::read(&f.journal).unwrap(), before);

    let result = f.answer(ALL, "false\ntrue\nfalse\ntrue\n");
    assert!(result.status.success(), "{result:?}");
    let out = String::from_utf8(result.stdout).unwrap();
    assert_eq!(out.matches("true / false").count(), 4);
    assert!(!out.contains("true  8 candidates"));
    for row in [
        "57 => false  kept 8/16",
        "61 => true  kept 4/8",
        "59 => false  kept 2/4",
        "60 => true  kept 1/2",
        "candidate 35 = 60  (accept 34 35)",
    ] {
        assert!(out.contains(row), "{out}");
    }
    assert!(f.ok(&["show"]).contains("?cutoff"));
    assert_eq!(f.ok(&["review", "17"]).matches("2/2").count(), 16);
    assert_eq!(f.ok(&["compare"]).matches("6/6").count(), 1);
    f.ok(&["accept", "34", "35"]);
    assert!(f.ok(&["show"]).ends_with("return score >= 60\n"));
    let history = f.ok(&["history"]);
    assert_eq!(history.matches("  group passed").count(), 4);
    assert!(history.find("31 -> 34").unwrap() < history.find("34 -> 35").unwrap());
    assert!(f.ok(&["history", "--jsonl"]).is_empty());
    let json = f.ok(&["history", "--jsonl", "--groups"]);
    let rows = json.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 4);
    for (i, row) in rows.iter().enumerate() {
        assert!(row.starts_with(r#"{"schema":"qwain.group.v1""#));
        assert_eq!(row.matches(r#""trial":"#).count(), 16 >> i);
    }
    assert!(!rows[0].contains("57 => false"));
    assert!(rows[1].contains("57 => false"));
}

#[test]
fn cancel_leaves_earlier_answers_durable_and_a_pair_can_finish_the_group() {
    let f = scores();
    let result = f.answer(ALL, "false\ntrue\nfalse\ncancel\n");
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8(result.stdout)
        .unwrap()
        .contains("answer.cancelled"));
    let saved = fs::read(&f.journal).unwrap();
    f.error(ALL, "edit.stale_revision");
    let redo = f.answer(&["compare", "31", "--all", "passed", "--ask"], "no\n");
    assert_eq!(redo.status.code(), Some(2));
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
    let response = f.answer(&["compare", "31", "32", "33", "passed", "--ask"], "true\n");
    assert!(response.status.success());
    assert_eq!(f.ok(&["history", "--jsonl", "--groups"]).lines().count(), 3);
    assert_eq!(f.ok(&["history", "--jsonl"]).lines().count(), 1);
    let history = f.ok(&["history"]);
    assert!(history.find("26 -> 31  group").unwrap() < history.find("31 -> 34  answer").unwrap());
    assert!(f.ok(&["inspect"]).contains("candidate 35  goal 1 = 60"));
}

#[test]
fn no_question_when_all_candidates_agree_or_none_pass() {
    let source = include_bytes!("../../../examples/drafts/pass-score.qw");
    let f = Fixture::with_source(source, "?cutoff");
    f.ok(&["expand", "0", "1", "3", "100"]);
    f.error(ALL, "question.no_candidates");
    f.ok(&["expand", "0", "1", "60", "60"]);
    let initial = fs::read(&f.journal).unwrap();
    let result = f.ok(ALL);
    assert!(result.contains("skipped failing [1, 2]"));
    assert!(result.contains("behavior.no_difference_found"));
    assert!(!result.contains("true / false"));
    assert_eq!(fs::read(&f.journal).unwrap(), initial);
}

#[test]
fn a_concurrent_edit_during_the_second_question_preserves_the_first_answer() {
    let f = scores();
    let mut child = f.spawn(ALL);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    for first in [true, false] {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(stdout.read_line(&mut line).unwrap() > 0);
            if line.contains("true / false") {
                break;
            }
        }
        if first {
            child.stdin.as_mut().unwrap().write_all(b"false\n").unwrap();
        }
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&f.journal)
        .unwrap();
    lock.try_lock().unwrap();
    drop(lock);
    f.ok(&["expand", "17", "1", "60"]);
    let saved = fs::read(&f.journal).unwrap();
    child.stdin.take().unwrap().write_all(b"true\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("edit.stale_revision"));
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
    assert_eq!(f.ok(&["history", "--jsonl", "--groups"]).lines().count(), 1);
}

fn missing_cutoff() -> Fixture {
    let source = include_bytes!("../../../examples/drafts/pass-score.qw");
    let f = Fixture::with_source(source, "?cutoff");
    f.ok(&["expand", "0", "1", "58", "59", "61", "62"]);
    f
}

#[test]
fn ask_for_a_boundary_before_suggesting_accept_then_resume_after_a_repair() {
    let f = missing_cutoff();
    let result = f.answer(ALL, "false\ntrue\ntrue\n");
    let out = String::from_utf8(result.stdout).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(out.contains("boundary.question  passed(60)"));
    assert!(out.contains("repair.required  revision 10"));
    assert!(!out.contains("accept "));
    let request = f.ok(&["repair", "10"]);
    assert!(request.contains(r#""schema":"qwain.repair.v1""#));
    assert!(request.contains(r#""name":"cutoff","type":"int""#));
    assert!(request.contains(r#""args":[60],"expected":true"#));
    let before = fs::read(&f.journal).unwrap();
    f.error(&["repair", "8", "60"], "edit.stale_revision");
    f.error(&["repair", "10", "61"], "repair.mismatch");
    f.error(&["repair", "10", "false"], "edit.type_mismatch");
    assert_eq!(fs::read(&f.journal).unwrap(), before);
    assert!(f
        .ok(&["repair", "10", "60"])
        .contains("created candidate 11"));
    f.error(&["repair", "10"], "repair.not_required");
    let report = f.ok(&["compare", "10", "--all", "passed", "--ask"]);
    assert!(report.contains("boundary.covered"));
    assert!(report.contains("accept 10 11"));
    assert!(f.ok(&["show"]).contains("?cutoff"));
    assert!(f
        .ok(&["review", "10"])
        .contains("candidate 9  goal 1 ?cutoff = 61  4/4"));
    assert_eq!(
        f.ok(&["history", "--jsonl", "--boundaries"])
            .lines()
            .count(),
        1
    );
    assert_eq!(f.ok(&["history", "--jsonl", "--groups"]).lines().count(), 2);
    f.ok(&["accept", "10", "11"]);
    assert!(f.ok(&["inspect"]).contains("5/5 examples passed"));
    assert!(f
        .ok(&["history"])
        .contains("8 -> 10  boundary passed  60 => true"));
}

#[test]
fn preview_cancel_and_budget_failure_keep_the_last_candidate_unchanged() {
    let f = missing_cutoff();
    let output = f.answer(ALL, "false\ntrue\ncancel\n");
    assert_eq!(output.status.code(), Some(1));
    let before = fs::read(&f.journal).unwrap();
    let args = ["compare", "8", "--all", "passed"];
    let result = f.run(&args);
    assert_eq!(result.status.code(), Some(1));
    let view = String::from_utf8(result.stdout).unwrap();
    assert!(view.contains("boundary.question  passed(60)"));
    assert!(view.contains("candidate 9 -> false  neighbor [61] -> true"));
    assert!(!view.contains("true / false"));
    f.error(
        &[&args[..], &["--limit", "1"]].concat(),
        "boundary.inconclusive limit.inputs",
    );
    f.error(
        &[&args[..], &["--steps", "0"]].concat(),
        "boundary.inconclusive limit.steps",
    );
    f.error(
        &[&args[..], &["--model", "unused"]].concat(),
        "qwain session",
    );
    assert_eq!(fs::read(&f.journal).unwrap(), before);
    let response = f.answer(&[&args[..], &["--ask"]].concat(), "false\n");
    assert!(response.status.success());
    assert!(String::from_utf8(response.stdout)
        .unwrap()
        .contains("candidate 11 = 61"));
}

#[test]
fn a_concurrent_edit_invalidates_a_boundary_answer_before_any_repair() {
    let f = missing_cutoff();
    let mut child = f.spawn(ALL);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"false\ntrue\n")
        .unwrap();
    for _ in 0..3 {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(stdout.read_line(&mut line).unwrap() > 0);
            if line.contains("true / false") {
                break;
            }
        }
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&f.journal)
        .unwrap();
    lock.try_lock().unwrap();
    drop(lock);
    f.ok(&["expand", "8", "1", "60"]);
    let saved = fs::read(&f.journal).unwrap();
    child.stdin.take().unwrap().write_all(b"true\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("edit.stale_revision"));
    assert_eq!(fs::read(&f.journal).unwrap(), saved);
    assert!(f.ok(&["history", "--jsonl", "--boundaries"]).is_empty());
}
