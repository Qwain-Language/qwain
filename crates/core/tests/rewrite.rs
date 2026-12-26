use qwain_core::{
    BoundaryOutcome, EditTarget, Expansion, Literal, Logic, QuestionOutcome, SearchBudget, Session,
    DEFAULT_STEPS, MAX_JOURNAL,
};

const ROOT: &str = include_str!("../../../examples/drafts/score-range.qw");
const FIT: &str = "60 <= score <= 100";

#[test]
fn diagnosis_proves_the_original_slot_is_insufficient_before_any_search() {
    let source = ROOT
        .replace("score >= ?cutoff", "score>=?cutoff  # оставить")
        .replace('\n', "\r\n");
    let mut s = Session::new(&source).unwrap();
    let request = s.rewrite_request(0, "passed").unwrap();
    assert_eq!(request.expression, "score>=?cutoff");
    assert_eq!(request.literal_conflict, [1, 3]);
    assert_eq!(request.parameter_conflicts, [0]);
    assert_eq!(request.examples[1], (vec![60], true));
    assert_eq!(request.examples[3], (vec![101], false));
    assert!(request.failure.is_none());
    let id = s.propose_rewrite(0, "passed", FIT).unwrap();
    assert_eq!(s.source(), source);
    assert_eq!(s.pending()[0].at.offset, source.find("score>=").unwrap());
    assert!(matches!(
        s.pending()[0].target,
        EditTarget::Rewrite { goal: 1, .. }
    ));
    let report = s.boundary(0, "passed", SearchBudget::default()).unwrap();
    assert_eq!(report.covered, 2);
    assert_eq!(report.outcome, BoundaryOutcome::Covered);
    s.discard(0, id).unwrap();
    let mut s = Session::restore(&source, s.journal()).unwrap();
    assert_eq!(s.revision(), 0);
    assert_eq!(s.source(), source);
    assert!(s.pending().is_empty());
    assert_eq!(s.discarded_rewrites()[0].candidate.text, FIT);
    assert_eq!(s.before_discard(id).unwrap().pending()[0].id, id);

    let second = s.propose_rewrite(0, "passed", FIT).unwrap();
    s.accept(0, second).unwrap();
    let mut s = Session::restore(&source, s.journal()).unwrap();
    assert_eq!(s.source(), source.replace("score>=?cutoff", FIT));
    let rows = s.program().unwrap().test(DEFAULT_STEPS).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r.passed()));
    assert_eq!(s.before_accept(second).unwrap().source(), source);
    assert_eq!(
        s.extend(second, "passed", Logic::And).unwrap_err().code,
        "edit.no_root"
    );
}

fn compare(op: &str, a: i64, b: i64) -> bool {
    match op {
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        "==" => a == b,
        "!=" => a != b,
        _ => unreachable!(),
    }
}

#[test]
fn all_operators_orders_and_labelings_match_an_independent_finite_partition() {
    // All equality points and a representative from every open interval in i64.
    let xs = [i64::MIN, -1, 0, 1, i64::MAX];
    let constants = [i64::MIN, -2, -1, 0, 1, 2, i64::MAX];
    for op in ["<", "<=", ">", ">=", "==", "!="] {
        for reversed in [false, true] {
            let expression = if reversed {
                format!("?cut {op} x")
            } else {
                format!("x {op} ?")
            };
            let run = |x, t| {
                if reversed {
                    compare(op, t, x)
                } else {
                    compare(op, x, t)
                }
            };
            for labels in 0..32_u32 {
                let expected = |i: usize| labels & (1_u32 << i) != 0;
                let cases = xs
                    .iter()
                    .enumerate()
                    .map(|(i, x)| format!("\t\t{x} => {}\n", expected(i)))
                    .collect::<String>();
                let source =
                    format!("fn f(x: int) -> bool:\n\texamples:\n{cases}\treturn {expression}");
                let possible = constants.iter().any(|&t| {
                    xs.iter()
                        .enumerate()
                        .all(|(i, &x)| run(x, t) == expected(i))
                }) || xs
                    .iter()
                    .enumerate()
                    .all(|(i, &x)| run(x, x) == expected(i));
                let session = Session::new(&source).unwrap();
                let result = session.rewrite_request(0, "f");
                assert_eq!(result.is_err(), possible, "{source}");
                if let Ok(proof) = result {
                    assert!(constants.iter().all(|&t| proof
                        .literal_conflict
                        .iter()
                        .any(|&i| run(xs[i], t) != expected(i))));
                    let i = proof.parameter_conflicts[0];
                    assert_ne!(run(xs[i], xs[i]), expected(i));
                }
            }
        }
    }
}

