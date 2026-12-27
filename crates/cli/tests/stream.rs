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
fn files_need_explicit_grants_and_checkpoint_names_cannot_escape_or_overwrite() {
    let dir = std::env::temp_dir().join(format!("qwain-stream-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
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
            "main.error",
        );
        assert_eq!(fs::read(root.join("second/sum.txt")).unwrap(), b"15");
        assert_eq!(fs::read_dir(root.join("second")).unwrap().count(), 1);
        fs::write(root.join("main.qw"), COPY.replace("files.create, ", "")).unwrap();
        error(run(&root, typed, &args), "effect.denied files.create");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn budget_is_opt_in_and_counts_snapshots_and_stream_rows_separately() {
    let dir = std::env::temp_dir().join(format!("qwain-budget-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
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
        assert!(report.contains(r#""schema":"qwain.budget.v1""#));
        assert!(report.contains(r#""rows":2,"#));
        assert!(report.contains(r#""list_bindings":1,"#));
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
        let plain = run(&dir, typed, &["--allow-read", "a", "--", "--budget"]);
        assert!(plain.status.success() && plain.stderr.is_empty());
        assert_eq!(plain.stdout, output.stdout);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_larger_than_read_lines_limit_streams_without_materializing_the_list() {
    let dir = std::env::temp_dir().join(format!("qwain-fold-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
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
