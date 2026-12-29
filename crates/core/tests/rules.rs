use qwain_core::script::{compare_contracts, Compatibility::*, Script, Value};

const SHOP: &str = include_str!("../../../examples/shop/supply.qw");

fn rejects(source: &str, name: &str, reason: &str) {
    let script = Script::parse(source).unwrap();
    for call in [Script::call, Script::call_typed] {
        let err = call(&script, name, vec![]).unwrap_err();
        assert!(err.contains(reason), "{name}: {err}");
    }
}

#[test]
fn the_same_orders_reach_both_engines_and_the_solver() {
    let script = Script::parse(SHOP).unwrap();
    for results in [script.test(), script.test_typed_all()] {
        let cases = results.unwrap();
        assert_eq!(cases.len(), 10);
        assert!(cases.iter().all(|c| c.passed()));
    }
    for (from, to, status) in [
        ("chilled", "fill_juice", Conditional),
        ("ambient", "fill_juice", Guaranteed),
        ("ambient", "fill_milk", Impossible),
        ("ambient", "from_warehouse", Guaranteed),
    ] {
        let r = compare_contracts(SHOP, from, to).unwrap();
        assert_eq!(r.status, status);
        if from == "ambient" {
            assert_eq!(
                r.accepted.or(r.rejected).unwrap(),
                "Order(Juice, 10, 20, Warehouse)"
            );
        }
    }
    let open = SHOP.replace(
        "result.product == Milk or result.product == Juice,",
        "true,",
    );
    assert_eq!(
        compare_contracts(&open, "ambient", "fill_juice")
            .unwrap()
            .status,
        Conditional
    );
    let loose = SHOP.replace("sender == Dairy => product == Milk", "true");
    assert_eq!(
        compare_contracts(&loose, "ambient", "from_warehouse")
            .unwrap()
            .status,
        Conditional
    );
}

const RULE: &str = "type Batch:
    temperature: int
    milk: bool
rules Safe for Batch:
    milk => temperature in 2..=6
    not milk => temperature >= 4
type Ready = Batch in Safe
";

#[test]
fn all_spellings_preserve_boundaries_and_negative_membership() {
    for check in ["Safe(b)", "b in Safe", "not (b not in Safe)"] {
        let source = format!("{RULE}fn fits(b: Batch) -> bool:\n    return {check}");
        let script = Script::parse(&source).unwrap();
        for milk in [true, false] {
            for n in [i64::MIN, 1, 2, 3, 4, 6, 7, i64::MAX] {
                let b = Value::Record(
                    "Batch".into(),
                    vec![
                        ("temperature".into(), Value::Int(n)),
                        ("milk".into(), Value::Bool(milk)),
                    ],
                );
                let expected = Value::Bool(if milk { (2..=6).contains(&n) } else { n >= 4 });
                for call in [Script::call, Script::call_typed] {
                    assert_eq!(call(&script, "fits", vec![b.clone()]).unwrap(), expected);
                }
            }
        }
    }
}

#[test]
fn a_bad_input_never_reaches_the_body() {
    for (ty, clause, reason) in [
        ("Ready", "", "rule.failed Safe (L5)"),
        ("Batch in Safe", "", "rule.failed Safe (L5)"),
        ("Batch", " where Safe(b)", "contract.failed take"),
        (
            "Batch",
            " where (b in Safe, result > 0)",
            "contract.failed take",
        ),
        ("Batch", " where b not in Safe", "division"),
    ] {
        let source = format!(
            "{RULE}fn take(b: {ty}) -> int{clause}:
    return 1 // (b.temperature - 20)
fn bad() -> int:
    return take(Batch(20, true))"
        );
        rejects(&source, "bad", reason);
    }
}

#[test]
fn no_stale_proof_after_construction_or_mutation() {
    let source = format!(
        "{RULE}fn stale() -> int:
    var b: Ready = Batch(4, true)
    b.temperature = 20
    return b.temperature
fn Batch.warm!() -> int:
    return 0
        temperature: 20
fn method() -> int:
    var b: Batch in Safe = Batch(4, true)
    return b.warm!()
fn bad_local() -> int:
    let b: Batch in Safe = Batch(20, true)
    return b.temperature
fn bad_return() -> Ready:
    return Batch(20, true)
fn bad_result() -> Batch where Safe(result):
    return Batch(20, true)
fn nested() -> Result[Ready, str]:
    return Ok(Batch(20, true))"
    );
    for name in ["stale", "method", "bad_local", "bad_return"] {
        rejects(&source, name, "rule.failed Safe (L5)");
    }
    rejects(&source, "bad_result", "contract.failed bad_result");
    rejects(&source, "nested", "type.expected Result");
}

