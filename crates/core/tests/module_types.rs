use qwain_core::script::{Script, Value};

const MAIN: &str = include_str!("../../../examples/receipts/main.qw");
const RECEIPTS: &str = include_str!("../../../examples/receipts/receipts.qw");

fn reject(files: &[(&str, &str)], expected: &str) {
    let message = Script::parse_project("main.qw", files).unwrap_err();
    assert!(message.contains(expected), "{message} lacked {expected}");
}

#[test]
fn receipt_example_runs_with_the_real_standard_library_in_both_engines() {
    let files = [("main.qw", MAIN), ("receipts.qw", RECEIPTS)];
    let app = Script::parse_project("main.qw", &files).unwrap();
    let modules = app.imported_modules().collect::<Vec<_>>();
    assert_eq!(modules.len(), 1);
    for script in [&app, modules[0]] {
        let rows = script.test_typed_all().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.passed()), "{rows:?}");
    }
    let direct = app.run(&[], |_| panic!("unexpected read")).unwrap();
    let typed = app.run_typed(&[], |_| panic!("unexpected read")).unwrap();
    assert_eq!(direct, "Позиций 3 · Итого 105");
    assert_eq!(typed, direct);
}

const PRICE: &str = "pub type Price:\n\tamount: int";
const STORE: &str = "import model.Price\n\
                    pub type Order:\n\tprice: Price\n\
                    pub fn order(prices: List[Price]) -> Order:\n\treturn Order(price: prices[0])";

#[test]
fn records_cross_modules_even_when_their_local_type_indices_differ() {
    let main = "import store.order\nimport store.Order\nimport model.Price\n\
                type A:\n\tid: int\n\
                fn total() -> int:\n\tlet price = Price(amount: 65)\n\
                \tlet first = order([price])\n\treturn first.price.amount";
    let mut files = [
        ("model.qwain", PRICE),
        ("store.qw", STORE),
        ("main.qw", main),
    ];
    for _ in 0..2 {
        let script = Script::parse_project("main.qw", &files).unwrap();
        assert_eq!(script.call("total", vec![]).unwrap(), Value::Int(65));
        assert_eq!(script.call_typed("total", vec![]).unwrap(), Value::Int(65));
        files.reverse();
    }
}

#[test]
fn public_record_defaults_work_on_both_sides_of_the_import() {
    let rules =
        "pub type Policy:\n\tenabled: bool = false\n\tamount: int = -7\n\tlabel: str = \"quiet\"\n\
        pub fn standard() -> Policy:\n\treturn Policy()";
    let main = "import rules.Policy\nimport rules.standard\n\
        fn explicit() -> bool:\n\tlet p = Policy(false)\n\treturn p.enabled\n\
        fn omitted() -> bool:\n\tlet p = Policy()\n\treturn p.enabled\n\
        fn named() -> bool:\n\tlet p = Policy(enabled: true)\n\treturn p.enabled\n\
        fn same() -> bool:\n\tlet a = Policy()\n\tlet b = standard()\n\treturn a.amount == -7 and a.amount == b.amount and b.label == \"quiet\"";
    let app = Script::parse_project("main.qw", &[("main.qw", main), ("rules.qw", rules)]).unwrap();
    for (name, expected) in [
        ("explicit", false),
        ("omitted", false),
        ("named", true),
        ("same", true),
    ] {
        assert_eq!(app.call(name, vec![]).unwrap(), Value::Bool(expected));
        assert_eq!(app.call_typed(name, vec![]).unwrap(), Value::Bool(expected));
    }
}

#[test]
fn a_private_record_stays_in_its_defining_module() {
    let lib = "type Internal:\n\tid: int\n\
               pub fn number() -> int:\n\tlet row = Internal(id: 7)\n\treturn row.id";
    let app = "import lib.number\nfn f() -> int:\n\treturn number()";
    let script = Script::parse_project("main.qw", &[("main.qw", app), ("lib.qw", lib)]).unwrap();
    assert_eq!(script.call("f", vec![]).unwrap(), Value::Int(7));
    assert_eq!(script.call_typed("f", vec![]).unwrap(), Value::Int(7));
    reject(
        &[("main.qw", "import lib.Internal"), ("lib.qw", lib)],
        "import.private lib.Internal",
    );
    reject(
        &[
            ("main.qw", "import store.Price"),
            ("store.qw", STORE),
            ("model.qw", PRICE),
        ],
        "import.private store.Price",
    );
}

