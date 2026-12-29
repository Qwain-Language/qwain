use qwain_core::script::project::Snapshot;

const ENTRY: &str = include_str!("../../../examples/league/main.qw");
const ROUND: &str = include_str!("../../../examples/league/cup/round.qwain");
const RULES: &str = include_str!("../../../examples/league/cup/rules.qw");

fn cup(rules: &str) -> Snapshot {
    Snapshot::parse(
        "main.qw",
        &[
            ("cup/rules.qw", rules),
            ("other.qw", "not parsed"),
            ("main.qw", ENTRY),
            ("cup/round.qwain", ROUND),
        ],
    )
    .unwrap()
}

#[test]
fn shared_imports_resolve_once_and_defaults_match_real_edited_outcomes() {
    let source = cup(RULES);
    assert_eq!(source.files().count(), 3);
    assert!(source.file("other.qw").is_err());
    let index = source.index();
    assert!(index.complete());
    let target = "cup.rules.qualifies";
    let all = index.impact(target, None).unwrap();
    assert_eq!(all.len(), 6);
    let filtered = index.impact(target, Some("passing")).unwrap();
    assert_eq!(
        filtered.iter().map(|r| r.chain[0]).collect::<Vec<_>>(),
        [target, "cup.round.current", "main.invitation", "main.main"]
    );
    assert_eq!(
        filtered[3].chain,
        ["main.main", "main.invitation", "cup.round.current", target]
    );
    assert!(index.impact(target, Some("player")).is_err());
    assert!(index.impact("qualifies", None).is_err());
    assert!(source
        .files()
        .flat_map(|(_, m)| m.test_typed_all().unwrap())
        .all(|r| r.passed()));
    let changed = cup(&RULES.replace("= 70)", "= 75)"));
    let failures = changed
        .files()
        .flat_map(|(p, m)| {
            m.test_typed_all()
                .unwrap()
                .into_iter()
                .filter(|r| !r.passed())
                .map(move |r| (p, r.line))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        failures,
        [("cup/round.qwain", 6), ("cup/rules.qw", 6), ("main.qw", 7)]
    );
    assert_eq!(
        source
            .file("main.qw")
            .unwrap()
            .run_typed(&[], |_| panic!())
            .unwrap(),
        "Welcome"
    );
}

#[test]
fn distinct_bindings_union_call_shapes_and_skip_explicit_positions() {
    let source = "fn fee(x: int, tax: int = 1, tip: int = 2) -> int:\n\treturn x + tax + tip\n\
fn mixed() -> int:\n\treturn fee(1, tip: 5) + fee(1, tax: 7)\n\
fn fixed() -> int:\n\treturn fee(1, 2, 3)\n";
    let snap = Snapshot::parse("a.qw", &[("a.qw", source)]).unwrap();
    let index = snap.index();
    for p in ["tax", "tip"] {
        let affected = index.impact("a.fee", Some(p)).unwrap();
        assert_eq!(affected.len(), 2);
        assert_eq!(affected[1].chain, ["a.mixed", "a.fee"]);
    }
}

#[test]
fn partial_index_never_suggests_that_a_change_is_safe() {
    let source = "fn fee() -> int:\n\tlet invalid = {}.get('key') else {}\n\treturn fee()";
    let snap = Snapshot::parse("main.qw", &[("main.qw", source)]).unwrap();
    assert!(!snap.index().complete());
    assert!(snap
        .index()
        .impact("main.fee", None)
        .unwrap_err()
        .starts_with("project.incomplete"));
}

use qwain_core::script::project::TestSession;

fn compare(session: &mut TestSession, current: &Snapshot, expected: (usize, usize, usize)) {
    let report = session.check(current).unwrap();
    let mut totals = (0, 0, 0);
    for row in report {
        let fresh = current.file(&row.path).unwrap().test_typed_all().unwrap();
        assert_eq!(
            row.passed,
            fresh
                .iter()
                .filter(|x| x.passed())
                .map(|x| x.line)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            row.failures.iter().map(|x| x.line).collect::<Vec<_>>(),
            fresh
                .iter()
                .filter(|x| !x.passed())
                .map(|x| x.line)
                .collect::<Vec<_>>()
        );
        assert_eq!(row.executed.len() + row.reused.len(), fresh.len());
        totals.0 += row.executed.len();
        totals.1 += row.reused.len();
        totals.2 += row.failures.len();
    }
    assert_eq!(totals, expected);
}

#[test]
fn sessions_reuse_only_checked_results_and_consumed_defaults() {
    let mut session = TestSession::default();
    let original = cup(RULES);
    compare(&mut session, &original, (7, 0, 0));
    compare(&mut session, &original, (0, 7, 0));
    let changed = cup(&RULES.replace("= 70)", "= 75)"));
    compare(&mut session, &changed, (4, 3, 3));
    compare(&mut session, &changed, (3, 4, 3));
    compare(&mut session, &original, (4, 3, 0));
    compare(&mut session, &cup(&RULES.replace(">=", ">")), (7, 0, 5));
}

#[test]
fn refresh_keeps_unaffected_modules_but_rechecks_names_and_transitive_imports() {
    let old = cup(RULES);
    let next = |main: &str, round: &str, rules: &str| {
        Snapshot::refresh(
            Some(&old),
            "main.qw",
            &[
                ("main.qw", main),
                ("cup/round.qwain", round),
                ("cup/rules.qw", rules),
            ],
        )
    };
    let fresh = next(&format!("{ENTRY}# text"), ROUND, RULES).unwrap();
    assert!(fresh.shares(&old, "cup/rules.qw") && fresh.shares(&old, "cup/round.qwain"));
    assert!(!fresh.shares(&old, "main.qw"));
    let fresh = next(ENTRY, ROUND, &format!("{RULES}# text")).unwrap();
    assert!(!fresh.files().any(|(path, _)| fresh.shares(&old, path)));
    assert!(next(ENTRY, ROUND, "invalid").is_err());
    assert!(Snapshot::refresh(Some(&old), "main.qw", &[("main.qw", ENTRY)]).is_err());
    assert!(Snapshot::refresh(
        Some(&old),
        "main.qw",
        &[("main.qw", ENTRY), ("main.qwain", ENTRY)]
    )
    .is_err());
    assert!(
        next(ENTRY, ROUND, &format!("import cup.round.previous\n{RULES}"))
            .unwrap_err()
            .contains("import.cycle")
    );
}

#[test]
fn setup_assertions_and_changed_examples_invalidate_independently() {
    let text="fn helper() -> int:\n\treturn 1\n\nfn same(x: int) -> int:\n\texamples:\n\t\thelper() => 1\n\t\t1 => helper()\n\t\t2 => 2\n\treturn x\n";
    let build = |s: &str| Snapshot::parse("entry.qw", &[("entry.qw", s)]).unwrap();
    let mut session = TestSession::default();
    compare(&mut session, &build(text), (3, 0, 0));
    compare(
        &mut session,
        &build(&text.replace("return 1", "return 2")),
        (2, 1, 2),
    );
    compare(&mut session, &build(text), (2, 1, 0));
    compare(
        &mut session,
        &build(&text.replace("2 => 2", "2 => 3")),
        (1, 2, 1),
    );
    compare(
        &mut session,
        &build(&format!("{text}\nfn added() -> int:\n\treturn 0\n")),
        (3, 0, 0),
    );
}

#[test]
fn recursive_defaults_are_indexed_and_only_consumers_rerun() {
    let src = "type Row:
\tpoints: int = even(4)
fn even(n: int) -> int:
\tif n == 0:
\t\treturn 1
\treturn odd(n - 1)
fn odd(n: int) -> int:
\tif n == 0:
\t\treturn 0
\treturn even(n - 1)
fn read() -> int:
\texamples:
\t\t() => 1
\treturn Row().points
fn explicit() -> int:
\texamples:
\t\t() => 3
\treturn Row(points: 3).points";
    let build = |text: &str| Snapshot::parse("main.qw", &[("main.qw", text)]).unwrap();
    let original = build(src);
    let index = original.index();
    assert!(index.complete());
    let affected = index.impact("main.odd", None).unwrap();
    assert_eq!(affected.len(), 3);
    assert_eq!(affected[2].chain, ["main.read", "main.even", "main.odd"]);
    let mut session = TestSession::default();
    compare(&mut session, &original, (2, 0, 0));
    compare(&mut session, &original, (0, 2, 0));
    compare(
        &mut session,
        &build(&src.replace("even(n - 1)", "even(n - 1) + 1")),
        (1, 1, 1),
    );
    compare(&mut session, &original, (1, 1, 0));
}

#[test]
fn a_recursive_callee_in_a_skipped_branch_is_rechecked_before_reuse() {
    let src="fn plus(x: int) -> int:\n\treturn x + 1\n\nfn sign(x: int) -> int:\n\texamples:\n\t\t0 => 0\n\tif x > 0:\n\t\treturn plus(x)\n\treturn 0\n";
    let build = |s: &str| Snapshot::parse("entry.qw", &[("entry.qw", s)]).unwrap();
    let mut session = TestSession::default();
    let original = build(src);
    compare(&mut session, &original, (1, 0, 0));
    let recursive = build(&src.replace("x + 1", "plus(x)"));
    let report = session.check(&recursive).unwrap();
    assert_eq!(report[0].checked, ["sign"]);
    assert_eq!(report[0].reused.len(), 1);
    let broken = build(&src.replace(
        "return x + 1",
        "let invalid = {}.get('key') else {}\n\treturn plus(x)",
    ));
    assert!(broken.file("entry.qw").unwrap().test_typed_all().is_err());
    assert!(session.check(&broken).is_err());
    compare(&mut session, &original, (0, 1, 0));
}

#[test]
fn checking_a_changed_leaf_does_not_relower_its_sibling_in_the_same_file() {
    let source="fn plus(x: int) -> int:\n\treturn x + 1\n\nfn sign(x: int) -> int:\n\texamples:\n\t\t0 => 0\n\tif x > 0:\n\t\treturn plus(x)\n\treturn 0\n\nfn other() -> int:\n\texamples:\n\t\t() => 5\n\treturn 5\n";
    let parse = |s: &str| Snapshot::parse("entry.qw", &[("entry.qw", s)]).unwrap();
    let mut session = TestSession::default();
    let before = parse(source);
    assert_eq!(
        session.check(&before).unwrap()[0].checked,
        ["other", "sign"]
    );
    let after = parse(&source.replace("x + 1", "x + 2"));
    let result = session.check(&after).unwrap();
    assert_eq!(result[0].checked, ["sign"]);
    assert_eq!(result[0].reused.len(), 2);
    assert!(session.check(&after).unwrap()[0].checked.is_empty());
}

#[test]
fn a_generic_encoder_tracks_every_bound_method_even_on_skipped_paths() {
    let source = r#"type Box:
    n: int

fn Box.to_json(prefix: str = "v") -> str:
    return "{prefix}{self.n}"

agg encode[T](item: T) -> str:
    examples:
        [Box(2)] => "v2"
        [3] => "3"
    let x = first else return "empty"
    return x.to_json()

fn show(n: int) -> str:
    examples:
        0 => "0"
    if n > 0:
        return encode([Box(n)])
    return encode([n])"#;
    let build = |text: &str| Snapshot::parse("entry.qw", &[("entry.qw", text)]).unwrap();
    let before = build(source);
    let index = before.index();
    assert!(index.complete());
    let affected = index.impact("entry.Box.to_json", Some("prefix")).unwrap();
    assert!(affected
        .iter()
        .any(|a| a.chain == ["entry.show", "entry.encode", "entry.Box.to_json"]));
    let alone = build(source.split("fn show").next().unwrap());
    let index = alone.index();
    assert!(index.complete());
    let affected = index.impact("entry.Box.to_json", Some("prefix")).unwrap();
    assert!(affected
        .iter()
        .any(|a| a.chain == ["entry.encode", "entry.Box.to_json"]));
    let mut session = TestSession::default();
    compare(&mut session, &before, (3, 0, 0));
    compare(&mut session, &before, (0, 3, 0));
    let changed = build(&source.replace(" = \"v\"", " = \"x\""));
    compare(&mut session, &changed, (1, 2, 1));
    let broken = build(&source.replace(
        "return \"{prefix}{self.n}\"",
        "let invalid = {}.get('key') else {}\n    return \"{prefix}{self.n}\"",
    ));
    assert!(session.check(&broken).is_err());
    compare(&mut session, &before, (1, 2, 0));
}
