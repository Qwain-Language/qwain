use qwain_core::{
    analyze, Analysis, Checks, Expansion, ExpansionKind, Literal, Operator, Session, DEFAULT_STEPS,
    MAX_SOURCE,
};

const ROOT: &str = include_str!("../../../examples/drafts/ballot-predicate.qw");
const BALLOT: &str = include_str!("../../../examples/ballot.qw");

fn reload(session: &Session) -> Session {
    Session::restore(ROOT, session.journal()).unwrap()
}

#[test]
fn a_literal_only_v1_journal_replays_without_migration() {
    let source = "fn f() -> bool:\n\treturn ?ok";
    let recorded = concat!(
        "qwain.session.v1 ",
        env!("CARGO_PKG_VERSION"),
        " 27\n",
        "fn f() -> bool:\n\treturn ?ok\n",
        "expand 0 1 1 24 false\nexpand 0 2 1 24 true\naccept 0 2\n"
    );
    let s = Session::restore(source, recorded).unwrap();
    assert_eq!(s.journal(), recorded);
    assert_eq!(s.source(), "fn f() -> bool:\n\treturn true");
    assert_eq!(s.before_accept(2).unwrap().pending().len(), 2);
}

#[test]
fn either_order_reconstructs_the_same_program_and_all_ten_results() {
    let Analysis::Ready(program) = analyze(BALLOT).unwrap() else {
        panic!("ballot is incomplete")
    };
    let expected = program.test(DEFAULT_STEPS).unwrap();
    assert_eq!(expected.len(), 10);
    assert!(expected.iter().all(|row| row.passed()));

    for (first, value, remaining, last) in [(1, 0, "max", 100), (2, 100, "min", 0)] {
        let mut s = Session::new(ROOT).unwrap();
        let goal = &s.inspect()[0];
        assert_eq!((goal.name.as_str(), goal.expected), ("valid", "bool"));
        assert_eq!(
            goal.allowed(),
            [
                ExpansionKind::Bool,
                ExpansionKind::Chain,
                ExpansionKind::And,
                ExpansionKind::Or
            ]
        );
        let chain = s.expand(0, 1, Expansion::bounds("score")).unwrap();
        let mut s = reload(&s);
        let preview = s.inspect_candidate(0, chain).unwrap();
        assert_eq!(preview.len(), 2);
        for (child, (name, column)) in preview.iter().zip([("min", 9), ("max", 26)]) {
            assert_eq!(child.name, name);
            assert_eq!(child.expected, "int");
            assert_eq!(child.function, "valid_score");
            assert_eq!(child.parameters, ["score"]);
            assert_eq!((child.at.line, child.at.column), (9, column));
            assert_eq!(
                child.allowed(),
                [ExpansionKind::Int, ExpansionKind::Parameter]
            );
        }
        assert_eq!(s.source(), ROOT);
        assert_eq!(s.checks(0), Ok(Checks::Draft { remaining: 1 }));
        assert_eq!(
            s.compare(0).next().unwrap().1,
            Ok(Checks::Draft { remaining: 2 })
        );
        s.accept(0, chain).unwrap();
        let mut s = reload(&s);
        assert_eq!(s.inspect(), preview);
        assert_eq!(s.source(), ROOT.replace("?valid", "?min <= score <= ?max"));
        assert_eq!(
            s.inspect_candidate(0, chain).unwrap_err().code,
            "edit.stale_revision"
        );
        let first_id = s.expand(chain, first, Literal::Int(value)).unwrap();
        s.accept(chain, first_id).unwrap();
        let mut s = reload(&s);
        assert_eq!(s.inspect().len(), 1);
        assert_eq!(s.inspect()[0].name, remaining);
        let last_id = s.expand(first_id, 1, Literal::Int(last)).unwrap();
        assert!(s.inspect_candidate(first_id, last_id).unwrap().is_empty());
        s.accept(first_id, last_id).unwrap();

        let s = reload(&s);
        assert_eq!(s.source(), BALLOT);
        assert_eq!(
            s.checks(DEFAULT_STEPS),
            Ok(Checks::Tested(expected.clone()))
        );
        assert_eq!(s.history().len(), 3);
        assert_eq!(s.history()[0].candidate.value, Expansion::bounds("score"));
        assert_eq!(
            s.before_accept(chain)
                .unwrap()
                .inspect_candidate(0, chain)
                .unwrap(),
            preview
        );
    }
}