#[test]
fn a_parameter_can_succeed_even_when_every_constant_fails() {
    let root = "fn f(x:int, limit:int)->bool:\n\texamples:\n\t\t(2, 1) => true\n\t\t(5, 6) => false\n\treturn x >= ?k";
    let mut s = Session::new(root).unwrap();
    assert_eq!(
        s.rewrite_request(0, "f").unwrap_err().code,
        "rewrite.not_required"
    );
    assert!(s.propose_rewrite(0, "f", "x < 4").is_err());
    let id = s
        .expand(0, 1, Expansion::Parameter("limit".into()))
        .unwrap();
    assert!(s
        .candidate_program(0, id)
        .unwrap()
        .test(DEFAULT_STEPS)
        .unwrap()
        .iter()
        .all(|row| row.passed()));
}

#[test]
fn weak_evidence_or_a_larger_draft_never_grants_rewrite_permission() {
    for root in [
        ROOT.replace("score >= ?cutoff", "score >= ?cutoff and score <= 100"),
        ROOT.replace("score >= ?cutoff", "?cutoff <= score <= 100"),
        ROOT.replace("score >= ?cutoff", "?predicate"),
        ROOT.replace("score >= ?cutoff", "score >= 60"),
        format!("{ROOT}\nfn g(n:int)->bool:\n\treturn n > ?limit"),
        ROOT.replace("101 => false", "101 => true"),
        "fn passed(score:int)->bool:\n\treturn score >= ?".to_owned(),
    ] {
        let mut s = Session::new(&root).unwrap();
        let before = s.journal().to_owned();
        assert_eq!(
            s.propose_rewrite(0, "passed", FIT).unwrap_err().code,
            "rewrite.not_required",
            "{root}"
        );
        assert_eq!(s.journal(), before);
    }
}