#[test]
fn private_types_cannot_escape_through_containers_or_field_types() {
    for declaration in [
        "pub fn get() -> List[Hidden]:\n\treturn []",
        "pub fn set(data: (int, Option[Hidden])) -> int:\n\treturn 1",
        "pub type Info:\n\tdata: Dict[str, List[Hidden]]",
    ] {
        let lib = format!("type Hidden:\n\tvalue: int\n{declaration}");
        reject(
            &[("main.qw", "import lib.get"), ("lib.qw", &lib)],
            "lib.qw:module.private_type lib.Hidden",
        );
    }
}

#[test]
fn nested_records_must_come_from_the_same_declaring_module() {
    for (app, error) in [
        ("import store.order", "import.required store.Order"),
        ("import store.Order", "import.required model.Price"),
        (
            "import store.Order\nimport other.Price",
            "import.type_origin model.Price",
        ),
        (
            "import store.Order\ntype Price:\n\tamount: int",
            "import.type_origin model.Price",
        ),
        (
            "import store.order\nimport model.Price\ntype Order:\n\tprice: Price",
            "import.type_origin store.Order",
        ),
    ] {
        reject(
            &[
                ("main.qw", app),
                ("model.qw", PRICE),
                ("other.qw", PRICE),
                ("store.qw", STORE),
            ],
            error,
        );
    }
}

#[test]
fn a_type_import_cannot_overwrite_a_declaration_or_another_import() {
    for app in [
        "import model.Price\nimport other.Price",
        "type Price = int\nimport model.Price",
        "import model.Price\ntype Price = int",
        "import model.Price\ntype Price:\n\tamount: int",
        "type Price:\n\tamount: int\nimport model.Price",
        "import model.Price\nfn Price() -> int:\n\treturn 0",
        "fn Price() -> int:\n\treturn 0\nimport model.Price",
        "type Price:\n\tFree\nimport model.Price",
        "import model.Price\ntype Cost:\n\tPrice",
    ] {
        reject(
            &[("main.qw", app), ("model.qw", PRICE), ("other.qw", PRICE)],
            "import.conflict Price",
        );
    }
}

#[test]
fn unsupported_public_shapes_are_rejected_before_any_call() {
    for (source, error) in [
        (
            "pub type Cost:\n\tprice: int = 1 + 1",
            "module.record_default Cost.price",
        ),
        (
            "pub type Cost:\n\tprice: int = base()\nfn base() -> int:\n\treturn 2",
            "module.record_default Cost.price",
        ),
        (
            "pub type Cost:\n\tprice: int\n\tlabel: str = \"{price}\"",
            "module.record_default Cost.label",
        ),
        (
            "pub type Cost:\n\tFree\n\tPaid(n: int)",
            "module.unsupported_type",
        ),
        ("pub type Cost:\n\tprice: T", "module.unsupported_type T"),
        ("pub type Some:\n\tprice: int", "module.conflict Some"),
        (
            "pub type Cost:\n\tprice: int\nfn Cost() -> int:\n\treturn 0",
            "module.conflict Cost",
        ),
    ] {
        reject(&[("main.qw", "import lib.Cost"), ("lib.qw", source)], error);
    }
}

