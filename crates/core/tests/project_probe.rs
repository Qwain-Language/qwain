use qwain_core::script::project::{
    CheckedPair, ProbeOutcome, ProbeQuestion, ProbeSpec, Snapshot, MAX_PROBE_ANSWER,
    MAX_PROBE_PAIRS,
};
use qwain_core::script::BehaviorSide;

fn shop(rate: &str) -> Snapshot {
    Snapshot::parse(
        "main.qw",
        &[
            ("main.qw", include_str!("../../../examples/postage/main.qw")),
            (
                "offer.qw",
                include_str!("../../../examples/postage/offer.qw"),
            ),
            (
                "vendor/postage/price.qwain",
                include_str!("../../../examples/postage/packages/original/price.qwain"),
            ),
            ("vendor/postage/rates.qw", rate),
        ],
    )
    .unwrap()
}

const ORIGINAL: &str = include_str!("../../../examples/postage/packages/original/rates.qw");
const CAPPED: &str = include_str!("../../../examples/postage/packages/capped/rates.qw");

fn projects(main: &str, a: &str, b: &str) -> [Snapshot; 2] {
    [a, b]
        .map(|s| Snapshot::parse("main.qw", &[("main.qw", main), ("vendor/x/lib.qw", s)]).unwrap())
}

fn ask<'a>(pair: &CheckedPair<'a>, query: &str, checked: usize) -> Box<ProbeQuestion<'a>> {
    let report = pair.probe(&query.parse().unwrap());
    assert_eq!(report.checked, checked);
    match report.outcome {
        ProbeOutcome::Question(q) => q,
        ProbeOutcome::Incomplete(e) => panic!("unexpected failure on {query}: {e}"),
        ProbeOutcome::NoDifference => panic!("missed a difference in {query}"),
    }
}

fn incomplete(pair: &CheckedPair<'_>, query: &str, tried: usize, code: &str) {
    let report = pair.probe(&query.parse().unwrap());
    assert_eq!(report.checked, tried, "{query}");
    let ProbeOutcome::Incomplete(error) = report.outcome else {
        panic!("{query}")
    };
    assert!(error.contains(code), "{query}: {error}");
}

#[test]
fn the_question_belongs_to_the_shop_and_either_or_neither_version_can_match() {
    let (a, b) = (shop(ORIGINAL), shop(CAPPED));
    let pair = CheckedPair::new(&a, &b);
    let q = ask(&pair, "checkout(0..121)", 101);
    assert_eq!(
        (q.path(), q.function(), q.input(), q.answer_type()),
        ("main.qw", "checkout", 100, "str")
    );
    for (text, before, after) in [("Fee 0", 5, 4), ("Fee 5", 4, 5), ("Fee 3", 4, 4)] {
        let decision = q.confirm(text).unwrap();
        assert_eq!(
            decision.selected(),
            match text {
                "Fee 0" => Some(BehaviorSide::Left),
                "Fee 5" => Some(BehaviorSide::Right),
                _ => None,
            }
        );
        assert_eq!(decision.example, format!("100 => \"{text}\""));
        assert!(decision
            .source
            .contains(&format!("\n\t\t{}\n", decision.example)));
        assert_eq!((decision.before.total, decision.after.total), (5, 5));
        assert_eq!(
            (decision.before.passed, decision.after.passed),
            (before, after)
        );
    }
    assert_eq!(
        a.file("main.qw").unwrap().source(),
        b.file("main.qw").unwrap().source()
    );
    assert!(!a.file("main.qw").unwrap().source().contains("100 =>"));
}

#[test]
fn a_qualified_caller_takes_a_boolean_answer_without_editing_the_library() {
    let (a, b) = (shop(ORIGINAL), shop(CAPPED));
    let pair = CheckedPair::new(&a, &b);
    let q = ask(&pair, "offer.earlier(99..=100)", 2);
    assert_eq!(q.path(), "offer.qw");
    assert_eq!(q.answer_type(), "bool");
    assert!(q.confirm("true").unwrap().before.matches());
    assert!(q.confirm("false").unwrap().after.matches());
    for input in ["1", "True", "true or false", "false # hi"] {
        assert!(q.confirm(input).is_err());
    }
    incomplete(
        &pair,
        "vendor.postage.rates.free(99..=100)",
        0,
        "probe.caller",
    );
    incomplete(&pair, "main(0..1)", 0, "probe.pure_function");
    incomplete(&pair, "quote(0..1)", 0, "probe.pure_function");
    incomplete(&pair, "elsewhere.ask(0..1)", 0, "probe.module");
}