#[test]
fn branches_use_independent_goals_and_previews() {
    let mut s = Session::new(ROOT).unwrap();
    let closed = s.expand(0, 1, Expansion::bounds("score")).unwrap();
    let open = s
        .expand(0, 1, "?lo<=score<?hi".parse::<Expansion>().unwrap())
        .unwrap();
    let constant = s.expand(0, 1, Literal::Bool(true)).unwrap();
    let mut s = reload(&s);
    assert_eq!(s.inspect_candidate(0, closed).unwrap()[0].name, "min");
    assert_eq!(s.inspect_candidate(0, open).unwrap()[1].name, "hi");
    assert!(s.inspect_candidate(0, constant).unwrap().is_empty());
    let reports: Vec<_> = s.compare(DEFAULT_STEPS).collect();
    assert!(matches!(reports[2].1, Ok(Checks::Tested(_))));
    assert_eq!(reports[1].0.value.to_string(), "?lo <= score < ?hi");
    s.discard(0, closed).unwrap();
    assert_eq!(
        s.inspect_candidate(0, closed).unwrap_err().code,
        "edit.unknown_candidate"
    );
    s.accept(0, open).unwrap();
    for n in [0, 100] {
        let base = s.revision();
        let id = s.expand(base, 1, Literal::Int(n)).unwrap();
        s.accept(base, id).unwrap();
    }
    let s = reload(&s);
    assert_eq!(s.source(), BALLOT.replace("score <= 100", "score < 100"));
    let Checks::Tested(rows) = s.checks(DEFAULT_STEPS).unwrap() else {
        panic!()
    };
    let failed: Vec<_> = rows
        .into_iter()
        .filter(|row| !row.passed())
        .map(|r| r.args)
        .collect();
    assert_eq!(failed, [vec![100], vec![94, 100, 93]]);
}

#[test]
fn one_hole_can_expand_between_existing_goals_without_capturing_their_names() {
    let source =
        "# ?min и ?max\r\nfn f(x: int, low: int) -> bool:\r\n\treturn ?min and ? and ?max # ?\r\n";
    let mut s = Session::new(source).unwrap();
    let id = s.expand(0, 2, Expansion::bounds("x")).unwrap();
    s.accept(0, id).unwrap();
    let expected = source.replace("and ? and", "and ?min <= x <= ?max and");
    assert_eq!(s.source(), expected);
    let names: Vec<_> = s.inspect().iter().map(|g| (&*g.name, g.expected)).collect();
    assert_eq!(
        names,
        [
            ("min", "bool"),
            ("min", "int"),
            ("max", "int"),
            ("max", "bool")
        ]
    );
    let low = s.expand(id, 2, Expansion::Parameter("low".into())).unwrap();
    s.accept(id, low).unwrap();
    let s = Session::restore(source, s.journal()).unwrap();
    assert_eq!(s.source(), expected.replace("?min <=", "low <="));
    assert_eq!(
        s.inspect()[1].at.offset,
        s.source().find("<= ?max").unwrap() + 3
    );
}

