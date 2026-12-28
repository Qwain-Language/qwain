mod common;
#[path = "deps/probe.rs"]
mod probe;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/postage");
const RATES: &str = "vendor/postage/rates.qw";
const PRICE: &str = "vendor/postage/price.qwain";
const PIN: &[&str] = &["deps", "pin", "postage", "0.1.0", "packages/original"];
const RESTORE: &[&str] = &["deps", "restore"];

struct Demo(PathBuf);

impl Demo {
    fn new() -> Self {
        let demo = Self(common::temp_dir("deps"));
        for name in ["main.qw", "offer.qw", "qwain.toml", "qwain.lock"] {
            fs::copy(Path::new(DEMO).join(name), demo.0.join(name)).unwrap();
        }
        for dir in ["original", "higher", "strict", "capped"] {
            for file in ["price.qwain", "rates.qw"] {
                let name = format!("packages/{dir}/{file}");
                demo.write(
                    &name,
                    &fs::read_to_string(Path::new(DEMO).join(&name)).unwrap(),
                );
            }
        }
        demo
    }

    fn write(&self, name: &str, body: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        self.input(args, code, b"")
    }

    fn input(&self, args: &[&str], code: i32, input: &[u8]) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .args(args)
            .current_dir(&self.0)
            .env("PATH", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        if args.last() == Some(&"--json") || args.last() == Some(&"--agent") {
            assert_eq!(stdout.lines().count(), 1, "{args:?} {stdout}");
            assert!(!stdout.contains(&self.0.to_string_lossy().to_string()));
            return stdout;
        }
        stdout + &String::from_utf8(out.stderr).unwrap()
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn pin_once_then_restore_from_the_exact_bytes_without_a_toolchain() {
    let d = Demo::new();
    let lock = d.read("qwain.lock");
    fs::remove_file(d.0.join("qwain.lock")).unwrap();
    assert!(d.run(&["deps", "--json"], 2).contains("deps.lock_missing"));
    assert!(d.run(&["project", "--agent"], 0).contains("offer.qw"));
    assert!(d.run(PIN, 0).contains("Pinned"));
    assert_eq!(d.read("qwain.lock"), lock);
    d.run(PIN, 0);
    assert!(d.run(&["check"], 2).contains("qwain deps restore"));
    let missing = d.run(&["deps", "--json"], 1);
    assert!(missing.contains(r#""actual":null"#) && missing.contains("postage"));
    assert!(!d.0.join("vendor").exists());
    d.run(RESTORE, 0);
    assert_eq!(d.run(&["run"], 0), "Fee 0");
    assert!(d.run(&["test", "--typed"], 0).contains("4/4"));
    let verified = d.run(&["deps", ".", "--json"], 0);
    assert_eq!(verified.matches(r#""state":"verified""#).count(), 2);
    for line in lock.lines().skip(2) {
        let hash = line.split_whitespace().next().unwrap();
        assert_eq!(verified.matches(hash).count(), 2);
    }
    fs::rename(d.0.join("packages"), d.0.join("away")).unwrap();
    d.run(RESTORE, 0);
    assert_eq!(d.run(&["run", "--typed"], 0), "Fee 0");
    assert_eq!(d.run(&["deps", "--json"], 0), verified);
}

#[test]
fn changed_source_local_edits_and_reused_versions_are_distinct() {
    let d = Demo::new();
    let lock = d.read("qwain.lock");
    let source = "packages/original/rates.qw";
    let good = d.read(source);
    // Byte checks also cover line endings. The last bad file stops the first copy.
    d.write(source, &good.replace('\n', "\r\n"));
    assert!(d.run(RESTORE, 2).contains("deps.source_mismatch"));
    assert!(d.run(PIN, 2).contains("deps.version_conflict"));
    assert!(!d.0.join("vendor").exists());
    d.write(source, &good);
    d.run(RESTORE, 0);
    assert!(d
        .run(
            &["deps", "preview", "postage", "0.1.0", "packages/higher"],
            2
        )
        .contains("deps.version_conflict"));
    assert!(d
        .run(&["deps", "pin", "postage", "0.2.0", "packages/higher"], 2)
        .contains("deps.already_pinned"));
    d.write(RATES, "# local work");
    for cmd in [
        &["check"][..],
        &["test"],
        &["run"],
        &["project", "--sources"],
        &["project", "--test"],
        &["why", "checkout(50)", "--graph"],
        &["deps", "preview", "postage", "0.2.0", "packages/higher"],
    ] {
        assert!(d.run(cmd, 2).contains("deps.modified"), "{cmd:?}");
    }
    fs::remove_file(d.0.join(PRICE)).unwrap();
    let report = d.run(&["deps", "restore", "--json"], 1);
    assert!(report.contains("modified") && report.contains("missing"));
    assert!(!d.0.join(PRICE).exists());
    assert_eq!(d.read(RATES), "# local work");
    assert_eq!(d.read("qwain.lock"), lock);
    fs::rename(d.0.join(RATES), d.0.join("my-edits.qw")).unwrap();
    d.run(RESTORE, 0);
    assert_eq!(d.read(RATES), good);
    assert_eq!(d.read("my-edits.qw"), "# local work");
    let bytes = [255, 254, 0, 9];
    fs::write(d.0.join(RATES), bytes).unwrap();
    assert!(d
        .run(&["deps", "restore", "--json"], 1)
        .contains("modified"));
    assert_eq!(fs::read(d.0.join(RATES)).unwrap(), bytes);
}

#[test]
fn defaults_reach_current_orders_and_a_comparison_reaches_the_archive_too() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let lock = d.read("qwain.lock");
    let preview = |dir: &str, options: &[&str], code| {
        d.run(
            &[&["deps", "preview", "postage", "0.2.0", dir][..], options].concat(),
            code,
        )
    };
    let static_report = preview("packages/higher", &[], 0);
    assert!(static_report.contains("main.main -> main.checkout -> offer.quote -> vendor.postage.price.shipping -> vendor.postage.rates.free (default threshold)"), "{static_report}");
    assert!(static_report.contains("Examples not run") && !static_report.contains("archived"));
    assert_eq!(
        static_report.matches("vendor.postage.rates.free").count(),
        1
    );
    assert!(static_report.contains("offer.quote  examples at 6,7"));
    let higher = preview("packages/higher", &["--test", "--json"], 1);
    assert_eq!(higher.matches(r#""chain":["#).count(), 5);
    assert!(higher.contains(r#""passed":4,"total":4"#));
    assert!(higher.contains(r#""passed":2,"total":4"#));
    assert!(higher.contains(r#""executed":3,"reused":1"#));
    assert!(higher.contains(r#""inputs":[50],"expected":"Fee 0","actual":"Fee 5""#));
    assert!(!higher.contains("offer.earlier") && !higher.contains("price.archived"));
    let strict = preview("packages/strict", &["--test", "--out", "blocked"], 1);
    assert!(strict.contains("offer.earlier -> vendor.postage.price.archived"));
    assert!(strict.contains("quote(50)") && strict.contains("1/4 examples passed"));
    assert!(!d.0.join("blocked").exists());
    assert_eq!(d.read("qwain.lock"), lock);
    assert_eq!(d.run(&["run"], 0), "Fee 0");
}

#[test]
fn an_explicit_review_is_a_separate_restorable_project_with_no_extra_files() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let lock = d.read("qwain.lock");
    d.write("packages/strict/hidden.qw", "# never declared");
    d.write("packages/strict/install.sh", "exit 1");
    d.write("secret.txt", "private");
    let rate = d.read(RATES).replace(">= threshold", "> threshold - 1");
    d.write("packages/strict/rates.qw", &rate);
    let args = [
        "deps",
        "preview",
        "postage",
        "0.1.1",
        "packages/strict",
        "--test",
        "--out",
        "review",
        "--json",
    ];
    assert!(d.run(&args, 0).contains(r#""exported":true"#));
    assert!(d.run(&args, 2).contains("deps.new_directory"));
    for file in [
        "secret.txt",
        "packages/strict/hidden.qw",
        "packages/strict/install.sh",
        "packages/original",
    ] {
        assert!(!d.0.join("review").join(file).exists());
    }
    assert!(d
        .read("review/qwain.lock")
        .contains("0.1.1 packages/strict"));
    assert_eq!(d.read("review/qwain.toml"), d.read("qwain.toml"));
    assert_eq!(d.read("qwain.lock"), lock);
    assert_ne!(d.read(RATES), rate);
    fs::remove_file(d.0.join("review").join(RATES)).unwrap();
    d.run(&["deps", "review", "restore"], 0);
    assert_eq!(d.read("review/vendor/postage/rates.qw"), rate);
    assert_eq!(
        d.run(&["project", "--agent"], 0),
        d.run(&["project", "review", "--agent"], 0)
    );
    d.run(&["test", "review", "--typed"], 0);
}

#[test]
fn the_lock_cannot_add_paths_or_expand_agent_access() {
    let d = Demo::new();
    let lock = d.read("qwain.lock");
    let export = d.run(&["project", "--agent"], 0);
    assert!(export.contains("offer.qw") && !export.contains("pub fn free"));
    for broken in [
        lock.replace("packages/original", "../outside"),
        lock.replace("packages/original", "vendor/postage"),
        lock.replace("packages/original", "C:/work"),
        lock.replace("  rates.qw", "  ../main.qw"),
        lock.replace("  rates.qw", "  price.qwain"),
        lock.replace("package postage", "package unknown"),
        lock.replace("e3f29", "bad"),
        lock.clone() + "unlisted\n",
    ] {
        d.write("qwain.lock", &broken);
        d.run(RESTORE, 2);
        assert_eq!(d.run(&["project", "--agent"], 0), export);
    }
    assert!(!d.0.join("vendor").exists());
    d.write("qwain.lock", &lock);
    d.run(RESTORE, 0);
    let workspace = d.run(&["project", "--sources", "--json"], 0);
    assert!(
        workspace.contains(r#""pinned":["vendor/postage/price.qwain","vendor/postage/rates.qw"]"#)
    );
    d.write(
        "qwain.toml",
        &d.read("qwain.toml")
            .replace("read = [\"offer.qw\"]", &format!("read = [\"{RATES}\"]")),
    );
    let limited = d.run(&["project", "--agent"], 0);
    assert!(limited.contains("pub fn free") && !limited.contains("pub fn archived"));
    d.write(RATES, "edited");
    let denied = d.run(&["project", "--agent"], 2);
    assert!(
        denied.contains("agent.scope") && !denied.contains("edited") && !denied.contains("postage")
    );
}

#[test]
fn no_restore_or_preview_implies_a_runtime_capability() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let source = d.read(RATES);
    for cmd in [&["run"][..], &["run", "--typed"]] {
        d.write(
            "main.qw",
            r#"import offer.quote

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let data = runtime.files.read_text("vendor/postage/rates.qw") else return
    return runtime.out.write(data)
"#,
        );
        assert!(d.run(cmd, 1).contains("effect.read_denied"));
        assert_eq!(d.run(&[cmd, &["--allow-read", RATES]].concat(), 0), source);
        d.write(
            "main.qw",
            r#"import offer.quote

fn main() -> Result[Unit, IoError] uses [files.save]:
    return runtime.files.save("vendor/postage/rates.qw", "local")
"#,
        );
        assert!(d.run(cmd, 1).contains("effect.save_denied"));
        assert_eq!(d.read(RATES), source);
    }
}

#[test]
fn failed_analysis_and_failing_examples_cannot_approve_a_review() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let p = "packages/strict/rates.qw";
    let args = [
        "deps",
        "preview",
        "postage",
        "0.2.0",
        "packages/strict",
        "--test",
        "--out",
        "review",
        "--json",
    ];
    d.write(
        p,
        &format!("import vendor.postage.price.shipping\n\n{}", d.read(RATES)),
    );
    assert!(d.run(&args, 2).contains("import.cycle"));
    d.write(
        p,
        &format!("{}\nfn extra() -> int:\n\treturn 42\n", d.read(RATES)),
    );
    let structural = d.run(&args, 1);
    assert!(
        structural.contains("project.structure_changed")
            && structural.contains(r#""complete":false"#)
    );
    assert!(structural.contains(r#""executed":4,"reused":0"#));
    d.write(
        p,
        &d.read(RATES).replace(
            "\treturn total",
            "\texamples:\n\t\t50 => false\n\n\treturn total",
        ),
    );
    let no_run = d.run(&[&args[..5], &["--json"]].concat(), 0);
    assert!(
        no_run.contains(r#""tests":null"#)
            && no_run.contains(r#""changed_examples":["vendor.postage.rates.free"]"#)
    );
    let ran = d.run(&args, 1);
    assert!(ran.contains(r#""passed":4,"total":5"#));
    assert!(!d.0.join("review").exists());
    d.run(&["test"], 0);
}

#[test]
fn an_interrupted_writer_never_exposes_unverified_bytes_or_replaces_a_local_edit() {
    let d = Demo::new();
    let pending = "vendor/postage/.qwain-rates.qw.pending";
    d.write(pending, "partial");
    assert!(d.run(RESTORE, 2).contains("save.busy"));
    assert_eq!(d.read(pending), "partial");
    assert!(!d.0.join(RATES).exists());
    assert!(d.run(&["run"], 2).contains("deps.missing"));
    fs::remove_file(d.0.join(pending)).unwrap();
    d.run(RESTORE, 0);
    assert_eq!(d.run(&["run"], 0), "Fee 0");
}

#[test]
fn every_package_and_only_its_declared_files_must_be_pinned_together() {
    let d = Demo::new();
    fs::remove_file(d.0.join("qwain.lock")).unwrap();
    d.write(
        "qwain.toml",
        &d.read("qwain.toml")
            .replace("[agent]", "extra = ['nested/points.qw']\n[agent]"),
    );
    d.write(
        "packages/extra/nested/points.qw",
        "pub fn points() -> int:\n\treturn 1",
    );
    assert!(d.run(PIN, 2).contains("deps.packages"));
    assert!(d
        .run(&[PIN, &PIN[2..]].concat(), 2)
        .contains("deps.duplicate"));
    assert!(!d.0.join("qwain.lock").exists());
    d.run(&[PIN, &["extra", "1.0", "packages/extra"]].concat(), 0);
    d.run(RESTORE, 0);
    assert!(d.0.join("vendor/extra/nested/points.qw").is_file());
    assert!(!d.run(&["project", "--agent"], 0).contains("points"));
    let scope = d.run(
        &[
            "deps",
            "preview",
            "extra",
            "1.1",
            "packages/extra",
            "--json",
        ],
        0,
    );
    assert!(scope.contains(r#""unreachable":["vendor/extra/nested/points.qw"]"#));
    assert!(scope.contains(r#""impact":[]"#));
    assert!(d
        .run(&["deps", "preview", "extra", "1.1", "../escape"], 2)
        .contains("deps.source_path"));
}

#[test]
fn no_lock_is_required_for_an_ordinary_vendor_directory() {
    let d = Demo::new();
    d.write(
        "qwain.toml",
        "[project]\nentry = 'main.qw'\nmodules = ['vendor/lib.qw']\n",
    );
    d.write(
        "main.qw",
        "import vendor.lib.answer\n\nfn result() -> int:\n\treturn answer()\n",
    );
    d.write("vendor/lib.qw", "pub fn answer() -> int:\n\treturn 42\n");
    d.write("qwain.lock", "unrelated");
    assert!(d.run(&["deps", "--json"], 0).contains(r#""packages":[]"#));
    assert!(!d
        .run(&["project", "--sources", "--json"], 0)
        .contains("pinned"));
    d.run(&["check"], 0);
}

#[cfg(unix)]
#[test]
fn linked_sources_destinations_and_locks_cannot_extend_the_project() {
    use std::os::unix::fs::symlink;
    let d = Demo::new();
    let dir = &d.0;
    fs::rename(dir.join("packages"), dir.join("private")).unwrap();
    symlink("private", dir.join("packages")).unwrap();
    assert!(d.run(RESTORE, 2).contains("manifest.link"));
    fs::remove_file(dir.join("packages")).unwrap();
    fs::rename(dir.join("private"), dir.join("packages")).unwrap();
    fs::create_dir(dir.join("unrelated")).unwrap();
    symlink("unrelated", dir.join("vendor")).unwrap();
    assert!(d.run(RESTORE, 2).contains("manifest.link"));
    assert_eq!(fs::read_dir(dir.join("unrelated")).unwrap().count(), 0);
    fs::remove_file(dir.join("vendor")).unwrap();
    fs::rename(dir.join("qwain.lock"), dir.join("copy")).unwrap();
    symlink("copy", dir.join("qwain.lock")).unwrap();
    assert!(d.run(RESTORE, 2).contains("manifest.link"));
}
