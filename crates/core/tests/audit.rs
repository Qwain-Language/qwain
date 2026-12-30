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

const QUEUE: &str = include_str!("../../../examples/shop/queue.qw");

#[test]
fn the_same_wrong_result_survives_two_good_answers_but_fails_an_independent_rule() {
    let a = Script::parse(QUEUE).unwrap();
    let b = Script::parse(&QUEUE.replace("x <= 7", "x < 7")).unwrap();
    for s in [&a, &b] {
        assert!(s.test_typed_all().unwrap().iter().all(|row| row.passed()));
        let report = s.audit().unwrap();
        let Some(Finding::Contract {
            args,
            rejected: Some(r),
            ..
        }) = &report.functions[0].finding
        else {
            panic!("{report:?}");
        };
        assert_eq!(args, &[Value::Int(1), Value::Int(3), Value::Int(2)]);
        assert_eq!(r.clause, 1);
        assert_eq!(r.actual, 9.into());
        assert_eq!(r.expected, Some(10.into()));
        for result in [
            s.call("batch_seconds", args.clone()),
            s.call_typed("batch_seconds", args.clone()),
        ] {
            assert!(result
                .unwrap_err()
                .contains("contract.failed batch_seconds"));
        }
    }
    let report = a.audit_shared(&b, "batch_seconds").unwrap();
    assert!(report.shared && !report.exhaustive && report.probes <= 256);
    assert_eq!(report.left, report.right);
    assert_eq!(report.status(), "shared_failure");
    let fixed = Script::parse(
        &QUEUE
            .replace("jobs % nodes", "(peak * nodes - jobs)")
            .replace("x <= 7", "x < 7"),
    )
    .unwrap();
    let one = a.audit_shared(&fixed, "batch_seconds").unwrap();
    assert_eq!(one.status(), "contract_failure");
    assert!(one.left.is_some() && one.right.is_none());
    let both = fixed.audit_shared(&fixed, "batch_seconds").unwrap();
    assert_eq!(both.status(), "no_counterexample");
    assert!(!both.exhaustive && both.probes <= 256);
}

#[test]
fn same_failure_means_same_arguments_value_and_clause() {
    let run = |body: &str| {
        Script::parse(&format!(
            "fn f(x: int in 0..=2) -> int where (result >= 0, result <= 2):\n\treturn {body}"
        ))
        .unwrap()
    };
    let bad = run("-1");
    for other in [run("-2"), run("3")] {
        let r = bad.audit_shared(&other, "f").unwrap();
        assert_eq!(r.status(), "contract_failure");
        assert!(r.exhaustive && !r.shared && r.probes == 3);
        assert!(r.left.unwrap().rejected.expected.is_none());
    }
    let first = run("if x == 0: -1 else: 0");
    let last = run("if x == 2: -1 else: 0");
    assert!(!first.audit_shared(&last, "f").unwrap().shared);
    let later = run("if x == 0: 3 else: -1");
    let r = bad.audit_shared(&later, "f").unwrap();
    assert!(r.shared);
    assert_eq!(r.left.unwrap().args, [Value::Int(1)]);
    let ok = run("x");
    let r = ok.audit_shared(&ok, "f").unwrap();
    assert!(r.exhaustive && r.probes == 3 && r.status() == "no_counterexample");
}

#[test]
fn different_rules_missing_rules_and_mismatched_domains_have_no_verdict() {
    let s = |sig: &str| Script::parse(&format!("fn f(x: {sig}:\n\treturn x")).unwrap();
    let a = s("int in 1..=4) -> int where result == x");
    for (sig, error) in [
        (
            "int in 0..=4) -> int where result == x",
            "audit.signature_mismatch",
        ),
        (
            "int in 1..=4) -> int where result >= x",
            "audit.contract_mismatch",
        ),
        ("int in 1..=4) -> int", "audit.no_contract"),
    ] {
        assert_eq!(a.audit_shared(&s(sig), "f").unwrap_err(), error);
    }
    let flag = Script::parse("fn f(x: bool) -> bool where x == result:\n\treturn not x").unwrap();
    let r = flag.audit_shared(&flag, "f").unwrap();
    assert!(r.shared);
    let witness = r.left.unwrap();
    assert_eq!(witness.rejected.expected, Some(false.into()));
    assert_eq!(witness.rejected.actual, true.into());
}

