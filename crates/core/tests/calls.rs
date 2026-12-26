use qwain_core::{
    analyze, Analysis, Checks, EditTarget, Expansion, ExpansionKind, Literal, Logic, Outcome,
    Session, DEFAULT_STEPS, MAX_SOURCE,
};

const ROOT: &str = include_str!("../../../examples/drafts/ballot-roots.qw");
const BALLOT: &str = include_str!("../../../examples/ballot.qw");

fn fill(s: &mut Session, goal: usize, edit: impl Into<Expansion>) {
    let base = s.revision();
    let id = s.expand(base, goal, edit).unwrap();
    s.accept(base, id).unwrap();
}

fn tested(s: &Session) -> Vec<Outcome> {
    let Checks::Tested(rows) = s.checks(DEFAULT_STEPS).unwrap() else {
        panic!("expected examples")
    };
    rows
}

fn assert_ballot(s: &Session) {
    assert_eq!(s.source(), BALLOT);
    let Analysis::Ready(reference) = analyze(BALLOT).unwrap() else {
        panic!()
    };
    let rows = tested(s);
    assert_eq!(rows.len(), 10);
    assert!(rows.iter().all(Outcome::passed));
    assert_eq!(rows, reference.test(DEFAULT_STEPS).unwrap());
    assert_eq!(
        Session::restore(ROOT, s.journal()).unwrap().source(),
        BALLOT
    );
}

#[test]
fn build_calls_first_then_complete_the_callee() {
    let mut s = Session::new(ROOT).unwrap();
    let valid = &s.inspect()[1];
    let signature = valid.callees().next().unwrap();
    assert_eq!(signature.name, "valid_score");
    assert_eq!(signature.parameters, ["score"]);
    assert!(valid.allowed().contains(&ExpansionKind::Call));
    fill(&mut s, 2, Expansion::Logic(Logic::And));
    fill(&mut s, 3, Expansion::Logic(Logic::And));
    assert!(s.source().contains("return ? and ? and ?"));
    for slot in (2..=4).rev() {
        fill(&mut s, slot, Expansion::call("valid_score"));
        let arg = &s.inspect()[slot - 1];
        assert_eq!((arg.name.as_str(), arg.expected), ("score", "int"));
        assert_eq!(arg.parameters, ["a", "b", "c"]);
        assert_eq!(
            arg.allowed(),
            [ExpansionKind::Int, ExpansionKind::Parameter]
        );
        assert_eq!(arg.callees().count(), 0);
        assert!(s.inspect()[0].callees().next().is_none());
        s = Session::restore(ROOT, s.journal()).unwrap();
    }
    assert!(s
        .source()
        .contains("valid_score(?score) and valid_score(?score) and valid_score(?score)"));
    for name in ["a", "b", "c"] {
        fill(&mut s, 2, Expansion::Parameter(name.into()));
    }
    assert_eq!(s.checks(0), Ok(Checks::Draft { remaining: 1 }));
    fill(&mut s, 1, Expansion::bounds("score"));
    fill(&mut s, 2, Literal::Int(100));
    fill(&mut s, 1, Literal::Int(0));
    assert_ballot(&s);
}

#[test]
fn extend_after_testing_keeps_previous_results_replayable() {
    let mut s = Session::new(ROOT).unwrap();
    fill(&mut s, 1, Expansion::bounds("score"));
    fill(&mut s, 1, Literal::Int(0));
    fill(&mut s, 1, Literal::Int(100));
    for (name, passed) in [("a", 8), ("b", 9), ("c", 10)] {
        if name != "a" {
            let base = s.revision();
            let id = s.extend(base, "valid_ballot", Logic::And).unwrap();
            let other = s.extend(base, "valid_ballot", Logic::Or);
            if name == "b" {
                let or_id = other.unwrap();
                let or_goal = &s.inspect_candidate(base, or_id).unwrap()[0];
                assert_eq!(or_goal.logic, Some(Logic::Or));
                assert!(!or_goal.allowed().contains(&ExpansionKind::And));
                s.discard(base, or_id).unwrap();
            } else {
                assert_eq!(other.unwrap_err().code, "syntax.mixed_logic");
            }
            assert_eq!(
                s.pending()[0].target,
                EditTarget::Body("valid_ballot".into())
            );
            assert_eq!(
                s.compare(0).next().unwrap().1,
                Ok(Checks::Draft { remaining: 1 })
            );
            let before = s.source().to_owned();
            s = Session::restore(ROOT, s.journal()).unwrap();
            s.accept(base, id).unwrap();
            assert_eq!(s.before_accept(id).unwrap().source(), before);
            assert_eq!(
                s.extend(base, "valid_ballot", Logic::And).unwrap_err().code,
                "edit.stale_revision"
            );
            let g = &s.inspect()[0];
            assert_eq!(g.logic, Some(Logic::And));
            assert!(g.allowed().contains(&ExpansionKind::And));
            assert!(!g.allowed().contains(&ExpansionKind::Or));
        }
        fill(&mut s, 1, Expansion::call("valid_score"));
        fill(&mut s, 1, Expansion::Parameter(name.into()));
        assert_eq!(tested(&s).iter().filter(|row| row.passed()).count(), passed);
    }
    assert_eq!(s.history().len(), 11);
    assert_ballot(&s);
}

