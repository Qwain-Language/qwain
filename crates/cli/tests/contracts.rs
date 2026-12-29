mod common;

use std::{fs, process::Command};

#[test]
fn contracts_can_read_a_draft_but_cannot_run_it() {
    let dir = common::temp_dir("contracts");
    let run = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let draft = "fn pack() -> int in 1..=10:\n\t?\nfn fill(n: int) -> int where n < 10:\n\t?";
    fs::write(dir.join("orders.qw"), draft).unwrap();
    let json = ["contracts", "orders.qw", "pack", "fill", "--json"];
    let result = run(&json, 1);
    assert_eq!(result.lines().count(), 1);
    assert_eq!(
        result.trim(),
        r#"{"schema":"qwain.contracts.v1","status":"Conditional","producer":"pack","producer_line":1,"output":"int in 1..=10","consumer":"fill","consumer_line":3,"input":"n: int where n < 10","accepted":"1","rejected":"10","reason":null}"#
    );
    run(&["check", "orders.qw"], 2);
    for (condition, code, status) in [
        ("n <= 10", 0, "Guaranteed"),
        ("n > 10", 1, "Impossible"),
        ("n + 1 > 0", 1, "Unknown"),
    ] {
        fs::write(dir.join("orders.qw"), draft.replace("n < 10", condition)).unwrap();
        assert!(run(&json[..4], code).starts_with(status));
    }
    fs::write(dir.join("orders.qw"), draft.replace("n < 10", "missing")).unwrap();
    assert!(run(&json, 2).contains("name.unknown_variable"));
    assert!(run(&["help", "contracts"], 0).contains("Guaranteed"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_same_conflict_reaches_check_and_both_engines_before_any_output() {
    let dir = common::temp_dir("contracts");
    let source = "fn pack() -> int where result == 10:
    return 10
fn fill(n: int) -> int where n > 10:
    return [1][n]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let sent = runtime.out.write(\"should never print\") else return
    let x = fill(pack())
    return Ok(())";
    fs::write(dir.join("input.qw"), source).unwrap();
    for cmd in [
        "check input.qw",
        "run input.qw",
        "run input.qw --typed",
        "test input.qw",
        "test input.qw --typed",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir)
            .args(cmd.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("7 contract.incompatible pack (L1)"));
    }
    fs::remove_dir_all(dir).unwrap();
}