#[test]
fn a_trap_an_inner_failure_and_a_false_input_only_guard_do_not_prove_a_common_wrong_value() {
    for source in [
        "fn f(n: int in 0..=2) -> int where result >= 0:\n\treturn 1 // n",
        "fn inner(n:int) -> int where result > 0:\n\treturn n\nfn f(n:int in 0..=2) -> int where result == n:\n\treturn inner(n)",
    ] {
        let s=Script::parse(source).unwrap();
        assert!(s.audit_shared(&s,"f").unwrap_err().starts_with("audit.incomplete"));
    }
    for clause in [
        "x > 0",
        "result == x or result == 3",
        "result == result + 1",
    ] {
        let s = Script::parse(&format!(
            "fn f(x: int in 0..=2) -> int where {clause}:\n\treturn 4"
        ))
        .unwrap();
        let r = s.audit_shared(&s, "f").unwrap();
        assert_eq!(r.status(), "contract_failure");
        assert_eq!(r.left.unwrap().rejected.expected, None);
    }
}

#[test]
fn boundaries_from_either_body_are_checked_even_when_examples_are_unusable() {
    let input =
        "fn f(x: int) -> int where result == x:\n\texamples:\n\t\t(1 // 0) => 0\n\treturn x";
    let ok = Script::parse(input).unwrap();
    let bad = Script::parse(&input.replace("return x", "return if x == 579: 0 else: x")).unwrap();
    let right = ok.audit_shared(&bad, "f").unwrap();
    let left = bad.audit_shared(&ok, "f").unwrap();
    assert_eq!(right.right, left.left);
    assert_eq!(right.right.unwrap().args, [Value::Int(579)]);
    assert!(right.left.is_none() && left.right.is_none());
}

#[test]
fn an_unchanged_closed_predicate_can_confirm_a_shared_failure() {
    let src="fn valid(x: int, elapsed: int) -> bool:\n\treturn elapsed >= x\nfn time(x: int in 1..=1) -> int where valid(x, result):\n\treturn 0";
    let a = Script::parse(src).unwrap();
    let r = a.audit_shared(&a, "time").unwrap();
    assert!(r.shared && r.exhaustive && r.probes == 1);
    assert_eq!(r.left.unwrap().rejected.expected, None);
    let revised = Script::parse(&src.replace("elapsed >= x", "elapsed > x")).unwrap();
    let r = a.audit_shared(&revised, "time").unwrap();
    assert!(!r.shared && r.left.is_some() && r.right.is_some());
    let callee = format!(
        "fn other(x: int) -> int:\n\treturn x\n{}",
        src.replace("elapsed >= x", "elapsed >= x and other(x) > 0")
    );
    let b = Script::parse(&callee).unwrap();
    assert!(!b.audit_shared(&b, "time").unwrap().shared);
    let second = Script::parse(
        &QUEUE
            .replace("jobs: int in 1..=26", "jobs: int in 4..=4")
            .replace("nodes: int in 1..=5", "nodes: int in 3..=3")
            .replace("seconds: int in 2..=6", "seconds: int in 3..=3")
            .replace(
                "\texamples:\n\t\t(9, 2, 4) => 27\n\t\t(12, 3, 5) => 26\n\t\t(24, 3, 2) => 27\n",
                "",
            ),
    )
    .unwrap();
    let r = second.audit_shared(&second, "batch_seconds").unwrap();
    assert!(r.shared && r.exhaustive);
    assert_eq!(r.left.unwrap().rejected.clause, 2);
}

#[test]
fn keep_a_matching_observation_without_hiding_earlier_rejections() {
    let parse = |body: &str, bound: &str| {
        Script::parse(&format!(
        "fn valid(y:int) -> bool:\n\treturn y {bound}\nfn f(x:int in 0..=2) -> int where valid(result):\n\treturn {body}"
    )).unwrap()
    };
    let a = parse("if x == 0: -2 else: -1", ">= 0");
    let b = parse("if x == 0: 1 else: -1", "> 0");
    let r = a.audit_shared(&b, "f").unwrap();
    assert_eq!(r.status(), "contract_failure");
    assert_eq!(r.left.unwrap().args, [Value::Int(0)]);
    let w = r.matching_rejection.unwrap();
    assert_eq!(w.args, [Value::Int(1)]);
    assert_eq!(w.rejected.actual, (-1).into());
    let c = parse("if x == 0: -3 else: 0", ">= 0");
    assert!(a
        .audit_shared(&c, "f")
        .unwrap()
        .matching_rejection
        .is_none());
}

