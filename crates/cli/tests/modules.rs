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
