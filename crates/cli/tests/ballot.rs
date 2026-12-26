use std::path::Path;
use std::process::Command;

fn run(command: &str, args: &[&str]) -> String {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ballot.qw");
    let output = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .arg(command)
        .arg(source)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn checking_testing_and_previewing_never_rewrite_the_file() {
    let source = include_str!("../../../examples/ballot.qw");
    assert!(run("check", &[]).contains("checked: 2 functions"));
    assert!(run("test", &[]).contains("10/10 examples passed"));
    let diff = run("impact", &["valid_score", "2", "<"]);
    assert!(diff.contains("changed: 2 of 10 examples"));
    assert!(diff.contains("valid_ballot(94, 100, 93)  true -> false  [14:3 -> 19:28 -> 9:20]"));
    assert_eq!(run("fmt", &[]), source);
}
