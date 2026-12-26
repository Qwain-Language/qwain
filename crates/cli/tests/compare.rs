use std::fs;
use std::path::Path;
use std::process::Command;

fn run(args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"))
        .arg("compare")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

const A: &str = "ballot.qw";
const B: &str = "compare/ballot-101.qw";

#[test]
fn report_locates_a_new_behavioral_difference_without_changing_files() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let read = || [A, B].map(|s| fs::read(dir.join(s)).unwrap());
    let original = read();
    let result = run(&[A, B, "valid_ballot"], 1);
    for line in [
        "behavior.divergence",
        "valid_ballot(101, 80, 80)  [generated]",
        "A -> false",
        "19:9 valid_ballot  valid_score(a) -> false",
        "9:20 101 <= 100 -> false",
        "B -> true",
        "19:16 101 <= 101 -> true",
        "checked: 22 inputs (5 public, 17 generated)",
    ] {
        assert!(result.contains(line), "{result}");
    }
    assert_eq!(result, run(&[A, B, "valid_ballot", "--limit", "22"], 1));
    assert!(!result.contains("expected"));
    let unaffected = run(&[A, B, "valid_score"], 0);
    assert!(unaffected.contains("behavior.no_difference_found"));
    assert_eq!(read(), original);
}

#[test]
fn invalid_options_drafts_and_limits_cannot_be_mistaken_for_agreement() {
    let partial = run(
        &[A, B, "valid_ballot", "--steps", "1000", "--limit", "21"],
        2,
    );
    assert!(partial.contains("behavior.inconclusive limit.inputs"));
    assert!(partial.contains("checked: 21 inputs"));
    let partial = run(&[A, B, "valid_ballot", "--steps", "0"], 2);
    assert!(partial.contains("behavior.inconclusive limit.steps A"));
    assert!(partial.contains("checked: 0 inputs"));
    assert!(run(&["drafts/ballot.qw", B, "valid_ballot"], 2).contains("edit.incomplete"));
    assert!(run(&[A, B, "missing"], 2).contains("name.unknown_function"));
    for flags in [
        &["--limit"][..],
        &["--invalid", "2"],
        &["--steps", "-1"],
        &["--limit", "1", "--limit", "2"],
    ] {
        let args = [&[A, B, "valid_ballot"][..], flags].concat();
        assert!(!run(&args, 2).contains("behavior."));
    }
}

#[test]
fn files_need_explicit_confirmation_and_preserve_sources_in_one_json_line() {
    use std::io::Write;
    use std::process::Stdio;
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("qwain-pair-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let a = dir.join("a.qw");
    let b = dir.join("b.qwain");
    let s = "# \"тест\" \\ \u{1}\r\nfn f(n:int)->bool:\r\n\treturn n == 7";
    let t = "fn f(n:int)->bool:\n    return false";
    fs::write(&a, s).unwrap();
    fs::write(&b, t).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_qwain"));
    command.current_dir(&dir).args([
        "compare", "a.qw", "b.qwain", "f", "--ask", "--out", "result",
    ]);
    let out = dir.join("result");
    let cancel = command.output().unwrap();
    assert_eq!(cancel.status.code(), Some(1));
    assert!(!out.exists());
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"true\n").unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    let path = out.join("selected.qw");
    let record = out.join("decision.jsonl");
    let json = fs::read_to_string(&record).unwrap();
    assert_eq!(json.lines().count(), 1);
    assert!(json.contains(r#"# \"тест\" \\ \u0001\r\nfn f(n:int)->bool:\r\n\treturn n == 7"#));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        s.replace("\treturn", "\texamples:\r\n\t\t7 => true\r\n\treturn")
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), s);
    assert_eq!(fs::read_to_string(&b).unwrap(), t);
    for file in [a, b, path, record] {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(out).unwrap();
    fs::remove_dir(dir).unwrap();
}
