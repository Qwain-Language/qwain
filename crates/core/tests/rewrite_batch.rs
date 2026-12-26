use qwain_core::{Literal, QuestionOutcome, SearchBudget, Session, DEFAULT_STEPS, MAX_JOURNAL};

const ROOT: &str = include_str!("../../../examples/drafts/score-range.qw");
const RANGE: &str = "60 <= score <= 100";
const POINTS: &str = "score == 60 or score == 100";

fn rejected(s: &mut Session, proposals: &[String], code: &str) {
    let source = s.source().to_owned();
    let pending = s.pending().to_vec();
    let journal = s.journal().to_owned();
    let revision = s.revision();
    assert_eq!(
        s.propose_rewrites(revision, "passed", proposals)
            .unwrap_err()
            .code,
        code
    );
    assert_eq!(s.revision(), revision);
    assert_eq!(s.source(), source);
    assert_eq!(s.pending(), pending);
    assert_eq!(s.journal(), journal);
}

#[test]
fn the_batch_is_replayable_as_ordered_ordinary_rewrites() {
    let mut s = Session::new(ROOT).unwrap();
    let proposals = [RANGE.into(), POINTS.into()];
    assert_eq!(s.propose_rewrites(0, "passed", &proposals).unwrap(), [1, 2]);
    assert_eq!(s.revision(), 0);
    assert_eq!(s.source(), ROOT);

    let mut singles = Session::new(ROOT).unwrap();
    for expression in proposals {
        singles.propose_rewrite(0, "passed", &expression).unwrap();
    }
    assert_eq!(s.journal(), singles.journal());
    let mut s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(s.pending(), singles.pending());
    s.discard(0, 2).unwrap();
    let mut s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(s.before_discard(2).unwrap().pending(), singles.pending());
    assert_eq!(s.pending().len(), 1);
    // Discarded proposals are not active votes and can be offered again.
    assert_eq!(
        s.propose_rewrites(0, "passed", &[POINTS.into()]).unwrap(),
        [3]
    );
    s.accept(0, 1).unwrap();
    let s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(s.source(), ROOT.replace("score >= ?cutoff", RANGE));
    assert_eq!(s.discarded_rewrites()[0].candidate.text, POINTS);
}

#[test]
fn invalid_or_repeated_alternatives_leave_all_existing_work_and_ids_intact() {
    let mut s = Session::new(ROOT).unwrap();
    s.expand(0, 1, Literal::Int(60)).unwrap();
    rejected(&mut s, &[], "rewrite.empty");
    for (last, code) in [
        ("score", "type.expected_bool"),
        ("60 <= score <= 101", "rewrite.mismatch"),
        ("true\naccept 0 2", "rewrite.invalid_expression"),
        ("60 <= score <= ?end", "rewrite.invalid_expression"),
        (RANGE, "rewrite.duplicate"),
        ("60<=score   <=100", "rewrite.duplicate"),
    ] {
        rejected(&mut s, &[RANGE.into(), last.into()], code);
    }
    assert_eq!(s.propose_rewrite(0, "passed", POINTS).unwrap(), 2);
    rejected(
        &mut s,
        &[RANGE.into(), "score==60   or  score==100".into()],
        "rewrite.duplicate",
    );
    assert_eq!(
        s.propose_rewrites(0, "passed", &[RANGE.into()]).unwrap(),
        [3]
    );

    // The existing one-at-a-time API and its journals still permit repeats.
    s.propose_rewrite(0, "passed", POINTS).unwrap();
    assert_eq!(
        Session::restore(ROOT, s.journal()).unwrap().pending(),
        s.pending()
    );
}

#[test]
fn normalization_preserves_word_boundaries() {
    let source = "fn passed(score:int,x:int,y:int,xandy:int)->bool:\n\texamples:\n\t\t(59,59,1,59) => false\n\t\t(60,59,1,59) => true\n\t\t(101,59,1,59) => false\n\treturn score >= ?cutoff";
    let mut s = Session::new(source).unwrap();
    let expressions = [
        "score > x and y > 0 and score <= 100".into(),
        "score > xandy > 0 and score <= 100".into(),
    ];
    assert_eq!(
        s.propose_rewrites(0, "passed", &expressions).unwrap(),
        [1, 2]
    );
}

