mod common;

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

const BOUNDARY: &str = "../../examples/shop/boundary.qw";

#[test]
fn views_distinguish_compact_projections_and_complete_execution() {
    let file = "../../examples/shop/checkout.qw";
    let call = "checkout(25,4)";
    let summary = run(&[file, call, "--view", "summary", "--json"], 0);
    assert!(summary.contains(r#""schema":"qwain.why.views.v1""#));
    assert!(summary.contains(r#""recorded":11,"roots":[11],"decisions":[4,7]"#));
    assert_eq!(summary.matches(r#""id":"#).count(), 3);
    let layers = run(&[file, call, "--view", "layers", "--json"], 0);
    assert!(layers.contains(r#""layers":[[1,2],[3],[6,9],[11]]"#));
    assert_eq!(layers.matches(r#""id":"#).count(), 6);
    let full = run(
        &[
            file, call, "--view", "trace", "--focus", "delivery", "--json",
        ],
        0,
    );
    assert!(full.contains(r#""selected":[1,2,3,7,8,9]"#));
    assert_eq!(full.matches(r#""id":"#).count(), 11);
    assert!(run(&[file, call, "--view", "layers"], 0).contains("delivery = 5"));
    assert!(run(&[file, call, "--view", "summary"], 0).contains("100 > 100 => false"));
    assert!(run(&[BOUNDARY, "shipping(50)", "--view", "summary"], 1).contains("Expected 0"));
    let pair = run(
        &[
            BOUNDARY,
            "shipping(50)",
            "vs",
            "shipping(51)",
            "--view",
            "trace",
            "--json",
        ],
        1,
    );
    assert!(pair.contains(r#""schema":"qwain.why.views.compare.v1","changed":true"#));
    for flags in [
        vec!["--view", "other"],
        vec!["--graph", "--view", "trace"],
        vec!["--view", "summary", "--view", "trace"],
    ] {
        let mut args = vec![file, call];
        args.extend(flags);
        run(&args, 2);
    }
}
fn run(args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .arg("why")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    if code != 2 {
        assert!(output.stderr.is_empty(), "{output:?}")
    }
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn mismatch_has_a_checked_suggestion_and_does_not_change_the_source() {
    let original = fs::read(BOUNDARY).unwrap();
    let out = run(&[BOUNDARY, "shipping(50)"], 1);
    assert!(out.contains("Expected 0 (example line 4, failed)"));
    assert!(out.contains("e1 if total > 50  50 > 50 => false"));
    assert!(out.contains("e3 return 5"));
    assert!(!out.contains("e2 return"));
    assert!(out.contains("total >= 50 passes all 3 file examples"));
    assert_eq!(fs::read(BOUNDARY).unwrap(), original);
    let json = run(&[BOUNDARY, "shipping(50)", "--json"], 1);
    assert!(json.contains(r#""schema":"qwain.why.v1""#));
    assert!(json.contains(r#""status":"failed","example":{"line":4,"expected":0}"#));
    assert!(json.contains(r#""target":"e1","expression":"total > 50""#));
    assert!(json.contains(r#""operation":{"operator":">","left":50,"right":50},"value":false"#));
    assert!(json.contains(
        r#""suggestions":[{"target":"e1","line":7,"replacement":"total >= 50","examples":3}]"#
    ));
}

#[test]
fn distinguishes_passed_observed_and_invalid() {
    let ok = run(&[BOUNDARY, "shipping(80)", "--json"], 0);
    assert!(ok.contains(r#""status":"passed""#));
    let observed = run(&[BOUNDARY, "shipping(49)", "--json"], 0);
    assert!(observed.contains(r#""status":"observed","example":null"#));
    assert!(observed.contains(r#""suggestions":[]"#));
    let invalid = run(&[BOUNDARY, "shipping(main())", "--json"], 2);
    assert!(invalid.contains(r#""status":"error""#));
    assert!(invalid.contains("why.literal_argument"));
}

#[test]
fn follows_only_the_supplied_modules() {
    let main = "../../examples/receipts/main.qw";
    let query = "print_line([30, 45, 30])";
    assert!(run(&[main, query, "--json"], 2).contains("import.unknown receipts.Receipt"));
    let json = run(
        &[
            main,
            query,
            "--module",
            "../../examples/receipts/receipts.qw",
            "--json",
        ],
        0,
    );
    assert!(json.contains("Позиций 3 · Итого 105"));
    assert!(json.contains(r#""module":"receipts","function":"checkout","depth":1"#));
    assert!(json.contains(r#""module":"std","function":"sum","depth":2"#));
    assert!(!json.contains(r#""target":"#));
}

#[test]
fn review_is_explicit_and_never_overwrites_a_candidate() {
    let dir = common::temp_dir("why-test");
    let original = fs::read_to_string(BOUNDARY).unwrap();
    fs::write(dir.join("main.qwain"), &original).unwrap();
    let review = |answer: &str, status: i32| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .args(["why", "shipping(50)", "--review", "review"])
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        cmd.stdin
            .take()
            .unwrap()
            .write_all(answer.as_bytes())
            .unwrap();
        let out = cmd.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(status), "{out:?}");
        assert!(String::from_utf8(out.stdout).unwrap().contains("[y/N]"));
    };
    review("\n", 1);
    assert!(!dir.join("review").exists());
    review("y\n", 1);
    assert_eq!(
        fs::read_to_string(dir.join("review/candidate.qw")).unwrap(),
        original.replace("> 50", ">= 50")
    );
    review("y\n", 2);
    assert_eq!(
        fs::read_to_string(dir.join("main.qwain")).unwrap(),
        original
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn graph_focus_omits_discount_and_has_its_own_schema() {
    let path = "../../examples/shop/checkout.qw";
    let args = [path, "checkout(25,4)", "--focus", "delivery", "--json"];
    let result = run(&args, 0);
    assert!(result.contains(r#""schema":"qwain.why.graph.v1""#));
    assert!(result.contains(r#""data":[1,2],"control":[]"#));
    assert!(result.contains(r#""focus":"delivery""#));
    assert!(!result.contains("discount"));
    assert!(!result.contains("suggestions"));
    assert_eq!(result, run(&args, 0));
    let err = run(&[path, "checkout(25,4)", "--focus", "missing", "--json"], 2);
    assert!(err.contains("why.unknown_focus"));
    assert!(run(&[path, "checkout(25,4)", "--graph"], 0).contains("discount"));
}

#[test]
fn comparison_status_describes_the_examples_even_when_outcomes_differ() {
    let out = run(
        &[BOUNDARY, "shipping(50)", "vs", "shipping(51)", "--json"],
        1,
    );
    assert!(out.contains(r#""schema":"qwain.why.compare.v1","changed":true"#));
    assert!(out.contains(r#""target":"e1","expression":"total > 50""#));
    assert!(out.contains(r#""status":"observed""#));
    assert!(out.contains(r#""status":"failed""#));
    let same = run(
        &[BOUNDARY, "shipping(60)", "vs", "shipping(61)", "--json"],
        0,
    );
    assert!(same.contains(r#""changed":false,"decision":null"#));
}

#[test]
fn reserve_method_is_private_and_shows_field_origin_or_reason_for_retention() {
    let path = "../../examples/warehouse.qw";
    let yes = "Stock(free: 10, held: 2).reserve!(3)";
    let no = "Stock(free: 10, held: 2).reserve!(11)";
    let before = fs::read(path).unwrap();
    let out = run(&[path, yes, "--focus", "after.held"], 0);
    assert!(out.contains("39  e8 write held = reserved => 5"));
    assert!(out.contains("after.held (changed) 2 => 5"));
    assert!(!out.contains("write free"));
    let out = run(&[path, yes, "vs", no, "--focus", "after.held", "--json"], 0);
    assert!(out.contains(r#""changed":false,"written":false,"before":2"#));
    assert!(out.contains(r#""changed":true,"written":true,"before":2"#));
    assert!(out.contains(r#""expected_after":{"record":"Stock""#));
    assert_eq!(before, fs::read(path).unwrap());
}
#[test]
fn graph_output_retains_synthetic_state_but_escapes_control_characters() {
    let root = common::temp_dir("report");
    let file = root.join("sample.qw");
    fs::write(&file,"type Item:\n\tn: int\n\tlabel: str\n\nfn Item.set!(n: int) -> int:\n\treturn n\n\t\tn: n\n").unwrap();
    let query = r#"Item(n: 1, label: "sample\nlabel").set!(2)"#;
    let out = run(
        &[
            file.to_str().unwrap(),
            query,
            "--focus",
            "after.n",
            "--json",
        ],
        0,
    );
    assert_eq!(out.lines().count(), 1);
    assert!(out.contains(r#""label":"sample\nlabel""#));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_escaped_json_object_is_a_literal_but_interpolation_is_not() {
    let file = "../../examples/orders/pick.qw";
    let out = run(&[file, r#"pick('[{{"id":"B"}}]')"#, "--view", "summary"], 0);
    assert!(out.contains("json.missing $[0].paid"), "{out}");
    for input in [
        "pick('{value}')",
        "pick('{value.name}')",
        "pick('{{}}{value}')",
    ] {
        let out = run(&[file, input, "--json"], 2);
        assert!(out.contains("why.literal_argument"), "{out}");
    }
}
