use std::path::Path;
use std::process::{Command, Output};

fn qwain(command: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/quasimodo"))
        .args([command, "tournament.qwain"])
        .args(args)
        .output()
        .unwrap()
}

fn successful(output: Output) -> String {
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stderr.is_empty(), "{:?}", output);
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn arithmetic_can_start_a_comparison_without_weakening_predicate_checks() {
    let path = std::env::temp_dir().join(format!("qwain-predicate-{}.qw", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    for (body, error) in [
        ("1 + x > 0", None),
        ("x", Some("type.expected_bool")),
        ("f(x)", Some("call.recursion")),
        ("(x > 0) and 2", Some("type.expected bool")),
    ] {
        use std::io::{Seek, Write};
        file.rewind().unwrap();
        file.set_len(0).unwrap();
        writeln!(file, "fn f(x: int) -> bool:\n\treturn {body}").unwrap();
        file.flush().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .arg("check")
            .arg(&path)
            .output()
            .unwrap();
        if let Some(reason) = error {
            assert_eq!(output.status.code(), Some(2), "{body}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{output:?}"
            );
        } else {
            assert_eq!(successful(output), "checked: 1 functions\n");
        }
    }
    drop(file);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn check_and_test_the_source_without_app_arguments() {
    assert_eq!(successful(qwain("check", &[])), "checked: 22 functions\n");
    assert_eq!(successful(qwain("test", &[])), "28/28 examples passed\n");
}

#[test]
fn permit_the_user_input_or_grant_an_explicit_default() {
    let report = include_str!("../../../examples/quasimodo/expected.txt").replace("\r\n", "\n");
    for options in [
        &["cup.txt"][..],
        &["--allow-read", "cup.txt"],
        &["--allow-read", "cup.txt", "--", "cup.txt"],
    ] {
        assert_eq!(successful(qwain("run", options)), report);
    }
    let tie = include_str!("../../../examples/quasimodo/tie-expected.txt").replace("\r\n", "\n");
    assert_eq!(successful(qwain("run", &["tie.txt"])), tie);
    assert_eq!(successful(qwain("run", &["--typed", "tie.txt"])), tie);
    assert_eq!(
        successful(qwain("run", &["--typed", "--allow-read", "cup.txt"])),
        report
    );
    assert!(successful(qwain("ir", &["main"])).contains("runtime.out.write"));
}

#[test]
fn neither_an_existing_default_nor_a_program_argument_confers_access() {
    for options in [
        &[][..],
        &["--", "cup.txt"],
        &["--allow-read", "cup.txt", "tie.txt"],
        &["--allow-read", "cup.txt", "--", "./cup.txt"],
    ] {
        let typed = qwain("run", &[&["--typed"][..], options].concat());
        let out = qwain("run", options);
        assert!(typed.stdout.is_empty());
        assert_eq!(typed.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&typed.stderr).contains("effect.read_denied"));
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("effect.read_denied"));
    }
}

#[test]
fn missing_input_and_malformed_flags_have_distinct_exit_codes() {
    let out = qwain("run", &["missing-input-for-cli-test.txt"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("main.error"));
    for args in [&["--allow-read"], &["--invalid-flag"]] {
        let out = qwain("run", args);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn binary_folds_need_a_grant_and_report_the_last_single_byte() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!("qwain-journal-{}.bin", std::process::id()));
    let mut input = std::fs::File::create_new(&path).unwrap();
    input.write_all(&65533u32.to_be_bytes()).unwrap();
    input.set_len(65537).unwrap();
    drop(input);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/chunks.qw");
    for typed in [false, true] {
        let run = |grant| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_qwain"));
            cmd.arg("run").arg(&source);
            if typed {
                cmd.arg("--typed");
            }
            cmd.arg("--budget");
            if grant {
                cmd.arg("--allow-read").arg(&path);
            }
            cmd.arg("--").arg(&path).output().unwrap()
        };
        let denied = run(false);
        assert_eq!(denied.status.code(), Some(1), "{denied:?}");
        assert!(denied.stdout.is_empty());
        assert!(String::from_utf8_lossy(&denied.stderr).contains("effect.read_denied"));
        let ok = run(true);
        assert!(ok.status.success(), "{ok:?}");
        assert_eq!(ok.stdout, b"frames = 1, bytes = 65537\n");
        let budget = String::from_utf8(ok.stderr).unwrap();
        assert!(budget.contains(r#""rows":2,"#), "{budget}");
        assert!(budget.contains(r#""stream_input_bytes":65537"#), "{budget}");
    }
    std::fs::remove_file(path).unwrap();
}
