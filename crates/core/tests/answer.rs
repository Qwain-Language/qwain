use qwain_core::{
    analyze, Analysis, Counterexample, Literal, Program, SearchBudget, SearchOutcome, Session,
    Side, DEFAULT_STEPS, MAX_SOURCE,
};

const BALLOT: &str = include_str!("../../../examples/ballot.qw");
const ALTERNATIVE: &str = include_str!("../../../examples/compare/ballot-101.qw");

fn ready(text: &str) -> Program {
    let Analysis::Ready(program) = analyze(text).unwrap() else {
        panic!("draft")
    };
    program
}

fn witness(a: &Program, b: &Program, function: &str) -> Counterexample {
    let search = a.compare(b, function, SearchBudget::default()).unwrap();
    let SearchOutcome::Divergence(case) = search.outcome else {
        panic!("{search:?}")
    };
    case
}

fn pending(session: &Session, a: usize, b: usize, name: &str) -> Counterexample {
    let search = session
        .compare_candidates(session.revision(), a, b, name, SearchBudget::default())
        .unwrap();
    let SearchOutcome::Divergence(case) = search.outcome else {
        panic!("{search:?}")
    };
    case
}

#[test]
fn the_author_decides_even_when_both_alternatives_pass() {
    let (a, b) = (ready(BALLOT), ready(ALTERNATIVE));
    let case = witness(&a, &b, "valid_ballot");
    for (expected, side, original) in [(false, Side::A, BALLOT), (true, Side::B, ALTERNATIVE)] {
        let answer = a.confirm(&b, &case, expected).unwrap();
        assert_eq!(answer.selected(), side);
        assert_eq!(answer.a.source, BALLOT);
        assert_eq!(answer.b.source, ALTERNATIVE);
        assert_eq!(answer.a.total, 11);
        assert_eq!(answer.b.total, 11);
        assert_eq!(answer.a.passed, if expected { 10 } else { 11 });
        assert_eq!(answer.b.passed, if expected { 11 } else { 10 });
        let source = answer.selected_source().unwrap();
        let row = format!("\t\t(101, 80, 80) => {expected}\n");
        assert_eq!(source.replace(&row, ""), original);
        let tests = ready(&source).test(DEFAULT_STEPS).unwrap();
        assert_eq!(tests.len(), 11);
        assert!(tests.iter().all(|test| test.passed()));
    }
}

#[test]
fn insertion_preserves_whitespace_comments_newlines_and_function_boundaries() {
    let s = "# Пример\r\nfn f(x:int)->bool:\r\n    examples:\r\n        3 => false  # пояснение\r\n\r\n    return x == -5\r\nfn g()->bool:\r\n    return true";
    let a = ready(s);
    let b = ready(&s.replace("x == -5", "false"));
    let result = a.confirm(&b, &witness(&a, &b, "f"), true).unwrap();
    assert_eq!(
        result.selected_source().unwrap(),
        s.replace("пояснение\r\n", "пояснение\r\n        -5 => true\r\n")
    );
    let c = ready(&s.replace("return true", "return false"));
    let result = a.confirm(&c, &witness(&a, &c, "g"), false).unwrap();
    assert_eq!(result.example(), "() => false");
    assert_eq!(
        result.selected_source().unwrap(),
        s.replace(
            "    return true",
            "    examples:\r\n        () => false\r\n    return false"
        )
    );
}

#[test]
fn a_new_expectation_cannot_hide_a_previous_failure_or_overwrite_a_label() {
    let a = ready("fn f(n:int)->bool:\n\texamples:\n\t\t7 => false\n\treturn n == 7");
    let b = ready("fn f(n:int)->bool:\n\treturn false");
    let mut case = witness(&a, &b, "f");
    assert!(case.from_example);
    assert_eq!(
        a.confirm(&b, &case, true).unwrap_err().code,
        "example.duplicate"
    );
    case.from_example = false;
    assert_eq!(
        a.confirm(&b, &case, false).unwrap_err().code,
        "example.duplicate"
    );
    let other = ready("fn f(n:int)->bool:\n\treturn n == 7 or n == 9");
    let fresh = witness(&a, &other, "f");
    assert_eq!(
        a.confirm(&other, &fresh, true).unwrap_err().code,
        "example.previous_failure"
    );
}

