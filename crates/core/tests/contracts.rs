use qwain_core::script::{compare_contracts, Compatibility::*, Script};

const FACTORY: &str = "type Product:
    Milk
    Juice
    Concentrate
type Order:
    product: Product
    bottles: int in 1..
fn order_a() -> Order where (result.product == Milk, result.bottles == 10):
    return Order(Milk, 10)
fn fill(order: Order) -> int where order.product == Juice:
    return order.bottles
";

#[test]
fn the_conflict_belongs_to_the_connection() {
    Script::parse(FACTORY).unwrap();
    let r = compare_contracts(FACTORY, "order_a", "fill").unwrap();
    assert_eq!(r.status, Impossible);
    assert_eq!(r.rejected.as_deref(), Some("Order(Milk, 10)"));
    assert_eq!((r.producer_line, r.consumer_line), (8, 10));
    for body in [
        "return fill(order_a())",
        "let x = (order_a())\n    let y = x\n    return fill(order: y)",
        "if false:\n        return fill(order_a())\n    return 0",
    ] {
        let source = format!("{FACTORY}fn request() -> int:\n    {body}");
        let e = Script::parse(&source).unwrap_err();
        assert!(e.contains("contract.incompatible order_a (L8)"), "{e}");
        assert!(
            e.contains("result.product == Milk")
                && e.contains("fill (L10) requires order: Order where order.product == Juice")
        );
    }
}

#[test]
fn shadowed_and_reassigned_bindings_do_not_reuse_evidence() {
    for body in [
        "let x = order_a()\n    if true:\n        let x = Order(Juice, 10)\n        return fill(x)\n    return 0",
        "var x = order_a()\n    x = Order(Juice, 10)\n    return fill(x)",
        "let x = order_a()\n    for x in [Order(Juice, 10)]:\n        return fill(x)\n    return 0",
    ] {
        let source = format!("{FACTORY}fn request() -> int:\n    examples:\n        () => 10\n    {body}");
        let s = Script::parse(&source).unwrap();
        assert!(s.test().unwrap()[0].passed());
        assert!(s.test_typed_all().unwrap()[0].passed());
    }
}

#[test]
fn a_conditional_contract_still_checks_the_actual_value() {
    let source = format!("{FACTORY}fn request() -> int:\n    examples:\n        () => 10\n    return fill(order_a())")
        .replace("== Milk", "!= Concentrate");
    let r = compare_contracts(&source, "order_a", "fill").unwrap();
    assert_eq!(r.status, Conditional);
    assert_eq!(r.accepted.as_deref(), Some("Order(Juice, 10)"));
    assert_eq!(r.rejected.as_deref(), Some("Order(Milk, 10)"));
    let s = Script::parse(&source).unwrap();
    for run in [s.test(), s.test_typed_all()] {
        assert!(run.unwrap_err().contains("contract.failed fill"));
    }
    let lies = source.replace("!= Concentrate", "== Juice");
    assert_eq!(
        compare_contracts(&lies, "order_a", "fill").unwrap().status,
        Guaranteed
    );
    let s = Script::parse(&lies).unwrap();
    for run in [s.test(), s.test_typed_all()] {
        assert!(run.unwrap_err().contains("contract.failed order_a"));
    }
}

#[test]
fn implication_excludes_an_origin_without_inventing_the_converse() {
    let draft = "type Product:
    Milk
    Concentrate
type Sender:
    Plant
    Dairy
    Warehouse
type Shipment:
    product: Product
    sender: Sender
fn supply() -> Shipment where (
    result.sender != Plant or result.product == Concentrate,
    result.product == Milk,
):
    ?
fn receive(s: Shipment) -> int where s.sender != Plant:
    ?";
    let status = |s: &str| compare_contracts(s, "supply", "receive").unwrap().status;
    assert_eq!(status(draft), Guaranteed);
    assert_eq!(
        status(&draft.replace("s.sender !=", "s.sender ==")),
        Impossible
    );
    assert_eq!(
        status(&draft.replace("== Milk", "== Concentrate")),
        Conditional
    );
    assert_eq!(
        status(&draft.replace("!= Plant:", "== Dairy:")),
        Conditional
    );
    assert!(Script::parse(draft).is_err());
    assert!(
        compare_contracts(&draft.replace("s.sender", "s.unknown"), "supply", "receive").is_err()
    );
}

