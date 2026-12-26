use qwain_core::script::{
    Script,
    Value::{self, *},
};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");
const STOCK: &str = include_str!("../../../examples/warehouse.qw");

fn same(source: &str, name: &str, args: Vec<Value>, expected: Value) {
    let script = Script::parse(source).unwrap();
    assert_eq!(script.call(name, args.clone()).unwrap(), expected);
    assert_eq!(script.call_typed(name, args).unwrap(), expected);
}

#[test]
fn every_embedded_example_uses_both_engines() {
    for (source, count) in [
        (CUP, 28),
        (STOCK, 9),
        (include_str!("../../../examples/records.qw"), 3),
        (include_str!("../../../examples/quasimodo/repairs.qw"), 26),
    ] {
        let p = Script::parse(source).unwrap();
        let examples = p.test_typed_all().unwrap();
        assert_eq!(examples.len(), count);
        assert!(examples.iter().all(|e| e.passed()));
        assert!(examples.windows(2).all(|pair| pair[0].line < pair[1].line));
    }
    let unsupported = Script::parse(
        "fn increment(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\treturn x + 1 -> int",
    )
    .unwrap();
    assert!(unsupported.test().unwrap()[0].passed());
    assert!(unsupported
        .test_typed_all()
        .unwrap_err()
        .contains("typed.expression"));
}

#[test]
fn the_cup_checks_error_payloads_after_list_destructuring() {
    for (line, error, args) in [
        ("", "BadLayout", vec![]),
        ("спор|Риф", "BadLayout", vec![]),
        (
            "спор|Риф|2|1,2,3|0,-1,50",
            "BadScore",
            vec![Str("-1".into())],
        ),
        ("лист|A|1,2,3|1,2|4,5,6", "WrongJudges", vec![]),
        (
            "спор|Риф|999999999999999999999|0,1,2",
            "BadStart",
            vec![Str("999999999999999999999".into())],
        ),
    ] {
        same(
            CUP,
            "parse_entry",
            vec![Str(line.into())],
            Variant("Err".into(), vec![Variant(error.into(), args)]),
        );
    }
}

#[test]
fn a_dictionary_keeps_first_key_order_and_last_value() {
    let row = |team: &str| {
        Record(
            "Standing".into(),
            vec![
                ("team".into(), Str(team.into())),
                ("total".into(), Int(120)),
                ("peak".into(), Int(65)),
            ],
        )
    };
    same(
        CUP,
        "positions",
        vec![List(vec![row("B"), row("A"), row("B")])],
        Dict(vec![("B".into(), Int(3)), ("A".into(), Int(2))]),
    );
    same(CUP, "positions", vec![List(vec![])], Dict(vec![]));
}

#[test]
fn optional_lookup_is_lazy_and_dictionary_writes_are_checked() {
    let src = "fn find(key: str) -> int:
\tvar table: Dict[str, int] = {}
\ttable['A'] = 1
\ttable['A'] = 9
\tlet v = table.get(key) else 7
\treturn v";
    same(src, "find", vec![Str("A".into())], Int(9));
    same(src, "find", vec![Str("Z".into())], Int(7));
    same(
        &src.replace("else 7", "else 1 // 0"),
        "find",
        vec![Str("A".into())],
        Int(9),
    );
    let src = src.replace("int]", "int in 0..5]");
    let s = Script::parse(&src).unwrap();
    for answer in [
        s.call("find", vec![Str("A".into())]),
        s.call_typed("find", vec![Str("A".into())]),
    ] {
        assert!(answer.unwrap_err().contains("type.expected Dict"));
    }
}

fn stock() -> Value {
    Record(
        "Stock".into(),
        vec![("free".into(), Int(10)), ("held".into(), Int(2))],
    )
}

#[test]
fn method_commits_only_after_success_and_valid_contracts() {
    let script = Script::parse(STOCK).unwrap();
    let plan = script.typed("Stock.reserve!").unwrap();
    let mut x = stock();
    assert!(plan
        .call(vec![Int(1)])
        .unwrap_err()
        .contains("call.receiver"));
    assert_eq!(
        plan.call_method(&mut x, vec![Int(11)]).unwrap(),
        Variant(
            "Err".into(),
            vec![Variant("InsufficientStock".into(), vec![])]
        )
    );
    assert_eq!(x, stock());
    assert_eq!(
        plan.call_method(&mut x, vec![Int(10)]).unwrap(),
        Variant("Ok".into(), vec![Int(12)])
    );
    assert_eq!(
        x,
        Record(
            "Stock".into(),
            vec![("free".into(), Int(0)), ("held".into(), Int(12))]
        )
    );

    for (rhs, diagnostic) in [
        ("self.free", "contract.failed"),
        ("-1", "type.expected Stock"),
        ("1 // 0", "zero"),
    ] {
        let source = STOCK.replace("free: self.free - amount", &format!("free: {rhs}"));
        let script = Script::parse(&source).unwrap();
        let mut x = stock();
        let e = script
            .typed("Stock.reserve!")
            .unwrap()
            .call_method(&mut x, vec![Int(2)])
            .unwrap_err();
        assert!(e.contains(diagnostic), "{e}");
        assert_eq!(x, stock());
    }
}

