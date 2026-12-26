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
            "pub type Cost:\n\tprice: int = 0",
            "module.record_default Cost",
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
        let args = vec![Value::List(input)];
        let error = app.call(name, args.clone()).unwrap_err();
        assert!(error.contains("overflow"), "{error}");
        assert_eq!(app.call_typed(name, args).unwrap_err(), error);
    }
}