#[test]
fn invalid_responses_never_edit_the_draft_or_consume_an_id() {
    let mut s = Session::new(ROOT).unwrap();
    let saved = s.journal().to_owned();
    for expression in [
        "",
        "score",
        "true",
        "return true",
        "60 <= score <= 101",
        "60 <= x <= 100",
        "passed(score)",
        "60 <= score <= ?end",
        "60 <= score <= 100 # comment",
        "true\n\texamples:\n\t\t9 => true",
        "60 <= score <= 100\rdiscard 0 1",
        "60 <= score <= 100\0",
        &"1".repeat(1025),
    ] {
        assert!(
            s.propose_rewrite(0, "passed", expression).is_err(),
            "{expression}"
        );
    }
    assert!(s.expand(0, 1, Expansion::Predicate(FIT.into())).is_err());
    assert!(s.propose_rewrite(0, "other", FIT).is_err());
    assert_eq!(
        s.propose_rewrite(1, "passed", FIT).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(s.journal(), saved);
    assert_eq!(s.propose_rewrite(0, "passed", FIT).unwrap(), 1);
    let at = s.pending()[0].at.offset;
    let record = format!("rewrite 0 1 passed {at} {FIT}");
    for bad in [
        record.replace("0 1", "0 9"),
        record.replace("passed", "other"),
        record.replace(&format!(" {at} "), " 0 "),
        record.replace("100", "101"),
        record.replace(FIT, "true # ignore"),
    ] {
        let data = s.journal().replace(&record, &bad);
        assert_ne!(s.journal(), data);
        assert_eq!(
            Session::restore(ROOT, &data).err().unwrap().code,
            "session.invalid_journal"
        );
    }
}

#[test]
fn checks_include_callers_and_other_declarations() {
    let root = format!(
        "{ROOT}\nfn eligible(n:int)->bool:\n\texamples:\n\t\t75 => true\n\treturn passed(n)"
    );
    let mut s = Session::new(&root).unwrap();
    assert_eq!(
        s.propose_rewrite(0, "passed", "score == 60 or score == 100")
            .unwrap_err()
            .code,
        "rewrite.mismatch"
    );
    assert_eq!(
        s.propose_rewrite(0, "passed", "eligible(score)")
            .unwrap_err()
            .code,
        "call.recursion"
    );
    let id = s
        .propose_rewrite(0, "passed", "score >= 60 and score <= 100")
        .unwrap();
    s.accept(0, id).unwrap();
    assert!(s.source().ends_with("return passed(n)"));
}

#[test]
fn revised_requirements_rebase_a_whole_expression_and_preserve_the_old_branches() {
    let mut s = Session::new(ROOT).unwrap();
    s.expand(0, 1, Literal::Int(60)).unwrap(); // unrelated failing sibling
    let fit = s.propose_rewrite(0, "passed", FIT).unwrap();
    s.propose_rewrite(0, "passed", "score == 60 or score == 100")
        .unwrap();
    let report = s.question(0, "passed", SearchBudget::default()).unwrap();
    assert_eq!(report.failed, [1]);
    let QuestionOutcome::Split(q) = report.outcome else {
        panic!()
    };
    assert!(q.candidates(true).any(|id| id == fit));
    let answer = s.answer_question(&q, true).unwrap();
    let rev = answer.revision;
    let mut s = Session::restore(ROOT, s.journal()).unwrap();
    assert_eq!(s.before_answer(rev).unwrap().pending().len(), 3);
    let kept = s.pending().iter().find(|c| c.text == FIT).unwrap();
    let id = kept.id;
    assert_eq!(kept.at.offset, s.source().find("score >= ?cutoff").unwrap());
    let original = s.source().to_owned();
    s.accept(rev, id).unwrap();
    assert_eq!(s.source(), original.replace("score >= ?cutoff", FIT));
    assert_eq!(s.program().unwrap().test(DEFAULT_STEPS).unwrap().len(), 5);
}

#[test]
fn another_boundary_refutation_can_request_another_expression() {
    let root = ROOT.replace("100 => true", "99 => true");
    let mut s = Session::new(&root).unwrap();
    s.propose_rewrite(0, "passed", "60 <= score <= 99").unwrap();
    let report = s.boundary(0, "passed", SearchBudget::default()).unwrap();
    let BoundaryOutcome::Ask(q) = report.outcome else {
        panic!()
    };
    assert_eq!(q.boundary().args, [100]);
    let rev = s.answer_boundary(&q, true).unwrap().revision;
    assert!(s.pending().is_empty());
    let mut s = Session::restore(&root, s.journal()).unwrap();
    let request = s.rewrite_request(rev, "passed").unwrap();
    assert_eq!(request.examples.last(), Some(&(vec![100], true)));
    assert_eq!(request.failure.unwrap().edit.text, "60 <= score <= 99");
    assert!(s
        .propose_rewrite(rev, "passed", "60 <= score <= 99")
        .is_err());
    let id = s.propose_rewrite(rev, "passed", FIT).unwrap();
    s.accept(rev, id).unwrap();
    let s = Session::restore(&root, s.journal()).unwrap();
    assert!(s.source().contains("100 => true"));
    assert!(s.source().contains(FIT));
}

#[test]
fn large_proposals_cannot_overflow_the_replay_limit() {
    let mut s = Session::new(ROOT).unwrap();
    let expression = format!("60 {}<= score <= 100", " ".repeat(1000));
    loop {
        let before = s.journal().to_owned();
        match s.propose_rewrite(0, "passed", &expression) {
            Ok(id) => s.discard(0, id).unwrap(),
            Err(e) => {
                assert_eq!(e.code, "limit.journal");
                assert_eq!(s.journal(), before);
                break;
            }
        }
    }
    assert!(s.journal().len() <= MAX_JOURNAL);
    assert!(Session::restore(ROOT, s.journal()).is_ok());
}
