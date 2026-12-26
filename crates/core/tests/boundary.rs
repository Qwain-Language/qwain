use qwain_core::{
    BoundaryOutcome, BoundaryQuestion, Expansion, Literal::Int, QuestionOutcome, SearchBudget,
    Session, DEFAULT_STEPS,
};

const ROOT: &str = include_str!("../../../examples/drafts/pass-score.qw");

fn selection() -> Session {
    let mut s = Session::new(ROOT).unwrap();
    for n in [58, 59, 61, 62] {
        s.expand(0, 1, Int(n)).unwrap();
    }
    for (score, expected) in [(59, false), (61, true)] {
        let q = s
            .question(s.revision(), "passed", SearchBudget::default())
            .unwrap();
        let QuestionOutcome::Split(q) = q.outcome else {
            panic!()
        };
        assert_eq!(q.args(), [score]);
        s.answer_question(&q, expected).unwrap();
    }
    s
}

fn next(s: &Session, name: &str) -> BoundaryQuestion {
    let report = s
        .boundary(s.revision(), name, SearchBudget::default())
        .unwrap();
    let BoundaryOutcome::Ask(q) = report.outcome else {
        panic!("{report:?}")
    };
    q
}

#[test]
fn the_missing_cutoff_returns_to_the_model_then_is_rechecked_before_accept() {
    let mut s = selection();
    let saved = s.journal().to_owned();
    let q = next(&s, "passed");
    let b = q.boundary();
    assert_eq!(s.journal(), saved);
    assert_eq!(b.args, [60]);
    assert_eq!(b.neighbor, [61]);
    assert!(!b.actual);
    let answer = s.answer_boundary(&q, true).unwrap();
    assert!(answer.rejected());
    assert_eq!((answer.trial.passed, answer.trial.total), (4, 5));
    assert!(answer.rebased.is_empty());
    assert_eq!(s.before_answer(10).unwrap().journal(), saved);
    assert!(s.pending().is_empty());
    assert_eq!(s.revision(), 10);
    let mut s = Session::restore(ROOT, s.journal()).unwrap();
    let request = s.repair_request(10).unwrap();
    assert_eq!(
        (
            request.ordinal,
            request.goal.name.as_str(),
            request.goal.expected
        ),
        (1, "cutoff", "int")
    );
    assert_eq!(request.failure.edit.text, "61");
    assert!(request.source.contains("60 => true"));
    assert!(request.source.contains("?cutoff"));
    assert!(!request.failure.trial.source.contains("60 => true"));
    assert_eq!(request.examples.len(), 5);
    assert_eq!(request.examples.last(), Some(&(vec![60], true)));

    let saved = s.journal().to_owned();
    for wrong in [58, 59, 61, 62] {
        assert_eq!(
            s.propose_repair(10, Int(wrong)).unwrap_err().code,
            "repair.mismatch"
        );
    }
    assert_eq!(
        s.propose_repair(10, Expansion::bounds("score"))
            .unwrap_err()
            .code,
        "edit.type_mismatch"
    );
    assert_eq!(s.journal(), saved);
    assert_eq!(s.propose_repair(10, Int(60)).unwrap(), 11);
    assert_eq!(
        s.propose_repair(10, Int(60)).unwrap_err().code,
        "repair.not_required"
    );
    let mut s = Session::restore(ROOT, s.journal()).unwrap();
    let report = s.boundary(10, "passed", SearchBudget::default()).unwrap();
    assert_eq!(report.covered, 1);
    assert_eq!(report.outcome, BoundaryOutcome::Covered);
    assert!(s.source().contains("?cutoff"));
    s.accept(10, 11).unwrap();
    let s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(s.boundary_answers().len(), 1);
    let rows = s.program().unwrap().test(DEFAULT_STEPS).unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|row| row.passed()));
    assert!(s.source().ends_with("return score >= 60\n"));
}

#[test]
fn an_agreeing_author_keeps_the_candidate_and_does_not_get_asked_twice() {
    let mut s = selection();
    let q = next(&s, "passed");
    let answer = s.answer_boundary(&q, false).unwrap();
    assert!(!answer.rejected());
    assert_eq!(answer.rebased, [(9, 11)]);
    let s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(
        s.repair_request(10).unwrap_err().code,
        "repair.not_required"
    );
    assert_eq!(s.pending()[0].text, "61");
    assert_eq!(
        s.boundary(10, "passed", SearchBudget::default())
            .unwrap()
            .outcome,
        BoundaryOutcome::Covered
    );
}

#[test]
fn both_sides_are_confirmed_when_there_are_no_initial_examples() {
    let root = "fn f(n:int)->bool:\r\n    return n < ?x # пример";
    let mut s = Session::new(root).unwrap();
    s.expand(0, 1, Int(-22)).unwrap();
    let mut seen = Vec::new();
    for _ in 0..2 {
        let q = next(&s, "f");
        let b = q.boundary();
        seen.push(b.args[0]);
        assert_eq!(b.actual, b.args[0] < -22);
        s.answer_boundary(&q, b.actual).unwrap();
        s = Session::restore(root, s.journal()).unwrap();
    }
    seen.sort();
    assert_eq!(seen, [-23, -22]);
    assert!(s.source().contains("    examples:\r\n"));
    assert_eq!(
        s.boundary(s.revision(), "f", SearchBudget::default())
            .unwrap()
            .outcome,
        BoundaryOutcome::Covered
    );
}

