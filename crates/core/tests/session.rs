use qwain_core::{Checks, Literal, Outcome, Session, DEFAULT_STEPS, MAX_JOURNAL, MAX_SOURCE};
use Literal::{Bool, Int};

const DRAFT: &str = include_str!("../../../examples/drafts/ballot.qw");
const BALLOT: &str = include_str!("../../../examples/ballot.qw");

fn tested(checks: Checks) -> Vec<Outcome> {
    let Checks::Tested(rows) = checks else {
        panic!("expected executed examples");
    };
    rows
}

#[test]
fn branches_preserve_the_draft_and_replay_every_example() {
    let mut session = Session::new(DRAFT).unwrap();
    let goal = &session.inspect()[0];
    assert_eq!(
        (
            goal.name.as_str(),
            goal.expected,
            goal.at.line,
            goal.at.column
        ),
        ("max", "int", 9, 23)
    );
    for n in 99..=101 {
        session.expand(0, 1, Int(n)).unwrap();
    }
    let before = session.journal().to_owned();
    let results: Vec<_> = session.compare(DEFAULT_STEPS).collect();
    assert_eq!(results.len(), 3);
    let failures: Vec<_> = results
        .iter()
        .map(|(_, result)| {
            let rows = tested(result.clone().unwrap());
            assert_eq!(rows.len(), 10);
            rows.into_iter()
                .filter(|r| !r.passed())
                .map(|r| (r.function, r.args))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        failures[0],
        [
            ("valid_score".into(), vec![100]),
            ("valid_ballot".into(), vec![94, 100, 93])
        ]
    );
    assert!(failures[1].is_empty());
    assert_eq!(
        failures[2],
        [
            ("valid_score".into(), vec![101]),
            ("valid_ballot".into(), vec![90, 101, 80]),
            ("valid_ballot".into(), vec![90, 80, 101])
        ]
    );
    assert_eq!(session.journal(), before);
    assert_eq!(session.source(), DRAFT);
    assert_eq!(session.revision(), 0);

    let mut client = Session::restore(DRAFT, &before).unwrap();
    client.accept(0, 2).unwrap();
    assert_eq!(client.revision(), 2);
    assert_eq!(client.source(), BALLOT);
    assert!(client.inspect().is_empty() && client.pending().is_empty());
    let saved = client.journal().to_owned();
    assert_eq!(client.accept(0, 1).unwrap_err().code, "edit.stale_revision");
    assert_eq!(
        client.expand(0, 1, Int(101)).unwrap_err().code,
        "edit.stale_revision"
    );
    assert_eq!(
        client.accept(2, 1).unwrap_err().code,
        "edit.unknown_candidate"
    );
    assert_eq!(client.journal(), saved);
    let restored = Session::restore(DRAFT, &saved).unwrap();
    assert_eq!(restored.source(), BALLOT);
    assert_eq!(restored.checks(DEFAULT_STEPS), results[1].1);
    let prior = restored.before_accept(2).unwrap();
    assert_eq!(prior.compare(DEFAULT_STEPS).collect::<Vec<_>>(), results);
    assert_eq!(prior.journal(), before);
    assert_eq!(
        restored.before_accept(3).err().unwrap().code,
        "edit.unknown_revision"
    );
}

#[test]
fn same_name_anonymous_hole_and_comments_survive_multiple_revisions() {
    let root = "# границы ?x\r\nfn f(n: int) -> bool:\r\n\treturn ?x <= n <= ?x and ? # ?x\r\n";
    let mut s = Session::new(root).unwrap();
    let end = s.expand(0, 2, Int(1000)).unwrap();
    assert_eq!(
        s.compare(0).next().unwrap().1.unwrap(),
        Checks::Draft { remaining: 2 }
    );
    s.accept(0, end).unwrap();
    assert_eq!(s.source(), root.replace("n <= ?x", "n <= 1000"));
    let mut s = Session::restore(root, s.journal()).unwrap();
    assert_eq!(s.inspect()[1].name, "");
    assert_eq!(s.inspect()[1].at.offset, s.source().find("? #").unwrap());
    let flag = s.expand(end, 2, Bool(true)).unwrap();
    s.accept(end, flag).unwrap();
    let min = s.expand(flag, 1, Int(-10)).unwrap();
    s.accept(flag, min).unwrap();
    let s = Session::restore(root, s.journal()).unwrap();
    assert_eq!(
        s.source(),
        "# границы ?x\r\nfn f(n: int) -> bool:\r\n\treturn -10 <= n <= 1000 and true # ?x\r\n"
    );
    assert_eq!(s.checks(0).unwrap(), Checks::NoExamples);
    assert_eq!(s.before_accept(flag).unwrap().revision(), end);
    assert_eq!(s.before_accept(end).unwrap().source(), root);
}

#[test]
fn only_typed_literals_can_close_one_known_goal() {
    let mut s = Session::new("fn f() -> bool:\n\treturn?ok").unwrap();
    let original = s.journal().to_owned();
    for token in [
        "+1",
        "01",
        "-0",
        "True",
        "true #",
        "false or true",
        "9223372036854775808",
        "1\n",
    ] {
        assert_eq!(
            token.parse::<Literal>().unwrap_err().code,
            "edit.invalid_literal"
        );
    }
    assert_eq!("-9223372036854775808".parse(), Ok(Int(i64::MIN)));
    assert_eq!(
        s.expand(0, 1, Int(1)).unwrap_err().code,
        "edit.type_mismatch"
    );
    for id in [0, 2, usize::MAX] {
        assert_eq!(
            s.expand(0, id, Bool(true)).unwrap_err().code,
            "edit.unknown_goal"
        );
    }
    assert_eq!(s.journal(), original);
    let id = s.expand(0, 1, Bool(false)).unwrap();
    assert_eq!(id, 1);
    s.accept(0, id).unwrap();
    assert_eq!(s.source(), "fn f() -> bool:\n\treturn false");
}

#[test]
fn a_timeout_does_not_consume_a_siblings_budget_or_select_a_winner() {
    let root = "fn f(x: int) -> bool:\n\texamples:\n\t\t3 => false\n\treturn ?flag and x < 5\n";
    let mut s = Session::new(root).unwrap();
    s.expand(0, 1, Bool(true)).unwrap();
    s.expand(0, 1, Bool(false)).unwrap();
    let mut results = s.compare(1);
    assert_eq!(results.next().unwrap().1.unwrap_err().code, "limit.steps");
    assert!(tested(results.next().unwrap().1.unwrap())[0].passed());
    assert_eq!(s.revision(), 0);
    assert_eq!(s.source(), root);
}

#[test]
fn discard_is_durable_and_ids_are_never_reused() {
    let mut s = Session::new(DRAFT).unwrap();
    let removed = s.expand(0, 1, Int(99)).unwrap();
    s.discard(0, removed).unwrap();
    let mut s = Session::restore(DRAFT, s.journal()).unwrap();
    assert!(s.pending().is_empty());
    assert_eq!(
        s.accept(0, removed).unwrap_err().code,
        "edit.unknown_candidate"
    );
    assert_eq!(s.expand(0, 1, Int(99)).unwrap(), 2);
    assert_eq!(s.expand(0, 1, Int(100)).unwrap(), 3);
    s.accept(0, 2).unwrap();
    assert_eq!(
        tested(s.checks(DEFAULT_STEPS).unwrap())
            .iter()
            .filter(|r| r.passed())
            .count(),
        8
    );
}

#[test]
fn external_edits_and_malformed_records_are_rejected() {
    let root = "fn f() -> bool:\n\treturn ?ok";
    let mut s = Session::new(root).unwrap();
    let prefix = s.journal().to_owned();
    s.expand(0, 1, Bool(true)).unwrap();
    s.accept(0, 1).unwrap();
    let data = s.journal();
    let error = |root: &str, data: &str| Session::restore(root, data).err().unwrap().code;
    assert_eq!(
        error(&root.replace("ok", "no"), data),
        "edit.source_changed"
    );
    assert_eq!(
        error(root, &data.replace(".v1 ", ".v2 ")),
        "session.version"
    );
    assert_eq!(error(root, &"x".repeat(MAX_JOURNAL + 1)), "limit.journal");
    let offset = root.find('?').unwrap();
    for corrupt in [
        data.trim_end().to_owned(),
        data.replace("expand 0 1", "expand 0 2"),
        data.replace("expand 0", "expand 00"),
        data.replace(&format!(" {offset} true"), " 1 true"),
        data.replace("accept 0", "accept 2"),
        data.replace(" true", " 123"),
        format!("{prefix}accept 0 1\n"),
        format!("{data}discard 0 1\n"),
        format!("{data}unknown\n"),
    ] {
        assert_eq!(error(root, &corrupt), "session.invalid_journal");
    }
}

#[test]
fn growing_past_the_source_limit_does_not_create_a_candidate() {
    let base = "fn f() -> bool:\n\treturn ? #";
    let root = format!("{base}{}", "a".repeat(MAX_SOURCE - base.len()));
    let mut s = Session::new(&root).unwrap();
    assert_eq!(s.expand(0, 1, Bool(true)).unwrap_err().code, "limit.source");
    assert!(s.pending().is_empty());
    assert_eq!(s.source(), root);
}

#[test]
fn session_limits_still_allow_accepting_the_last_candidate() {
    let mut s = Session::new(DRAFT).unwrap();
    for n in 1..=32 {
        s.expand(0, 1, Int(n)).unwrap();
    }
    assert_eq!(
        s.expand(0, 1, Int(33)).unwrap_err().code,
        "limit.candidates"
    );
    for id in 1..=32 {
        s.discard(0, id).unwrap();
    }
    for id in 33..128 {
        s.expand(0, 1, Int(99)).unwrap();
        s.discard(0, id).unwrap();
    }
    assert_eq!(s.expand(0, 1, Int(100)).unwrap(), 128);
    assert_eq!(
        s.expand(0, 1, Int(101)).unwrap_err().code,
        "limit.candidates"
    );
    s.accept(0, 128).unwrap();
    assert_eq!(
        Session::restore(DRAFT, s.journal()).unwrap().source(),
        BALLOT
    );
}
