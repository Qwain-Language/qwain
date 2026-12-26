use qwain_core::{
    analyze, Analysis, Counterexample, Literal, Operator, Program, SearchBudget, SearchOutcome,
    Session, Side, DEFAULT_STEPS,
};

const BALLOT: &str = include_str!("../../../examples/ballot.qw");
const ALTERNATIVE: &str = include_str!("../../../examples/compare/ballot-101.qw");

fn ready(text: &str) -> Program {
    let Analysis::Ready(program) = analyze(text).unwrap() else {
        panic!("draft")
    };
    program
}

fn witness(a: &Program, b: &Program, name: &str) -> Counterexample {
    let report = a.compare(b, name, SearchBudget::default()).unwrap();
    let SearchOutcome::Divergence(found) = report.outcome else {
        panic!("{report:?}")
    };
    found
}

#[test]
fn ballot_finds_a_fresh_input_and_explains_the_executed_paths() {
    let (a, b) = (ready(BALLOT), ready(ALTERNATIVE));
    for program in [&a, &b] {
        let cases = program.test(DEFAULT_STEPS).unwrap();
        assert_eq!(cases.len(), 10);
        assert!(cases.iter().all(|row| row.passed()));
    }
    let report = a
        .compare(&b, "valid_ballot", SearchBudget::default())
        .unwrap();
    assert_eq!((report.examples_checked, report.checked), (5, 22));
    let found = witness(&a, &b, "valid_ballot");
    assert_eq!(report.outcome, SearchOutcome::Divergence(found.clone()));
    assert!(!found.from_example);
    assert_eq!(found.args, [101, 80, 80]);
    assert!(!found.a.value && found.b.value);
    assert_eq!(found.a.path.len(), 2);
    assert_eq!(found.a.path[0].expression, "valid_score(a)");
    assert_eq!(found.a.path[1].function, "valid_score");
    let left = found.a.path[1].comparison.as_ref().unwrap();
    assert_eq!(
        (left.left, left.operator, left.right),
        (101, Operator::Le, 100)
    );
    assert_eq!((left.at.line, left.at.column), (9, 20));
    assert_eq!(found.b.path.len(), 1);
    assert_eq!(found.b.path[0].expression, "0 <= a <= 101");
    let right = found.b.path[0].comparison.as_ref().unwrap();
    assert_eq!(
        (right.left, right.right, right.at.line, right.at.column),
        (101, 101, 19, 16)
    );

    let swapped = witness(&b, &a, "valid_ballot");
    assert_eq!(swapped.args, found.args);
    assert_eq!(swapped.a, found.b);
    assert_eq!(swapped.b, found.a);
    assert_eq!(a.source(), BALLOT);
    assert_eq!(b.source(), ALTERNATIVE);
}

#[test]
fn one_shared_example_or_one_sided_example_is_checked_before_generated_inputs() {
    let a = ready("fn f(n: int) -> bool:\n\texamples:\n\t\t-42 => false\n\treturn true");
    let b = ready(
        "fn f(x: int) -> bool:\n\texamples:\n\t\t-42 => true\n\t\t77 => true\n\treturn x != 77",
    );
    let report = a
        .compare(
            &b,
            "f",
            SearchBudget {
                inputs: 2,
                steps: 2,
            },
        )
        .unwrap();
    assert_eq!((report.checked, report.examples_checked), (2, 2));
    let SearchOutcome::Divergence(found) = report.outcome else {
        panic!()
    };
    assert!(found.from_example);
    assert_eq!(found.args, [77]);
    assert!(found.a.value && !found.b.value);
    let same = ready("fn f(x: int) -> bool:\n\texamples:\n\t\t-42 => true\n\treturn true");
    assert_eq!(
        a.compare(&same, "f", SearchBudget::default())
            .unwrap()
            .outcome,
        SearchOutcome::NoDifferenceFound
    );
}

