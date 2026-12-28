use qwain_core::script::{Finding, Script, Value};

#[test]
fn passing_examples_can_still_hide_a_broken_rule() {
    let source = include_str!("../../../examples/shop/properties.qw");
    let script = Script::parse(source).unwrap();
    assert!(script.test_typed_all().unwrap().iter().all(|e| e.passed()));
    let report = script.audit().unwrap();
    assert_eq!(report.status(), "counterexample");
    let vote = report.functions.iter().find(|f| f.name == "vote").unwrap();
    assert_eq!(vote.property_line, Some(4));
    let Some(Finding::Property { first, second, .. }) = &vote.finding else {
        panic!("{vote:?}")
    };
    assert_eq!(first.args, [Value::Int(7), Value::Int(3)]);
    assert_eq!(second.args, [Value::Int(3), Value::Int(7)]);
    assert_ne!(first.actual, second.actual);
    for observed in [first, second] {
        assert_eq!(
            script.call("vote", observed.args.clone()).unwrap(),
            observed.actual
        );
        assert_eq!(
            script.call_typed("vote", observed.args.clone()).unwrap(),
            observed.actual
        );
    }
    let fee = report.functions.iter().find(|f| f.name == "fee").unwrap();
    assert!(fee.finding.is_none() && !fee.exhaustive);
}

#[test]
fn finite_products_include_every_flag_and_both_endpoints() {
    let src = "fn rate(n: int in -2..=2, fast: bool) -> int where result <= 12:
    examples where nondecreasing(n):
        (0, false) => 0
    return if fast: n + 10 else: n";
    let report = Script::parse(src).unwrap().audit().unwrap();
    let rate = &report.functions[0];
    assert_eq!(report.status(), "no_counterexample");
    assert!(rate.exhaustive);
    assert_eq!(rate.probes, 10);
    let broken = Script::parse(&src.replace("<= 12", "< 12"))
        .unwrap()
        .audit()
        .unwrap();
    assert!(
        matches!(&broken.functions[0].finding, Some(Finding::Contract {args, ..})
        if args == &[Value::Int(2), Value::Bool(true)])
    );
}

#[test]
fn two_unwritten_inputs_can_contradict_each_other() {
    let src = "fn rate(n: int, fast: bool) -> int:
    examples where nondecreasing(n):
        (0, false) => 0
    if fast and n == 37:
        return 0
    return n";
    let report = Script::parse(src).unwrap().audit().unwrap();
    let Some(Finding::Property { first, second, .. }) = &report.functions[0].finding else {
        panic!("{report:?}")
    };
    assert_eq!(first.args[1], Value::Bool(true));
    assert_eq!(second.args[1], Value::Bool(true));
    assert!(first.args[0] == Value::Int(37) || second.args[0] == Value::Int(37));
}

#[test]
fn incomplete_search_never_erases_other_findings_or_reports_success() {
    let source = "fn bad(n: int) -> int:
    examples where nondecreasing(n):
        1 => 4
    return n
fn zero(n: int) -> int where result >= 0:
    return 1 // n
fn unsupported(s: str) -> int where result >= 0:
    return 0";
    let report = Script::parse(source).unwrap().audit().unwrap();
    assert_eq!(report.status(), "incomplete");
    let finding = |name| {
        report
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .finding
            .as_ref()
            .unwrap()
    };
    assert!(matches!(finding("bad"), Finding::Example { line: 3, .. }));
    assert!(
        matches!(finding("zero"), Finding::Incomplete{args:Some(args),error}
        if args==&[Value::Int(0)] && error.ends_with("runtime.division_by_zero"))
    );
    assert!(
        matches!(finding("unsupported"), Finding::Incomplete{args:None,error}
        if error=="audit.unsupported_signature")
    );
}

#[test]
fn probe_limits_are_shared_and_checked_before_claiming_full_coverage() {
    let src = |n| {
        (0..n)
            .map(|i| format!("fn f{i}(n: int in 0..256) -> int where result >= 0:\n    return n\n"))
            .collect::<String>()
    };
    let report = Script::parse(&src(17)).unwrap().audit().unwrap();
    assert_eq!(report.status(), "incomplete");
    assert_eq!(
        report.functions.iter().map(|f| f.probes).sum::<usize>(),
        4096
    );
    assert_eq!(report.functions.iter().filter(|f| f.exhaustive).count(), 16);
    assert!(
        matches!(&report.functions.last().unwrap().finding, Some(Finding::Incomplete{error,..}) if error=="audit.call_limit")
    );
    assert_eq!(
        Script::parse(&src(65)).unwrap().audit().unwrap_err(),
        "audit.function_limit"
    );
}

#[test]
fn flat_records_are_counted_by_coordinate_and_swapped_as_whole_values() {
    let source = "type Score = int in 1..=4
type Entry:
    score: Score
    ready: bool
fn ok(a: Entry, b: Entry, grant: bool) -> bool:
    examples where symmetric(a, b):
        (Entry(3, true), Entry(1, false), false) => false
    return grant and a.ready and b.ready";
    let s = Script::parse(source).unwrap();
    let audit = s.audit().unwrap();
    assert_eq!(audit.status(), "no_counterexample");
    assert_eq!(audit.functions[0].probes, 8 * 8 * 2);
    assert!(audit.functions[0].exhaustive);
    assert!(s.ask_counterexample("ok").is_err());
    let broken = Script::parse(&source.replace(" and b.ready", "")).unwrap();
    let report = broken.audit().unwrap();
    let Some(Finding::Property { first, second, .. }) = &report.functions[0].finding else {
        panic!("{report:?}")
    };
    assert_eq!(first.args[0], second.args[1]);
    assert_eq!(first.args[1], second.args[0]);
    assert_eq!(first.args[2], second.args[2]);
    assert_ne!(first.actual, second.actual);
}

#[test]
fn sampled_record_checks_keep_flags_and_look_at_field_boundaries() {
    let src = "type Item:
    total: int
    enabled: bool
fn fee(item: Item) -> int where result >= 0:
    if item.enabled and item.total == 573:
        return -1
    return 0";
    let report = Script::parse(src).unwrap().audit().unwrap();
    assert!(!report.functions[0].exhaustive);
    assert!(
        matches!(&report.functions[0].finding,Some(Finding::Contract{args,..})
        if args == &[Value::Record("Item".into(),vec![("total".into(),Value::Int(573)),("enabled".into(),Value::Bool(true))])])
    );
}

#[test]
fn unsupported_shapes_and_nonliteral_record_examples_do_not_execute() {
    let fields = (0..33)
        .map(|i| format!("    n{i}: bool\n"))
        .collect::<String>();
    for ty in [
        format!("type Item:\n{fields}"),
        "type Item:\n    data: List[int]\n".to_string(),
    ] {
        let s = Script::parse(&format!(
            "{ty}fn f(value: Item) -> int where result >= 0:\n    return 0"
        ))
        .unwrap();
        assert_eq!(s.audit().unwrap().status(), "incomplete");
    }
    let source = include_str!("../../../examples/shop/pair.qw");
    let bad = source.replace("Player(7, true)", "Player(7 // 0, true)");
    assert!(Script::parse(&bad)
        .unwrap_err()
        .contains("example.property_literal"));
    let bad = source.replace("Player(7, true)", "Player(12, true)");
    assert!(Script::parse(&bad).is_err());
}