#[test]
fn projected_results_require_an_unchanged_closed_predicate() {
    let f = |e: &str, condition: &str| {
        Script::parse(&format!(
        "fn valid(part:int) -> bool:\n\treturn part {condition}\nfn f(n:int in 1..=4) -> int where valid({e}):\n\treturn 123"
    )).unwrap()
    };
    let projected = f("result // 10 % 10", "> 2");
    let other = f("result // 10 % 10", "> 3");
    let r = projected.audit_shared(&projected, "f").unwrap();
    assert!(r.shared && r.matching_rejection.is_none());
    assert_eq!(r.left.unwrap().rejected.actual, 123.into());
    let r = projected.audit_shared(&other, "f").unwrap();
    assert!(!r.shared && r.matching_rejection.is_some());
    for expr in ["result % n", "result - result", "n"] {
        let s = f(expr, "> 9");
        let verdict = s.audit_shared(&s, "f").unwrap();
        assert!(!verdict.shared && verdict.matching_rejection.is_some());
    }
}

#[test]
fn later_strict_evidence_wins_over_a_coincident_rejection() {
    let s = Script::parse("fn f(n:int in 0..=2) -> int where (n > 0, result == n):\n\treturn 9")
        .unwrap();
    let r = s.audit_shared(&s, "f").unwrap();
    assert!(r.shared && r.matching_rejection.is_none());
    assert_eq!(r.left.unwrap().args, [Value::Int(1)]);
}

#[test]
fn a_mixed_sample_escapes_axis_sweeps_and_stays_bounded() {
    let src="fn f(x: int in 0..=17, y: int in 0..=18, z: int in 0..=6) -> int where result == 0:\n\treturn if x * y * z % 37 == 23: 1 else: 0";
    let s = Script::parse(src).unwrap();
    let r = s.audit_shared(&s, "f").unwrap();
    assert!(r.shared && !r.exhaustive && r.probes <= 256);
    let repeat = s.audit_shared(&s, "f").unwrap();
    assert_eq!(r.left, repeat.left);
    let fixed = Script::parse(&src.replace("1 else", "0 else")).unwrap();
    let good = fixed.audit_shared(&fixed, "f").unwrap();
    assert!(good.probes > 128 && good.probes <= 256 && !good.exhaustive && good.left.is_none());
}

#[test]
fn a_hypothesis_uses_written_answers_even_if_the_body_traps() {
    let text = include_str!("../../../examples/tabs.qw");
    let s = Script::parse(&text.replace("return 0", "return 1 // 0")).unwrap();
    let r = s.suggest_contracts("restore", None).unwrap();
    assert_eq!(
        r.rules,
        [
            "not private_session or result == 0",
            "result <= saved",
            "result <= slots",
            "result >= 0"
        ]
    );
    for rule in &r.rules {
        let revised = s.preview_contract("restore", rule).unwrap();
        assert_eq!(
            revised.replace(&format!(" where {rule}"), ""),
            text.replace("return 0", "return 1 // 0")
        );
    }
    let item = s.probe_contract("restore", &r.rules[0]).unwrap();
    assert!(matches!(item.finding, Some(Finding::Incomplete { .. })));
    for bad in [
        "saved > 0",
        "result == 3",
        "result == 0, true",
        "result >= 0 # comment",
        "result == 0\n\treturn 7",
        "restore(saved, slots, true) == result",
        "result + 1",
        "result // 0 == 1",
    ] {
        assert!(s.suggest_contracts("restore", Some(bad)).is_err(), "{bad}");
    }
    let ok = "private_session or (result <= slots and result <= saved)";
    assert!(s.suggest_contracts("restore", Some(ok)).is_ok());
}

#[test]
fn suggestions_need_distinct_literal_inputs_and_respect_the_declared_domain() {
    let f = |params: &str, rows: &str| {
        Script::parse(&format!(
            "fn f({params}) -> int:\n\texamples:\n{rows}\n\treturn 0"
        ))
        .unwrap()
    };
    let one = f("n:int", "\t\t1 => 3\n\t\t1 => 3\n\t\t2 => 5");
    let r = one.suggest_contracts("f", None).unwrap();
    assert!(r.rules.is_empty() && r.examples == 2);
    let expr = f("n:int", "\t\t(1 // 0) => 4");
    assert!(expr
        .suggest_contracts("f", None)
        .unwrap_err()
        .contains("example.property_literal"));
    let prices = "\t\t2 => 6\n\t\t7 => 18\n\t\t11 => 24";
    let s = f("n:int in 0..=32", prices);
    assert_eq!(
        s.suggest_contracts("f", None).unwrap().rules,
        ["result <= 3 * n"]
    );
    assert!(f("n:int", prices)
        .suggest_contracts("f", None)
        .unwrap()
        .rules
        .is_empty());
    assert!(s
        .suggest_contracts("f", Some("result <= 3 * n - n // 3"))
        .is_ok());
    let broken = f("n:int", "\t\t2 => 6\n\t\t2 => 5");
    assert!(broken
        .suggest_contracts("f", None)
        .unwrap_err()
        .contains("suggest.conflict"));
}