#[test]
fn boundaries_in_transitive_calls_and_literal_arguments_work_without_examples() {
    let a = ready(
        "fn f(x: int) -> bool:\n\treturn mid(x)\n\
                   fn mid(z: int) -> bool:\n\treturn check(z, 500003)\n\
                   fn check(n: int, max: int) -> bool:\n\treturn n == max",
    );
    let b = ready("fn f(x: int) -> bool:\n\treturn false");
    let found = witness(&a, &b, "f");
    assert_eq!(found.args, [500003]);
    assert_eq!(
        found
            .a
            .path
            .iter()
            .map(|s| s.function.as_str())
            .collect::<Vec<_>>(),
        ["f", "mid", "check"]
    );
    assert_eq!(found.b.path[0].expression, "false");
    assert!(!found.from_example);

    let adjacent = ready("fn f(x: int) -> bool:\n\treturn x < -12345");
    assert_eq!(witness(&adjacent, &b, "f").args, [-12346]);
}

#[test]
fn i64_endpoints_have_no_wrapped_neighbours() {
    let no = ready("fn f(n: int) -> bool:\n\treturn false");
    for edge in [i64::MIN, i64::MAX] {
        let yes = ready(&format!("fn f(n: int) -> bool:\n\treturn n == {edge}"));
        assert_eq!(witness(&no, &yes, "f").args, [edge]);
        assert_eq!(
            yes.compare(&yes, "f", SearchBudget::default())
                .unwrap()
                .outcome,
            SearchOutcome::NoDifferenceFound
        );
    }
}

#[test]
fn simultaneous_arguments_and_order_inside_a_gap() {
    let no = ready("fn f(a: int, b: int, c: int) -> bool:\n\treturn false");
    let gap = ready("fn f(a: int, b: int, c: int) -> bool:\n\treturn 100 < a < b < c < 200");
    let found = witness(&gap, &no, "f");
    let [a, b, c] = found.args[..] else { panic!() };
    assert!(100 < a && a < b && b < c && c < 200);
    let exact =
        ready("fn f(a: int, b: int, c: int) -> bool:\n\treturn a == 5 and b == 9 and c == 42");
    assert_eq!(witness(&no, &exact, "f").args, [5, 9, 42]);
}

#[test]
fn wide_signatures_vary_only_positions_used_on_either_side() {
    let header = "fn f(a:int,b:int,c:int,d:int,e:int,f:int,g:int,h:int,i:int,j:int,k:int,l:int,m:int,n:int,o:int,p:int) -> bool:\n\treturn ";
    let a = ready(&format!("{header}a == 42 and c == 77"));
    let b = ready(&format!("{header}false"));
    let mut expected = [0; 16];
    expected[0] = 42;
    expected[2] = 77;
    assert_eq!(witness(&b, &a, "f").args, expected);
}

#[test]
fn trace_skips_equal_siblings_and_short_circuited_work_with_utf8_crlf() {
    let left = "# тест\r\nfn f(x: int) -> bool:\r\n\treturn check(x) and check(7)  and true # trailing\r\n\
                fn check(n: int) -> bool:\r\n\treturn n != 7";
    let right = left.replace("n != 7", "n != 8");
    let found = witness(&ready(left), &ready(&right), "f");
    assert_eq!(found.args, [0]);
    assert_eq!(found.a.path[0].expression, "check(7)");
    assert_eq!(found.a.path[0].at.offset, left.find("check(7)").unwrap());
    assert_eq!(found.a.path[1].expression, "n != 7");
    assert_eq!(found.b.path[1].expression, "n != 8");
    assert_eq!(found.b.path[1].comparison.as_ref().unwrap().left, 7);
    let and = ready("fn f() -> bool:\n\treturn false and true");
    let or = ready("fn f() -> bool:\n\treturn false or true");
    let found = witness(&and, &or, "f");
    assert!(found.args.is_empty());
    assert_eq!(found.a.path[0].expression, "false");
    assert_eq!(found.b.path[0].expression, "true");
}

#[test]
fn opposite_joins_explain_the_return_values_even_when_earlier_terms_disagree() {
    let a = ready("fn f() -> bool:\n\treturn false or true");
    let b = ready("fn f() -> bool:\n\treturn true and false");
    let found = witness(&a, &b, "f");
    assert!(found.a.value && !found.b.value);
    assert_eq!(found.a.path[0].expression, "true");
    assert_eq!(found.b.path[0].expression, "false");
}

