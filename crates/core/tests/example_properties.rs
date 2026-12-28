use qwain_core::script::project::{Snapshot, TestSession};
use qwain_core::script::{ExampleConflict, Script};

const SHOP: &str = include_str!("../../../examples/shop/properties.qw");

fn conflict(source: &str) -> ExampleConflict {
    let mut problem = None;
    let err = Script::parse_with_conflict(source, &mut problem).unwrap_err();
    let problem = problem.unwrap_or_else(|| panic!("{err}"));
    assert_eq!(problem.to_string(), err);
    problem
}

fn pair(rule: &str, a: &str, b: &str) -> String {
    format!(
        "fn f(x: int, y: int) -> int:\n\texamples where {rule}:\n\t\t{a}\n\t\t{b}\n\treturn 1 // 0"
    )
}

#[test]
fn passing_examples_can_contradict_each_other_without_a_failing_call() {
    let source = SHOP.replace("(6, 6) => 0", "(3, 7) => 0");
    let plain = source.replace(" where symmetric(x, y)", "");
    let rows = Script::parse(&plain).unwrap().test_typed_all().unwrap();
    assert!(rows.iter().all(|r| r.passed()));
    let c = conflict(&source);
    assert_eq!(c.function, "vote");
    assert_eq!(c.property, "symmetric(x, y)");
    assert_eq!(c.property_line, 4);
    assert_eq!(c.lines, [5, 6]);
    assert_eq!(c.examples, ["(7, 3) => 1", "(3, 7) => 0"]);
    let mut old = Some(c);
    Script::parse_with_conflict(SHOP, &mut old).unwrap();
    assert!(old.is_none());
}

#[test]
fn compare_only_matching_contexts_and_allow_ties_in_either_source_order() {
    let high = "(9223372036854775807, 2) => -9223372036854775808";
    let low = "(-9223372036854775808, 2) => 9223372036854775807";
    for (a, b) in [(high, low), (low, high)] {
        let c = conflict(&pair("nondecreasing(x)", a, b));
        assert_eq!(c.lines, [3, 4]);
        Script::parse(&pair("nonincreasing(x)", a, b)).unwrap();
    }
    let rules = "(nondecreasing(x), nonincreasing(y))";
    let a = "(2, 1) => 0";
    Script::parse(&pair(rules, a, "(3, 1) => 0")).unwrap();
    Script::parse(&pair(rules, a, "(3, 2) => -1")).unwrap();
    let c = conflict(&pair(rules, a, "(2, 2) => 1"));
    assert_eq!(c.property, "nonincreasing(y)");
    let c = conflict(&pair(rules, a, "(2, 1) => 1"));
    assert_eq!(c.property, "same_input");
}

#[test]
fn swapping_flags_keeps_the_other_parameters_fixed() {
    let source = "fn f(a: bool, n: int, b: bool) -> bool:
    examples where symmetric(a, b):
        (true, 2, false) => true
        (false, 0, true) => false
        (false, 2, true) => true
    return a or b";
    Script::parse(source).unwrap();
    let c = conflict(&source.replace("(false, 2, true) => true", "(false, 2, true) => false"));
    assert_eq!(c.lines, [3, 5]);
}

#[test]
fn reject_invalid_declarations_and_executable_expressions_without_running_them() {
    for (rule, code) in [
        ("ordered(x)", "property_syntax"),
        ("symmetric(x, x)", "property_pair"),
        ("symmetric(x, z)", "property_parameter"),
        ("symmetric(x, y + 1)", "property_parameter"),
        ("(symmetric(x, y), symmetric(y, x))", "property_duplicate"),
    ] {
        let src = pair(rule, "(0, 0) => 0", "(1, 1) => 1");
        let err = Script::parse(&src).unwrap_err();
        assert!(err.contains(code), "{err}");
    }
    for row in ["(1 // 0, 1) => 0", "(0, 1) => 1 // 0", "(0, 1) => f(0, 1)"] {
        let src = pair("symmetric(x, y)", row, "(2, 2) => 0");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            "3 example.property_literal"
        );
    }
    let src = SHOP.replace("nonincreasing(total)", "nonincreasing(express)");
    assert!(Script::parse(&src).unwrap_err().contains("property_order"));
    let src = SHOP.replace("total: int", "total: int in 0..50");
    assert!(Script::parse(&src).unwrap_err().contains("type.expected"));
}

#[test]
fn a_missing_partner_prompts_a_question_even_without_a_branch() {
    let s = Script::parse(SHOP).unwrap();
    let report = s.gaps("vote").unwrap();
    let q = &report.questions[0];
    assert_eq!((q.kind, q.line), ("property", 4));
    assert_eq!(q.example, "(3, 7) => ?");
    let src = "fn f(n: int) -> int:\n\texamples where nondecreasing(n):\n\t\t4 => -4\n\treturn -n";
    let report = Script::parse(src).unwrap().gaps("f").unwrap();
    assert_eq!(report.questions.len(), 2);
    assert!(report.questions.iter().all(|q| q.kind == "property"));
    let src = src.replace("nondecreasing", "nonincreasing");
    let report = Script::parse(&src).unwrap().gaps("f").unwrap();
    assert!(report.questions.is_empty());
}

#[test]
fn confirming_an_answer_cannot_silently_override_an_existing_property() {
    let left = Script::parse(SHOP).unwrap();
    let fixed = SHOP.replace(
        "x >= 7 and y >= 3",
        "x >= 3 and y >= 3 and (x >= 7 or y >= 7)",
    );
    let right = Script::parse(&fixed).unwrap();
    let question = left.distinguish(&right, "vote").unwrap();
    assert_eq!(question.example(), "(3, 7) => ?");
    let err = left.confirm(&right, &question, 0).unwrap_err();
    assert!(err.contains("example.conflict"));
    let decision = left.confirm(&right, &question, 1).unwrap();
    let (_, candidate) = decision.candidate.unwrap();
    assert!(candidate.contains("examples where symmetric(x, y):"));
    assert!(candidate.contains("(3, 7) => 1"));
    let script = Script::parse(&candidate).unwrap();
    assert!(script.test_typed_all().unwrap().iter().all(|r| r.passed()));
}

#[test]
fn comparisons_and_incremental_sessions_notice_a_removed_rule() {
    let removed = SHOP.replace(" where symmetric(x, y)", "");
    let left = Script::parse(SHOP).unwrap();
    let right = Script::parse(&removed).unwrap();
    assert_eq!(
        left.distinguish(&right, "vote").unwrap_err(),
        "behavior.examples_changed"
    );
    let snapshot = |s: &str| Snapshot::parse("shop.qw", &[("shop.qw", s)]).unwrap();
    let (a, b) = (snapshot(SHOP), snapshot(&removed));
    assert_eq!(b.changed_examples(&a), ["shop.vote"]);
    let mut session = TestSession::default();
    session.check(&a).unwrap();
    let report = session.check(&b).unwrap();
    assert_eq!(report[0].reused.len(), 3);
}
