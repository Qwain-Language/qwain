mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = common::temp_dir("quickstart");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn invoke(dir: &Path, args: &[&str], input: &str, status: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(status), "{args:?} {out:?}");
    if status == 2 {
        String::from_utf8(out.stderr).unwrap()
    } else {
        if status == 1 && args[0] == "run" {
            return String::from_utf8(out.stderr).unwrap();
        } else if status == 1 && args[0] == "test" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("example.mismatch"));
        } else {
            assert!(out.stderr.is_empty(), "{out:?}");
        }
        String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n")
    }
}

#[test]
fn json_test_reports_the_same_values_and_conversion_errors() {
    let Scratch(ref root) = Scratch::new();
    let file = root.join("main.qw");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    };
    for (expected, code) in [(30, 0), (31, 1)] {
        fs::write(&file, format!(
            "fn add(s: str) -> int:\n\texamples:\n\t\t'20' => {expected}\n\tlet n = 10 + s -> int else -1\n\treturn n\n"
        )).unwrap();
        let reference = run(&["test", "main.qw", "--json"]);
        assert_eq!(reference.status.code(), Some(code));
        for args in [
            &["test", "--typed", "--json"][..],
            &["test", "main.qw", "--typed", "--json"],
        ] {
            let actual = run(args);
            assert_eq!(actual.status.code(), Some(code), "{actual:?}");
            assert_eq!(actual.stdout, reference.stdout);
        }
    }

    fs::write(&file,
        "fn f(n: int) -> int:\n\texamples:\n\t\t1 => 1\n\tif n == 1:\n\t\treturn 1\n\treturn [true] -> int\n"
    ).unwrap();
    let reference = run(&["test", "--json"]);
    assert_eq!(reference.status.code(), Some(2));
    let err = run(&["test", "--typed", "--json"]);
    assert_eq!(err.status.code(), Some(2));
    assert_eq!(err.stdout, reference.stdout);
    let report = String::from_utf8(err.stdout).unwrap();
    assert!(
        report.contains(r#""schema":"qwain.examples.v1","error":"6 type.cast""#),
        "{report}"
    );

    for (body, error) in [
        ("let d = {}\n\t", None),
        ("let unused = ({}, 1)\n\t", None),
        (
            "if false:\n\t\tlet a, b = (1, 2, 3)\n\t",
            Some("5 pattern.arity"),
        ),
        (
            "let a = if n > 0: [1] else: [false]\n\t",
            Some("4 type.branch List[int] vs List[bool]"),
        ),
        ("let a = (n, 'tea')[n]\n\t", Some("4 type.tuple_index")),
        ("let a = (n, 'tea')[1]\n\t", None),
        (
            "if false:\n\t\tlet values = [n, [false][0]]\n\t",
            Some("5 type.expected int"),
        ),
        (
            "if false:\n\t\treturn [n]['x']\n\t",
            Some("5 type.list_index expected int or range got str"),
        ),
        (
            "let rows = [[n], [false]]\n\t",
            Some("4 type.list_item 2 expected List[int] got List[bool]"),
        ),
        (
            "let a, ..middle, b = (n, 2, 'x', n)\n\t",
            Some("4 type.rest_type field 3 expected int got str"),
        ),
        (
            "let d, v = ({}, n)\n\tlet x = d.get(7) else return v\n\t",
            Some("5 type.dict_key d expected str got int"),
        ),
        ("var d = {}\n\td['x'] = []\n\t", None),
        (
            "var d = {}\n\tif false:\n\t\tlet msg = '{d}'\n\t",
            Some("6 type.expected_scalar"),
        ),
        (
            "if false:\n\t\tfor a, b in 0..0:\n\t\t\treturn a\n\t",
            Some("5 loop.arity expected 1 got 2"),
        ),
        (
            "if false:\n\t\tlet x: int\n\t\t\tmatch n:\n\t\t\t\t0 => 2\n\t",
            Some("6 match.else"),
        ),
        (
            "if false:\n\t\tlet invalid = 1 == Some(1)\n\t",
            Some("5 type.comparison int == Option[int]"),
        ),
        ("let reply = Ok(n)\n\tlet ok = reply == Ok(n)\n\t", None),
        ("let same = {} == {}\n\t", None),
        ("let same = [] == ['x']\n\t", None),
        (
            "if false:\n\t\tlet invalid = n == [n]\n\t",
            Some("5 type.comparison int == List[int]"),
        ),
        (
            "if false:\n\t\tlet invalid = [n] == n\n\t",
            Some("5 type.comparison List[int] == int"),
        ),
        (
            "if false:\n\t\tlet invalid = n == (n, n)\n\t",
            Some("5 type.comparison int == (int, int)"),
        ),
        (
            "var x = 1\n\tif false:\n\t\tx = 'no'\n\t",
            Some("6 type.assignment x expected int got str (line 4)"),
        ),
    ] {
        fs::write(
            &file,
            format!("fn f(n: int) -> int:\n\texamples:\n\t\t1 => 1\n\t{body}return n\n"),
        )
        .unwrap();
        let plain = run(&["test", "--json"]);
        let typed = run(&["test", "--typed", "--json"]);
        let code = if error.is_some() { 2 } else { 0 };
        assert_eq!(plain.status.code(), Some(code));
        assert_eq!(typed.status.code(), Some(code));
        assert_eq!(plain.stdout, typed.stdout);
        if let Some(reason) = error {
            assert!(String::from_utf8(plain.stdout).unwrap().contains(reason));
        }
    }

    // A genuine gap remains visible to tools. Never fall back to a
    // passing source run after the explicit typed check fails.
    fs::write(
        &file,
        "fn f(n: int) -> int:\n\texamples:\n\t\t1 => 1\n\tif false:\n\t\tlet invalid = {}.get('key') else {}\n\treturn n\n",
    )
    .unwrap();
    assert!(run(&["test", "--json"]).status.success());
    let err = run(&["test", "--typed", "--json"]);
    assert_eq!(err.status.code(), Some(2));
    assert!(String::from_utf8(err.stdout)
        .unwrap()
        .contains("5 typed.dict_annotation"));
}