#[test]
fn concrete_standard_aggregates_run_their_original_each_blocks() {
    let app = Script::parse(
        "import std.stats.sum\nimport std.stats.product\nimport std.stats.any\nimport std.stats.all\n\
         fn costs(xs: List[int]) -> (int, int):\n\
         \texamples:\n\t\t[] => (0, 1)\n\t\t[3, -5, 2] => (0, -30)\n\
         \treturn (sum(xs), product(xs))\n\
         fn checks(xs: List[bool]) -> (bool, bool):\n\
         \texamples:\n\t\t[] => (false, true)\n\t\t[true, false] => (true, false)\n\
         \treturn (any(xs), all(xs))",
    )
    .unwrap();
    let rows = app.test_typed_all().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row.passed()), "{rows:?}");
    for (name, input) in [
        ("sum", vec![Value::Int(i64::MAX), Value::Int(1)]),
        ("product", vec![Value::Int(i64::MAX), Value::Int(2)]),
    ] {
        let args = vec![Value::List(input.into())];
        let error = app.call(name, args.clone()).unwrap_err();
        assert!(error.contains("overflow"), "{error}");
        assert_eq!(app.call_typed(name, args).unwrap_err(), error);
    }
}

#[test]
fn user_aggregates_run_as_typed_functions_in_main_and_across_imports() {
    use qwain_core::script::project::{Snapshot, TestSession};
    let text = include_str!("../../../examples/total.qw");
    let app = Script::parse(text).unwrap();
    assert_eq!(app.run(&[], |_| panic!()).unwrap(), "45");
    assert_eq!(app.run_typed(&[], |_| panic!()).unwrap(), "45");
    let rows = app.test_typed_all().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.passed()));
    let lib = format!("pub {}", text.split("fn main").next().unwrap());
    let main="import stats.total\nfn overall(xs: List[int]) -> str:\n\texamples:\n\t\t[10, 35] => \"45\"\n\treturn total(xs) -> str\n";
    let build = |source: &str| {
        Snapshot::parse("main.qw", &[("main.qw", main), ("stats.qw", source)]).unwrap()
    };
    let before = build(&lib);
    assert!(before.index().complete());
    assert_eq!(before.index().impact("stats.total", None).unwrap().len(), 2);
    let mut session = TestSession::default();
    let first = session.check(&before).unwrap();
    assert_eq!(first.iter().map(|r| r.passed.len()).sum::<usize>(), 4);
    let next = build(&lib.replace("sum + value", "sum - value"));
    let changed = session.check(&next).unwrap();
    assert!(changed.iter().all(|r| r.reused.is_empty()));
    assert_eq!(changed.iter().map(|r| r.failures.len()).sum::<usize>(), 3);
    let args = vec![Value::List(
        vec![Value::Int(i64::MAX), Value::Int(1)].into(),
    )];
    let overflow = app.call("total", args.clone()).unwrap_err();
    assert!(overflow.contains("overflow"));
    assert_eq!(app.call_typed("total", args).unwrap_err(), overflow);
    assert!(app
        .call_typed("total", vec![Value::List(vec![Value::Bool(true)].into())])
        .is_err());
}

#[test]
fn generic_aggregate_binds_its_result_at_each_call_site() {
    use qwain_core::script::project::Snapshot;
    let lib = "pub agg copy[T](item: T) -> List[T]:
\texamples:
\t\t[] => []
\t\t[1, 2] => [1, 2]
\t\t['a'] => ['a']
\tvar out: List[T] = []
\teach:
\t\tout.push!(item)
\treturn out";
    let main = "import lib.copy
type Pair:
\tn: int
fn value(x: int) -> int:
\texamples:
\t\t5 => 12
\tlet rows = copy([Pair(n: x)])
\tlet ns = copy([7])
\treturn rows[0].n + ns[0]
fn groups(xs: List[List[str]]) -> List[List[str]]:
\texamples:
\t\t[['a'], ['b']] => [['a'], ['b']]
\treturn each copy in xs
fn empty() -> List[str]:
\texamples:
\t\t() => []
\treturn copy([])
fn nested() -> List[List[str]]:
\texamples:
\t\t() => [[], ['hi']]
\treturn each copy in [[], ['hi']]";
    let project = Snapshot::parse("main.qw", &[("main.qw", main), ("lib.qw", lib)]).unwrap();
    assert!(project.index().complete());
    assert_eq!(project.index().impact("lib.copy", None).unwrap().len(), 5);
    for (name, count) in [("main.qw", 4), ("lib.qw", 3)] {
        let rows = project.file(name).unwrap().test_typed_all().unwrap();
        assert_eq!(rows.len(), count);
        assert!(rows.iter().all(|r| r.passed()));
    }
    let plan = project.file("lib.qw").unwrap().typed("copy").unwrap();
    assert!(plan.to_string().contains("List[T]"));
    for items in [vec![], vec![Value::Int(7)], vec![Value::Str("a".into())]] {
        let list = Value::List(items.into());
        assert_eq!(plan.call(vec![list.clone()]).unwrap(), list);
    }
    let bad = main.replace("return copy([])", "return copy([1])");
    let s = Script::parse_project("main.qw", &[("main.qw", &bad), ("lib.qw", lib)]).unwrap();
    assert!(s.typed("empty").unwrap_err().contains("typed.expected Str"));
}