#[test]
fn an_indirect_err_cannot_commit_a_patch() {
    let source = STOCK.replace("return Ok(reserved)", "return refuse()")
        + "\nfn refuse() -> Result[int, Failure]:\n\treturn Err(InvalidAmount)\n";
    let script = Script::parse(&source).unwrap();
    let mut x = stock();
    let e = script
        .typed("Stock.reserve!")
        .unwrap()
        .call_method(&mut x, vec![Int(2)])
        .unwrap_err();
    assert!(e.contains("edit.invalid_return"), "{e}");
    assert_eq!(x, stock());
    assert!(script.test().unwrap_err().contains("edit.invalid_return"));
}

const EACH: &str = "fn convert(n: int) -> Result[int, int]:
\tif n < 0:
\t\treturn Err(n)
\treturn Ok(10 // n)

fn guarded(ns: List[int]) -> Result[List[int], int]:
\tlet items = each convert in ns else return
\treturn Ok(items)

fn plain(ns: List[int]) -> List[Result[int, int]]:
\treturn each convert in ns";

#[test]
fn each_stops_at_the_first_err_only_with_propagation() {
    let err = Variant("Err".into(), vec![Int(-4)]);
    same(
        EACH,
        "guarded",
        vec![List(vec![Int(1), Int(-4), Int(0)])],
        err.clone(),
    );
    same(
        EACH,
        "guarded",
        vec![List(vec![])],
        Variant("Ok".into(), vec![List(vec![])]),
    );
    same(
        EACH,
        "plain",
        vec![List(vec![Int(-4), Int(5)])],
        List(vec![err, Variant("Ok".into(), vec![Int(2)])]),
    );
}

#[test]
fn exhaustiveness_and_shadowing_are_checked_for_match() {
    let source = EACH.to_owned()
        + "
fn value(n: int) -> int:
\tlet amount: int
\t\tmatch convert(n):
\t\t\tOk(let n) => n
\t\t\tErr(_) => 0
\treturn n + amount

fn status(n: int) -> int:
\tmatch convert(n):
\t\tOk(let amount) => return amount
\t\tErr(let error) => return error";
    for (name, input, expected) in [
        ("value", 2, 7),
        ("value", -3, -3),
        ("status", 2, 5),
        ("status", -3, -3),
    ] {
        same(&source, name, vec![Int(input)], Int(expected));
    }
    let incomplete = source.replace("\n\t\tErr(let error) => return error", "");
    let s = Script::parse(&incomplete).unwrap();
    assert!(s
        .typed("status")
        .unwrap_err()
        .contains("typed.match_missing Err"));
}

#[test]
fn static_errors_fail_even_for_empty_or_untaken_paths() {
    for (src, name, expected) in [
        (
            STOCK.replace("var items:", "let items:"),
            "reserve",
            "edit.immutable",
        ),
        (
            STOCK.replace("items[product].held", "items[3].held"),
            "reserve",
            "typed.expected Str",
        ),
        (
            STOCK.replace("name, item in items", "item in items"),
            "reserve",
            "typed.loop_arity",
        ),
        (
            STOCK.replace("return Ok(reserved)", "return Ok(false)"),
            "Stock.reserve!",
            "typed.expected Int",
        ),
        (
            STOCK.replace("return Ok(reserved)", "return Err(InvalidAmount)"),
            "Stock.reserve!",
            "edit.invalid_return",
        ),
        (
            EACH.replace("Result[List[int], int]", "Result[List[int], str]"),
            "guarded",
            "typed.propagation",
        ),
        (
            STOCK.replace(
                "let _ = stock.reserve!(amount) else return",
                "let _ = stock.reserve!(amount) else 'bad'",
            ),
            "reserve",
            "typed.expected Int",
        ),
    ] {
        let e = match Script::parse(&src) {
            Ok(program) => program.typed(name).unwrap_err(),
            Err(error) => error,
        };
        assert!(e.contains(expected), "expected {expected}, got {e}");
    }
}

#[test]
fn explicit_string_conversion_keeps_groups_and_numeric_subtraction() {
    for (expr, expected) in [
        ("1 + 2 -> str", "12"),
        ("(1 + 2) -> str", "3"),
        ("42 + 'abc' -> str", "42abc"),
        ("true + 10 - 3 + 'x' -> str", "true7x"),
        ("(1 + 2 -> str) + 3 -> str", "123"),
        ("9223372036854775807 + 1 -> str", "92233720368547758071"),
    ] {
        same(
            &format!("fn f() -> str:\n\treturn {expr}"),
            "f",
            vec![],
            Str(expected.into()),
        );
    }
}