#[test]
fn inspect_actual_output_and_target_the_callee_goal_not_the_caller() {
    let root = "fn eligible(age:int, paid:int)->bool:\n\texamples:\n\t\t(19, 1) => true\n\treturn paid == 1 and age_ok(age)\nfn age_ok(n:int)->bool:\n\treturn n >= ?min";
    let mut s = Session::new(root).unwrap();
    s.expand(0, 1, Int(19)).unwrap();
    let q = next(&s, "eligible");
    assert_eq!(q.boundary().args, [18, 1]);
    s.answer_boundary(&q, true).unwrap();
    let request = s.repair_request(s.revision()).unwrap();
    assert_eq!(request.failure.boundary.function, "eligible");
    assert_eq!(request.goal.function, "age_ok");
    assert_eq!(request.goal.parameters, ["n"]);
    assert!(request.source.contains("(18, 1) => true"));
    let id = s.propose_repair(s.revision(), Int(18)).unwrap();
    let repaired = s.candidate_program(s.revision(), id).unwrap();
    assert!(repaired.source().ends_with("return n >= 18"));
    assert!(s.source().ends_with("return n >= ?min"));
}

#[test]
fn hidden_branch_limits_and_previously_failing_siblings_do_not_create_labels() {
    let root = "fn f(n:int)->bool:\n\treturn true or n == ?k";
    let mut s = Session::new(root).unwrap();
    s.expand(0, 1, Int(7)).unwrap();
    let report = s.boundary(0, "f", SearchBudget::default()).unwrap();
    assert_eq!(report.outcome, BoundaryOutcome::NoTransitionFound);
    s.expand(0, 1, Int(8)).unwrap();
    assert_eq!(
        s.boundary(0, "f", SearchBudget::default())
            .unwrap_err()
            .code,
        "boundary.expected_single"
    );

    let mut s = selection();
    let base = s.revision();
    s.expand(base, 1, Int(0)).unwrap();
    let saved = s.journal().to_owned();
    let limit = s
        .boundary(
            base,
            "passed",
            SearchBudget {
                inputs: 1,
                steps: 100,
            },
        )
        .unwrap();
    assert_eq!(limit.checked, 1);
    assert_eq!(limit.outcome, BoundaryOutcome::InputLimit);
    let limit = s
        .boundary(
            base,
            "passed",
            SearchBudget {
                inputs: 10,
                steps: 0,
            },
        )
        .unwrap();
    assert_eq!(limit.checked, 0);
    assert!(matches!(limit.outcome, BoundaryOutcome::StepLimit { .. }));
    assert_eq!(s.journal(), saved);
    let q = next(&s, "passed");
    s.answer_boundary(&q, true).unwrap();
    assert_eq!(s.pending().len(), 1);
    assert_eq!(s.pending()[0].text, "0");
    assert!(s.repair_request(s.revision()).is_ok());
}

#[test]
fn endpoints_do_not_wrap_and_edges_of_an_equality_are_distinct() {
    for n in [i64::MIN, i64::MAX, 80] {
        let root = format!("fn f(n:int)->bool:\n\texamples:\n\t\t{n} => true\n\treturn n == ?x");
        let mut s = Session::new(&root).unwrap();
        s.expand(0, 1, Int(n)).unwrap();
        let count = if n == 80 { 2 } else { 1 };
        for _ in 0..count {
            let q = next(&s, "f");
            assert_eq!(q.boundary().neighbor, [n]);
            assert_eq!(q.boundary().args[0].abs_diff(n), 1);
            s.answer_boundary(&q, false).unwrap();
        }
        let report = s
            .boundary(s.revision(), "f", SearchBudget::default())
            .unwrap();
        assert_eq!(report.outcome, BoundaryOutcome::Covered);
        assert_eq!(report.covered, count);
    }
}

#[test]
fn stale_questions_and_inconsistent_journal_records_are_rejected() {
    let mut s = selection();
    let q = next(&s, "passed");
    s.expand(8, 1, Int(1)).unwrap();
    let saved = s.journal().to_owned();
    assert_eq!(
        s.answer_boundary(&q, true).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(s.journal(), saved);
    let mut s = selection();
    s.answer_boundary(&q, true).unwrap();
    s.propose_repair(10, Int(60)).unwrap();
    for (from, to) in [
        ("reject 60 61", "reject 60 62"),
        ("reject 60 61", "reject 60 59"),
        ("reject 60 61", "reject 61 60"),
        ("true false reject", "true true reject"),
        ("true false reject", "false false reject"),
        ("boundary 8 10 9", "boundary 8 10 1"),
        ("repair 10 11 1", "repair 10 11 2"),
        (" 60\n", " 61\n"),
    ] {
        let bad = s.journal().replace(from, to);
        assert_ne!(bad, s.journal());
        assert_eq!(
            Session::restore(ROOT, &bad).err().unwrap().code,
            "session.invalid_journal"
        );
    }
}
