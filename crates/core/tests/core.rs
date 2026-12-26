use qwain_core::{analyze, Analysis, Operator, Outcome, Program, DEFAULT_STEPS, MAX_SOURCE};

const BALLOT: &str = include_str!("../../../examples/ballot.qw");

fn ready(text: &str) -> Program {
    let Analysis::Ready(program) = analyze(text).unwrap() else {
        panic!("unexpected draft")
    };
    program
}

#[test]
fn ballot_checks_all_examples_before_and_after_formatting() {
    let canonical = BALLOT.replace("\r\n", "\n");
    let source = format!(
        "# Судьи\r\n{}",
        canonical.replace('\t', "    ").replace('\n', "\r\n")
    );
    let first = ready(&source);
    assert_eq!(first.source(), source);
    assert_eq!(first.function_count(), 2);
    let output = first.formatted();
    assert_eq!(
        output,
        format!("# Судьи\r\n{}", canonical.replace('\n', "\r\n"))
    );
    let second = ready(&output);
    assert_eq!(second.formatted(), output);
    for program in [&first, &second] {
        let cases = program.test(DEFAULT_STEPS).unwrap();
        assert_eq!(cases.len(), 10);
        assert!(cases.iter().all(Outcome::passed));
    }
}

#[test]
fn one_operator_has_two_witnesses_and_no_other_text_changes() {
    let source = format!("# <= 100\n{BALLOT}# оставить <= 100");
    let base = ready(&source);
    let target = base.comparison("valid_score", 2).unwrap();
    assert_eq!(target.operator(), Operator::Le);
    let impact = base.preview(&target, Operator::Lt, DEFAULT_STEPS).unwrap();
    assert_eq!(base.source(), source);
    assert_eq!(
        impact.candidate.source(),
        source.replace("score <= 100", "score < 100")
    );
    assert_eq!(impact.affected, ["valid_score", "valid_ballot"]);
    assert_eq!(impact.checked_examples, 10);
    assert_eq!(impact.changes.len(), 2);
    assert_eq!(impact.changes[0].before.args, [100]);
    assert_eq!(impact.changes[1].before.args, [94, 100, 93]);
    let path: Vec<_> = impact.changes[1]
        .path
        .iter()
        .map(|s| (s.line, s.column))
        .collect();
    assert_eq!(path, [(15, 3), (20, 28), (10, 20)]);
    for change in impact.changes {
        assert!(change.before.passed());
        assert!(!change.after);
        assert_eq!(change.path.last(), Some(&target.site()));
    }
    assert_eq!(
        impact
            .candidate
            .test(DEFAULT_STEPS)
            .unwrap()
            .iter()
            .filter(|x| x.passed())
            .count(),
        8
    );
    assert_eq!(
        impact
            .candidate
            .preview(&target, Operator::Le, DEFAULT_STEPS)
            .unwrap_err()
            .code,
        "edit.stale_revision"
    );
    assert_eq!(
        ready(&source)
            .preview(&target, Operator::Lt, DEFAULT_STEPS)
            .unwrap_err()
            .code,
        "edit.stale_revision"
    );
}

#[test]
fn forward_calls_transitive_impact_and_unaffected_examples() {
    let source = "fn outer(n: int) -> bool:
    examples:
        10 => true
    return mid(n)
fn mid(a: int) -> bool:
    return inner(a)
fn fixed(b: int) -> bool:
    examples:
        10 => true
    return true or inner(b)
fn other() -> bool:
    examples:
        () => false
    return false
fn inner(x: int) -> bool:
    return x >= 10";
    let p = ready(source);
    let edit = p.comparison("inner", 1).unwrap();
    let diff = p.preview(&edit, Operator::Gt, DEFAULT_STEPS).unwrap();
    assert_eq!(diff.affected, ["outer", "mid", "fixed", "inner"]);
    assert_eq!(diff.checked_examples, 2);
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].before.function, "outer");
    assert_eq!(diff.changes[0].path.len(), 4);
}

