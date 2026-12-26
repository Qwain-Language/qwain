use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qwain-start-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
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
        if status == 1 && args[0] == "test" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("example.mismatch"));
        } else {
            assert!(out.stderr.is_empty(), "{out:?}");
        }
        String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n")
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
