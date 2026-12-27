mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const COPY: &str = r#"fn add(total: int, line: str) -> Result[int, IoError]:
	let n = line -> int else return Err("invalid amount")
	return Ok(total + n)

fn main() -> Result[Unit, IoError] uses [files.read, files.create, console.write]:
	let a = runtime.files.fold_lines("a", 0, add) else return
	let b = runtime.files.fold_lines("b", a, add) else return
	let name = runtime.args.get(0) else "sum.txt"
	let saved = runtime.files.create(name, "{b}") else return
	return runtime.out.write("{b}")
"#;

fn run(root: &Path, typed: bool, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_qwain"));
    cmd.current_dir(root).args(["run", "main.qw"]);
    if typed {
        cmd.arg("--typed");
    }
    cmd.args(args).output().unwrap()
}

fn error(out: Output, fragment: &str) {
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(fragment),
        "{out:?}"
    );
}

#[test]
fn malformed_options_never_become_output_paths_or_program_arguments() {
    let dir = common::temp_dir("options");
    fs::write(
        dir.join("main.qw"),
        r#"fn main() -> Result[Unit, IoError] uses [files.create]:
    let name = runtime.args.get(0) else "sum.txt"
    return runtime.files.create(name, "saved")
"#,
    )
    .unwrap();
    for typed in [false, true] {
        for args in [
            &["--out", "--budget"][..],
            &["--out", "--profile"],
            &["--allow-read", "--profile"],
            &["--profile", "--out", "new", "--profile"],
            &["--profile", "--budget", "--budget"],
            &["--out", "--"],
            &["--out", ""],
            &["--out", "new", "--allow-read", ""],
            &["--out", "new", "--allow-read", "--budget"],
            &["--out", "new", "--budget", "--budget"],
            &["--allow-read", "in", "--out", "new", "--unknown"],
            &["--out", "new", "--out", "other"],
        ] {
            let out = run(&dir, typed, args);
            assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
            assert!(out.stdout.is_empty(), "{out:?}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "{args:?}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_folds_report_only_encountered_rows_and_do_not_publish() {
    let dir = common::temp_dir("early");
    let src = COPY.replace(
        "let a = runtime.files.fold_lines",
        "let ready = runtime.out.write('buffered') else return\n\tlet a = runtime.files.fold_lines",
    );
    fs::write(dir.join("main.qw"), src).unwrap();
    fs::write(dir.join("a"), b"1\n2\n").unwrap();
    let args = [
        "--budget",
        "--allow-read",
        "a",
        "--allow-read",
        "b",
        "--out",
        "new",
    ];
    for typed in [false, true] {
        for (input, message) in [
            (&b"3\r\nprivate-data\n\xff"[..], "line 2 invalid amount"),
            (&b"3\r\n\xff\nprivate-data"[..], "line 2 io.invalid_utf8"),
        ] {
            fs::write(dir.join("b"), input).unwrap();
            let out = run(&dir, typed, &args);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert!(out.stdout.is_empty());
            assert!(!dir.join("new").exists());
            let err = String::from_utf8(out.stderr).unwrap();
            let mut lines = err.lines();
            let budget = lines.next().unwrap();
            assert!(budget.starts_with(r#"{"schema":"qwain.budget.v1","#));
            assert!(budget.contains(r#""rows":4,"#), "{budget}");
            assert!(!budget.contains("memory_failure"));
            assert!(!budget.contains(r#""row_bytes":0,"#), "{budget}");
            assert!(lines.next().unwrap().contains(message), "{err}");
            assert!(lines.next().is_none());
            assert!(!err.contains("private-data"));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_need_explicit_grants_and_checkpoint_names_cannot_escape_or_overwrite() {
    let dir = common::temp_dir("stream");
    let grants = ["--allow-read", "a", "--allow-read", "b"];
    for typed in [false, true] {
        let root = dir.join(typed.to_string());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main.qw"), COPY).unwrap();
        fs::write(root.join("a"), b"4\r\n6\n").unwrap();
        fs::write(root.join("b"), b"2\n3").unwrap();
        error(
            run(
                &root,
                typed,
                &[
                    "--allow-read",
                    "a",
                    "--",
                    "--allow-read",
                    "b",
                    "--out",
                    "new",
                ],
            ),
            "effect.read_denied",
        );
        error(
            run(
                &root,
                typed,
                &[&grants[..], &["--", "--out", "new"]].concat(),
            ),
            "effect.create_denied",
        );
        assert!(!root.join("new").exists());
        for name in [
            "../bad",
            "bad/file",
            r"bad\file",
            "C:bad",
            "a:b",
            "CON.txt",
            "nul",
            "Lpt1.csv",
            ".hidden",
            "bad.",
            "",
        ] {
            error(
                run(
                    &root,
                    typed,
                    &[&grants[..], &["--out", "new", "--", name]].concat(),
                ),
                "output.name",
            );
            assert!(!root.join("new").exists());
        }
        let args = [&grants[..], &["--out", "new"]].concat();
        let out = run(&root, typed, &args);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"15");
        assert_eq!(fs::read(root.join("new/sum.txt")).unwrap(), b"15");
        assert_eq!(fs::read_dir(root.join("new")).unwrap().count(), 1);
        error(run(&root, typed, &args), "output.exists");
        let twice = COPY.replace(
            "return runtime.out.write(\"{b}\")",
            "return runtime.files.create(name, 'overwrite')",
        );
        fs::write(root.join("main.qw"), twice).unwrap();
        error(
            run(&root, typed, &[&grants[..], &["--out", "second"]].concat()),
            "output.exists",
        );
        assert_eq!(fs::read(root.join("second/sum.txt")).unwrap(), b"15");
        assert_eq!(fs::read_dir(root.join("second")).unwrap().count(), 1);
        fs::write(root.join("main.qw"), COPY.replace("files.create, ", "")).unwrap();
        error(run(&root, typed, &args), "effect.denied files.create");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_later_read_error_preserves_the_completed_checkpoint() {
    let dir = common::temp_dir("checkpoint");
    let source = COPY.replace(
        "let b = runtime.files.fold_lines",
        "let checkpoint = runtime.files.create('first.txt', 'π {a}\\n') else return\n\tlet b = runtime.files.fold_lines",
    );
    fs::write(dir.join("main.qw"), source).unwrap();
    fs::write(dir.join("a"), b"12\n").unwrap();
    fs::create_dir(dir.join("b")).unwrap();
    for typed in [false, true] {
        let out = format!("results {typed}");
        let args = ["--allow-read", "a", "--allow-read", "b", "--out", &out];
        error(run(&dir, typed, &args), "io.not_file");
        let checkpoint = dir.join(&out).join("first.txt");
        assert_eq!(fs::read(&checkpoint).unwrap(), "π 12\n".as_bytes());
        assert_eq!(fs::read_dir(dir.join(&out)).unwrap().count(), 1);
        error(run(&dir, typed, &args), "output.exists");
        assert_eq!(fs::read(checkpoint).unwrap(), "π 12\n".as_bytes());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn budget_is_opt_in_and_counts_snapshots_and_stream_rows_separately() {
    let dir = common::temp_dir("budget");
    fs::write(dir.join("a"), b"5\n8\n").unwrap();
    let src = r#"fn identity(xs: List[int]) -> List[int]:
	return xs

fn add(n: int, row: str) -> Result[int, IoError]:
	return Ok(n + 1)

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let original = [1, 2, 3]
	var xs = identity(original)
	xs[1] = 9
	let count = runtime.files.fold_lines("a", 0, add) else return
	return runtime.out.write("{count}")
"#;
    fs::write(dir.join("main.qw"), src).unwrap();
    for typed in [false, true] {
        let output = run(&dir, typed, &["--budget", "--allow-read", "a"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"2");
        let report = String::from_utf8(output.stderr).unwrap();
        assert!(!report.contains("profile"));
        assert!(report.contains(r#""schema":"qwain.budget.v1""#));
        assert!(report.contains(r#""rows":2,"#));
        assert!(report.contains(r#""list_bindings":1,"#));
        assert!(!report.contains("memory_failure"));
        for key in [
            "shared_read_bytes",
            "shared_return_bytes",
            "row_bytes",
            "detach_bytes",
        ] {
            let after = report.split_once(&format!("\"{key}\":")).unwrap().1;
            assert!(
                matches!(after.as_bytes().first(), Some(b'1'..=b'9')),
                "{report}"
            );
        }
        let plain = run(
            &dir,
            typed,
            &["--allow-read", "a", "--", "--budget", "--profile"],
        );
        assert!(plain.status.success() && plain.stderr.is_empty());
        assert_eq!(plain.stdout, output.stdout);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn profile_keeps_permissions_arguments_and_program_output_separate() {
    let dir = common::temp_dir("profile-options");
    let source = r#"fn add(n: int, row: str) -> Result[int, IoError]:
    return Ok(n + 1)

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let arg = runtime.args.get(0) else return Err("missing argument")
    let count = runtime.files.fold_lines("private.txt", 0, add) else return
    return runtime.out.write("{arg} {count}")"#;
    fs::write(dir.join("main.qw"), source).unwrap();
    fs::write(dir.join("private.txt"), b"sensitive\nsecond\n").unwrap();
    for typed in [false, true] {
        let args = ["--allow-read", "private.txt", "--", "--profile"];
        let denied = run(&dir, typed, &["--profile", "--", "private.txt"]);
        assert_eq!(denied.status.code(), Some(1));
        error(denied, "effect.read_denied");
        let plain = run(&dir, typed, &args);
        assert_eq!(plain.stdout, b"--profile 2");
        assert!(plain.stderr.is_empty());
        let text = run(&dir, typed, &[&["--profile"][..], &args].concat());
        assert_eq!(text.stdout, plain.stdout);
        let table = String::from_utf8(text.stderr).unwrap();
        assert!(table.contains("main  ") && table.contains("2 input rows"));
        assert!(table.contains("line 6") && table.contains("line 2"));
        let flags = ["--budget", "--profile"];
        let machine = run(&dir, typed, &[&flags[..], &args].concat());
        assert_eq!(machine.stdout, plain.stdout);
        let reversed = run(
            &dir,
            typed,
            &[&["--profile", "--budget"][..], &args].concat(),
        );
        assert_eq!(reversed.stderr, machine.stderr);
        let json = String::from_utf8(machine.stderr).unwrap();
        assert_eq!(json.lines().count(), 1);
        assert!(json.contains(r#""profile":{"schema":"qwain.profile.v1""#));
        assert!(json.contains(r#""carry":"#) && json.contains(r#""input":"#));
        for secret in [
            "sensitive",
            "private.txt",
            "--profile",
            "runtime.files",
            "main.qw",
        ] {
            assert!(
                !json.contains(secret) && !table.contains(secret),
                "{secret}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn profile_finds_a_default_main_and_respects_the_argument_separator() {
    let dir = common::temp_dir("profile-default");
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let arg = runtime.args.get(0) else "none"
    return runtime.out.write(arg)"#;
    fs::write(dir.join("main.qwain"), source).unwrap();
    for flags in [&["--profile"][..], &["--typed", "--budget", "--profile"]] {
        let invoke = |file: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_qwain"))
                .current_dir(&dir)
                .arg("run")
                .args(file)
                .args(flags)
                .args(["--", "--out"])
                .output()
                .unwrap()
        };
        let out = invoke(&[]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"--out");
        assert_eq!(out.stderr, invoke(&["main.qwain"]).stderr);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn profile_maps_module_numbers_only_in_human_output() {
    let dir = common::temp_dir("profile-modules");
    let program = "import orders.total\nfn main() -> Result[Unit, IoError] uses [console.write]:\n\treturn runtime.out.write(total() -> str)";
    let orders = "import std.stats.sum\npub fn total() -> int:\n\treturn sum([2, 5, 11])";
    fs::write(dir.join("main.qw"), program).unwrap();
    fs::write(dir.join("orders.qw"), orders).unwrap();
    for typed in [false, true] {
        let flags = ["--module", "orders.qw", "--profile"];
        let table = run(&dir, typed, &flags);
        assert_eq!(table.stdout, b"18");
        let table = String::from_utf8(table.stderr).unwrap();
        assert!(
            table.contains("orders:3") && table.contains("main:3"),
            "{table}"
        );
        let out = run(&dir, typed, &[&flags[..], &["--budget"]].concat());
        assert_eq!(out.stdout, b"18");
        let json = String::from_utf8(out.stderr).unwrap();
        assert!(json.contains(r#""module":1,"line":3"#));
        assert!(!json.contains("orders") && !json.contains("sum") && !json.contains("main.qw"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_reducer_reports_the_input_line_in_its_own_file() {
    let dir = common::temp_dir("row-failure");
    let source = r#"fn count(n: int, row: str) -> Result[int, IoError]:
    if row == "private-record":
        var text = "x"
        for k in 0..19:
            text = text + text
        for i in 0..160:
            let copy = text
    return Ok(n + 1)

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let first = runtime.files.fold_lines("file-a", 0, count) else return
    let second = runtime.files.fold_lines("file-b", first, count) else return
    return runtime.out.write("{second}")
"#;
    fs::write(dir.join("main.qw"), source).unwrap();
    fs::write(dir.join("file-a"), "one\ntwo\n").unwrap();
    fs::write(dir.join("file-b"), "example\nprivate-record\nunused\n").unwrap();
    let args = ["--allow-read", "file-a", "--allow-read", "file-b"];
    for typed in [false, true] {
        let out = run(&dir, typed, &[&["--budget"][..], &args].concat());
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        let (report, diagnostic) = err.split_once('\n').unwrap();
        for field in [
            r#""rows":4,"#,
            r#""memory_failure":{"scope":"row","#,
            r#""operation":"read","component":"str","#,
            r#""line":7,"input_line":2,"#,
        ] {
            assert!(report.contains(field), "{report}");
        }
        assert!(
            diagnostic.contains("main.qw:12 line 2 7 count limit.memory"),
            "{err}"
        );
        for hidden in ["file-a", "file-b", "private-record", "unused"] {
            assert!(!err.contains(hidden), "{err}");
        }
        let plain = run(&dir, typed, &args);
        assert_eq!(plain.status, out.status);
        assert_eq!(plain.stderr, diagnostic.as_bytes());
        let detailed = run(
            &dir,
            typed,
            &[&["--budget", "--profile"][..], &args].concat(),
        );
        assert_eq!(detailed.status, out.status);
        let record = String::from_utf8(detailed.stderr).unwrap();
        let (json, after) = record.split_once('\n').unwrap();
        assert_eq!(after, diagnostic);
        assert_eq!(
            json.split_once(r#","profile":"#).unwrap().0,
            report.strip_suffix('}').unwrap()
        );
        assert!(json.contains(r#""rows":{"lines":[{"module":0,"line":7,"#));
        assert!(!json.contains("private-record"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_standard_function_reports_both_the_caller_and_the_library_line() {
    let dir = common::temp_dir("std-failure");
    // A single join fits now that appending only charges the new bytes.
    // Repeat it to exhaust the cumulative budget inside the library.
    let source = r#"import std.text.join
type Report:
    id: int
    text: str
fn main() -> Result[Unit, IoError] uses [console.write]:
    var text = "personal-example,"
    for i in 0..13:
        text = text + text
    let parts = split(text, ",") else return Err("invalid")
    for repeat in 0..40:
        let merged: Report
            id: 1
            text: join(parts, ".")
    return runtime.out.write("ok")
"#;
    fs::write(dir.join("main.qw"), source).unwrap();
    for typed in [false, true] {
        let out = run(&dir, typed, &["--budget"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        let (report, diagnostic) = err.split_once('\n').unwrap();
        assert!(report.contains(r#""scope":"main""#));
        assert!(
            report.contains(r#""library":"std.text","caller_line":13,"input_line":null"#),
            "{report}"
        );
        let location = diagnostic.split_once("main.qw:13 std.text:").unwrap().1;
        let (line, _) = location.split_once(" limit.memory").unwrap();
        assert!(report.contains(&format!(r#""line":{line},"#)), "{report}");
        let statement = include_str!("../../../std/text.qw")
            .lines()
            .nth(line.parse::<usize>().unwrap() - 1)
            .unwrap();
        assert!(
            statement.trim().starts_with("text = text + "),
            "{statement}"
        );
        assert!(!err.contains("personal-example"));
        assert_eq!(run(&dir, typed, &[]).stderr, diagnostic.as_bytes());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_larger_than_read_lines_limit_streams_without_materializing_the_list() {
    let dir = common::temp_dir("fold");
    fs::write(dir.join("a"), ("x".repeat(65536) + "\n").repeat(17)).unwrap();
    let src = "fn increment(n: int, row: str) -> Result[int, IoError]:\n\treturn Ok(n+1)\n\
        fn main() -> Result[Unit, IoError] uses [files.read, console.write]:\n\
        \tlet total = runtime.files.fold_lines('a', 0, increment) else return\n\
        \treturn runtime.out.write('{total}')";
    fs::write(dir.join("main.qw"), src).unwrap();
    for typed in [false, true] {
        let output = run(&dir, typed, &["--allow-read", "a"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"17");
    }
    fs::remove_dir_all(dir).unwrap();
}