#[test]
fn a_type_parameter_is_not_a_wildcard_for_concrete_operations() {
    let src = "agg size[T](item: T) -> int:
\tvar n = 0
\teach:
\t\tn = n + 1
\treturn n
fn count_one(x: int) -> int:
\treturn size([x])";
    let mixed = src.replace("size([x])", "size([1, 'a'])");
    assert_eq!(Script::parse(&mixed).unwrap_err(), "7 type.expected int");
    for (invalid, expected) in [
        ("size(7)", "List[T]"),
        ("size([1, ['a'][0]])", "int"),
        ("size(true)", "List[T]"),
    ] {
        assert_eq!(
            Script::parse(&src.replace("size([x])", invalid)).unwrap_err(),
            format!("7 type.expected {expected}")
        );
    }
    let s = Script::parse(&src.replace("n + 1", "n + item")).unwrap();
    assert!(s.typed("size").unwrap_err().contains("typed.expected Int"));
    reject(
        &[
            ("main.qw", "import lib.f"),
            ("lib.qw", "pub fn f(x: T) -> T:\n\treturn x"),
        ],
        "module.unsupported_type T",
    );
}

#[test]
fn each_consumes_its_input_once_and_can_return_early() {
    let source="agg any_negative(item: int) -> bool:\n\texamples:\n\t\t[] => false\n\t\t[2, -1, 0] => true\n\teach:\n\t\tif item < 0:\n\t\t\treturn true\n\treturn false\n";
    let script = Script::parse(source).unwrap();
    assert!(script.test_typed_all().unwrap().iter().all(|r| r.passed()));
    let twice = Script::parse(&source.replace(
        "\treturn false\n",
        "\teach:\n\t\tif item < 0:\n\t\t\treturn true\n\treturn false\n",
    ))
    .unwrap();
    let args = vec![Value::List(vec![Value::Int(2)].into())];
    let err = twice.call("any_negative", args.clone()).unwrap_err();
    assert!(err.contains("agg.outside"));
    assert_eq!(twice.call_typed("any_negative", args).unwrap_err(), err);
}

#[test]
fn record_and_boolean_aggregates_accept_lists_and_check_contracts() {
    let script=Script::parse("type Row:\n\tvalue: int\nagg score(row: Row) -> int where result >= 0:\n\texamples:\n\t\t[] => 0\n\t\t[Row(value: 40), Row(value: 5)] => 45\n\tvar n = 0\n\teach:\n\t\tn = n + row.value\n\treturn n\nagg yes(flag: bool) -> int:\n\texamples:\n\t\t[true, false, true] => 2\n\tvar n = 0\n\teach:\n\t\tif flag:\n\t\t\tn = n + 1\n\treturn n\n").unwrap();
    assert!(script.test_typed_all().unwrap().iter().all(|r| r.passed()));
    let input = vec![Value::List(
        vec![Value::Record(
            "Row".into(),
            vec![("value".into(), Value::Int(-1))],
        )]
        .into(),
    )];
    let err = script.call("score", input.clone()).unwrap_err();
    assert_eq!(script.call_typed("score", input).unwrap_err(), err);
}
