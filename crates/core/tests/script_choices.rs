use qwain_core::script::{Script, Value};
use qwain_core::Operator::{Gt, Ne};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

#[test]
fn mirrored_team_scores_distinguish_two_repairs_without_an_oracle() {
    let source = CUP.replace("peak > other_peak", "peak < other_peak");
    let script = Script::parse(&source).unwrap();
    let result = script.comparison_choices("leads").unwrap();
    assert_eq!(result.attempted, 15);
    let actions = &result.alternatives;
    assert_eq!(actions.len(), 2);
    assert_eq!((actions[0].new, actions[1].new), (Gt, Ne));
    let question = result.question.unwrap();
    assert_eq!(question.args, [183, 92, 183, 94]);
    assert_eq!(question.answers, [false, true]);
    for (a, expected) in actions.iter().zip(question.answers) {
        let trial = script
            .preview_comparison("leads", a.ordinal, a.old, a.new)
            .unwrap();
        let candidate = Script::parse(&trial.source).unwrap();
        let args: Vec<_> = question.args.iter().copied().map(Value::Int).collect();
        assert_eq!(
            candidate.call("leads", args.clone()).unwrap(),
            Value::Bool(expected)
        );
        assert_eq!(
            candidate.call_typed("leads", args).unwrap(),
            Value::Bool(expected)
        );
    }
}

#[test]
fn multiple_repairs_do_not_mean_their_behavior_differs() {
    let source = CUP.replace("total == other_total", "total < other_total");
    let choices = Script::parse(&source)
        .unwrap()
        .comparison_choices("leads")
        .unwrap();
    assert_eq!(choices.alternatives.len(), 2);
    assert!(choices.question.is_none());
}

#[test]
fn distinguish_no_failure_from_no_passing_edit() {
    let clean = Script::parse(CUP).unwrap();
    assert_eq!(
        clean.comparison_choices("leads").unwrap_err(),
        "preview.no_failing_predicate"
    );
    let src = "fn f(n: int) -> bool:\n\texamples:\n\t\t0 => false\n\t\t0 => true\n\treturn n > 0";
    let choices = Script::parse(src).unwrap().comparison_choices("f").unwrap();
    assert_eq!(choices.attempted, 5);
    assert!(choices.alternatives.is_empty() && choices.question.is_none());
}

#[test]
fn erroneous_execution_does_not_count_as_exhaustive_search() {
    let src = "fn f(n: int) -> bool:\n\texamples:\n\t\t9223372036854775807 => false\n\treturn n > 0 or n + 1 == 0";
    let error = Script::parse(src)
        .unwrap()
        .comparison_choices("f")
        .unwrap_err();
    assert!(error.contains("overflow"), "{error}");
}

#[test]
fn selected_examples_run_in_both_interpreters_including_default_arguments() {
    let cup = Script::parse(CUP).unwrap();
    for (name, count) in [("median", 2), ("medal", 3), ("leads", 4), ("fits", 5)] {
        let cases = cup.test_typed(name).unwrap();
        assert_eq!(cases.len(), count);
        assert!(cases.iter().all(|r| r.function == name && r.passed()));
    }
    assert!(cup.test_typed("main").is_err());
    let file = include_str!("../../../examples/best-two.qw");
    let other = Script::parse(file).unwrap();
    let rows = other.test_typed("best_two").unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|r| r.passed()));
    let changed = Script::parse(&file.replace("[73] => 73", "[73] => 72")).unwrap();
    assert!(!changed.test_typed("best_two").unwrap()[1].passed());
    let ir = other.typed("best_two").unwrap().to_string();
    assert!(ir.contains("List[int] as List[Score]") && ir.contains("var total: int"));
    assert!(ir.contains("sort(%0)") && ir.contains("if ("));
}