#[test]
fn groups_on_both_sides_of_and_are_not_a_tuple_of_conditions() {
    let src = "fn ship() -> int where (result < 3 or result > 7) and (result >= 1 and result < 10):
    return 8
fn take(n: int) -> int where (n in 1..=2 or n in 8..10):
    return n
fn request() -> int:
    examples:
        () => 8
    return take(ship())";
    assert_eq!(
        compare_contracts(src, "ship", "take").unwrap().status,
        Guaranteed
    );
    let s = Script::parse(src).unwrap();
    assert!(s.test().unwrap()[0].passed());
    assert!(s.test_typed_all().unwrap()[0].passed());
    let bad = src.replace("return 8", "return 10");
    let s = Script::parse(&bad).unwrap();
    for run in [s.test(), s.test_typed_all()] {
        assert!(run.unwrap_err().contains("contract.failed ship"));
    }
    Script::parse("fn text() -> str where (result == \")\", result != \"(\",):\n    return \")\"")
        .unwrap();
}

#[test]
fn intervals_include_extremes_without_overflow_or_sampling() {
    for (from, to, expected) in [
        ("int in 1..=10", "int in 11..", Impossible),
        ("int in 1..=10", "int in 10..", Conditional),
        ("int in 1..=10", "int where n in 1..11", Guaranteed),
        (
            "int where result in -3..3",
            "int where n not in -3..=2",
            Impossible,
        ),
        (
            "int where 3 > result >= -3",
            "int where n in -3..3",
            Guaranteed,
        ),
        (
            "int where result != 0",
            "int where n < 0 or n > 0",
            Guaranteed,
        ),
        ("int", "int where n != 912345678901234567", Conditional),
        (
            "int where result == 9223372036854775807",
            "int in 9223372036854775807..",
            Guaranteed,
        ),
        (
            "int where result == -9223372036854775808",
            "int where n > -9223372036854775808",
            Impossible,
        ),
        (
            "int where result in 0..=9223372036854775807",
            "int where n in 0..",
            Guaranteed,
        ),
        ("int where result < 0 and result >= 0", "int", Unknown),
        ("int", "int where n % 2 == 0", Unknown),
        ("int", "int where result == n", Unknown),
        ("bool where not result", "bool where n", Impossible),
    ] {
        let to = to.replacen(" where", ") -> int where", 1);
        let suffix = if to.contains(" where") {
            ""
        } else {
            ") -> int"
        };
        let src = format!("fn make() -> {from}:\nfn take(n: {to}{suffix}:");
        let r = compare_contracts(&src, "make", "take").unwrap();
        assert_eq!(r.status, expected, "{src}");
        assert_eq!(r.reason.is_some(), expected == Unknown);
    }
}

#[test]
fn exhaustive_small_integer_oracle_checks_status_and_both_witnesses() {
    for lo in -4..=4 {
        for hi in -4..=4 {
            let src = format!("type Small = int in -3..=3\nfn make() -> Small where result >= {lo}:\nfn take(n: Small) -> int where not (n > {hi} or n == 0):");
            let r = compare_contracts(&src, "make", "take").unwrap();
            let (yes, no): (Vec<_>, Vec<_>) = (-3..=3)
                .filter(|n| *n >= lo)
                .partition(|n| *n <= hi && *n != 0);
            let expected = match (yes.is_empty(), no.is_empty()) {
                (true, true) => Unknown,
                (false, true) => Guaranteed,
                (true, false) => Impossible,
                _ => Conditional,
            };
            assert_eq!(r.status, expected, "{src}");
            for (witness, values) in [(r.accepted, yes), (r.rejected, no)] {
                assert_eq!(witness.is_none(), values.is_empty());
                if let Some(text) = witness {
                    assert!(values.contains(&text.parse::<i32>().unwrap()));
                }
            }
        }
    }
}

#[test]
fn proof_limits_and_unsupported_terms_cannot_become_success() {
    let fields = (0..13)
        .map(|i| format!("    f{i}: bool\n"))
        .collect::<String>();
    let checks = (0..13)
        .map(|i| format!("x.f{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let src = format!(
        "type Bits:\n{fields}fn make() -> Bits:\nfn take(x: Bits) -> int where ({checks}):"
    );
    let r = compare_contracts(&src, "make", "take").unwrap();
    assert_eq!(r.status, Unknown);
    assert_eq!(r.reason, Some("contract analysis limit"));
    assert!(r.accepted.is_none() && r.rejected.is_none());
    for src in [
        FACTORY.replace("order_a()", "order_a(Milk: Product)"),
        FACTORY
            .replace("Milk\n", "Milk(n: int)\n")
            .replace("== Milk,", "== Milk(1),"),
        FACTORY.replace("result.bottles == 10", "result.bottles == helper()")
            + "fn helper() -> int:\n    ?",
    ] {
        assert_eq!(
            compare_contracts(&src, "order_a", "fill").unwrap().status,
            Unknown
        );
    }
}