#[test]
fn holes_are_typed_and_do_not_hide_errors_elsewhere() {
    assert_eq!(
        analyze("fn f(n: int) -> bool:\n\treturn f(?next)")
            .unwrap_err()
            .code,
        "call.recursion"
    );
    let source = BALLOT
        .replace("<= 100", "<= ?max")
        .replace("valid_score(c)", "?ready");
    let Analysis::Draft(goals) = analyze(&source).unwrap() else {
        panic!("draft was executable")
    };
    assert_eq!(goals.len(), 2);
    assert_eq!(goals[0].name, "max");
    assert_eq!(goals[0].expected, "int");
    assert_eq!(goals[0].parameters, ["score"]);
    assert_eq!(goals[1].name, "ready");
    assert_eq!(goals[1].expected, "bool");
    assert_eq!(goals[1].parameters, ["a", "b", "c"]);
    assert_eq!(
        analyze(&source.replace("valid_score(b)", "valid_score(typo)"))
            .unwrap_err()
            .code,
        "name.unknown_parameter"
    );
    let Analysis::Draft(goals) =
        analyze(&BALLOT.replace("valid_score(b)", "valid_score(?)")).unwrap()
    else {
        panic!()
    };
    assert_eq!(goals[0].expected, "int");
    assert_eq!(goals[0].name, "");
}

#[test]
fn invalid_declarations_and_calls_fail_before_running() {
    for (before, after, code) in [
        ("valid_ballot(", "valid_score(", "name.duplicate_function"),
        ("b: int", "a: int", "name.duplicate_parameter"),
        ("valid_score(a)", "unknown(a)", "name.unknown_function"),
        ("valid_score(b)", "valid_score(a,b)", "call.arity"),
        ("valid_score(c)", "valid_score(true)", "type.expected_int"),
        ("valid_score(c)", "c", "type.expected_bool"),
        ("valid_score(c)", "valid_ballot(c,b,a)", "call.recursion"),
        (
            "and valid_score(c)",
            "or valid_score(c)",
            "syntax.mixed_logic",
        ),
        ("99 => true", "0 => false", "example.duplicate"),
        ("100 => true", "(100, 1) => true", "example.arity"),
        ("100 => true", "0100 => true", "syntax.integer"),
        (
            "100 => true",
            "9223372036854775808 => true",
            "range.integer",
        ),
        (
            "\treturn",
            "\u{20}\u{20}\u{20}\u{20}return",
            "syntax.indent",
        ),
    ] {
        assert_eq!(
            analyze(&BALLOT.replace(before, after)).unwrap_err().code,
            code,
            "{after}"
        );
    }
}

#[test]
fn short_circuit_and_limits_are_observable() {
    let p = ready(
        "fn f(n: int) -> bool:\n\texamples:\n\t\t-1 => false\n\t\t1 => true\n\treturn 0 <= n < 10",
    );
    assert_eq!(p.test(2).unwrap_err().code, "limit.steps");
    assert_eq!(p.test(3).unwrap().len(), 2);
    let target = p.comparison("f", 2).unwrap();
    assert_eq!(
        p.preview(&target, Operator::Ge, 1).unwrap_err().code,
        "limit.steps"
    );
    assert_eq!(p.comparison("f", 0).unwrap_err().code, "edit.no_comparison");
    assert_eq!(
        analyze(&" ".repeat(MAX_SOURCE + 1)).unwrap_err().code,
        "limit.source"
    );
    let p = ready("fn f() -> bool:\n\texamples:\n\t\t() => false\n\treturn false and true");
    assert!(p.test(1).unwrap()[0].passed());
}

#[test]
fn operator_matrix_preserves_the_oracle_including_already_failing_cases() {
    let p=ready("fn f(n: int) -> bool:\n\texamples:\n\t\t-1 => true\n\t\t0 => false\n\t\t1 => false\n\treturn n<=0");
    let target = p.comparison("f", 1).unwrap();
    for (op, values) in [
        (Operator::Lt, [true, false, false]),
        (Operator::Le, [true, true, false]),
        (Operator::Gt, [false, false, true]),
        (Operator::Ge, [false, true, true]),
        (Operator::Eq, [false, true, false]),
        (Operator::Ne, [true, false, true]),
    ] {
        let impact = p.preview(&target, op, DEFAULT_STEPS).unwrap();
        let outcomes = impact.candidate.test(3).unwrap();
        assert_eq!(
            outcomes.iter().map(|r| r.actual).collect::<Vec<_>>(),
            values
        );
        assert_eq!(
            outcomes.iter().map(|r| r.expected).collect::<Vec<_>>(),
            [true, false, false]
        );
        assert_eq!(
            impact.changes.len(),
            values
                .iter()
                .zip([true, true, false])
                .filter(|(a, b)| **a != *b)
                .count()
        );
    }
}