#[test]
fn independent_boundary_case_distinguishes_two_perfect_public_scores() {
    let mut other = Session::new(ROOT).unwrap();
    for (param, upper) in [("score", 100), ("a", 101)] {
        fill(&mut other, 1, Expansion::bounds(param));
        fill(&mut other, 1, Literal::Int(0));
        fill(&mut other, 1, Literal::Int(upper));
    }
    for param in ["b", "c"] {
        let base = other.revision();
        let id = other.extend(base, "valid_ballot", Logic::And).unwrap();
        other.accept(base, id).unwrap();
        fill(&mut other, 1, Expansion::call("valid_score"));
        fill(&mut other, 1, Expansion::Parameter(param.into()));
    }

    // The evaluator adds an example to a separate copy only after both edits are complete.
    for (source, expected_actual) in [(BALLOT, false), (other.source(), true)] {
        let public = tested(&Session::new(source).unwrap());
        assert_eq!(public.len(), 10);
        assert!(public.iter().all(Outcome::passed));
        let input = source.replace(
            "(0, 0, 0) => true",
            "(0, 0, 0) => true\n\t\t(101, 80, 80) => false",
        );
        let results = tested(&Session::new(&input).unwrap());
        assert_eq!(results.len(), 11);
        let witness = results.iter().find(|r| r.args == [101, 80, 80]).unwrap();
        assert_eq!(witness.actual, expected_actual);
        assert_eq!(witness.passed(), !expected_actual);
    }
}

#[test]
fn forward_signatures_cover_zero_and_multiple_arguments_without_leaking_names() {
    let root = "fn outer(n: int) -> bool:\n\texamples:\n\t\t7 => true\n\treturn ?\n\
                fn inside(low: int, high: int) -> bool:\n\treturn low < high\n\
                fn empty() -> bool:\n\treturn false\n";
    let mut s = Session::new(root).unwrap();
    let pair = s.expand(0, 1, Expansion::call("inside")).unwrap();
    let zero = s.expand(0, 1, Expansion::call("empty")).unwrap();
    assert_eq!(s.pending()[0].text, "inside(?low, ?high)");
    assert_eq!(s.pending()[1].text, "empty()");
    assert!(s.inspect_candidate(0, zero).unwrap().is_empty());
    assert_eq!(s.inspect_candidate(0, pair).unwrap().len(), 2);
    assert_eq!(s.source(), root);
    s.accept(0, pair).unwrap();
    assert_eq!(s.inspect()[0].parameters, ["n"]);
    assert_eq!(
        s.expand(pair, 1, Expansion::Parameter("low".into()))
            .unwrap_err()
            .code,
        "name.unknown_parameter"
    );
    assert_eq!(
        s.expand(pair, 1, Expansion::call("empty"))
            .unwrap_err()
            .code,
        "edit.type_mismatch"
    );
    assert_eq!(
        s.expand(pair, 2, Expansion::Logic(Logic::And))
            .unwrap_err()
            .code,
        "edit.type_mismatch"
    );
    fill(&mut s, 2, Expansion::Parameter("n".into()));
    fill(&mut s, 1, Literal::Int(0));
    assert!(tested(&s)[0].passed());
}