#[test]
fn aliases_and_predicates_refine_both_sides_of_a_connection() {
    let source = format!(
        "{RULE}fn raw() -> Batch where (result.milk, result.temperature == 7):
    return Batch(7, true)
fn ready() -> Ready:
    return Batch(6, true)
fn yes(b: Batch in Safe) -> int:
    return 1
fn alias(b: Ready) -> int:
    return 1
fn guard(b: Batch) -> int where Safe(b):
    return 1
fn no(b: Batch) -> int where b not in Safe:
    return 0
fn partial() -> Batch where result in Safe:
    ?
"
    );
    for to in ["yes", "alias", "guard"] {
        assert_eq!(
            compare_contracts(&source, "raw", to).unwrap().status,
            Impossible
        );
        assert_eq!(
            compare_contracts(&source, "partial", to).unwrap().status,
            Guaranteed
        );
        let code = source.replace("    ?", &format!("    return Batch({to}(raw()), true)"));
        assert!(Script::parse(&code)
            .unwrap_err()
            .contains("contract.incompatible"));
    }
    assert_eq!(
        compare_contracts(&source, "ready", "no").unwrap().status,
        Impossible
    );
    assert_eq!(
        compare_contracts(&source, "raw", "no").unwrap().status,
        Guaranteed
    );
}

#[test]
fn changing_only_a_rule_invalidates_saved_example_results() {
    use qwain_core::script::project::{Snapshot, TestSession};
    let source = format!(
        "{RULE}fn fits(b: Batch) -> bool:
    examples:
        Batch(6, true) => true
    return b in Safe"
    );
    let snapshot = |s: &str| Snapshot::parse("entry.qw", &[("entry.qw", s)]).unwrap();
    let mut session = TestSession::default();
    let original = snapshot(&source);
    assert_eq!(session.check(&original).unwrap()[0].passed.len(), 1);
    assert_eq!(session.check(&original).unwrap()[0].reused.len(), 1);
    let changed = snapshot(&source.replace("2..=6", "2..6"));
    let report = session.check(&changed).unwrap();
    assert!(report[0].reused.is_empty());
    assert_eq!(report[0].failures.len(), 1);
}

#[test]
fn proof_exhaustion_and_empty_outputs_never_prove_a_guarantee() {
    let many = "type Bits:\n".to_owned()
        + &(0..13)
            .map(|i| format!("    b{i}: bool\n"))
            .collect::<String>()
        + "rules Wide for Bits:\n"
        + &(0..13)
            .map(|i| format!("    b{i} or not b{i}\n"))
            .collect::<String>()
        + "fn output() -> Bits in Wide:\n    ?\nfn input(x: Bits) -> int:\n    ?";
    let report = compare_contracts(&many, "output", "input").unwrap();
    assert_eq!(report.status, Unknown);
    assert_eq!(report.reason, Some("contract analysis limit"));
    let empty = format!(
        "{RULE}fn output() -> Ready where (result.milk, result.temperature == 7):
    ?
fn input(b: Ready) -> int:
    ?"
    );
    let report = compare_contracts(&empty, "output", "input").unwrap();
    assert_eq!(report.status, Unknown);
    assert_eq!(report.reason, Some("empty producer domain"));
}

#[test]
fn a_rule_can_only_read_fields_of_its_declared_record() {
    for (extra, code) in [
        ("rules Bad for Batch:\n    typo == 2", "rule.unsupported"),
        (
            "rules Bad for Batch:\n    milk => Safe(milk)",
            "rule.unsupported",
        ),
        (
            "rules Bad for Batch:\n    milk => temperature in 1..temperature",
            "rule.unsupported",
        ),
        ("rules Bad for Ghost:\n    true", "rule.record"),
        ("rules Safe for Batch:\n    true", "name.duplicate_rules"),
        (
            "fn Safe(x: Batch) -> bool:\n    return true",
            "name.duplicate_rules",
        ),
        ("type Bad = Batch in Missing", "rule.unknown"),
        (
            "type Other:\n    milk: bool\ntype Bad = Other in Safe",
            "rule.target",
        ),
        ("fn f() -> bool:\n    return 2 not in Safe", "type.expected"),
    ] {
        let err = Script::parse(&format!("{RULE}{extra}")).unwrap_err();
        assert!(err.contains(code), "{extra}: {err}");
    }
}
