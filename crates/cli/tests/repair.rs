mod common;

use std::{fs, path::PathBuf, process::Command};

const SOURCE: &str = "fn admit(age: int) -> bool:\r\n\texamples:\r\n\
\t\t17 => false\r\n\t\t18 => true\r\n\t\t19 => true\r\n\
\t# Проверка\r\n\treturn age > 18  # age > 18\r\n";

struct Trial(PathBuf);

impl Trial {
    fn mismatch(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?} {out:?}");
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(text.contains("example.mismatch"));
        text
    }

    fn new(source: &str) -> Self {
        let dir = Self(common::temp_dir("repair"));
        dir.write("app.qw", source);
        dir
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.0.join(path), text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        if code != 2 {
            assert!(out.stderr.is_empty(), "{out:?}");
        }
        String::from_utf8(out.stdout).unwrap()
    }

    fn repair(&self, args: &[&str], code: i32) -> String {
        let text = self.run(&[&["repair"][..], args, &["--json"]].concat(), code);
        assert!(
            text.starts_with(r#"{"schema":"qwain.repair.v1","#),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1);
        assert_eq!(text.contains(r#""status":"error""#), code == 2, "{text}");
        text
    }

    fn propose(&self, at: &[&str], target: &str, text: &str, code: i32) -> String {
        let flags = [
            "--replace",
            target,
            text,
            "--snapshot",
            "review",
            "--out",
            "change",
        ];
        self.repair(&[at, &flags].concat(), code)
    }
}

#[test]
fn a_prediction_can_prioritize_a_question_but_never_becomes_an_answer() {
    let dir = Trial::new(FREIGHT);
    let at = ["gaps", "app.qw", "freight", "--ask", "(5, 9)"];
    let screen = |flags: &[&str], code| dir.run(&[&at[..], flags, &["--json"]].concat(), code);
    let q = screen(&[], 0);
    assert_eq!(screen(&["--prediction", "11"], 0), q);
    assert!(screen(&["--prediction", "10"], 2).contains("example.conflict"));
    screen(&["--prediction", "11", "--out", "guess"], 2);
    screen(
        &[
            "--prediction",
            "11",
            "--expect",
            revision(&q),
            "--answer",
            "11",
        ],
        2,
    );
    assert!(!dir.0.join("guess").exists());
    dir.write("app.qw", &FREIGHT.replace(" where symmetric(x, y)", ""));
    assert_eq!(
        screen(&["--prediction", "11"], 0),
        screen(&["--prediction", "12"], 0)
    );
    let agree = screen(&["--prediction", "10"], 0);
    assert!(agree.contains(r#""status":"agrees""#));
    assert_eq!(
        agree,
        screen(&[], 0).replace(r#""status":"question""#, r#""status":"agrees""#)
    );
    assert!(!agree.contains("actual"));
}

const FREIGHT: &str = include_str!("../../../examples/shop/freight.qw");

#[test]
fn one_requirement_survives_a_rejected_fix_and_a_verified_alternative() {
    let dir = Trial::new(FREIGHT);
    let at = ["gaps", "app.qw", "freight", "--ask", "(5, 9)"];
    let question = dir.run(&[&at[..], &["--json"]].concat(), 0);
    assert!(question.contains(r#""example":"(5, 9) => ?""#));
    assert!(!question.contains("actual") && !question.contains("replacement"));
    let rev = revision(&question);
    let answer = |input: &[&str], value, code| {
        dir.run(
            &[
                input,
                &[
                    "--expect", rev, "--answer", value, "--out", "choice", "--json",
                ],
            ]
            .concat(),
            code,
        )
    };
    let conflict = answer(&at, "10", 2);
    assert!(conflict.contains("example.conflict") && conflict.contains(r#""lines":[4,8]"#));
    let mut other = at;
    other[4] = "5, 6";
    assert!(answer(&other, "11", 2).contains("question.stale_revision"));
    other[2] = "other";
    other[4] = at[4];
    assert!(answer(&other, "11", 2).contains("question.stale_revision"));
    dir.write("app.qw", "no longer valid source");
    assert!(answer(&at, "11", 2).contains("question.stale_revision"));
    dir.write("app.qw", FREIGHT);
    assert!(!dir.0.join("choice").exists());
    let accepted = answer(&at, "11", 0);
    assert!(
        accepted.contains(r#""status":"fails","line":8,"example":"(5, 9) => 11","actual":"10""#)
    );
    assert!(accepted.contains(r#""exported":true"#));
    answer(&at, "11", 2);
    assert_eq!(fs::read_dir(dir.0.join("choice")).unwrap().count(), 1);
    let path = "choice/requirements.qw";
    let confirmed = dir.read(path);
    assert_eq!(
        confirmed,
        FREIGHT.replace(
            "\treturn",
            &format!(
                "\t\t(5, 9) => 11{}\treturn",
                if FREIGHT.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                }
            )
        )
    );
    let report = dir.repair(&[path, "8", "--sites"], 0);
    let trial = [
        path,
        "8",
        "--explain",
        "--expect",
        revision(&report),
        "--replace",
        "e1",
        "11",
        "--replace",
        "e1",
        "if x >= y: x + y // 2 else: y + x // 2",
    ];
    let checked = dir.repair(&trial, 0);
    assert!(checked.contains(r#""status":"rejected","fixed":1,"regressed":3"#));
    assert!(checked.contains(r#""status":"verified","fixed":1,"regressed":0"#));
    assert_eq!(dir.read(path), confirmed);
    dir.write(path, &confirmed.replace("=> 11", "=> 12"));
    assert!(dir.repair(&trial, 2).contains("edit.stale_revision"));
    assert_eq!(dir.read("app.qw"), FREIGHT);
}

#[test]
fn a_prompt_ignores_the_pipe_bom_and_rechecks_after_the_user_answers() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let dir = Trial::new(FREIGHT);
    for (reply, changed, status) in [
        ("", false, 0),
        ("\r\n", false, 0),
        ("cancel\n", false, 0),
        ("11 + 0\n", false, 2),
        ("11\n", true, 2),
        ("\u{feff}11\r\n", false, 0),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir.0)
            .args(["gaps", "app.qw", "freight", "--ask", "5,9", "--out", "out"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut prompt = String::new();
        let mut stream = BufReader::new(child.stdout.take().unwrap());
        stream.read_line(&mut prompt).unwrap();
        assert_eq!(prompt.trim_end(), "freight · (5, 9) => ?");
        if changed {
            dir.write("app.qw", &format!("{FREIGHT}\n"));
        }
        child
            .stdin
            .take()
            .unwrap()
            .write_all(reply.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(status), "{result:?}");
        if changed {
            assert!(String::from_utf8_lossy(&result.stderr).contains("question.stale_revision"));
            dir.write("app.qw", FREIGHT);
        }
        assert_eq!(dir.0.join("out").exists(), reply.starts_with('\u{feff}'));
    }
    assert!(dir.read("out/requirements.qw").contains("(5, 9) => 11"));
}

impl Drop for Trial {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn test_and_repair_report_results_using_qwain_values() {
    let dir = Trial::new(
        "fn guess(x: int) -> Result[int, str]:
    examples:
        8 => Ok(8)
    return Ok(x - 1)",
    );
    let text = "Expected Ok(8), got Ok(7)";
    assert!(dir.mismatch(&["test", "app.qw", "--typed"]).contains(text));
    assert!(dir
        .run(&["repair", "app.qw", "3", "--sites"], 0)
        .contains(text));
    let json = dir.repair(&["app.qw", "3", "--sites"], 0);
    assert!(json.contains(
        r#""expected":{"variant":"Ok","values":[8]},"actual":{"variant":"Ok","values":[7]}"#
    ));
}

#[test]
fn a_wrong_field_with_a_correct_return_names_only_that_field_in_scripts_and_projects() {
    let dir = Trial::new(
        "type Meter:
    count: int
    seen: int
fn Meter.tick!(delta: int) -> int:
    examples:
        Meter(count: 4, seen: 1):
            3 => 1
                seen: 2
    return 1
        count: delta
        seen: self.seen + 1",
    );
    dir.write("qwain.toml", "[project]\nentry = \"app.qw\"\n");
    for msg in [
        dir.mismatch(&["test", "app.qw"]),
        dir.mismatch(&["project", ".", "--test"]),
        dir.run(&["repair", ".", "app.qw:7", "--sites"], 0),
    ] {
        assert!(msg.contains("after.count expected 4, got 3"), "{msg}");
        assert!(!msg.contains("after.seen") && !msg.contains("Expected 1, got 1"));
    }
}

#[test]
fn a_matrix_diagnostic_pinpoints_the_first_wrong_cell_instead_of_dumping_two_lists() {
    let dir = Trial::new(
        "fn grid(x: int) -> List[List[int]]:
    examples:
        3 => [[1, 2], [3, 4]]
        4 => [[1, 2], [4]]
    return [[1, 2], [x, x]]",
    );
    let text = dir.mismatch(&["test", "app.qw", "--typed"]);
    assert!(text.contains("result[1][1] expected 4, got 3"), "{text}");
    assert!(
        text.contains("result[1] length expected 1, got 2"),
        "{text}"
    );
    let json = dir.repair(&["app.qw", "3", "--sites"], 0);
    assert!(!json.contains(r#""expected":"#) && !json.contains(r#""actual":"#));
}

#[test]
fn probing_and_reviewing_preserve_the_original_and_never_overwrite_an_export() {
    let dir = Trial::new(SOURCE);
    let preview = dir.repair(&["app.qw", "4"], 0);
    assert!(preview.contains(r#""status":"verified""#));
    assert!(preview.contains(r#""replacement":"age >= 18""#));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    let args = ["app.qw", "4", "--out", "review"];
    assert_eq!(dir.repair(&args, 0), preview);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = dir.0.join("review").metadata().unwrap();
        assert_eq!(metadata.permissions().mode() & 0o077, 0);
    }
    assert_eq!(dir.read("review/.gitignore"), "*\n");
    assert_eq!(dir.read("review/review.json") + "\n", preview);
    assert_eq!(
        dir.read("review/snapshot.json"),
        format!(
            r#"{{"schema":"qwain.repair.snapshot.v1","path":"","line":4,"files":[{{"path":"","source":{SOURCE:?}}}]}}"#
        ) + "\n"
    );
    assert_eq!(
        dir.read("review/sites.txt"),
        format!(
            "e1 {} {}",
            SOURCE.find("age > 18").unwrap(),
            "age > 18".len()
        )
    );
    let candidate = SOURCE.replacen("age > 18", "age >= 18", 1);
    assert_eq!(dir.read("review/candidate.qw"), candidate);
    dir.run(&["test", "review/candidate.qw", "--typed"], 0);
    let checked = dir.propose(&["app.qw", "4"], "e1", "age > 17", 0);
    assert!(checked.contains(r#""replacement":"age > 17""#));
    assert_eq!(dir.read("change/review.json") + "\n", checked);
    let alternate = SOURCE.replacen("age > 18", "age > 17", 1);
    assert_eq!(dir.read("change/candidate.qw"), alternate);
    dir.propose(&["app.qw", "4"], "e1", "age >= 18", 2);
    assert_eq!(dir.read("change/candidate.qw"), alternate);
    assert_eq!(dir.read("change/review.json") + "\n", checked);
    assert_eq!(dir.read("app.qw"), SOURCE);
}

#[test]
fn a_constant_that_passes_still_reports_the_dropped_input() {
    let dir = Trial::new("fn guess(x: int) -> int:\n\texamples:\n\t\t8 => 8\n\treturn x - 1\n");
    let sites = dir.repair(&["app.qw", "3", "--sites", "--out", "review"], 0);
    assert!(!sites.contains(r#""trace":"#));
    let checked = dir.propose(&["app.qw", "3"], "e1", "8", 0);
    assert!(
        checked.contains(r#""removed_inputs":["x"],"added_inputs":[]"#),
        "{checked}"
    );
    let human = dir.run(
        &[
            "repair",
            "app.qw",
            "3",
            "--replace",
            "e1",
            "8",
            "--snapshot",
            "review",
        ],
        0,
    );
    assert!(
        human.contains("result path no longer includes x"),
        "{human}"
    );
}

#[test]
fn missing_option_values_never_create_a_directory_or_export_sources() {
    let dir = Trial::new(SOURCE);
    for arg in [
        "--sites",
        "--json",
        "--replace",
        "--snapshot",
        "--help",
        "-o",
        "",
    ] {
        dir.repair(&["app.qw", "4", "--out", arg], 2);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
    dir.repair(&["app.qw", "4", "--out", "./-review"], 0);
    assert_eq!(dir.read("-review/.gitignore"), "*\n");
}

#[test]
fn two_verified_sites_require_an_explicit_choice_before_exporting_a_candidate() {
    let dir = Trial::new(
        "fn add(n: int) -> int:\n\texamples:\n\t\t2 => 6\n\t\t3 => 7\n\
\tlet x = n + 1\n\treturn x + 2\n",
    );
    let choices = dir.repair(&["app.qw", "3", "--out", "review"], 0);
    for edit in ["n + 2", "x + 3"] {
        assert!(
            choices.contains(&format!(r#""replacement":"{edit}""#)),
            "{choices}"
        );
    }
    assert!(!dir.0.join("review/candidate.qw").exists());
    let preview = dir.run(
        &[
            "repair",
            "app.qw",
            "3",
            "--replace",
            "e2",
            "x + 3",
            "--snapshot",
            "review",
        ],
        0,
    );
    assert!(preview.contains("x + 3"));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    assert!(!dir.0.join("review/candidate.qw").exists());
    dir.propose(&["app.qw", "3"], "e2", "x + 3", 0);
    assert_eq!(
        dir.read("change/candidate.qw"),
        dir.read("app.qw").replace("x + 2", "x + 3")
    );
}

#[test]
fn invalid_proposals_and_stale_reviews_never_create_an_export() {
    let dir = Trial::new(SOURCE);
    let sites = dir.repair(&["app.qw", "4", "--sites", "--out", "review"], 0);
    assert!(sites.contains(r#""status":"inspected""#));
    assert!(sites.contains(r#""target":"e1","function":"admit""#));
    assert!(!sites.contains(r#""replacement":"#));
    assert!(!dir.0.join("review/candidate.qw").exists());
    let at = &["app.qw", "4"];
    for (id, expr, reason) in [
        ("e9", "true", "repair.outside_slice"),
        ("e1", "true", "repair.example_failed"),
        ("e1", "age  > 18", "edit.unchanged"),
        ("e1", "age\n\treturn true", "edit.invalid_expression"),
    ] {
        let error = dir.propose(at, id, expr, 2);
        assert!(error.contains(reason), "{error}");
    }
    dir.propose(at, "e1", "0", 2);
    dir.repair(
        &[
            "app.qw",
            "4",
            "--replace",
            "e1",
            "age >= 18",
            "--out",
            "change",
        ],
        2,
    );
    let stale = |line: &str| {
        let error = dir.propose(&["app.qw", line], "e1", "age >= 18", 2);
        assert!(error.contains("edit.stale_revision"), "{error}");
    };
    stale("3");
    dir.write("app.qw", &SOURCE.replace("# age > 18", "# age > 19"));
    stale("4");
    dir.write("app.qw", SOURCE);
    dir.write("review/sites.txt", "e1 0 8");
    stale("4");
    assert!(!dir.0.join("change").exists());
    assert_eq!(dir.read("review/review.json") + "\n", sites);
    assert_eq!(dir.read("app.qw"), SOURCE);
}

#[test]
fn duplicate_inputs_select_the_exact_why_row_and_distinguish_no_match_from_errors() {
    let dir =
        Trial::new("fn size(n: int) -> int:\n\texamples:\n\t\t4 => 4\n\t\t4 => 5\n\treturn n\n");
    let why = dir.run(&["why", "app.qw", "@4", "--view", "summary", "--json"], 1);
    assert!(why.contains(r#""schema":"qwain.why.views.v1""#));
    assert!(why.contains(
        r#""inputs":[4],"actual":4,"status":"failed","example":{"line":4,"expected":5}"#
    ));
    let miss = dir.repair(&["app.qw", "4", "--out", "review"], 1);
    assert!(miss.contains(r#""status":"no_match""#));
    assert!(miss.contains(r#""function":"size","line":4"#));
    assert!(miss.contains(r#""expected":5,"actual":4"#));
    assert_eq!(dir.read("review/review.json") + "\n", miss);
    assert!(!dir.0.join("review/candidate.qw").exists());
    for (line, reason) in [("3", "repair.passed"), ("5", "example.unknown")] {
        let error = dir.repair(&["app.qw", line, "--out", "change"], 2);
        assert!(error.contains(reason), "{error}");
        assert!(!dir.0.join("change").exists());
    }
}

const ENTRY: &str = "import lib.bridge.minutes\nfn duration(n: int) -> int:\n\
\texamples:\n\t\t2 => 120\n\t\t3 => 180\n\treturn minutes(n)\n";
const BRIDGE: &str = "import lib.math.scale\npub fn minutes(n: int) -> int:\n\treturn scale(n)\n";
const MATH: &str = "## Δ\r\npub fn scale(n: int) -> int:\r\n\texamples:\r\n\
\t\t2 => 120\r\n\t\t0 => 0\r\n\treturn n  # n\r\n";

fn project() -> Trial {
    let dir = Trial::new(ENTRY);
    dir.write(
        "qwain.toml",
        r#"[project]
entry = "app.qw"
modules = ["lib/bridge.qw", "lib/math.qwain"]
[entries]
other = "other.qw"
"#,
    );
    dir.write("other.qw", ENTRY);
    fs::create_dir(dir.0.join("lib")).unwrap();
    dir.write("lib/bridge.qw", BRIDGE);
    dir.write("lib/math.qwain", MATH);
    dir
}

#[test]
fn why_uses_exact_rows_inside_the_selected_project_graph() {
    let dir = project();
    let query = "@lib/math.qwain:4";
    let view = dir.run(
        &[
            "why", ".", query, "--entry", "other", "--view", "summary", "--json",
        ],
        1,
    );
    assert!(
        view.contains(
            r#""inputs":[2],"actual":2,"status":"failed","example":{"line":4,"expected":120}"#
        ),
        "{view}"
    );
    let pair = dir.run(
        &[
            "why",
            ".",
            query,
            "vs",
            "@lib/math.qwain:5",
            "--view",
            "summary",
            "--json",
        ],
        1,
    );
    for row in [r#""line":4,"expected":120"#, r#""line":5,"expected":0"#] {
        assert!(pair.contains(row), "{pair}");
    }
    dir.run(&["why", ".", query, "vs", "@app.qw:4"], 2);
    dir.run(&["why", ".", "@other.qw:4"], 2);
    dir.run(&["why", ".", "@lib/../app.qw:4"], 2);
    dir.run(&["why", "app.qw", query], 2);
}

#[test]
fn named_entry_can_fix_a_transitive_callee_with_the_same_local_target_id() {
    let dir = project();
    let at = [".", "--entry", "other", "other.qw:4"];
    let sites = dir.repair(&[&at[..], &["--sites", "--out", "review"]].concat(), 0);
    assert!(sites.contains(r#""files":3,"total":4,"failures":3"#));
    for path in ["other.qw", "lib/bridge.qw", "lib/math.qwain"] {
        assert!(
            sites.contains(&format!(r#""path":"{path}","target":"e1""#)),
            "{sites}"
        );
    }
    assert!(dir
        .propose(&at, "e1", "n * 60", 2)
        .contains("repair.outside_slice"));
    let veto = dir.propose(&at, "other.qw:e1", "n * 60", 2);
    assert!(
        veto.contains("lib/math.qwain:4 repair.example_failed"),
        "{veto}"
    );
    assert!(!dir.0.join("change").exists());

    let checked = dir.propose(&at, "lib/math.qwain:e1", "n * 60", 0);
    assert!(checked.contains(r#""status":"verified","path":"other.qw""#));
    assert!(checked.contains(r#""replacement":"n * 60""#));
    assert_eq!(dir.read("change/review.json") + "\n", checked);
    assert_eq!(
        dir.read("change/candidate.qw"),
        MATH.replace("return n", "return n * 60")
    );
    assert_eq!(
        dir.read("change/snapshot.json"),
        dir.read("review/snapshot.json")
    );
    assert_eq!(dir.read("lib/math.qwain"), MATH);
    assert_eq!(dir.read("lib/bridge.qw"), BRIDGE);
    assert_eq!(dir.read("other.qw"), ENTRY);
}

#[test]
fn a_project_review_binds_the_entry_the_selected_path_and_every_module() {
    let dir = project();
    dir.repair(&[".", "lib/math.qwain:4", "--sites", "--out", "review"], 0);
    let stale = |at: &[&str]| {
        let error = dir.propose(at, "lib/math.qwain:e1", "n * 60", 2);
        assert!(error.contains("edit.stale_revision"), "{error}");
        assert!(!dir.0.join("change").exists());
    };
    stale(&[".", "app.qw:4"]);
    stale(&[".", "--entry", "other", "lib/math.qwain:4"]);
    dir.write("lib/bridge.qw", &format!("{BRIDGE}# changed\n"));
    stale(&[".", "lib/math.qwain:4"]);
    assert!(dir.repair(&[".", "4"], 2).contains("repair.example_path"));
}

fn revision(report: &str) -> &str {
    let (_, tail) = report.split_once(r#""revision":""#).unwrap();
    let rev = tail.split('"').next().unwrap();
    assert!(rev.len() == 64 && rev.bytes().all(|b| b.is_ascii_hexdigit()));
    rev
}

#[test]
fn compare_proposals_without_exporting_a_snapshot_or_mistaking_a_regression_for_a_fix() {
    let source = include_str!("../../../examples/shop/boundary.qw");
    let dir = Trial::new(source);
    let at = ["app.qw", "4", "--explain"];
    let automated = dir.repair(&at, 0);
    assert!(automated.contains(r#""status":"explained""#));
    assert!(automated.contains(r#""operation":{"operator":">","left":50,"right":50}"#));
    let sites = dir.repair(&["app.qw", "4", "--sites"], 0);
    let rev = revision(&sites);
    assert_eq!(rev, revision(&automated));
    let args = [
        "app.qw",
        "4",
        "--explain",
        "--expect",
        rev,
        "--replace",
        "e3",
        "0",
    ];
    let bad = dir.run(
        &[
            "repair",
            "app.qw",
            "4",
            "--explain",
            "--expect",
            rev,
            "--replace",
            "e1",
            "1",
            "--json",
        ],
        1,
    );
    assert!(bad.contains(r#""status":"error","error":"#) && !bad.contains(r#""fixed":"#));
    let one = dir.repair(&args, 1);
    assert!(
        one.contains(r#""status":"rejected","fixed":1,"regressed":1,"remaining":0"#),
        "{one}"
    );
    assert!(one.contains(r#""line":3,"function":"shipping","passed":false,"inputs":[35],"before":5,"after":0,"expected":5"#),"{one}");
    let both = dir.repair(
        &[&args[..], &["--replace", "e1", "total >= 50"]].concat(),
        0,
    );
    assert!(both.contains(r#""status":"verified","fixed":1,"regressed":0,"remaining":0"#));
    assert_eq!(both.matches(r#""replacement":"#).count(), 2);
    assert_eq!(dir.read("app.qw"), source);
    for extras in [
        &["--out", "result"][..],
        &["--replace", "e1"],
        &["--replace", "e2", "3"],
    ] {
        dir.repair(&[&args[..], extras].concat(), 2);
    }
    dir.repair(&["app.qw", "4", "--explain", "--replace", "e1", "true"], 2);
    dir.write("app.qw", &format!("{source}# changed\n"));
    assert!(dir.repair(&args, 2).contains("edit.stale_revision"));
    dir.write("app.qw", "this version does not parse");
    assert!(dir.repair(&args, 2).contains("edit.stale_revision"));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn explanation_is_bound_to_the_entry_caller_and_exact_module_bytes() {
    let dir = project();
    let sites = dir.repair(&[".", "app.qw:4", "--sites"], 0);
    let rev = revision(&sites);
    let trial = [
        "--explain",
        "--expect",
        rev,
        "--replace",
        "lib/math.qwain:e1",
        "n * 60",
    ];
    let run = |at: &[&str], code| dir.repair(&[at, &trial].concat(), code);
    let at = [".", "app.qw:4"];
    let ok = run(&at, 0);
    assert!(ok.contains(r#""status":"verified","fixed":3"#), "{ok}");
    assert!(run(&[".", "--entry", "other", "other.qw:4"], 2).contains("edit.stale_revision"));
    assert!(run(&[".", "app.qw:3"], 2).contains("edit.stale_revision"));
    for (name, original) in [
        ("lib/math.qwain", MATH),
        ("lib/bridge.qw", BRIDGE),
        ("app.qw", ENTRY),
    ] {
        dir.write(name, &format!("{original}\n# comment"));
        assert!(run(&at, 2).contains("edit.stale_revision"));
        dir.write(name, original);
    }
}