#[test]
fn direct_and_transitive_recursion_are_filtered_even_with_pending_arguments() {
    let root = "fn inner(x: int) -> bool:\n\treturn ?\n\
                fn mid(y: int) -> bool:\n\treturn inner(?arg)\n\
                fn outer() -> bool:\n\treturn true or mid(1)\n\
                fn safe() -> bool:\n\treturn true";
    let mut s = Session::new(root).unwrap();
    let allowed: Vec<_> = s.inspect()[0].callees().map(|f| f.name.as_str()).collect();
    assert_eq!(allowed, ["safe"]);
    let old = s.journal().to_owned();
    for name in ["inner", "mid", "outer"] {
        assert_eq!(
            s.expand(0, 1, Expansion::call(name)).unwrap_err().code,
            "call.recursion"
        );
    }
    for name in ["missing", "safe() #", "safe\n\treturn true", "mid(1)"] {
        assert_eq!(
            s.expand(0, 1, Expansion::call(name)).unwrap_err().code,
            "name.unknown_function"
        );
    }
    assert_eq!(s.journal(), old);
    assert_eq!(s.expand(0, 1, Expansion::call("safe")).unwrap(), 1);
    let tampered = s.journal().replace("call safe", "call outer");
    assert_eq!(
        Session::restore(root, &tampered).err().unwrap().code,
        "session.invalid_journal"
    );
}

#[test]
fn logic_respects_the_enclosing_operator_and_short_circuits() {
    for (op, other, first) in [
        (Logic::And, Logic::Or, false),
        (Logic::Or, Logic::And, true),
    ] {
        let root = format!(
            "fn test() -> bool:\n\texamples:\n\t\t() => {first}\n\treturn ?flag\n\
                            fn slow() -> bool:\n\treturn true\n"
        );
        let mut s = Session::new(&root).unwrap();
        fill(&mut s, 1, Expansion::Logic(op));
        let base = s.revision();
        assert_eq!(
            s.expand(base, 2, Expansion::Logic(other)).unwrap_err().code,
            "syntax.mixed_logic"
        );
        fill(&mut s, 1, Literal::Bool(first));
        fill(&mut s, 1, Expansion::call("slow"));
        let Checks::Tested(rows) = s.checks(1).unwrap() else {
            panic!()
        };
        assert!(rows[0].passed());
    }
}

#[test]
fn extension_uses_the_current_end_of_the_authorized_body_only() {
    let root = "# редакция\r\nfn first(n: int) -> bool:\r\n\treturn ?x < n\r\n\
                fn f() -> bool:\r\n\treturn?ok  # ?ok\r\n\
                fn last() -> bool:\r\n\treturn true and ?flag\r\n";
    let mut s = Session::new(root).unwrap();
    assert_eq!(
        s.extend(0, "f", Logic::And).unwrap_err().code,
        "edit.no_root"
    );
    fill(&mut s, 2, Literal::Bool(false));
    fill(&mut s, 1, Literal::Int(123456));
    fill(&mut s, 1, Literal::Bool(true));
    let before = s.journal().to_owned();
    for name in ["first", "last", "missing"] {
        assert_eq!(
            s.extend(3, name, Logic::And).unwrap_err().code,
            "edit.no_root"
        );
    }
    assert_eq!(s.journal(), before);
    let id = s.extend(3, "f", Logic::Or).unwrap();
    s.accept(3, id).unwrap();
    let expected = root
        .replace("?x", "123456")
        .replace("return?ok", "return false or ?")
        .replace("?flag", "true");
    assert_eq!(s.source(), expected);
    assert_eq!(
        Session::restore(root, s.journal()).unwrap().source(),
        expected
    );
    let bad = s.journal().replace("extend 3 4 f", "extend 3 4 last");
    assert_eq!(
        Session::restore(root, &bad).err().unwrap().code,
        "session.invalid_journal"
    );
}

#[test]
fn call_or_logic_growth_respects_source_and_goal_limits() {
    let mut full =
        String::from("fn f() -> bool:\n\treturn ?\nfn g(named: int) -> bool:\n\treturn true #");
    full.push_str(&" ".repeat(MAX_SOURCE - full.len()));
    let mut s = Session::new(&full).unwrap();
    assert_eq!(
        s.expand(0, 1, Expansion::call("g")).unwrap_err().code,
        "limit.source"
    );
    assert!(s.pending().is_empty());
    let root = format!(
        "fn f() -> bool:\n\treturn ?{}\nfn g(a: int, b: int) -> bool:\n\treturn true",
        " or ?".repeat(1023)
    );
    let mut s = Session::new(&root).unwrap();
    for value in [Expansion::call("g"), Expansion::Logic(Logic::Or)] {
        assert_eq!(s.expand(0, 1, value).unwrap_err().code, "limit.goals");
    }
    assert!(s.pending().is_empty());
}