#[test]
fn proof_and_global_example_checks_are_mandatory_for_every_branch() {
    let source =
        format!("{ROOT}\nfn caller(n:int)->bool:\n\texamples:\n\t\t75 => true\n\treturn passed(n)");
    let mut s = Session::new(&source).unwrap();
    rejected(&mut s, &[RANGE.into(), POINTS.into()], "rewrite.mismatch");
    assert_eq!(
        s.propose_rewrites(0, "passed", &[RANGE.into()]).unwrap(),
        [1]
    );
    let mut satisfiable = Session::new(&ROOT.replace("101 => false", "101 => true")).unwrap();
    rejected(
        &mut satisfiable,
        &["score >= 60".into()],
        "rewrite.not_required",
    );
}

#[test]
fn either_answer_selects_and_rebases_one_branch_then_accept_or_discard_is_explicit() {
    for expected in [false, true] {
        let mut s = Session::new(ROOT).unwrap();
        s.propose_rewrites(0, "passed", &[RANGE.into(), POINTS.into()])
            .unwrap();
        let report = s.question(0, "passed", SearchBudget::default()).unwrap();
        let QuestionOutcome::Split(q) = report.outcome else {
            panic!()
        };
        assert!((61..=99).contains(&q.args()[0]));
        let result = s.answer_question(&q, expected).unwrap();
        let selected = if expected { 1 } else { 2 };
        assert_eq!(result.rebased, [(selected, 4)]);
        let mut s = Session::restore(ROOT, s.journal()).unwrap();
        assert_eq!(s.before_answer(3).unwrap().pending().len(), 2);
        let source = s.source().to_owned();
        assert!(source.contains(&format!("{} => {expected}", q.args()[0])));
        assert!(source.contains("?cutoff"));
        let fit = if expected { RANGE } else { POINTS };
        assert_eq!(s.pending()[0].text, fit);
        assert_eq!(
            s.propose_rewrites(0, "passed", &[fit.into()])
                .unwrap_err()
                .code,
            "edit.stale_revision"
        );
        rejected(&mut s, &[fit.into()], "rewrite.duplicate");
        let mut discarded = Session::restore(ROOT, s.journal()).unwrap();
        discarded.discard(3, 4).unwrap();
        assert_eq!(discarded.source(), source);
        assert!(discarded.pending().is_empty());
        s.accept(3, 4).unwrap();
        let s = Session::restore(ROOT, s.journal()).unwrap();
        assert_eq!(s.source(), source.replace("score >= ?cutoff", fit));
        let rows = s.program().unwrap().test(DEFAULT_STEPS).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.passed()));
    }
}

#[test]
fn slots_and_ids_are_reserved_for_the_entire_batch() {
    let proposals: Vec<_> = (61..94)
        .map(|x| format!("{RANGE} and score != {x}"))
        .collect();
    let mut s = Session::new(ROOT).unwrap();
    rejected(&mut s, &proposals, "limit.candidates");
    assert_eq!(s.propose_rewrite(0, "passed", POINTS).unwrap(), 1);
    rejected(&mut s, &proposals[..32], "limit.candidates");
    s.discard(0, 1).unwrap();
    let ids = s.propose_rewrites(0, "passed", &proposals[..32]).unwrap();
    assert_eq!(ids, (2..34).collect::<Vec<_>>());
    assert_eq!(
        Session::restore(ROOT, s.journal()).unwrap().pending(),
        s.pending()
    );

    let mut s = Session::new(ROOT).unwrap();
    for _ in 1..128 {
        let id = s.expand(0, 1, Literal::Int(60)).unwrap();
        s.discard(0, id).unwrap();
    }
    rejected(&mut s, &proposals[..2], "limit.candidates");
    assert_eq!(
        s.propose_rewrites(0, "passed", &proposals[..1]).unwrap(),
        [128]
    );
}

#[test]
fn journal_budget_is_checked_for_the_entire_batch() {
    let mut s = Session::new(ROOT).unwrap();
    let long = RANGE.replacen(' ', &" ".repeat(1000), 1);
    let mut last = 0;
    while MAX_JOURNAL - s.journal().len() > 1900 {
        last = s.propose_rewrite(0, "passed", &long).unwrap();
        s.discard(0, last).unwrap();
    }
    let spaces = " ".repeat((MAX_JOURNAL - s.journal().len()) / 2);
    let proposals = [
        RANGE.replacen(' ', &spaces, 1),
        POINTS.replacen(' ', &spaces, 1),
    ];
    rejected(&mut s, &proposals, "limit.journal");
    assert_eq!(
        s.propose_rewrites(0, "passed", &proposals[..1]).unwrap(),
        [last + 1]
    );
    assert!(Session::restore(ROOT, s.journal()).is_ok());
}