#[test]
fn answer_rebases_other_edits_and_replay_recovers_the_original_comparison() {
    let root = ALTERNATIVE.replace("a <= 101", "a <= ?max");
    let mut s = Session::new(&root).unwrap();
    for n in [100, 101, 102] {
        s.expand(0, 1, Literal::Int(n)).unwrap();
    }
    let before = s.journal().to_owned();
    let case = pending(&s, 1, 2, "valid_ballot");
    let answer = s.answer(0, 1, 2, &case, false).unwrap();
    assert_eq!(answer.rebased, [(1, 5), (3, 6)]);
    assert_eq!(answer.excluded(), 2);
    assert_eq!(s.revision(), 4);
    assert_eq!(s.before_answer(4).unwrap().journal(), before);
    assert_eq!(s.source().replace("\t\t(101, 80, 80) => false\n", ""), root);
    assert_eq!(s.inspect()[0].at.offset, s.source().find("?max").unwrap());
    assert_eq!(
        s.candidate_program(4, 6)
            .unwrap()
            .test(DEFAULT_STEPS)
            .unwrap()
            .iter()
            .filter(|r| !r.passed())
            .count(),
        1
    );
    let saved = s.journal().to_owned();
    assert_eq!(
        s.answer(0, 1, 2, &case, true).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(s.accept(4, 2).unwrap_err().code, "edit.unknown_candidate");
    assert_eq!(s.journal(), saved);
    s.accept(4, 5).unwrap();
    let replay = Session::restore(&root, s.journal()).unwrap();
    assert_eq!(replay.revision(), 5);
    assert_eq!(replay.source(), s.source());
    assert_eq!(replay.answers(), s.answers());
    assert_eq!(replay.before_accept(5).unwrap().journal(), saved);
    assert_eq!(replay.before_answer(4).unwrap().journal(), before);
    assert!(replay
        .program()
        .unwrap()
        .test(DEFAULT_STEPS)
        .unwrap()
        .iter()
        .all(|r| r.passed()));
}

#[test]
fn two_author_answers_survive_replay_in_order() {
    let root = "fn f(n:int)->bool:\n\treturn n <= ?limit";
    let mut s = Session::new(root).unwrap();
    for n in [0, 1, 2] {
        s.expand(0, 1, Literal::Int(n)).unwrap();
    }
    let first = pending(&s, 1, 2, "f");
    s.answer(0, 1, 2, &first, true).unwrap();
    let second = pending(&s, 5, 6, "f");
    s.answer(4, 5, 6, &second, false).unwrap();
    s.accept(7, 8).unwrap();
    let replay = Session::restore(root, s.journal()).unwrap();
    assert_eq!(
        replay.source(),
        "fn f(n:int)->bool:\n\texamples:\n\t\t1 => true\n\t\t2 => false\n\treturn n <= 1"
    );
    assert_eq!(replay.answers().len(), 2);
    assert_eq!(replay.before_answer(7).unwrap().answers().len(), 1);
    assert_eq!(replay.history().len(), 1);
}

#[test]
fn journal_checks_the_observed_split_and_canonical_record_including_empty_tuple() {
    let root = "fn f()->bool:\n\treturn ?";
    let mut s = Session::new(root).unwrap();
    for flag in [true, false] {
        s.expand(0, 1, Literal::Bool(flag)).unwrap();
    }
    let case = pending(&s, 1, 2, "f");
    s.answer(0, 1, 2, &case, false).unwrap();
    let record = "answer 0 3 1 2 f false 1\n";
    assert!(s.journal().ends_with(record));
    assert_eq!(
        Session::restore(root, s.journal()).unwrap().answers(),
        s.answers()
    );
    for corrupt in [
        "answer 0 3 1 1 f false 1\n",
        "answer 0 3 1 2 f true 1\n",
        "answer 0 3 1 2 f false 1 5\n",
        "answer 0 3 1 2 f false 2\n",
        "answer 0 3 1 2 f false 1",
    ] {
        let data = s.journal().replace(record, corrupt);
        assert_eq!(
            Session::restore(root, &data).err().unwrap().code,
            "session.invalid_journal"
        );
    }
}

#[test]
fn stale_observations_and_failed_insertions_leave_the_session_intact() {
    let prefix = "fn f(n:int)->bool:\n\treturn n == ?v #";
    let long = format!("{prefix}{}", "x".repeat(MAX_SOURCE - prefix.len()));
    for (root, code) in [
        (prefix, "example.stale_observation"),
        (&long[..], "limit.source"),
    ] {
        let mut s = Session::new(root).unwrap();
        s.expand(0, 1, Literal::Int(1)).unwrap();
        s.expand(0, 1, Literal::Int(2)).unwrap();
        let before = s.journal().to_owned();
        let mut case = pending(&s, 1, 2, "f");
        case.a.value = !case.a.value;
        assert_eq!(s.answer(0, 1, 2, &case, false).unwrap_err().code, code);
        assert_eq!(s.journal(), before);
        assert_eq!(s.source(), root);
        assert_eq!(s.pending().len(), 2);
        assert!(s.answers().is_empty());
    }
}

#[test]
fn the_confirmation_budget_covers_the_new_example_too() {
    // The target call itself is cheap. One previously passing example
    // exercises the other function's expensive, acyclic call tree.
    let mut root = "fn f()->bool:\n\treturn ?flag\nfn g0()->bool:\n\treturn true\n".to_owned();
    for i in 1..=15 {
        let prev = i - 1;
        root.push_str(&format!(
            "fn g{i}()->bool:\n\treturn g{prev}() and g{prev}()\n"
        ));
    }
    // g15 costs 98,302 steps plus its call. Add 1,697 true terms to reach 100,000.
    root.push_str("fn busy()->bool:\n\texamples:\n\t\t() => true\n\treturn g15()");
    root.push_str(&" and true".repeat(1697));
    let mut s = Session::new(&root).unwrap();
    s.expand(0, 1, Literal::Bool(true)).unwrap();
    s.expand(0, 1, Literal::Bool(false)).unwrap();
    let before = s.journal().to_owned();
    let case = pending(&s, 1, 2, "f");
    let program = s.candidate_program(0, 1).unwrap();
    assert!(program.test(DEFAULT_STEPS).unwrap()[0].passed());
    assert_eq!(
        s.answer(0, 1, 2, &case, false).unwrap_err().code,
        "limit.steps"
    );
    assert_eq!(s.journal(), before);
}
