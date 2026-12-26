use qwain_core::{
    Expansion,
    Literal::{Bool, Int},
    Question, QuestionOutcome, SearchBudget, Session, DEFAULT_STEPS,
};

const ROOT: &str = include_str!("../../../examples/drafts/pass-score.qw");

fn alternatives(source: &str, values: impl IntoIterator<Item = i64>) -> Session {
    let mut s = Session::new(source).unwrap();
    for n in values {
        s.expand(0, 1, Int(n)).unwrap();
    }
    s
}

fn next(s: &Session, name: &str) -> Question {
    let report = s
        .question(s.revision(), name, SearchBudget::default())
        .unwrap();
    let QuestionOutcome::Split(q) = report.outcome else {
        panic!("{report:?}")
    };
    q
}

#[test]
fn every_one_of_sixteen_thresholds_takes_exactly_four_answers_even_across_restarts() {
    for cutoff in 50..=65 {
        let mut s = alternatives(ROOT, 50..=65);
        for round in 0..4 {
            let before = s.journal().to_owned();
            let q = next(&s, "passed");
            assert_eq!(s.journal(), before);
            assert!(q.balanced());
            let half = 8 >> round;
            assert_eq!(q.candidates(false).count(), half);
            assert_eq!(q.candidates(true).count(), half);
            if round == 0 {
                assert_eq!(q.args(), [57]);
            }
            let expected = q.args()[0] >= cutoff;
            let ids = q.candidates(!expected).collect::<Vec<_>>();
            let answer = s.answer_question(&q, expected).unwrap();
            assert_eq!(answer.trials.len(), half * 2);
            assert_eq!(answer.excluded().collect::<Vec<_>>(), ids);
            assert_eq!(answer.rebased.len(), half);
            for (_, trial) in &answer.trials {
                assert_eq!(trial.total, round + 3);
                assert_eq!(
                    trial.passed,
                    round + 2 + usize::from(trial.actual == expected)
                );
                assert!(!trial.source.contains(&answer.example()));
            }
            let rev = answer.revision;
            assert_eq!(s.before_answer(rev).unwrap().journal(), before);
            s = Session::restore(ROOT, s.journal()).unwrap();
            assert_eq!(s.pending().len(), half);
            assert_eq!(s.group_answers().len(), round + 1);
            assert_eq!(s.revision(), rev);
        }
        let report = s
            .question(s.revision(), "passed", SearchBudget::default())
            .unwrap();
        assert_eq!(report.outcome, QuestionOutcome::TooFew);
        assert!(s.source().contains("?cutoff"));
        let id = s.pending()[0].id;
        assert_eq!(s.pending()[0].text, cutoff.to_string());
        s.accept(s.revision(), id).unwrap();
        let rows = s.program().unwrap().test(DEFAULT_STEPS).unwrap();
        assert_eq!(rows.len(), 6);
        assert!(rows.iter().all(|row| row.passed()));
    }
}

#[test]
fn balanced_odd_split_uses_all_reachable_literals_regardless_of_insertion_order() {
    let source =
        "fn f(n:int)->bool:\n\treturn threshold(n)\nfn threshold(x:int)->bool:\n\treturn x >= ?k";
    let values = [500, 300, 200, 400, 100];
    let a = alternatives(source, values);
    let b = alternatives(source, values.into_iter().rev());
    let q = next(&a, "f");
    assert_eq!(q.args(), [200]);
    assert!(q.balanced());
    assert_eq!(q.candidates(true).collect::<Vec<_>>(), [3, 5]);
    assert_eq!(next(&b, "f").args(), q.args());
}

#[test]
fn skewed_search_keeps_the_best_split_not_the_first_and_no_duplicates_are_reasked() {
    let mut s = alternatives("fn f(n:int)->bool:\n\treturn n == ?x", [1, 2, 2, 3, 4, 5]);
    let q = next(&s, "f");
    assert_eq!(q.args(), [2]);
    assert!(!q.balanced());
    assert_eq!(q.candidates(true).collect::<Vec<_>>(), [2, 3]);
    s.answer_question(&q, true).unwrap();
    let report = s
        .question(s.revision(), "f", SearchBudget::default())
        .unwrap();
    assert_eq!(report.eligible.len(), 2);
    assert_eq!(report.outcome, QuestionOutcome::NoDifferenceFound);
    assert!(s.history().is_empty());
}

