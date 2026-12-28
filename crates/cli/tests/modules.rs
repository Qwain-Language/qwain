use std::process::Command;

const MAIN: &str = "examples/modules/main.qwain";
const LIB: &str = "examples/modules/tournament/score.qw";

fn run(args: &[&str], exit: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(exit), "{args:?} {stdout} {stderr}");
    if exit == 0 {
        assert!(stderr.is_empty());
        stdout
    } else {
        assert!(stdout.is_empty());
        stderr
    }
}

#[test]
fn an_import_does_not_open_an_existing_neighbor_or_read_grant() {
    for args in [
        vec!["run", MAIN],
        vec!["run", MAIN, "--typed", "--allow-read", LIB],
        vec!["run", MAIN, "--", "--module", LIB],
        vec!["test", MAIN, "--typed"],
    ] {
        assert!(run(&args, 2).contains("import.unknown tournament.score.report"));
    }
    assert!(
        run(&["check", MAIN, "--module", "examples/warehouse.qw"], 2)
            .contains("module.outside_root")
    );
    assert!(run(&["check", MAIN, "--module", LIB, "--module", LIB], 2).contains("module.duplicate"));
}

#[test]
fn project_runs_and_ir_names_the_source_module() {
    for flag in [vec![], vec!["--typed"]] {
        let mut args = vec!["run", MAIN];
        args.extend(flag);
        args.extend(["--module", LIB]);
        assert_eq!(run(&args, 0), "Анна — прошла отбор");
        args[0] = "test";
        assert_eq!(run(&args, 0).trim(), "2/2 examples passed");
    }
    assert_eq!(
        run(&["test", LIB, "--typed"], 0).trim(),
        "2/2 examples passed"
    );
    assert!(run(&["ir", MAIN, "announce", "--module", LIB], 0)
        .contains("calls tournament.score.report (line 6)"));
    assert!(run(&["check", MAIN, "--module", LIB], 0).contains("checked: 2 functions"));
}

mod common;

#[test]
fn explicit_module_root_only_changes_logical_names_of_listed_files() {
    use std::fs;
    let dir = common::temp_dir("module-base");
    fs::create_dir(dir.join("sim")).unwrap();
    fs::write(
        dir.join("sim/price.qw"),
        "pub fn price() -> int:\n\treturn 1000\n",
    )
    .unwrap();
    fs::write(dir.join("sim/total.qw"),"import sim.price.price\npub fn total(n: int) -> int:\n\texamples:\n\t\t2 => 2000\n\treturn n * price()\n").unwrap();
    let call = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    let old = call(&["check", "sim/total.qw", "--module", "sim/price.qw"], 2);
    assert!(old.contains("Explicit modules [price]") && old.contains("--module-root"));
    assert!(call(&["check", "sim/total.qw", "--module-root", "."], 2).contains("import.unknown"));
    assert!(call(
        &[
            "test",
            "sim/total.qw",
            "--typed",
            "--module-root",
            ".",
            "--module",
            "sim/price.qw"
        ],
        0
    )
    .contains("1/1"));
    assert!(call(
        &[
            "why",
            "sim/total.qw",
            "total(2)",
            "--module-root",
            ".",
            "--module",
            "sim/price.qw"
        ],
        0
    )
    .contains("2000"));
    fs::write(dir.join("other.qw"), "pub fn other() -> int:\n\treturn 1").unwrap();
    for args in [
        [
            "check",
            "sim/total.qw",
            "--module-root",
            "sim",
            "--module",
            "other.qw",
        ],
        [
            "check",
            "other.qw",
            "--module-root",
            "sim",
            "--module",
            "sim/price.qw",
        ],
    ] {
        assert!(call(&args, 2).contains("module.outside_root"));
    }
    fs::remove_dir_all(dir).unwrap();
}