#[test]
fn a_matching_prefix_a_complete_range_and_a_partial_search_are_different() {
    let (a, b) = (shop(ORIGINAL), shop(CAPPED));
    let pair = CheckedPair::new(&a, &b);
    let r = pair.probe(&"checkout(-2..100)".parse().unwrap());
    assert!(matches!(r.outcome, ProbeOutcome::NoDifference));
    assert_eq!(r.checked, 102);
    let q = ask(&pair, "checkout(100..=100)", 1);
    assert_eq!(q.input(), 100);
    let same = CheckedPair::new(&a, &a);
    let full = same.probe(&format!("checkout(0..{MAX_PROBE_PAIRS})").parse().unwrap());
    assert_eq!(full.checked, MAX_PROBE_PAIRS);
    assert!(full.remaining.is_none());
    assert!(matches!(full.outcome, ProbeOutcome::NoDifference));
    let first = pair.probe(&"offer.earlier(-156..121)".parse().unwrap());
    assert_eq!(first.checked, MAX_PROBE_PAIRS);
    assert_eq!(first.remaining.as_deref(), Some("offer.earlier(100..=120)"));
    let q = ask(&pair, first.remaining.as_deref().unwrap(), 1);
    assert_eq!(q.input(), 100);
    let near_max = same.probe(
        &"checkout(9223372036854775551..=9223372036854775807)"
            .parse()
            .unwrap(),
    );
    assert_eq!(
        near_max.remaining.as_deref(),
        Some("checkout(9223372036854775807..=9223372036854775807)")
    );
    incomplete(
        &same,
        "checkout(-9223372036854775808..=9223372036854775807)",
        MAX_PROBE_PAIRS,
        "limit.probe",
    );
}

#[test]
fn the_bounds_are_literal_finite_and_ascending() {
    for s in [
        "",
        "f()",
        "f(1)",
        "f(0..)",
        "f(10..9)",
        "f(0..0)",
        "f(-9223372036854775808..-9223372036854775808)",
        "f(0..1+2)",
        "f(1..x)",
        "f(x..y)",
        "f(1..2, 1..2)",
        "f(1..2)\n",
        "a..b(1..3)",
        "f(0..=9223372036854775808)",
        "f(0..1) # hi",
        "f(0..1) or g(0..1)",
        "f(foo()..2)",
        "../f(0..1)",
    ] {
        assert!(s.parse::<ProbeSpec>().is_err(), "{s:?}");
    }
}

const SOURCE: &str = "import vendor.x.lib.foo\nfn f(n: int) -> int:\n    return foo(n)";
const BASE: &str = "pub fn foo(n: int) -> int:\n    return n";

#[test]
fn first_example_matches_crlf_spaces_and_exact_signed_integer_boundaries() {
    let main = SOURCE.replace('\n', "\r\n");
    let [a, b] = projects(&main, BASE, &BASE.replace("return n", "return 0"));
    let pair = CheckedPair::new(&a, &b);
    for value in [i64::MIN, i64::MAX] {
        let q = ask(&pair, &format!("f({value}..={value})"), 1);
        assert_eq!(q.input(), value);
        assert_eq!(q.answer_type(), "int");
        let d = q.confirm(&value.to_string()).unwrap();
        assert!(d.before.matches() && !d.after.matches());
        assert_eq!(
            d.source,
            main.replace(
                "    return",
                &format!("    examples:\r\n        {value} => {value}\r\n\r\n    return")
            )
        );
        assert!(q.confirm("9223372036854775808").is_err());
        assert!(q.confirm("0 # code").is_err());
        assert!(q.confirm("0 + 1").is_err());
    }
}

#[test]
fn a_string_answer_round_trips_as_one_literal_even_with_template_delimiters() {
    let (a, b) = (shop(ORIGINAL), shop(CAPPED));
    let pair = CheckedPair::new(&a, &b);
    let q = ask(&pair, "checkout(100..101)", 1);
    for text in ["", "Привет {total} # => ?", "\"}\t\\{{", "🦊'\\\" # hi"] {
        let decision = q.confirm(text).unwrap();
        assert_eq!((decision.before.passed, decision.after.passed), (4, 4));
        assert_eq!(
            decision.source.lines().count(),
            a.file("main.qw").unwrap().source().lines().count() + 1
        );
    }
    for text in [
        "\r",
        "\n\t\t100 => 0",
        "\0",
        &"я".repeat(MAX_PROBE_ANSWER / 2 + 1),
    ] {
        assert!(q.confirm(text).is_err());
    }
}

#[test]
fn a_bad_input_stops_both_searches_before_a_later_witness() {
    let update = "pub fn foo(n: int) -> int:\n    if n < 0:\n        return n\n    return 3 // n";
    let [a, b] = projects(SOURCE, BASE, update);
    incomplete(
        &CheckedPair::new(&a, &b),
        "f(-2..4)",
        2,
        "after f(0): runtime.division_by_zero",
    );
    incomplete(
        &CheckedPair::new(&b, &a),
        "f(-2..4)",
        2,
        "before f(0): runtime.division_by_zero",
    );
    incomplete(
        &CheckedPair::new(&b, &b),
        "f(0..2)",
        0,
        "runtime.division_by_zero",
    );
}

