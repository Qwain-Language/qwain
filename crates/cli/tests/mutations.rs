mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        Self(common::temp_dir("mutations"))
    }
    fn put(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }
    fn audit(&self, args: &[&str], code: i32) -> String {
        let p = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&self.0)
            .arg("audit")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(p.status.code(), Some(code), "{p:?}");
        let text = String::from_utf8(p.stdout).unwrap();
        if args.contains(&"--json") {
            assert_eq!(text.lines().count(), 1, "{text}");
            let schema = if args.contains(&"--ask-pair") {
                "qwain.mutation-pair.v1"
            } else if args.contains(&"--suggest") {
                "qwain.suggestions.v1"
            } else if args.contains(&"--shared") {
                "qwain.shared.v1"
            } else if args.contains(&"--mutations") {
                "qwain.mutations.v2"
            } else {
                "qwain.audit.v1"
            };
            assert!(
                text.starts_with(&format!(r#"{{"schema":"{schema}","#)),
                "{text}"
            );
        }
        text
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn the_shipping_boundary_is_a_reviewable_example() {
    let dir = Folder::new();
    let source = include_str!("../../../examples/shop/cart.qw");
    dir.put("a cart.qw", source);
    let args = [
        "a cart.qw",
        "--mutations",
        "--function",
        "shipping",
        "--json",
    ];
    let result = dir.audit(&args, 1);
    assert_eq!(result, dir.audit(&args, 1));
    assert!(result.contains(
        r#""status":"uncovered","examples":2,"detected":0,"equivalent":0,"uncovered":1"#
    ));
    assert!(result.contains(r#""before":"total >= 50","after":"total > 50""#));
    assert!(result.contains(r#""suggestion":{"example":"50 => 0","changed_result":"5"}"#));
    let text = dir.audit(&args[..4], 1);
    assert!(text.contains("50 => 0") && text.contains("total > 50"));
    assert_eq!(fs::read_to_string(dir.0.join("a cart.qw")).unwrap(), source);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    dir.put("a cart.qw", &source.replace("35 => 5", "50 => 0"));
    let caught = dir.audit(&args, 0);
    assert!(
        caught.contains(r#""caught_by":{"path":"a cart.qw","line":3}"#),
        "{caught}"
    );
}

#[test]
fn the_filter_keeps_caller_examples_but_cannot_grant_access() {
    let dir = Folder::new();
    dir.put(
        "qwain.toml",
        "[project]\nentry = \"app.qw\"\nmodules = [\"price.qw\"]\n[entries]\nshop = \"shop.qw\"\n",
    );
    dir.put(
        "app.qw",
        "fn unrelated(x: int) -> int:\n\texamples:\n\t\t0 => 2\n\treturn x",
    );
    dir.put("shop.qw","import price.free\nfn bill(n: int) -> int:\n\texamples:\n\t\t5 => 0\n\treturn if free(n): 0 else: 3\nfn main() -> Result[Unit, IoError] uses [console.write]:\n\treturn runtime.out.write(\"not called\")");
    let price = "pub fn free(x: int) -> bool:\n\texamples:\n\t\t1 => false\n\treturn x >= 5";
    dir.put("price.qw", price);
    let args = [
        ".",
        "--entry",
        "shop",
        "--mutations",
        "--function",
        "free",
        "--json",
    ];
    let result = dir.audit(&args, 0);
    assert!(result.contains(r#""examples":2,"detected":1"#));
    assert!(result.contains(r#""path":"price.qw","function":"free""#));
    assert!(result.contains(r#""caught_by":{"path":"shop.qw","line":4}"#));
    assert!(!result.contains("app.qw") && !result.contains("not called"));
    assert!(dir
        .audit(&[".", "--mutations", "--function", "free", "--json"], 2)
        .contains("mutations.unknown_function"));
    for flags in [
        ["--allow-read", "price.qw"],
        ["--out", "copy"],
        ["--ask", "free"],
    ] {
        assert!(dir
            .audit(&[".", "--mutations", flags[0], flags[1], "--json"], 2)
            .contains("mutations.options"));
    }
    assert_eq!(fs::read_to_string(dir.0.join("price.qw")).unwrap(), price);
    assert!(!dir.0.join("copy").exists());
}

#[test]
fn an_error_or_an_empty_search_is_never_green() {
    let dir = Folder::new();
    let args = ["test.qw", "--mutations", "--json"];
    for (source, reason) in [
        (
            "fn f(x: int) -> int:\n\treturn x + 1",
            "mutations.no_examples",
        ),
        (
            "fn f(x: int) -> int:\n\texamples:\n\t\t3 => 7\n\treturn x + 1",
            "mutations.baseline_failed",
        ),
        (
            "fn f(x: int) -> str:\n\texamples:\n\t\t3 => \"a + b\"\n\treturn \"a + b\" # x < 42",
            r#""status":"no_changes""#,
        ),
        (
            "fn f(x: int) -> int:\n\texamples:\n\t\t0 => 1\n\treturn 1 // (x + 1)",
            r#""status":"incomplete""#,
        ),
    ] {
        dir.put("test.qw", source);
        let result = dir.audit(&args, 2);
        assert!(result.contains(reason), "{result}");
        assert!(!result.contains(r#""status":"detected""#));
    }
}

#[test]
fn sampling_alone_is_never_a_proof() {
    let dir = Folder::new();
    dir.put(
        "same.qw",
        "fn f(x: int) -> int:\n\texamples:\n\t\t1 => 1\n\treturn x + 0",
    );
    let result = dir.audit(&["same.qw", "--mutations", "--json"], 2);
    assert!(
        result.contains(r#""unknown":1"#) && result.contains(r#""suggestion":null"#),
        "{result}"
    );
}

#[test]
fn repeated_suggestions_are_printed_once_per_function() {
    let dir = Folder::new();
    dir.put("pair.qw", "fn pair(x: int) -> int:\n\texamples:\n\t\t1 => 1\n\tlet a = x + 1\n\tlet b = x + 1\n\treturn if x == 0: a * b else: x");
    let text = dir.audit(&["pair.qw", "--mutations"], 1);
    assert_eq!(text.matches("0 => 1").count(), 1, "{text}");
    assert!(
        text.contains("Example 1 also catches this change."),
        "{text}"
    );
    let json = dir.audit(&["pair.qw", "--mutations", "--json"], 1);
    assert_eq!(json.matches("0 => 1").count(), 2);
}

#[test]
fn a_contract_error_or_runtime_limit_is_reported_as_incomplete() {
    let dir = Folder::new();
    for (name, src, reason) in [
        (
            "bracket.qw",
            include_str!("../../../examples/bracket.qw"),
            "limit.calls",
        ),
        (
            "warehouse.qw",
            include_str!("../../../examples/warehouse.qw"),
            "contract.failed",
        ),
    ] {
        dir.put(name, src);
        let result = dir.audit(&[name, "--mutations", "--json"], 2);
        assert!(
            result.contains(reason) && result.contains(r#""status":"incomplete""#),
            "{result}"
        );
        assert!(!result.contains("main.qw"));
    }
}

#[test]
fn the_limit_is_visible_even_when_every_attempted_change_is_detected() {
    let dir = Folder::new();
    let source = (0..65)
        .map(|i| format!("fn f{i}(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\treturn x + 1\n"))
        .collect::<String>();
    dir.put("many.qw", &source);
    let result = dir.audit(&["many.qw", "--mutations", "--json"], 2);
    assert!(
        result.contains(r#""status":"incomplete""#) && result.contains(r#""truncated":true"#),
        "{result}"
    );
}

#[test]
fn equivalence_requires_declared_bounds_and_keeps_detected_changes_separate() {
    let dir = Folder::new();
    let bounded = include_str!("../../../examples/shop/rental.qw");
    let args = ["rent.qw", "--mutations", "--json"];
    dir.put("rent.qw", bounded);
    let json = dir.audit(&args, 0);
    assert!(json.contains(r#""status":"resolved","examples":4,"detected":1,"equivalent":1,"uncovered":0,"unknown":0"#),"{json}");
    assert!(json.contains(
        r#""status":"equivalent","probes":24,"compared":24,"domain_size":24,"exhaustive":true"#
    ));
    let text = dir.audit(&args[..2], 0);
    assert!(text.contains("Equivalent") && text.contains("all 24 declared inputs."));
    assert_eq!(fs::read_to_string(dir.0.join("rent.qw")).unwrap(), bounded);
    dir.put("rent.qw", &bounded.replace("int in 1..=24", "int"));
    let json = dir.audit(&args, 2);
    assert!(
        json.contains(r#""status":"unknown""#) && json.contains(r#""reason":"domain_too_large""#),
        "{json}"
    );
    assert!(!json.contains(r#""exhaustive":true"#));
    assert!(dir.audit(&args[..2], 2).contains("Unknown"));
}

#[test]
fn a_bounded_module_has_its_own_domain_and_a_confirmed_gap_takes_priority() {
    let dir = Folder::new();
    dir.put(
        "qwain.toml",
        "[project]\nentry = \"app.qw\"\nmodules = [\"price.qw\"]\n",
    );
    dir.put(
        "app.qw",
        "import price.free\nfn bill(n: int) -> int:\n\texamples:\n\t\t1 => 1\n\treturn n + 0",
    );
    dir.put(
        "price.qw",
        "pub fn free(x: int in 1..=8) -> bool:\n\texamples:\n\t\t1 => false\n\treturn x >= 5",
    );
    let report = dir.audit(&[".", "--mutations", "--json"], 1);
    assert!(report.contains(r#""status":"uncovered","examples":2,"detected":0,"equivalent":0,"uncovered":1,"unknown":1"#),"{report}");
    assert!(report.contains(
        r#""status":"uncovered","probes":5,"compared":5,"domain_size":8,"exhaustive":false"#
    ));
    assert!(report.contains(r#""example":"5 => true","changed_result":"false""#));
    let only = dir.audit(&[".", "--mutations", "--function", "free"], 1);
    assert!(only.contains("Uncovered") && !only.contains("Unknown"));
    dir.put(
        "price.qw",
        "pub fn free(x: int in 1..=8) -> bool:\n\texamples:\n\t\t1 => true\n\treturn x < 10",
    );
    let safe = dir.audit(&[".", "--mutations", "--function", "free", "--json"], 0);
    assert!(
        safe.contains(r#""status":"equivalent","examples":2"#)
            && safe.contains(r#""domain_size":8,"exhaustive":true"#),
        "{safe}"
    );
}

#[test]
fn the_last_partial_product_cannot_consume_a_fresh_budget() {
    let dir = Folder::new();
    let source = (0..17)
        .map(|i| {
            format!("fn f{i}(x: int in 0..250) -> int:\n\texamples:\n\t\t0 => 0\n\treturn x + 0\n")
        })
        .collect::<String>();
    dir.put("many.qw", &source);
    let json = dir.audit(&["many.qw", "--mutations", "--json"], 2);
    assert!(
        json.contains(r#""equivalent":16,"uncovered":0,"unknown":1"#),
        "{json}"
    );
    assert!(json.contains(r#""probes":96,"compared":96,"domain_size":250,"exhaustive":false,"reason":"pair_limit""#),"{json}");
}

#[test]
fn checkout_exercises_two_helpers_without_direct_examples() {
    let dir = Folder::new();
    let src = include_str!("../../../examples/shop/checkout.qw");
    dir.put("my cart.qw", src);
    let report = dir.audit(&["my cart.qw", "--mutations", "--json"], 1);
    assert!(report.contains(r#""examples":3,"detected":0,"equivalent":0,"uncovered":2"#));
    assert_eq!(
        report
            .matches(r#""via":{"path":"my cart.qw","function":"checkout","line":13}"#)
            .count(),
        2
    );
    assert!(report.contains(r#""example":"101 => 0","changed_result":"5""#));
    assert!(report.contains(r#""example":"149 => 0","changed_result":"10""#));
    assert_eq!(
        report
            .matches(r#""callers":[{"path":"my cart.qw","function":"checkout","line":13"#)
            .count(),
        2
    );
    assert_eq!(report.matches(r#""same_input":true"#).count(), 2);
    assert!(report.contains(r#""example":"(101, 1) => 101","changed_result":"106""#));
    assert!(report.contains(r#""example":"(149, 1) => 149","changed_result":"139""#));
    assert!(!report.contains("main.qw"));
    let text = dir.audit(&["my cart.qw", "--mutations", "--function", "shipping"], 1);
    assert!(text.contains("checkout at my cart.qw:13") && text.contains("for shipping"));
    assert!(!text.contains("discount"));
    assert!(text.contains("Caller  checkout in my cart.qw"));
    assert!(text.contains("(101, 1) => 101") && text.contains("Changed result  106"));
    assert_eq!(fs::read_to_string(dir.0.join("my cart.qw")).unwrap(), src);
    let with_examples = src
        .replace(
            "\tif total > 100:",
            "\texamples:\n\t\t101 => 0\n\tif total > 100:",
        )
        .replace(
            "\tif total < 150:",
            "\texamples:\n\t\t149 => 0\n\tif total < 150:",
        );
    dir.put("my cart.qw", &with_examples);
    let after = dir.audit(&["my cart.qw", "--mutations", "--json"], 0);
    assert!(after.contains(r#""examples":5,"detected":2"#));
    assert!(!after.contains(r#""via":"#));
}

#[test]
fn a_caller_can_catch_a_change_to_an_import_without_any_direct_example() {
    let dir = Folder::new();
    dir.put(
        "qwain.toml",
        "[project]\nentry = \"app.qw\"\nmodules = [\"price.qw\"]\n",
    );
    dir.put("app.qw","import price.free\nfn bill(n: int) -> int:\n\texamples:\n\t\t3 => 2\n\t\t5 => 0\n\treturn if free(n): 0 else: 2");
    dir.put("price.qw", "pub fn free(x: int) -> bool:\n\treturn x >= 5");
    let args = [".", "--mutations", "--function", "free", "--json"];
    let result = dir.audit(&args, 0);
    assert!(result.contains(r#""path":"price.qw","function":"free""#));
    assert!(result.contains(r#""via":{"path":"app.qw","function":"bill","line":4}"#));
    assert!(result.contains(r#""caught_by":{"path":"app.qw","line":5}"#));
    let text = dir.audit(&args[..4], 0);
    assert!(text.contains("Caught by the example at app.qw:5"), "{text}");
}

#[test]
fn caller_json_preserves_the_local_finding_when_the_bill_cannot_change() {
    let dir = Folder::new();
    dir.put(
        "qwain.toml",
        "[project]\nentry = \"app.qw\"\nmodules = [\"price.qw\"]\n",
    );
    dir.put("price.qw", "pub fn fee(x: int) -> int:\n\treturn x + 1");
    dir.put("app.qw","import price.fee\nfn bill(n: int in 0..=2) -> int:\n\texamples:\n\t\t1 => 0\n\tlet ignored = fee(n)\n\treturn 0");
    let args = [".", "--mutations", "--function", "fee", "--json"];
    let result = dir.audit(&args, 1);
    assert!(
        result.contains(
            r#""status":"uncovered","examples":1,"detected":0,"equivalent":0,"uncovered":1"#
        ),
        "{result}"
    );
    assert!(result.contains(r#""example":"1 => 2","changed_result":"1""#));
    assert!(result.contains(r#""callers":[{"path":"app.qw","function":"bill","line":4,"status":"equivalent","probes":3,"compared":3,"domain_size":3,"exhaustive":true"#),"{result}");
    let text = dir.audit(&args[..4], 1);
    assert!(
        text.contains("Same return value on all 3 declared inputs."),
        "{text}"
    );
}

#[test]
fn the_same_edit_has_two_replayed_orders_but_counts_once() {
    let dir = Folder::new();
    let src = include_str!("../../../examples/shop/trays.qw");
    dir.put("trays.qw", src);
    let args = [
        "trays.qw",
        "--mutations",
        "--function",
        "tray_setup",
        "--json",
    ];
    let result = dir.audit(&args, 1);
    assert_eq!(dir.audit(&args, 1), result);
    assert!(result.contains(r#""examples":3,"detected":0,"equivalent":0,"uncovered":1"#));
    assert!(
        result.contains(r#""example":"(16, 0, 0) => 21","changed_result":"25""#),
        "{result}"
    );
    assert!(result.contains(r#""contrast":{"status":"uncovered""#));
    assert!(result.contains(r#""same_input":true,"varied":"tag","suggestion":{"example":"(16, 0, 1) => 22","changed_result":"26""#));
    let text = dir.audit(&args[..4], 1);
    assert!(text.contains("Change only tag") && text.contains("What should each call return?"));
    assert_eq!(fs::read_to_string(dir.0.join("trays.qw")).unwrap(), src);
    let rows = "\texamples:\n\t\t(16, 0, 0) => 21\n\t\t(16, 0, 1) => 26";
    let specified = src.replace("\texamples:", rows);
    for (program, failed) in [
        (specified.clone(), "(16, 0, 1)"),
        (specified.replace("x <= 48", "x < 48"), "(16, 0, 0)"),
    ] {
        dir.put("trays.qw", &program);
        let run = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir.0)
            .args(["test", "trays.qw", "--typed", "--json"])
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(1));
        let output = String::from_utf8(run.stdout).unwrap();
        let inputs = failed.replace('(', "[").replace(')', "]").replace(' ', "");
        assert!(
            output.contains(r#""passed":4"#) && output.contains(&inputs),
            "{output}"
        );
    }
    let fixed = specified.replace("2 * narrow", "2 * narrow + tag");
    dir.put("trays.qw", &fixed);
    assert!(dir.audit(&args, 0).contains(r#""detected":1"#));
}

const TRAYS: &str = include_str!("../../../examples/shop/trays.qw");
const PAIR: [&str; 5] = [
    "trays.qw",
    "--mutations",
    "--function",
    "tray_setup",
    "--ask-pair",
];

fn revision(prompt: &str) -> &str {
    prompt
        .split_once(r#""revision":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
}

#[test]
fn the_blind_pair_binds_both_answers_to_the_revision_and_exports_only_on_request() {
    let dir = Folder::new();
    dir.put("trays.qw", TRAYS);
    let invoke =
        |tail: &[&str], code| dir.audit(&[PAIR.as_slice(), tail, &["--json"]].concat(), code);
    let question = invoke(&[], 0);
    assert!(question.contains(r#""status":"question""#));
    assert!(question.contains(r#""inputs":["(16, 0, 0)","(16, 0, 1)"]"#));
    for spoiler in ["=>", "\"original\"", "\"changed\"", "proposal", "x < 48"] {
        assert!(!question.contains(spoiler), "{question}");
    }
    let rev = revision(&question);
    let submit = ["--expect", rev, "--answers", "21", "26"];
    let result = invoke(&submit, 1);
    assert!(
        result.contains(r#""status":"neither","total":5"#),
        "{result}"
    );
    assert!(
        result.contains(r#""shared_call":"tray_setup(48)""#),
        "{result}"
    );
    assert!(result.contains(r#""original_pass":true,"changed_pass":false"#));
    assert!(result.contains(r#""original_pass":false,"changed_pass":true"#));
    assert!(result.contains(r#""exported":false,"candidate":null,"proposal":{"status":"verified""#));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    let out = dir.0.join("review");
    let with_out = |args: &[&str], code| invoke(&[args, &["--out", "review"]].concat(), code);
    for args in [
        &["--answers", "21", "26"][..],
        &["--expect", rev, "--answers", "21", "26 + 1"],
        &["--expect", rev, "--answers", "21"],
        &["--expect", &format!("{rev}f"), "--answers", "21", "26"],
        &["2", "--expect", rev, "--answers", "21", "26"],
    ] {
        assert!(with_out(args, 2).contains(r#""status":"error""#));
        assert!(!out.exists());
    }
    dir.put("trays.qw", &format!("# edited\n{TRAYS}"));
    assert!(with_out(&submit, 2).contains("question.stale_revision"));
    assert!(!out.exists());
    dir.put("trays.qw", TRAYS);
    let saved = with_out(&submit, 1);
    assert_eq!(
        fs::read_to_string(out.join("decision.json")).unwrap(),
        saved
    );
    assert!(!out.join("candidate.qw").exists());
    let req = fs::read_to_string(out.join("requirements.qw")).unwrap();
    assert!(req.contains("(16, 0, 0) => 21\n\t\t(16, 0, 1) => 26"));
    assert_eq!(
        fs::read_to_string(out.join("proposal.qw")).unwrap(),
        req.replace("3 * wide + 2 * narrow", "(3 * wide + 2 * narrow) + tag")
    );
    with_out(&["--expect", rev, "--answers", "21", "22"], 2);
    assert!(!out.join("candidate.qw").exists());
    assert_eq!(
        fs::read_to_string(out.join("decision.json")).unwrap(),
        saved
    );
    assert_eq!(fs::read_to_string(dir.0.join("trays.qw")).unwrap(), TRAYS);
}

#[test]
fn cancelling_either_prompt_leaves_no_partial_decision() {
    use std::{io::Write, process::Stdio};
    let dir = Folder::new();
    dir.put("trays.qw", TRAYS);
    let interactive = |input: &str| {
        let mut p = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .current_dir(&dir.0)
            .arg("audit")
            .args(PAIR)
            .args(["--out", "copy"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let output = p.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    for cancel in ["\n", "21\n", "21\ncancel\n", "21\r\n\r\n"] {
        let msg = interactive(cancel);
        assert!(msg.contains("Cancelled") && !msg.contains("Original 21"));
        assert!(!dir.0.join("copy").exists());
    }
    let msg = interactive("21\r\n22\r\n");
    assert!(msg.contains("Only the original passes all 5"));
    assert!(dir.0.join("copy/candidate.qw").exists());
    assert!(!dir.0.join("copy/proposal.qw").exists());
    dir.put("single.qw", include_str!("../../../examples/shop/cart.qw"));
    assert!(dir
        .audit(&["single.qw", "--mutations", "--ask-pair", "--json"], 2)
        .contains("mutations.no_pair"));
    assert!(dir
        .audit(
            &["single.qw", "--mutations", "--ask-pair", "0", "--json"],
            2
        )
        .contains("mutations.pair_index"));
}

#[test]
fn a_surviving_change_in_an_import_exports_both_modules() {
    let dir = Folder::new();
    dir.put(
        "qwain.toml",
        "[project]\nentry = \"app.qw\"\nmodules = [\"price.qw\"]\n",
    );
    let price = "pub fn fee(x: int) -> int:\n\treturn if x >= 3: 1 else: 0\n";
    let app = "import price.fee\npub fn bill(x: int in 1..=4, tag: int in 0..=1) -> int:\n\texamples:\n\t\t(1, 0) => 0\n\treturn fee(x) + tag\n";
    dir.put("price.qw", price);
    dir.put("app.qw", app);
    let args = [".", "--mutations", "--function", "fee", "--ask-pair", "1"];
    let invoke =
        |tail: &[&str], code| dir.audit(&[args.as_slice(), tail, &["--json"]].concat(), code);
    let q = invoke(&[], 0);
    assert!(
        q.contains(r#""path":"app.qw","function":"bill""#)
            && q.contains(r#""edit_path":"price.qw""#)
    );
    let answer = [
        "--expect",
        revision(&q),
        "--answers",
        "0",
        "1",
        "--out",
        "save",
    ];
    dir.put("price.qw", &format!("{price}# new\n"));
    assert!(invoke(&answer, 2).contains("stale_revision"));
    dir.put("price.qw", price);
    let d = invoke(&answer, 0);
    assert!(d.contains(r#""status":"changed""#), "{d}");
    assert_eq!(
        fs::read_to_string(dir.0.join("save/candidate.qw")).unwrap(),
        price.replace(">=", ">")
    );
    assert!(fs::read_to_string(dir.0.join("save/requirements.qw"))
        .unwrap()
        .contains("(3, 0) => 0\n\t\t(3, 1) => 1"));
    assert_eq!(fs::read_to_string(dir.0.join("price.qw")).unwrap(), price);
    assert_eq!(fs::read_to_string(dir.0.join("app.qw")).unwrap(), app);
}

const QUEUE: &str = include_str!("../../../examples/shop/queue.qw");

#[test]
fn the_same_counterexample_is_reported_for_a_single_file_two_files_and_a_blind_pair() {
    let dir = Folder::new();
    dir.put("a.qw", QUEUE);
    let b = QUEUE.replace("x <= 7", "x < 7");
    dir.put("b.qw", &b);
    let single = dir.audit(&["a.qw", "--json"], 1);
    let detail = r#""clause":1,"actual":9,"expected":10"#;
    assert!(single.contains(detail), "{single}");
    let together = ["a.qw", "--shared", "b.qw", "batch_seconds", "--json"];
    let result = dir.audit(&together, 1);
    assert!(result.contains(r#""status":"shared_failure""#));
    assert_eq!(result.matches(detail).count(), 2);
    assert!(dir
        .audit(&together[..4], 1)
        .contains("Both versions computed 9 for batch_seconds(1, 3, 2)."));
    let args = [
        "a.qw",
        "--mutations",
        "--function",
        "setup_time",
        "--ask-pair",
    ];
    let prompt = dir.audit(&[&args[..], &["--json"]].concat(), 0);
    assert!(!prompt.contains("shared_failure") && !prompt.contains("expected"));
    let submit = |code| {
        dir.audit(
            &[
                &args[..],
                &[
                    "--expect",
                    revision(&prompt),
                    "--answers",
                    "25",
                    "32",
                    "--out",
                    "review",
                    "--json",
                ],
            ]
            .concat(),
            code,
        )
    };
    dir.put("a.qw", &QUEUE.replace("nodes - jobs", "jobs - nodes"));
    assert!(submit(2).contains("stale_revision"));
    assert!(!dir.0.join("review").exists());
    dir.put("a.qw", QUEUE);
    let decision = submit(1);
    assert_eq!(decision.matches(detail).count(), 2);
    assert_eq!(decision.matches(r#""changed_pass":true"#).count(), 2);
    assert!(decision.contains(r#""status":"neither""#));
    assert!(decision.contains(r#""contracts":{"status":"shared_failure""#));
    assert!(decision.contains(r#""candidate":null,"proposal":{"status":"not_attempted"}"#));
    let out = dir.0.join("review");
    assert_eq!(
        fs::read_to_string(out.join("decision.json")).unwrap(),
        decision
    );
    assert!(fs::read_to_string(out.join("requirements.qw"))
        .unwrap()
        .contains("(7, 1, 2) => 25\n\t\t(7, 1, 3) => 32"));
    assert!(!out.join("candidate.qw").exists() && !out.join("proposal.qw").exists());
    assert_eq!(fs::read_to_string(dir.0.join("a.qw")).unwrap(), QUEUE);
    assert_eq!(fs::read_to_string(dir.0.join("b.qw")).unwrap(), b);
}

#[test]
fn shared_requires_the_same_contract_and_stops_on_incomplete_execution() {
    let dir = Folder::new();
    let good = "fn f(x: int in 0..=1) -> int where result >= 0:\n\treturn x";
    let args = ["a.qw", "--shared", "b.qw", "f", "--json"];
    dir.put("a.qw", good);
    dir.put("b.qw", good);
    assert!(dir
        .audit(&args, 0)
        .contains(r#""status":"no_counterexample","probes":2,"exhaustive":true"#));
    for (source, reason) in [
        (good.replace(">= 0", "== 0"), "audit.contract_mismatch"),
        (
            good.replace("return x", "return 1 // x"),
            "audit.incomplete",
        ),
        (good.replace(" where result >= 0", ""), "audit.no_contract"),
        (good.replace("0..=1", "0..=2"), "audit.signature_mismatch"),
    ] {
        dir.put("b.qw", &source);
        let r = dir.audit(&args, 2);
        assert!(r.contains(reason) && !r.contains("shared_failure"), "{r}");
    }
    dir.put("b.qw", &good.replace("return x", "return -1"));
    let result = dir.audit(&args, 1);
    assert!(
        result.contains(r#""status":"contract_failure""#)
            && result.contains(r#""actual":-1,"expected":null"#)
    );
    assert!(dir
        .audit(
            &["a.qw", "--shared", "b.qw", "f", "--out", "export", "--json"],
            2
        )
        .contains("audit.shared_options"));
    assert!(!dir.0.join("export").exists());
}

#[test]
fn matching_rejections_are_observations_without_a_claim_about_the_rule() {
    let dir = Folder::new();
    let source="fn valid(x:int)-> bool:\n\treturn x > 0\nfn rate(n:int in 0..=4) -> int where valid(result):\n\treturn 0";
    dir.put("a.qw", source);
    dir.put("b.qw", &source.replace("> 0", "> 1"));
    let cmd = ["a.qw", "--shared", "b.qw", "rate", "--json"];
    let result = dir.audit(&cmd, 1);
    assert!(result.contains(r#""status":"contract_failure""#));
    assert!(result.contains(r#""matching_rejection":{"call":"rate(0)","inputs":[0],"clause":1,"actual":0,"expected":null}"#));
    assert!(dir
        .audit(&cmd[..4], 1)
        .contains("Rule equivalence is unconfirmed"));
}

#[test]
fn a_proposal_is_reviewed_on_a_fixed_snapshot_and_only_exported_on_acceptance() {
    let dir = Folder::new();
    let text = include_str!("../../../examples/tabs.qw")
        .replace("-> int:", "-> int: # keep")
        .replace('\n', "\r\n");
    dir.put("tabs.qw", &text);
    let list = ["tabs.qw", "--suggest", "restore", "--json"];
    let result = dir.audit(&list, 0);
    assert!(result.contains(r#""status":"review","origin":"examples","examples":4"#));
    let rev = result
        .split_once(r#""revision":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let mut args = vec!["tabs.qw", "--suggest", "restore", "--expect", rev];
    let choice = |tail: &[&str], code| dir.audit(&[&args[..], tail].concat(), code);
    assert!(choice(&["--reject", "1", "--json"], 0).contains(r#""status":"rejected""#));
    assert!(choice(&["--probe", "1", "--json"], 0).contains(r#""status":"no_counterexample""#));
    for tail in [
        ["--accept", "0", "--out", "bad", "--json"],
        ["--accept", "5", "--out", "bad", "--json"],
        ["--reject", "1", "--out", "bad", "--json"],
        ["--probe", "1", "--out", "bad", "--json"],
    ] {
        choice(&tail, 2);
    }
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    let accept = ["--accept", "1", "--out", "review", "--json"];
    assert!(choice(&accept, 0).contains(r#""status":"exported""#));
    choice(&accept, 2);
    assert_eq!(
        fs::read_to_string(dir.0.join("review/requirements.qw")).unwrap(),
        text.replace(
            "-> int:",
            "-> int where not private_session or result == 0:"
        )
    );
    assert_eq!(fs::read_to_string(dir.0.join("tabs.qw")).unwrap(), text);
    dir.put("tabs.qw", &text.replace("return 0", "return 1"));
    assert!(choice(&["--accept", "1", "--out", "stale", "--json"], 2).contains("stale_revision"));
    assert!(!dir.0.join("stale").exists());
    dir.put("tabs.qw", &text);
    args.splice(3..3, ["--rule", "not private_session or result == 0"]);
    args.extend(["--accept", "1", "--out", "mixed", "--json"]);
    assert!(dir.audit(&args, 2).contains("stale_revision"));
    assert!(!dir.0.join("mixed").exists());
}

#[test]
fn probe_a_hypothesis_without_applying_it_or_running_other_functions() {
    let dir = Folder::new();
    let text="fn unrelated(n:int) -> int where result == 0:\n\treturn n // 0\nfn f(n:int in 0..=9) -> int:\n\texamples:\n\t\t1 => 1\n\t\t2 => 2\n\t\t3 => 3\n\treturn if n == 4: 0 else: n";
    dir.put("a.qw", text);
    let options = ["a.qw", "--suggest", "f", "--rule", "result == n"];
    let review = dir.audit(&[&options[..], &["--json"]].concat(), 0);
    let rev = review
        .split_once(r#""revision":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let result = dir.audit(
        &[&options[..], &["--expect", rev, "--probe", "1", "--json"]].concat(),
        1,
    );
    assert!(
        result.contains(r#""status":"counterexample""#)
            && result.contains("f(4)")
            && result.contains(r#""actual":0,"expected":4"#)
    );
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    assert!(dir
        .audit(
            &["a.qw", "--suggest", "f", "--rule", "result > n", "--json"],
            2
        )
        .contains("suggest.conflict"));
    dir.audit(
        &[
            "a.qw",
            "--suggest",
            "f",
            "--accept",
            "1",
            "--out",
            "unexpected",
            "--json",
        ],
        2,
    );
    assert!(!dir.0.join("unexpected").exists());
}