#[test]
fn a_hidden_bad_conversion_stops_both_runs_before_any_host_call() {
    let Scratch(ref root) = Scratch::new();
    fs::write(
        root.join("main.qw"),
        r#"fn main() -> Result[Unit, IoError] uses [files.create, console.write]:
    let saved = runtime.files.create("note.txt", "created") else return
    if false:
        let value = [true] -> int
    return runtime.out.write("ok")"#,
    )
    .unwrap();
    for args in [
        &["check", "main.qw"][..],
        &["run", "main.qw", "--budget", "--out", "out"],
        &["run", "main.qw", "--typed", "--budget", "--out", "out"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(result.stdout.is_empty());
        assert_eq!(
            String::from_utf8(result.stderr).unwrap().trim(),
            "main.qw:4 type.cast"
        );
        assert!(!root.join("out").exists());
    }
}

#[test]
fn help_and_version_work_without_a_project() {
    let Scratch(ref root) = Scratch::new();
    for args in [&[][..], &["--help"], &["help"], &["-h"]] {
        let summary = invoke(root, args, "", 0);
        assert!(summary.contains("qwain new DIR"));
        assert!(summary.contains("qwain demo"));
    }
    let why = invoke(root, &["help", "why"], "", 0);
    let run = invoke(root, &["help", "run"], "", 0);
    assert_eq!(run, invoke(root, &["run", "--help"], "", 0));
    for hint in [
        "--budget",
        "--profile",
        "stderr",
        "hard links",
        "--allow-read",
        "test --typed",
    ] {
        assert!(run.contains(hint), "missing {hint} in {run}");
    }
    assert_eq!(why, invoke(root, &["why", "--help"], "", 0));
    assert!(why.contains("qwain why [FILE]"));
    assert!(!why.contains("qwain demo"));
    assert!(invoke(root, &["help", "unknown"], "", 2).contains("Unknown command"));
    for option in ["--version", "-V"] {
        assert_eq!(
            invoke(root, &[option], "", 0),
            format!("qwain {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn a_new_project_runs_and_tests_through_both_engines() {
    let Scratch(ref root) = Scratch::new();
    assert!(invoke(root, &["run"], "", 2).contains("qwain new"));
    invoke(root, &["new", "Привет Qwain"], "", 0);
    let project = root.join("Привет Qwain");
    let source = project.join("main.qw");
    let original = fs::read_to_string(&source).unwrap();
    assert!(original.contains("\n\texamples:"));
    assert!(invoke(&project, &["check"], "", 0).contains("checked:"));
    for flag in [&[][..], &["--typed"]] {
        let args = [&["run"][..], flag].concat();
        assert_eq!(invoke(&project, &args, "", 0), "Hello, Qwain!\n");
        let args = [&["test"][..], flag].concat();
        assert_eq!(invoke(&project, &args, "", 0), "1/1 examples passed\n");
    }
    assert!(invoke(&project, &["test", "--json"], "", 0).contains(r#""passed":1"#));
    assert_eq!(fs::read_to_string(&source).unwrap(), original);
    assert_eq!(fs::read_dir(&project).unwrap().count(), 1);
}

#[test]
fn explicit_file_resolves_ambiguous_defaults_and_new_never_overwrites() {
    let Scratch(ref root) = Scratch::new();
    invoke(root, &["new", "hello"], "", 0);
    let dir = root.join("hello");
    fs::rename(dir.join("main.qw"), dir.join("main.qwain")).unwrap();
    assert_eq!(invoke(&dir, &["run"], "", 0), "Hello, Qwain!\n");
    fs::write(dir.join("main.qw"), "keep this").unwrap();
    assert!(invoke(root, &["new", "hello"], "", 2).contains("already exists"));
    assert_eq!(
        fs::read_to_string(dir.join("main.qw")).unwrap(),
        "keep this"
    );
    assert!(invoke(&dir, &["run"], "", 2).contains("both main.qw and main.qwain"));
    assert_eq!(
        invoke(&dir, &["run", "main.qwain"], "", 0),
        "Hello, Qwain!\n"
    );
}

#[test]
fn demo_checks_the_answer_without_creating_files_by_default() {
    let Scratch(ref root) = Scratch::new();
    let free = invoke(root, &["demo"], "\u{feff}0\r\n", 0);
    assert!(free.contains("shipping(50) => ?"));
    assert!(free.contains("50 => 0"));
    assert!(free.contains("3/3 examples passed"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    for input in ["q\n", ""] {
        let cancel = invoke(root, &["demo", "--out", "never"], input, 0);
        assert!(cancel.contains("cancelled"));
        assert!(!root.join("never").exists());
    }
    assert!(invoke(root, &["demo"], &"0".repeat(65), 2).contains("too long"));
}

#[test]
fn saved_demos_preserve_the_selected_condition_or_unmet_requirement() {
    let Scratch(ref root) = Scratch::new();
    for (input, dir, file, status, expected) in [
        ("abc\n-1\n0\n", "free", "candidate.qw", 0, "total >= 50"),
        ("5\n", "paid", "candidate.qw", 0, "total > 50"),
        ("3\n", "other", "requirements.qw", 1, "50 => 3"),
    ] {
        let report = invoke(root, &["demo", "--out", dir], input, status);
        if dir == "free" {
            assert!(report.contains("nonnegative"));
        }
        let saved = root.join(dir);
        let source = fs::read_to_string(saved.join(file)).unwrap();
        assert!(source.contains(expected));
        assert_eq!(saved.join("candidate.qw").exists(), status == 0);
        let check = invoke(&saved, &["test", file, "--typed"], "", status);
        assert!(report.contains(check.lines().last().unwrap()));
        assert!(invoke(root, &["demo", "--out", dir], "5\n", 2).contains("already exists"));
        assert_eq!(fs::read_to_string(saved.join(file)).unwrap(), source);
    }
}

#[test]
fn manifest_is_explicit_for_new_projects_and_never_grants_reads_by_import() {
    let Scratch(ref root) = Scratch::new();
    invoke(root, &["new", "Привет Qwain", "--project"], "", 0);
    let dir = root.join("Привет Qwain");
    assert!(dir.join("qwain.toml").is_file());
    assert_eq!(invoke(&dir, &["run"], "", 0), "Hello, Qwain!\n");
    assert_eq!(
        invoke(&dir, &["project", "--agent"], "", 0).trim(),
        r#"{"schema":"qwain.agent.v1","files":[]}"#
    );
    assert!(invoke(root, &["new", "Привет Qwain", "--project"], "", 2).contains("already exists"));
    fs::write(
        dir.join("qwain.toml"),
        "[project]\nentry='main.qw'\nmodules=['missing.qw']\n[agent]\nread=['main.qw']",
    )
    .unwrap();
    assert!(invoke(&dir, &["project", "--agent"], "", 0).contains("greeting"));
    assert!(invoke(&dir, &["run"], "", 2).contains("missing.qw"));
    fs::write(
        dir.join("qwain.toml"),
        "[project]\nentry='main.qw'\n[agent]\nread=['private.qw']",
    )
    .unwrap();
    assert!(invoke(&dir, &["project", "--agent"], "", 2).contains("agent.scope"));
    assert!(invoke(&dir, &["run"], "", 2).contains("manifest.agent_scope"));
    assert_eq!(invoke(&dir, &["run", "main.qw"], "", 0), "Hello, Qwain!\n");
}

#[cfg(unix)]
#[test]
fn manifest_rejects_linked_sources_and_directories() {
    use std::os::unix::fs::symlink;
    let Scratch(ref root) = Scratch::new();
    let dir = root.join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(root.join("private.qw"), "fn private() -> int:\n\treturn 42").unwrap();
    symlink(root.join("private.qw"), dir.join("file.qw")).unwrap();
    symlink(root, dir.join("other")).unwrap();
    for path in ["file.qw", "other/private.qw"] {
        fs::write(
            dir.join("qwain.toml"),
            format!("[project]\nentry='{path}'\n[agent]\nread=['{path}']"),
        )
        .unwrap();
        assert!(invoke(&dir, &["project"], "", 2).contains("manifest.link"));
        assert!(invoke(&dir, &["project", "--agent"], "", 2).contains("agent.scope"));
    }
    symlink(dir.join("qwain.toml"), root.join("qwain.toml")).unwrap();
    assert!(invoke(root, &["project"], "", 2).contains("manifest.link"));
}

#[test]
fn view_and_program_input_permissions_are_separate() {
    let Scratch(ref root) = Scratch::new();
    fs::write(
        root.join("qwain.toml"),
        "[project]\nentry='main.qw'\n[agent]\nread=['main.qw']",
    )
    .unwrap();
    fs::write(
        root.join("main.qw"),
        r#"fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let path = runtime.args.get(0) else return Err("Missing path")
	let lines = runtime.files.read_lines(path) else return
	return runtime.out.write(lines[0])
"#,
    )
    .unwrap();
    assert!(invoke(root, &["project", "--list"], "", 0).contains("agent.read  main.qw"));
    for flags in [&[][..], &["--typed"][..]] {
        for args in [&["main.qw"][..], &["--", "main.qw"][..]] {
            let cmd = [&["run", "."][..], flags, args].concat();
            assert!(invoke(root, &cmd, "", 1).contains("effect.read_denied"));
        }
        let cmd = [
            &["run", "."][..],
            flags,
            &["--allow-read", "main.qw", "--", "main.qw"],
        ]
        .concat();
        assert!(invoke(root, &cmd, "", 0).starts_with("fn main()"));
    }
}

#[test]
fn installer_is_idempotent_and_refuses_to_replace_other_files() {
    let Scratch(ref root) = Scratch::new();
    let profile = root.join("Test User");
    let (key, file) = if cfg!(windows) {
        ("LOCALAPPDATA", profile.join("Qwain/bin/qwain.exe"))
    } else {
        ("HOME", profile.join(".local/bin/qwain"))
    };
    let run = |arg: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(root)
            .env(key, &profile)
            .env("PATH", "")
            .args(["install", "--no-path"])
            .args(arg)
            .output()
            .unwrap()
    };
    // A similarly named VSIX in the current folder cannot be installed.
    fs::write(root.join("qwain-vscode-0.17.0.vsix"), b"other").unwrap();
    for invalid in [&["--vscode"], &["--no-path"], &["--force"]] {
        assert!(!run(invalid).status.success());
        assert!(!profile.exists());
    }
    for _ in 0..2 {
        let out = run(&[]);
        assert!(out.status.success(), "{out:?}");
        assert!(Command::new(&file)
            .arg("--version")
            .output()
            .unwrap()
            .status
            .success());
    }
    fs::write(&file, b"local edit").unwrap();
    assert!(!run(&[]).status.success());
    assert_eq!(fs::read(&file).unwrap(), b"local edit");
}

#[test]
fn audit_only_visits_the_selected_entry_and_never_runs_main() {
    let Scratch(ref root) = Scratch::new();
    fs::write(
        root.join("qwain.toml"),
        "[project]\nentry = \"app.qw\"\nmodules = [\"math.qw\"]\n[entries]\nother = \"other.qw\"\n",
    )
    .unwrap();
    fs::write(root.join("app.qw"), "import math.score\nfn main() -> Result[Unit, IoError] uses [console.write]:\n\treturn runtime.out.write(\"should not print\")").unwrap();
    let math = "pub fn score(n: int in 0..=1) -> int where result >= 0:\n\treturn n\n";
    fs::write(root.join("math.qw"), math).unwrap();
    fs::write(
        root.join("other.qw"),
        "fn bad(n: int) -> int where result > 0:\n\treturn n",
    )
    .unwrap();
    let output = invoke(root, &["audit", ".", "--json"], "", 0);
    assert_eq!(output, invoke(root, &["audit", "--json"], "", 0));
    assert_eq!(output.lines().count(), 1);
    assert!(
        output.contains(r#""status":"no_counterexample","probes":2"#),
        "{output}"
    );
    assert!(output.contains(r#""path":"math.qw","function":"score""#));
    assert!(!output.contains("should not print") && !output.contains("other.qw"));
    let other = invoke(root, &["audit", ".", "--entry", "other", "--json"], "", 1);
    assert!(
        other.contains(r#""code":"contract.failed","call":"bad(0)""#),
        "{other}"
    );
    assert!(!other.contains("math.qw"));
    assert_eq!(fs::read_to_string(root.join("math.qw")).unwrap(), math);
    assert!(
        invoke(root, &["audit", "math.qw", "--entry", "other"], "", 2)
            .contains("audit.manifest_required")
    );
    assert!(
        invoke(root, &["audit", ".", "--allow-read", "math.qw"], "", 2).contains("audit.options")
    );
    fs::write(root.join("plain.qw"), "fn f(n: int) -> int:\n\treturn n").unwrap();
    assert!(invoke(root, &["audit", "plain.qw"], "", 2).contains("audit.no_rules"));
}

#[test]
fn confirm_a_record_counterexample_on_the_same_snapshot_then_test_a_fix() {
    let dir = Scratch::new();
    let root = &dir.0;
    let path = root.join("pair.qw");
    let source = include_str!("../../../examples/shop/pair.qw")
        .replace('\t', "    ")
        .replace('\n', "\r\n");
    fs::write(&path, &source).unwrap();
    let observed = invoke(root, &["audit", "pair.qw", "--json"], "", 1);
    assert!(observed.contains(r#""record":"Player","fields":{"points":3,"active":true}"#));
    assert!(observed.contains("qualify(Player(3, true), Player(7, true))"));
    let ask = ["audit", "pair.qw", "--ask", "qualify", "--json"];
    let question = invoke(root, &ask, "", 0);
    assert!(question.contains("(Player(3, true), Player(7, true)) => ?"));
    assert!(!question.contains("actual"));
    let revision = question
        .split("\"revision\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let reply = |rev: &str, answer: &str, code| {
        invoke(
            root,
            &[
                "audit", "pair.qw", "--ask", "qualify", "--expect", rev, "--answer", answer,
                "--out", "review", "--json",
            ],
            "",
            code,
        )
    };
    fs::write(&path, format!("{source}# changed\r\n")).unwrap();
    assert!(reply(revision, "true", 2).contains("question.stale_revision"));
    fs::write(&path, &source).unwrap();
    assert!(reply(&format!("{revision}0"), "true", 2).contains("question.stale_revision"));
    assert!(reply(revision, "false", 2).contains("example.conflict"));
    assert!(reply(revision, "true\n    return false", 2).contains("literal"));
    assert!(!root.join("review").exists());
    assert!(reply(revision, "true", 0).contains(r#""status":"fails""#));
    let out = "review/requirements.qw";
    let requirements = fs::read_to_string(root.join(out)).unwrap();
    assert_eq!(
        source,
        requirements.replace("        (Player(3, true), Player(7, true)) => true\r\n", "")
    );
    invoke(root, &["test", out, "--typed"], "", 1);
    let fixed = requirements.replace(
        "a.points >= 7 and b.points >= 3",
        "((a.points >= 7 and b.points >= 3) or (b.points >= 7 and a.points >= 3))",
    );
    fs::write(root.join(out), fixed).unwrap();
    invoke(root, &["test", out, "--typed"], "", 0);
    invoke(root, &["audit", out], "", 0);
    invoke(root, &["audit", out, "--ask", "qualify", "--json"], "", 2);
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}
