use super::{Demo, RESTORE};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const PREVIEW: &[&str] = &[
    "deps",
    "preview",
    "postage",
    "0.3.0",
    "packages/capped",
    "--probe",
];
const QUERY: &str = "checkout(0..121)";

fn ask(d: &Demo) -> String {
    let report = d.run(&[PREVIEW, &[QUERY, "--json"]].concat(), 1);
    assert!(
        report.contains(r#""status":"question","checked":101"#),
        "{report}"
    );
    assert!(report.contains(r#""call":"checkout(100)","type":"str""#));
    assert!(!report.contains("Fee ") && !report.contains("votes"));
    assert!(report.contains(r#""decision":null"#) && report.contains(r#""exported":false"#));
    let ticket = report
        .split_once(r#""ticket":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(ticket.ends_with(".100") && ticket.len() == 68);
    ticket.into()
}

#[test]
fn the_answer_is_only_applied_to_an_explicit_fresh_copy_of_the_matching_version() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let agent = d.run(&["project", "--agent"], 0);
    let lock = d.read("qwain.lock");
    let caller = d.read("main.qw");
    let ticket = ask(&d);
    assert_eq!(ask(&d), ticket);
    let replay = [PREVIEW, &[QUERY, "--answer", &ticket]].concat();
    let dry = d.input(&[&replay[..], &["--json"]].concat(), 0, b"Fee 0\n");
    assert!(dry.contains(r#""status":"answered""#) && dry.contains(r#""exported":false"#));

    for (answer, folder, side, version) in [
        ("Fee 0", "keep", "installed", "0.1.0"),
        ("Fee 5", "raise", "candidate", "0.3.0"),
    ] {
        let args = [&replay[..], &["--out", folder, "--json"]].concat();
        let reply = d.input(&args, 0, format!("{answer}\r\n").as_bytes());
        assert!(
            reply.contains(&format!(r#""selected":"{side}""#))
                && reply.contains(r#""exported":true"#),
            "{reply}"
        );
        assert!(d
            .read(&format!("{folder}/main.qw"))
            .contains(&format!("100 => \"{answer}\"")));
        assert!(d.read(&format!("{folder}/qwain.lock")).contains(version));
        assert!(d
            .run(&["test", folder, "--typed"], 0)
            .contains("5/5 examples"));
        assert_eq!(d.run(&["project", folder, "--agent"], 0), agent);
        assert!(d
            .input(&args, 2, answer.as_bytes())
            .contains("deps.new_directory"));
    }
    let neither = d.input(
        &[&replay[..], &["--out", "neither", "--json"]].concat(),
        1,
        b"Fee 3\n",
    );
    assert!(neither.contains(r#""selected":null"#));
    assert_eq!(neither.matches(r#""passed":4,"total":5"#).count(), 2);
    assert!(!d.0.join("neither").exists());
    assert_eq!(d.read("qwain.lock"), lock);
    assert_eq!(d.read("main.qw"), caller);
    assert_eq!(d.run(&["run"], 0), "Fee 0");
}

#[test]
fn a_new_range_version_or_edit_invalidates_the_original_answer() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let ticket = ask(&d);
    let check = |query: &str, token: &str| {
        let args = [
            PREVIEW,
            &[query, "--answer", token, "--out", "old", "--json"],
        ]
        .concat();
        let reply = d.input(&args, 2, b"Fee 0\n");
        assert!(reply.contains("question.stale_revision"), "{reply}");
        assert!(!d.0.join("old").exists());
    };
    check("checkout(1..121)", &ticket);
    check(QUERY, &ticket.replace(".100", ".101"));
    for file in [
        "main.qw",
        "offer.qw",
        "qwain.toml",
        "packages/capped/rates.qw",
        "packages/capped/price.qwain",
    ] {
        let original = d.read(file);
        d.write(file, &(original.clone() + "\n# change\n"));
        check(QUERY, &ticket);
        d.write(file, &original);
    }
    let lock = d.read("qwain.lock");
    d.write("qwain.lock", &lock.replace('\n', "\r\n"));
    check(QUERY, &ticket);
    d.write("qwain.lock", &lock);
    let mut args = [PREVIEW, &[QUERY, "--answer", &ticket, "--json"]].concat();
    args[3] = "0.3.1";
    assert!(d
        .input(&args, 2, b"Fee 5\n")
        .contains("question.stale_revision"));
    assert_eq!(ask(&d), ticket);
}

#[test]
fn a_caller_can_be_a_module_and_the_answer_never_writes_to_a_pinned_file() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let review = d.input(
        &[
            PREVIEW,
            &["offer.earlier(100..=100)", "--ask", "--out", "review"],
        ]
        .concat(),
        0,
        b"false\n",
    );
    assert!(review.contains("offer.earlier(100) => ?") && review.contains("100 => false"));
    assert!(d.read("review/offer.qw").contains("100 => false"));
    assert_eq!(d.read("review/main.qw"), d.read("main.qw"));
    assert_eq!(
        d.read("review/vendor/postage/rates.qw"),
        d.read("packages/capped/rates.qw")
    );
    let bad = d.run(
        &[
            PREVIEW,
            &[
                "vendor.postage.rates.free(100..101)",
                "--out",
                "blocked",
                "--json",
            ],
        ]
        .concat(),
        1,
    );
    assert!(bad.contains("probe.caller"));
    assert!(!d.0.join("blocked").exists());
}

#[test]
fn a_short_range_a_stopped_search_and_a_pending_question_never_export() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    for (query, status, checked, code) in [
        ("checkout(0..100)", "no_difference", 100, 0),
        ("checkout(-300..100)", "incomplete", 256, 1),
        (QUERY, "question", 101, 1),
        ("checkout(0..=100)", "question", 101, 1),
    ] {
        let args = [PREVIEW, &[query, "--out", "none", "--json"]].concat();
        let reply = d.input(&args, code, b"Fee 5\n");
        assert!(
            reply.contains(&format!(r#""status":"{status}","checked":{checked}"#)),
            "{reply}"
        );
        assert!(reply.contains(r#""exported":false"#));
        if status == "incomplete" {
            assert!(reply.contains("limit.probe") && reply.contains(r#""complete":false"#));
            assert!(reply.contains(r#""remaining":"checkout(-44..=99)""#));
        }
    }
    let text = d.run(&[PREVIEW, &["checkout(0..100)"]].concat(), 0);
    assert!(text.contains("No difference in 100 pairs") && text.contains("outside this range"));
    let pending = d.run(&[PREVIEW, &[QUERY, "--ask", "--out", "none"]].concat(), 1);
    assert!(pending.contains("checkout(100) => ?") && !pending.contains("Fee 0"));
    let mut failing = [PREVIEW, &[QUERY, "--out", "none", "--json"]].concat();
    failing[4] = "packages/higher";
    let report = d.run(&failing, 1);
    assert!(report.contains("probe.failing_example") && report.contains(r#""question":null"#));
    assert!(!d.0.join("none").exists());
}

#[test]
fn answer_is_one_bounded_utf8_value_and_never_executable_source() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let ticket = ask(&d);
    let args = [
        PREVIEW,
        &[QUERY, "--answer", &ticket, "--out", "bad", "--json"],
    ]
    .concat();
    for input in [
        &b""[..],
        b"Fee 5\nnext\n",
        b"\xff",
        b"Fee 5\0",
        &vec![b'a'; 4097],
    ] {
        assert!(d.input(&args, 2, input).contains(r#""complete":false"#));
    }
    for input in ["\n", "{total}\n", "   Fee 5\n", "\"Fee 5\" #\n"] {
        let reply = d.input(&args, 1, input.as_bytes());
        assert!(reply.contains(r#""selected":null"#));
    }
    for flags in [
        &["checkout(0..)"][..],
        &["checkout(0..1+1)"],
        &[QUERY, "--ask"],
        &[QUERY, "--agent"],
        &[QUERY, "--answer"],
        &[QUERY, "--answer", "unbound"],
        &[QUERY, "--probe", QUERY],
        &[QUERY, "--ask", "--answer", &ticket],
    ] {
        let invalid = [PREVIEW, flags, &["--json"]].concat();
        assert!(
            d.run(&invalid, 2).contains(r#""complete":false"#),
            "{invalid:?}"
        );
    }
    assert!(!d.0.join("bad").exists());
}

#[test]
fn a_change_while_the_terminal_is_waiting_keeps_the_files_untouched() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .current_dir(&d.0)
        .args(PREVIEW)
        .args([QUERY, "--ask", "--out", "late"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut question = Vec::new();
    stdout.read_until(b'?', &mut question).unwrap();
    let filename = "packages/capped/rates.qw";
    let edited = d.read(filename) + "\n# newer proposal\n";
    d.write(filename, &edited);
    let _ = child.stdin.take().unwrap().write_all(b"Fee 5\n");
    let out = child.wait_with_output().unwrap();
    assert!(String::from_utf8(question)
        .unwrap()
        .contains("checkout(100) => ?"));
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("question.stale_revision"));
    assert!(!d.0.join("late").exists());
    assert_eq!(d.read(filename), edited);
}

#[test]
fn the_static_plan_binds_the_run_without_testing_either_side() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let args = [PREVIEW, &[QUERY, "--plan", "--json"]].concat();
    let plan = d.run(&args, 0);
    assert!(
        plan.contains(r#""status":"ready","checked":0"#) && plan.contains(r#""tests":null"#),
        "{plan}"
    );
    assert!(plan.contains(r#""question":null,"decision":null"#) && !plan.contains("Fee "));
    let revision = plan
        .split_once(r#""revision":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(revision.len(), 64);
    let run = [PREVIEW, &[QUERY, "--expect", revision, "--json"]].concat();
    let pending = d.run(&run, 1);
    assert_eq!(pending, d.run(&[PREVIEW, &[QUERY, "--json"]].concat(), 1));
    assert!(pending.contains(&format!("{revision}.100")));
    let mut failing = args.clone();
    failing[4] = "packages/higher";
    assert!(d.run(&failing, 0).contains(r#""tests":null"#));
    for (query, reason) in [
        ("main(0..1)", "probe.pure_function"),
        ("unknown(0..1)", "probe.function"),
    ] {
        for flags in [&["--plan", "--json"][..], &["--json"]] {
            let cmd = [PREVIEW, &[query], flags].concat();
            let bad = d.run(&cmd, 1);
            assert!(
                bad.contains(reason)
                    && bad.contains(r#""tests":null"#)
                    && bad.contains(r#""status":"incomplete""#),
                "{bad}"
            );
        }
    }
    for flags in [
        &[QUERY, "--plan", "--out", "no"][..],
        &[QUERY, "--plan", "--expect", revision],
        &[QUERY, "--expect"],
    ] {
        d.run(&[PREVIEW, flags, &["--json"]].concat(), 2);
    }
    assert!(!d.0.join("no").exists());
    d.write(
        "packages/capped/price.qwain",
        &(d.read("packages/capped/price.qwain") + "\n"),
    );
    let stale = d.run(&run, 2);
    assert!(stale.contains("question.stale_revision") && !stale.contains("tests"));
    assert!(!d.run(&args, 0).contains(revision));
}

#[test]
fn a_named_entry_binds_its_siblings_and_uncalled_files_but_never_changes_them() {
    let d = Demo::new();
    let config = d
        .read("qwain.toml")
        .replace(r#"["offer.qw"]"#, r#"["offer.qw","unused.qw"]"#);
    d.write(
        "qwain.toml",
        &(config + "\n[entries]\nlast-year = 'history.qwain'\n"),
    );
    d.write("history.qwain", &d.read("main.qw"));
    d.write("unused.qw", "pub fn unused(x: int) -> int:\n\treturn x\n");
    d.run(RESTORE, 0);
    let named = [&PREVIEW[..5], &["--entry", "last-year", "--probe", QUERY]].concat();
    let replay = |ticket: &str, code| {
        d.input(
            &[
                &named[..],
                &["--answer", ticket, "--out", "audit", "--json"],
            ]
            .concat(),
            code,
            b"Fee 0\n",
        )
    };
    assert!(replay(&ask(&d), 2).contains("question.stale_revision"));
    let pending = d.run(&[&named[..], &["--json"]].concat(), 1);
    assert!(
        pending.contains(r#""path":"history.qwain","function":"checkout""#),
        "{pending}"
    );
    assert!(pending.contains(r#""other_entries":["default"]"#));
    let ticket = pending
        .split_once(r#""ticket":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    for file in ["main.qw", "unused.qw"] {
        let saved = d.read(file);
        d.write(file, &(saved.clone() + "\n# local edit\n"));
        assert!(replay(ticket, 2).contains("question.stale_revision"));
        assert!(!d.0.join("audit").exists());
        d.write(file, &saved);
    }
    // The pinned buffers are sufficient even when the original package
    // folder is offline. The proposed package is still checked separately.
    fs::rename(d.0.join("packages/original"), d.0.join("offline")).unwrap();
    assert!(replay(ticket, 0).contains(r#""selected":"installed""#));
    assert_eq!(d.read("audit/main.qw"), d.read("main.qw"));
    assert!(d.read("audit/history.qwain").contains("100 => \"Fee 0\""));
    assert_eq!(d.read("audit/unused.qw"), d.read("unused.qw"));
    assert_eq!(
        d.read("audit/packages/original/rates.qw"),
        d.read("vendor/postage/rates.qw")
    );
    assert!(!d.read("history.qwain").contains("100 =>"));
}

#[cfg(unix)]
#[test]
fn replacing_a_proposal_with_a_link_between_question_and_answer_is_rejected() {
    use std::os::unix::fs::symlink;
    let d = Demo::new();
    d.run(RESTORE, 0);
    let ticket = ask(&d);
    let proposal = d.0.join("packages/capped");
    fs::rename(&proposal, d.0.join("original-proposal")).unwrap();
    symlink("../original-proposal", &proposal).unwrap();
    let args = [
        PREVIEW,
        &[QUERY, "--answer", &ticket, "--out", "rejected", "--json"],
    ]
    .concat();
    let result = d.input(&args, 2, b"Fee 5\n");
    assert!(result.contains("manifest.link"));
    assert!(!d.0.join("rejected").exists());
    assert_eq!(d.run(&["run"], 0), "Fee 0");
}

#[test]
fn a_first_requirement_can_be_saved_without_running_main_or_reading_other_files() {
    let d = Demo::new();
    d.run(RESTORE, 0);
    let main = d
        .read("main.qw")
        .replace("\texamples:\n\t\t50 => \"Fee 0\"\n\n", "")
        .replace("checkout(50)", r#""main must stay silent""#);
    let lib = d
        .read("offer.qw")
        .replace(
            "\texamples:\n\t\t49 => \"Fee 5\"\n\t\t50 => \"Fee 0\"\n\n",
            "",
        )
        .replace("\texamples:\n\t\t50 => true\n\n", "");
    d.write("main.qw", &main);
    d.write("offer.qw", &lib);
    d.write("packages/capped/private.qw", "not a Qwain module");
    d.write("private.txt", "never copy this file");
    let reply = d.input(
        &[PREVIEW, &[QUERY, "--ask", "--out", "first"]].concat(),
        0,
        b"Fee 5\n",
    );
    assert!(
        reply.contains("installed 0/1") && reply.contains("candidate 1/1"),
        "{reply}"
    );
    assert!(!reply.contains("main must stay silent"));
    assert!(!d.0.join("first/packages/capped/private.qw").exists());
    assert!(!d.0.join("first/private.txt").exists());
    assert_eq!(d.read("main.qw"), main);
    assert!(d
        .read("first/main.qw")
        .contains("\texamples:\n\t\t100 => \"Fee 5\""));
    assert!(d
        .run(&["test", "first", "--typed"], 0)
        .contains("1/1 examples passed"));
}