#[test]
fn skip_failing_and_unfinished_branches_without_discarding_them() {
    let mut s = alternatives(ROOT, [0, 50, 51, 52, 200]);
    let report = s.question(0, "passed", SearchBudget::default()).unwrap();
    assert_eq!(report.failed, [1, 5]);
    assert_eq!(report.eligible, [2, 3, 4]);
    let q = next(&s, "passed");
    let answer = s.answer_question(&q, true).unwrap();
    assert_eq!(answer.trials.len(), 3);
    assert_eq!(answer.rebased, [(1, 7), (2, 8), (5, 9)]);
    let report = s.question(6, "passed", SearchBudget::default()).unwrap();
    assert_eq!(report.eligible, [8]);
    assert_eq!(report.failed, [7, 9]);

    let mut s =
        Session::new("fn f(n:int)->bool:\n\texamples:\n\t\t0 => true\n\treturn ?flag or n == 0")
            .unwrap();
    s.expand(0, 1, Bool(true)).unwrap();
    s.expand(0, 1, Bool(false)).unwrap();
    s.expand(0, 1, Expansion::bounds("n")).unwrap();
    let report = s.question(0, "f", SearchBudget::default()).unwrap();
    assert_eq!(report.drafts, [3]);
    assert_eq!(report.eligible, [1, 2]);
    let q = next(&s, "f");
    assert_ne!(q.args(), [0]);
    s.answer_question(&q, false).unwrap();
    assert_eq!(s.inspect_candidate(4, 6).unwrap().len(), 2);
}

#[test]
fn partial_votes_and_early_suboptimal_questions_are_never_committed_on_limits() {
    let s = alternatives(ROOT, 50..=65);
    let before = s.journal().to_owned();
    for inputs in [0, 1, 7, 8] {
        let report = s
            .question(0, "passed", SearchBudget { inputs, steps: 8 })
            .unwrap();
        assert_eq!(report.checked, inputs);
        if inputs < 8 {
            assert_eq!(report.outcome, QuestionOutcome::InputLimit);
        } else {
            assert!(matches!(report.outcome, QuestionOutcome::Split(_)));
        }
    }
    assert_eq!(s.journal(), before);
    let mut s = Session::new("fn f(n:int)->bool:\n\treturn ?flag or n == 1").unwrap();
    s.expand(0, 1, Bool(true)).unwrap();
    s.expand(0, 1, Bool(false)).unwrap();
    let report = s
        .question(
            0,
            "f",
            SearchBudget {
                inputs: 5,
                steps: 1,
            },
        )
        .unwrap();
    assert_eq!(report.checked, 0);
    assert!(matches!(
        report.outcome,
        QuestionOutcome::StepLimit { candidate: 2, .. }
    ));
    assert!(s.group_answers().is_empty());
}

#[test]
fn same_revision_changes_and_malformed_vote_records_are_rejected() {
    let mut s = alternatives(ROOT, 50..54);
    let q = next(&s, "passed");
    s.expand(0, 1, Int(54)).unwrap();
    let saved = s.journal().to_owned();
    assert_eq!(
        s.answer_question(&q, true).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(s.journal(), saved);
    s.discard(0, 5).unwrap();
    let fresh = next(&s, "passed");
    s.answer_question(&fresh, false).unwrap();
    assert_eq!(
        s.answer_question(&fresh, true).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(
        s.question(0, "passed", SearchBudget::default())
            .unwrap_err()
            .code,
        "edit.stale_revision"
    );
    let data = s.journal();
    for (from, to) in [
        ("-1=true", "+1=true"),
        ("passed false", "passed true"),
        (" 51\n", " 49\n"),
        ("group 0 6", "group 0 8"),
    ] {
        let bad = data.replace(from, to);
        assert_ne!(data, bad);
        assert_eq!(
            Session::restore(ROOT, &bad).err().unwrap().code,
            "session.invalid_journal"
        );
    }
}

#[test]
fn empty_tuple_opens_a_first_example_and_an_unrelated_function_cannot_vote() {
    let root = "fn f()->bool:\n\treturn ?flag\nfn g()->bool:\n\treturn false";
    let mut s = Session::new(root).unwrap();
    let initial = s.question(0, "f", SearchBudget::default()).unwrap();
    assert!(initial.eligible.is_empty());
    assert_eq!(initial.outcome, QuestionOutcome::TooFew);
    s.expand(0, 1, Bool(false)).unwrap();
    s.expand(0, 1, Bool(true)).unwrap();
    assert_eq!(
        s.question(0, "g", SearchBudget::default()).unwrap().outcome,
        QuestionOutcome::NoDifferenceFound
    );
    assert_eq!(
        s.question(0, "missing", SearchBudget::default())
            .unwrap_err()
            .code,
        "name.unknown_function"
    );
    let q = next(&s, "f");
    assert!(q.args().is_empty());
    s.answer_question(&q, false).unwrap();
    let s = Session::restore(root, s.journal()).unwrap();
    assert!(s.source().contains("\t\t() => false\n"));
    assert_eq!(s.pending().len(), 1);
}

#[test]
fn revision_capacity_failure_does_not_leave_an_example_or_remove_candidates() {
    let mut s = Session::new(ROOT).unwrap();
    for _ in 0..125 {
        let id = s.expand(0, 1, Int(50)).unwrap();
        s.discard(0, id).unwrap();
    }
    s.expand(0, 1, Int(50)).unwrap();
    s.expand(0, 1, Int(51)).unwrap();
    let q = next(&s, "passed");
    let saved = s.journal().to_owned();
    assert_eq!(
        s.answer_question(&q, true).unwrap_err().code,
        "limit.candidates"
    );
    assert_eq!(s.journal(), saved);
    assert_eq!(s.source(), ROOT);
    assert_eq!(s.pending().len(), 2);
}