#[test]
fn budget_counts_complete_distinct_pairs_and_preserves_a_last_probe_witness() {
    let (a, b) = (ready(BALLOT), ready(ALTERNATIVE));
    let search = |inputs| {
        a.compare(
            &b,
            "valid_ballot",
            SearchBudget {
                inputs,
                ..Default::default()
            },
        )
        .unwrap()
    };
    for n in [0, 1, 21] {
        let report = search(n);
        assert_eq!(report.checked, n);
        assert_eq!(report.outcome, SearchOutcome::InputLimit);
    }
    assert!(matches!(search(22).outcome, SearchOutcome::Divergence(_)));
    let constant = ready("fn f() -> bool:\n\treturn true");
    let one = constant
        .compare(
            &constant,
            "f",
            SearchBudget {
                inputs: 1,
                steps: 1,
            },
        )
        .unwrap();
    assert_eq!(
        (one.checked, one.outcome),
        (1, SearchOutcome::NoDifferenceFound)
    );
    let wide = ready("fn f(a:int,b:int,c:int,d:int,e:int,f:int,g:int,h:int,i:int,j:int,k:int,l:int,m:int,n:int,o:int,p:int) -> bool:\n\treturn a == b == c == d == e == f == g == h == i == j == k == l == m == n == o == p");
    let report = wide
        .compare(
            &wide,
            "f",
            SearchBudget {
                inputs: 250,
                steps: DEFAULT_STEPS,
            },
        )
        .unwrap();
    assert_eq!(
        (report.checked, report.outcome),
        (250, SearchOutcome::InputLimit)
    );
}

#[test]
fn step_budget_is_cumulative_per_side_and_never_treated_as_an_answer() {
    let a = ready("fn f(n:int) -> bool:\n\treturn true");
    let b = ready("fn f(n:int) -> bool:\n\treturn true and n == n");
    let budget = SearchBudget {
        inputs: 8,
        steps: 3,
    };
    for (left, right, expected) in [(&a, &b, Side::B), (&b, &a, Side::A)] {
        let report = left.compare(right, "f", budget).unwrap();
        assert_eq!(report.checked, 1);
        let SearchOutcome::StepLimit { side, at } = report.outcome else {
            panic!()
        };
        assert_eq!(side, expected);
        assert_eq!(at.line, 2);
    }
}

#[test]
fn signatures_and_limits_are_checked_before_invocation() {
    let a = ready("fn f(n: int) -> bool:\n\treturn true");
    let b = ready("fn f() -> bool:\n\treturn false");
    assert_eq!(
        a.compare(&b, "f", SearchBudget::default())
            .unwrap_err()
            .code,
        "compare.arity"
    );
    assert_eq!(
        a.compare(&b, "g", SearchBudget::default())
            .unwrap_err()
            .code,
        "name.unknown_function"
    );
    for budget in [
        SearchBudget {
            inputs: 65_537,
            steps: 1,
        },
        SearchBudget {
            inputs: 1,
            steps: 1_000_001,
        },
    ] {
        assert_eq!(
            a.compare(&a, "f", budget).unwrap_err().code,
            "compare.budget"
        );
    }
}

#[test]
fn pending_revisions_are_isolated_and_incomplete_candidates_do_not_run() {
    let source = "fn f(n: int) -> bool:\n\treturn n <= ?max";
    let mut s = Session::new(source).unwrap();
    let a = s.expand(0, 1, Literal::Int(100)).unwrap();
    let b = s.expand(0, 1, Literal::Int(101)).unwrap();
    let before = s.journal().to_owned();
    let budget = SearchBudget::default();
    let report = s.compare_candidates(0, a, b, "f", budget).unwrap();
    let SearchOutcome::Divergence(found) = report.outcome else {
        panic!()
    };
    assert_eq!(found.args, [101]);
    assert_eq!(s.source(), source);
    assert_eq!(s.journal(), before);
    assert_eq!(s.program().unwrap_err().code, "edit.incomplete");
    s.accept(0, a).unwrap();
    assert_eq!(
        s.compare_candidates(0, a, b, "f", budget).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(
        s.compare_candidates(a, a, b, "f", budget).unwrap_err().code,
        "edit.unknown_candidate"
    );
    let mut s = Session::new("fn f(n:int)->bool:\n\treturn ? and ?").unwrap();
    s.expand(0, 1, Literal::Bool(true)).unwrap();
    s.expand(0, 1, Literal::Bool(false)).unwrap();
    assert_eq!(
        s.compare_candidates(0, 1, 2, "f", budget).unwrap_err().code,
        "edit.incomplete"
    );
}
