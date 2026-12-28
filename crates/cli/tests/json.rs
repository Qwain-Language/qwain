mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const PICK: &str = include_str!("../../../examples/orders/pick.qw");
const ORDERS: &str = include_str!("../../../examples/orders/paid.json");
const LINES: &str = include_str!("../../../examples/orders/delivery.jsonl");

fn run(folder: &Path, typed: bool, args: &[&str]) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_qwain"));
    cli.current_dir(folder).args(["run", "main.qw"]);
    if typed {
        cli.arg("--typed");
    }
    cli.args(args).output().unwrap()
}

fn failure(out: Output, reason: &str) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let message = String::from_utf8(out.stderr).unwrap();
    assert_eq!(message.trim_end(), format!("main.qw: main.error {reason}"));
}

#[test]
fn why_can_replay_a_rejected_order_without_granting_a_file() {
    let folder = common::temp_dir("order-why");
    fs::write(folder.join("main.qw"), PICK).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(&folder)
        .args(["why", "main.qw", "@36", "--view", "summary"])
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let answer = String::from_utf8(out.stdout).unwrap();
    assert!(answer.contains("json.missing $[0].paid"), "{answer}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_same_orders_can_arrive_in_a_document_or_one_per_line() {
    let folder = common::temp_dir("orders");
    fs::write(folder.join("main.qw"), PICK).unwrap();
    fs::write(folder.join("orders.json"), ORDERS).unwrap();
    fs::write(folder.join("bad.jsonl"), LINES).unwrap();
    fs::write(
        folder.join("ok.jsonl"),
        LINES.replace("\"qty\":0", "\"qty\":1"),
    )
    .unwrap();
    for typed in [false, true] {
        failure(
            run(&folder, typed, &["--", "orders.json"]),
            "effect.read_denied",
        );
        failure(
            run(&folder, typed, &["--", "bad.jsonl", "lines"]),
            "effect.read_denied",
        );
        failure(
            run(&folder, typed, &["bad.jsonl", "lines"]),
            "line 3 json.range $.items[0].qty at 1:52 expected int in 1..=999",
        );
        for (args, units) in [
            (&["orders.json"][..], 5),
            (&["--allow-read", "orders.json", "--", "orders.json"][..], 5),
            (&["ok.jsonl", "lines"][..], 6),
        ] {
            let out = run(&folder, typed, args);
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(out.stdout, format!("Pick {units} units\n").as_bytes());
        }
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn read_text_preserves_line_endings_and_checks_the_same_grant_and_byte_cap() {
    let folder = common::temp_dir("json-file");
    let source = r#"fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let text = runtime.files.read_text("input") else return
    return runtime.out.write(text)"#;
    fs::write(folder.join("main.qw"), source).unwrap();
    let path = folder.join("input");
    for typed in [false, true] {
        let args = ["--allow-read", "input"];
        let text = "  я\r\n\n{}\t";
        fs::write(&path, text).unwrap();
        failure(run(&folder, typed, &["other"]), "effect.read_denied");
        let out = run(&folder, typed, &args);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, text.as_bytes());
        fs::write(&path, b"{}\r\n\xff").unwrap();
        failure(run(&folder, typed, &args), "line 2 io.invalid_utf8");
        let full = "a".repeat(1 << 20);
        fs::write(&path, &full).unwrap();
        let out = run(&folder, typed, &args);
        assert!(out.status.success(), "{:?}", out.stderr);
        assert_eq!(out.stdout.len(), full.len());
        fs::write(&path, full + "🙂").unwrap();
        let out = run(&folder, typed, &args);
        assert_eq!(out.status.code(), Some(2));
        assert!(
            out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains("limit.input")
        );
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn invalid_json_never_prints_a_partial_result_or_private_input_in_the_budget() {
    let folder = common::temp_dir("json-budget");
    fs::write(folder.join("main.qw"), PICK).unwrap();
    fs::write(
        folder.join("data"),
        r#"[{"id":"private-id","paid":true,"items":[{"sku":"private-sku","qty":"private-qty"}]}]"#,
    )
    .unwrap();
    let mut first = None;
    for typed in [false, true] {
        let out = run(&folder, typed, &["--budget", "--profile", "data"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.contains("private-"), "{err}");
        assert!(
            err.contains("json.type $[0].items[0].qty at ")
                && err.contains("expected int, got str"),
            "{err}"
        );
        assert!(
            err.contains("qwain.budget.v1") && err.contains("materialize"),
            "{err}"
        );
        if let Some(expected) = &first {
            assert_eq!(&err, expected);
        }
        first = Some(err);
    }
    fs::remove_dir_all(folder).unwrap();
}