#[test]
fn wrong_scope_and_wrong_type_never_mutate_the_session() {
    let mut s = Session::new(ROOT).unwrap();
    let baseline = s.journal().to_string();
    for name in ["a", "valid_score", "score #", "score\n\treturn true", ""] {
        let err = s.expand(0, 1, Expansion::bounds(name)).unwrap_err();
        assert_eq!(err.code, "name.unknown_parameter");
        assert_eq!(err.at, s.inspect()[0].at);
    }
    let param = Expansion::Parameter("score".into());
    assert_eq!(
        s.expand(0, 1, param).unwrap_err().code,
        "edit.type_mismatch"
    );
    assert_eq!(s.journal(), baseline);
    let id = s.expand(0, 1, Expansion::bounds("score")).unwrap();
    assert_eq!(id, 1);
    s.accept(0, id).unwrap();
    let baseline = s.journal().to_string();
    assert_eq!(
        s.expand(id, 1, Expansion::bounds("score"))
            .unwrap_err()
            .code,
        "edit.type_mismatch"
    );
    assert_eq!(
        s.expand(id, 2, Expansion::Parameter("a".into()))
            .unwrap_err()
            .code,
        "name.unknown_parameter"
    );
    assert_eq!(s.journal(), baseline);
    let empty = Session::new("fn f() -> bool:\n\treturn ? and ? < 1").unwrap();
    assert_eq!(
        empty.inspect()[0].allowed(),
        [ExpansionKind::Bool, ExpansionKind::And]
    );
    assert_eq!(empty.inspect()[1].allowed(), [ExpansionKind::Int]);
}

#[test]
fn no_raw_code_can_enter_via_template_builder_or_replay() {
    for text in [
        "?min <= score <= ?max # hide",
        "?min <= score <= ?max\n\texamples:\n\t\t42 => true",
        "?min <= score <= ?max or true",
        "?min <= 42 <= ?max",
        "?min <= score <= ?return",
        "?min <= f(score) <= ?max",
        "true #",
        "1 + 1",
        "?a = score < ?b",
    ] {
        assert_eq!(
            text.parse::<Expansion>().unwrap_err().code,
            "edit.invalid_expansion"
        );
    }
    let mut s = Session::new(ROOT).unwrap();
    for name in ["lo #", "x\nfn f()", "int", "9", "x ", &"a".repeat(129)] {
        let edit = Expansion::Chain {
            first: name.into(),
            left: Operator::Le,
            parameter: "score".into(),
            right: Operator::Le,
            last: "hi".into(),
        };
        assert_eq!(s.expand(0, 1, edit).unwrap_err().code, "edit.invalid_hole");
    }
    assert!(s.pending().is_empty());
    s.expand(0, 1, Expansion::bounds("score")).unwrap();
    for tampered in [
        "?min<=score<=?max",
        "?min <= a <= ?max",
        "?min <= score <= ?max #",
    ] {
        let bad = s.journal().replace("?min <= score <= ?max", tampered);
        assert_eq!(
            Session::restore(ROOT, &bad).err().unwrap().code,
            "session.invalid_journal"
        );
    }
}

#[test]
fn every_pair_of_supported_operators_round_trips_with_anonymous_goals() {
    let ops = ["<", ">", "==", "!=", "<=", ">="];
    for left in ops {
        for right in ops {
            let text = format!("?{left}score{right}?");
            let edit = text.parse::<Expansion>().unwrap();
            let canonical = format!("? {left} score {right} ?");
            assert_eq!(edit.to_string(), canonical);
            let mut s = Session::new(ROOT).unwrap();
            let id = s.expand(0, 1, edit).unwrap();
            s.accept(0, id).unwrap();
            assert_eq!(reload(&s).source(), ROOT.replace("?valid", &canonical));
        }
    }
}

#[test]
fn expanding_past_either_limit_leaves_no_record() {
    let many = format!("fn f(x: int) -> bool:\n\treturn ?{}", " and ?".repeat(1023));
    let full = format!("{}#{}", ROOT, "x".repeat(MAX_SOURCE - ROOT.len() - 1));
    for (root, name, error) in [(many, "x", "limit.goals"), (full, "score", "limit.source")] {
        let mut s = Session::new(&root).unwrap();
        let original = s.journal().to_owned();
        assert_eq!(
            s.expand(0, 1, Expansion::bounds(name)).unwrap_err().code,
            error
        );
        assert_eq!(s.journal(), original);
        assert!(s.pending().is_empty());
    }
}