#[test]
fn a_moving_or_failed_assertion_blocks_a_question_even_if_the_text_stayed_the_same() {
    let changed = BASE.replace("return n", "return n + 1");
    for (example, code) in [
        ("1 => 1", "probe.failing_example"),
        ("1 => foo(1)", "probe.examples_changed"),
    ] {
        let main = SOURCE.replace(
            "    return",
            &format!("    examples:\n        {example}\n    return"),
        );
        let [a, b] = projects(&main, BASE, &changed);
        incomplete(&CheckedPair::new(&a, &b), "f(0..3)", 0, code);
    }
    let [a, b] = projects(
        SOURCE,
        BASE,
        &changed.replace("    return", "    examples:\n        1 => 2\n    return"),
    );
    incomplete(
        &CheckedPair::new(&a, &b),
        "f(0..3)",
        0,
        "probe.examples_changed",
    );
}

#[test]
fn aliases_and_negative_inclusive_ranges_are_valid_but_wrong_signatures_are_not() {
    let main="import vendor.x.lib.foo\ntype Amount = int\nfn f(n: Amount) -> Amount:\n    return foo(n)\nfn g(n: str) -> str:\n    return n\nfn h(x: int, y: int) -> int:\n    return x + y";
    let [a, b] = projects(main, BASE, &BASE.replace("return n", "return n + 1"));
    let pair = CheckedPair::new(&a, &b);
    let q = ask(&pair, "f(-4..=-3)", 1);
    assert_eq!(q.input(), -4);
    assert!(q.confirm("-3").unwrap().after.matches());
    incomplete(&pair, "g(0..1)", 0, "probe.signature");
    incomplete(&pair, "h(0..1)", 0, "probe.signature");
    incomplete(&pair, "unlisted(0..1)", 0, "probe.function");
}

#[test]
fn an_allowance_is_shared_instead_of_granting_a_full_vm_per_pair() {
    let program="fn f(n: int) -> int:\n    var s = n\n    for i in 0..10000:\n        s = s + i\n    return s";
    let a = Snapshot::parse("main.qw", &[("main.qw", program)]).unwrap();
    let pair = CheckedPair::new(&a, &a);
    let r = pair.probe(&"f(0..256)".parse().unwrap());
    assert!(r.remaining.is_none());
    let ProbeOutcome::Incomplete(why) = r.outcome else {
        panic!("budget did not run out")
    };
    assert!(r.checked > 0 && r.checked < 256, "{}", r.checked);
    assert!(
        why.contains("limit.steps") || why.contains("limit.memory"),
        "{why}"
    );
}

#[test]
fn the_plan_checks_signatures_and_rejects_effects_without_calling_the_function() {
    let source="fn value(n: int) -> int:\n    return 40 // n\nfn main() -> Result[Unit, IoError] uses [console.write]:\n    return runtime.out.write(\"must not run\")";
    let p = Snapshot::parse("main.qw", &[("main.qw", source)]).unwrap();
    let spec = |q: &str| q.parse::<ProbeSpec>().unwrap();
    spec("value(0..4)").validate(&p, &p).unwrap();
    assert_eq!(
        spec("main(0..4)").validate(&p, &p).unwrap_err(),
        "probe.pure_function"
    );
    let pair = CheckedPair::new(&p, &p);
    incomplete(&pair, "value(0..4)", 0, "division_by_zero");
    incomplete(&pair, "main(0..4)", 0, "probe.pure_function");
}

#[test]
fn a_constrained_input_stops_at_the_first_invalid_argument() {
    let main = "type Day = int in 1..=7\nfn same(n: Day) -> Day:\n    return n";
    let p = Snapshot::parse("main.qw", &[("main.qw", main)]).unwrap();
    let pair = CheckedPair::new(&p, &p);
    incomplete(&pair, "same(0..=7)", 0, "before same(0)");
    incomplete(&pair, "same(6..=8)", 2, "before same(8)");
    let report = pair.probe(&"same(1..=7)".parse().unwrap());
    assert_eq!(report.checked, 7);
    assert!(matches!(report.outcome, ProbeOutcome::NoDifference));
}

#[test]
fn text_that_cannot_be_entered_as_a_single_answer_cannot_be_a_question() {
    let main = SOURCE.replace("-> int:", "-> str:");
    let lib = "pub fn foo(n: int) -> str:\n    return \"ok\"";
    let long = "я".repeat(MAX_PROBE_ANSWER / 2 + 1);
    for (text, code) in [
        ("a\\nb", "probe.single_line"),
        (long.as_str(), "limit.probe_answer"),
    ] {
        let other = lib.replace("\"ok\"", &format!("\"{text}\""));
        let [a, b] = projects(&main, lib, &other);
        incomplete(&CheckedPair::new(&a, &b), "f(0..4)", 1, code);
        incomplete(&CheckedPair::new(&b, &a), "f(0..4)", 1, code);
    }
}

#[test]
fn two_matching_expectations_cannot_hide_a_change_to_their_test_inputs() {
    let root="import vendor.x.lib.foo\nfn f(n: int) -> int:\n    examples:\n        foo(0) => 0\n    return 0";
    let [a, b] = projects(root, BASE, &BASE.replace("return n", "return 1"));
    let pair = CheckedPair::new(&a, &b);
    assert!(pair.reports().iter().all(|side| side
        .as_ref()
        .unwrap()
        .iter()
        .all(|file| file.failures.is_empty())));
    incomplete(&pair, "f(0..1)", 0, "probe.examples_changed");
}
