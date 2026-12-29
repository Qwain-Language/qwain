use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const MAIN: &str = include_str!("../../../examples/league/main.qw");
const RULES: &str = include_str!("../../../examples/league/cup/rules.qw");
const ROUND: &str = include_str!("../../../examples/league/cup/round.qwain");

fn run(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .args(args)
        .current_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/league"
        ))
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
    child.wait_with_output().unwrap()
}
fn frame(path: &str, source: &str) -> String {
    format!("{path} {}\n{source}", source.len())
}
fn inputs() -> String {
    frame("main.qw", MAIN) + &frame("cup/rules.qw", RULES) + &frame("cup/round.qwain", ROUND)
}

#[test]
fn cli_and_editor_return_identical_indices_without_absolute_names() {
    let args = [
        "project",
        "main.qw",
        "--module",
        "cup/round.qwain",
        "--module",
        "cup/rules.qw",
    ];
    let command = |flags: &[&str]| run(&[&args[..], flags].concat(), "");
    let cli = command(&["--json"]);
    let editor = run(&["ide", "project"], &inputs());
    assert!(cli.status.success() && editor.status.success());
    assert_eq!(cli.stdout, editor.stdout);
    let index = String::from_utf8(cli.stdout).unwrap();
    assert!(index.contains(r#""schema":"qwain.project.v1""#));
    assert!(index.contains(r#""omitted":["passing"]"#));
    assert!(!index.contains(env!("CARGO_MANIFEST_DIR")));
    let limited = command(&["--impact", "cup.rules.qualifies", "--default", "passing"]);
    let text = String::from_utf8(limited.stdout).unwrap();
    assert!(text.contains("main.invitation -> cup.round.current -> cup.rules.qualifies"));
    assert!(!text.contains("previous"));
    let tests = command(&["--test", "--json"]);
    assert!(tests.status.success());
    assert!(String::from_utf8(tests.stdout)
        .unwrap()
        .contains(r#""passed":7,"total":7"#));
}

#[test]
fn no_disk_fallback_and_no_forged_lengths_or_paths() {
    let rejected = |input: &str, code: &str| {
        let out = run(&["ide", "project"], input);
        assert_eq!(out.status.code(), Some(2));
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(code), "{text}");
    };
    rejected(&frame("main.qw", MAIN), "import.unknown");
    rejected(&frame("../escape.qw", MAIN), "module.path");
    rejected("x.qw 1\né", "project.frame");
    rejected("x.qw 65537\n", "limit.source");
    rejected(&(inputs() + &frame("main.qwain", MAIN)), "module.duplicate");
    rejected(&(inputs() + &"x.qw 0\n".repeat(30)), "limit.modules");
    let outside = run(
        &["project", "main.qw", "--module", "../records.qw", "--json"],
        "",
    );
    assert_eq!(outside.status.code(), Some(2));
    assert!(String::from_utf8(outside.stdout)
        .unwrap()
        .contains("outside_root"));
}

#[test]
fn inspect_is_static_and_only_explicit_examples_run_against_unsaved_sources() {
    let dirty = inputs().replace("= 70)", "= 75)");
    let result = run(&["ide", "project", "test", "main.qw", "7"], &dirty);
    assert!(result.status.success());
    assert!(String::from_utf8(result.stdout)
        .unwrap()
        .contains(r#""actual":"Try again""#));
    let unused = run(
        &["ide", "project", "test", "unused.qw"],
        &(inputs() + &frame("unused.qw", ROUND)),
    );
    assert_eq!(unused.status.code(), Some(2));
    let dangerous = frame(
        "app.qw",
        "fn fail(n: int) -> int:\n\texamples:\n\t\t0 => 1\n\treturn 1 // n",
    );
    assert!(run(&["ide", "project"], &dangerous).status.success());
    assert_eq!(
        run(&["ide", "project", "test", "app.qw"], &dangerous)
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn folder_commands_use_one_manifest_and_allow_an_explicit_file_override() {
    for args in [
        &["project", "--test"][..],
        &["test"],
        &["test", "--typed"],
        &["test", "qwain.toml", "--typed"],
        &["project", ".", "--test"],
    ] {
        let out = run(args, "");
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("7/7 examples passed"));
    }
    assert_eq!(
        run(&["project", "--json"], "").stdout,
        run(&["ide", "project"], &inputs()).stdout
    );
    assert_eq!(run(&["run"], "").stdout, b"Welcome");
    assert_eq!(
        run(&["run", ".", "--entry", "history", "--typed"], "").stdout,
        b"Qualified last year"
    );
    assert!(run(&["check", "--entry", "history"], "").status.success());
    assert!(
        run(&["why", "outcome(70)", "--entry", "history", "--graph"], "")
            .status
            .success()
    );
    assert_eq!(
        run(&["test", "--entry", "missing"], "").status.code(),
        Some(2)
    );
    assert_eq!(run(&["check", "main.qw"], "").status.code(), Some(2));
    assert_eq!(
        run(&["project", "--module", "cup/rules.qw"], "")
            .status
            .code(),
        Some(2)
    );
    let out = run(
        &["project", "--entry", "history", "--sources", "--json"],
        "",
    );
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains(r#""schema":"qwain.workspace.v1","entry":"history.qw""#));
    assert!(!report.contains("invitation"));
    assert!(report.contains("previous"));
}

#[test]
fn agent_export_never_expands_a_request_into_an_index_or_tests() {
    let exported = run(&["project", "--agent"], "");
    let report = String::from_utf8(exported.stdout).unwrap();
    assert!(report.starts_with(r#"{"schema":"qwain.agent.v1","files":[{"path":"cup/rules.qw","#));
    assert!(report.contains("qualifies"));
    for secret in [
        "invitation",
        "previous",
        "history",
        "main.qw",
        "round.qwain",
    ] {
        assert!(!report.contains(secret), "{secret}");
    }
    for opt in ["--test", "--sources", "--module", "--impact", "--entry"] {
        let bad = run(&["project", "--agent", opt, "--json"], "");
        assert_eq!(bad.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&bad.stdout).trim(),
            r#"{"schema":"qwain.agent.v1","error":"agent.scope"}"#
        );
    }
}

fn packet(data: &str) -> String {
    format!("{}\n{data}", data.len())
}

#[test]
fn persistent_project_sessions_match_fresh_indices_and_recover_after_a_bad_edit() {
    let source = inputs();
    let app = source.replace("Welcome", "Success");
    let broken = frame("main.qw", "not valid");
    let input = packet(&source) + &packet(&app) + &packet(&broken) + &packet(&source);
    let response = run(&["ide", "project", "session"], &input);
    assert!(response.status.success());
    let stdout = String::from_utf8(response.stdout).unwrap();
    let rows = stdout.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 4);
    for (i, s) in [(0, &source), (1, &app), (3, &source)] {
        let fresh = String::from_utf8(run(&["ide", "project"], s).stdout).unwrap();
        let base = fresh.trim_end().strip_suffix('}').unwrap();
        let reused = if i == 1 {
            r#"["cup/round.qwain","cup/rules.qw"]"#
        } else {
            "[]"
        };
        assert_eq!(rows[i], format!(r#"{base},"reused":{reused}}}"#));
    }
    assert!(rows[2].contains(r#""error":"#));
    for malformed in ["0\n", "999999999\n", "1", "3\nx", "test 1\nX", "-1\n"] {
        assert_eq!(
            run(&["ide", "project", "session"], malformed).status.code(),
            Some(2)
        );
    }
}

#[test]
fn deltas_track_the_import_closure_and_reset_after_entry_changes_or_errors() {
    let app = "import bridge.amount\nimport spare.offset\nfn total() -> int:\n\treturn amount() + offset()";
    let modules = frame(
        "bridge.qw",
        "import lib.leaf.value\npub fn amount() -> int:\n\treturn value()",
    ) + &frame("lib/leaf.qwain", "pub fn value() -> int:\n\treturn 1")
        + &frame(
            "spare.qw",
            "pub fn offset() -> int:\n\treturn 0\nfn broken() -> int:\n\tlet invalid = {}.get('key') else {}\n\treturn broken()",
        );
    let initial = frame("app.qw", app) + &modules;
    let edited = initial.replace("return 1", "return 2");
    // Keep spare.qw in the supplied buffers but drop its last import.
    let reduced = frame(
        "app.qw",
        "import bridge.amount\nfn total() -> int:\n\treturn amount()",
    ) + &modules.replace("return 1", "return 2");
    let switched = reduced.replacen("app.qw ", "other.qw ", 1);
    let data: String = [
        initial.as_str(),
        &initial,
        &edited,
        &reduced,
        &switched,
        "invalid",
        &switched,
    ]
    .into_iter()
    .map(packet)
    .collect();
    let response = run(&["ide", "project", "session", "--delta"], &data);
    assert!(response.status.success(), "{response:?}");
    let stdout = String::from_utf8(response.stdout).unwrap();
    let rows = stdout.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 7);
    for (i, source) in [(0, &initial), (4, &switched), (6, &switched)] {
        let fresh = String::from_utf8(run(&["ide", "project"], source).stdout).unwrap();
        let base = fresh.trim_end().strip_suffix('}').unwrap().replacen(
            "qwain.project.v1",
            "qwain.project.delta.v1",
            1,
        );
        assert_eq!(rows[i], format!(r#"{base},"reused":[]}}"#));
    }
    assert_eq!(
        rows[1],
        r#"{"schema":"qwain.project.delta.v1","entry":"app.qw","complete":false,"files":[],"reused":["app.qw","bridge.qw","lib/leaf.qwain","spare.qw"]}"#
    );
    assert!(rows[2].contains(r#""complete":false"#));
    for path in ["app.qw", "bridge.qw", "lib/leaf.qwain"] {
        assert!(
            rows[2].contains(&format!(r#""path":"{path}""#)),
            "{}",
            rows[2]
        );
    }
    assert!(!rows[2].contains(r#""path":"spare.qw""#));
    assert!(rows[2].ends_with(r#""reused":["spare.qw"]}"#));
    assert!(rows[3].contains(r#""complete":true,"files":[{"path":"app.qw""#));
    assert_eq!(rows[3].matches(r#""path":"#).count(), 1);
    assert!(!rows[3].contains("spare.qw"));
    assert!(rows[3].ends_with(r#""reused":["bridge.qw","lib/leaf.qwain"]}"#));
    assert_eq!(
        rows[5],
        r#"{"schema":"qwain.project.v1","error":"project.frame"}"#
    );
}

#[test]
fn delta_is_an_analysis_only_session_option() {
    for flags in [
        ["--delta", "--test"],
        ["--test", "--delta"],
        ["--delta", "--delta"],
    ] {
        let bad = run(&["ide", "project", "session", flags[0], flags[1]], "");
        assert_eq!(bad.status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn example_session_is_explicit_and_never_extends_agent_access() {
    let source = inputs();
    let changes = source.replace("= 70)", "= 75)");
    let input = packet(&source) + &packet(&source) + &packet(&changes);
    let report = run(&["ide", "project", "session", "--test"], &input);
    assert!(report.status.success());
    let lines = String::from_utf8(report.stdout).unwrap();
    let rows = lines.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].ends_with(r#""executed":7,"reused":0}"#));
    assert!(rows[1].ends_with(r#""executed":0,"reused":7}"#));
    assert!(rows[2].ends_with(r#""executed":4,"reused":3}"#));
    assert!(rows[2].contains(r#""passed":4,"total":7"#));
    let disk = run(&["project", "--test", "--session", "--json"], "\nq\n");
    assert_eq!(
        String::from_utf8(disk.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        &rows[..2]
    );
    let denied = run(&["project", "--test", "--session", "--agent"], "");
    assert_eq!(denied.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(denied.stdout).unwrap().trim(),
        r#"{"schema":"qwain.agent.v1","error":"agent.scope"}"#
    );
}
