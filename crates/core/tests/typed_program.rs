use qwain_core::script::{Script, Value::*};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

#[test]
fn the_complete_tournament_uses_the_host_only_for_the_permitted_read() {
    let source = Script::parse(CUP).unwrap();
    let plan = source.typed_entry().unwrap();
    assert!(plan.to_string().contains("runtime.files.read_lines"));
    assert!(plan
        .call(vec![])
        .unwrap_err()
        .contains("effect.runtime_scope"));
    let mut reads = vec![];
    let result = source
        .run_typed(&[], |path| {
            reads.push(path.to_owned());
            Ok(include_str!("../../../examples/quasimodo/cup.txt").into())
        })
        .unwrap();
    assert_eq!(reads, ["cup.txt"]);
    assert_eq!(
        result,
        include_str!("../../../examples/quasimodo/expected.txt").replace("\r\n", "\n")
    );
    let error = source
        .run_typed(&["denied".into()], |_| Err("no-access".into()))
        .unwrap_err();
    assert!(
        error.contains("main.error") && error.contains("no-access"),
        "{error}"
    );
}

#[test]
fn lowering_is_complete_before_any_effect() {
    let wrong = CUP.replace("if old != place:", "if old != false:");
    let source = Script::parse(&wrong).unwrap();
    let error = source
        .run_typed(&[], |_| panic!("executed before validation"))
        .unwrap_err();
    assert!(error.contains("typed.expected"), "{error}");
}

#[test]
fn inserted_text_never_becomes_another_interpolation() {
    let s = Script::parse(
        "fn show(n: int, b: bool, value: str) -> str:\n\treturn '{{{value}}} {n} {b}'",
    )
    .unwrap();
    let args = vec![Int(12), Bool(true), Str("{no_such.name}".into())];
    let expected = Str("{{no_such.name}} 12 true".into());
    assert_eq!(s.call("show", args.clone()).unwrap(), expected);
    assert_eq!(s.call_typed("show", args).unwrap(), expected);
    assert!(Script::parse("fn show(n: int) -> str:\n\treturn '{n + 1}'")
        .unwrap_err()
        .contains("syntax.interpolation"));
}

#[test]
fn guarded_cases_do_not_prove_exhaustiveness_and_nested_cases_check_all_payloads() {
    let missing = CUP.replace("BadScore(.raw) =>", "BadScore(.raw) if raw != \"\" =>");
    let script = Script::parse(&missing).unwrap();
    assert!(script
        .typed("problem")
        .unwrap_err()
        .contains("typed.match_missing BadScore"));
    let missing = CUP.replace(
        "\t\t\tErr(NoGain) => \"сумма не выросла, попытка сохранена\"\n",
        "",
    );
    assert!(Script::parse(&missing)
        .unwrap()
        .typed("decision_text")
        .unwrap_err()
        .contains("typed.match_missing Err"));
    let src = Script::parse(CUP).unwrap();
    for raw in ["", "{raw}", "{{", "10001"] {
        let v = vec![Variant("BadScore".into(), vec![Str(raw.into())])];
        assert_eq!(
            src.call("problem", v.clone()).unwrap(),
            src.call_typed("problem", v).unwrap()
        );
    }
}

#[test]
fn record_spread_evaluates_once_with_explicit_overrides() {
    let source = "type Point:\n\tx: int\n\ty: int\n\
        type Pixel:\n\tx: int\n\ty: int\n\tname: str\n\
        fn pick(p: Point) -> Pixel:\n\treturn Pixel(..p, name: 'one', y: 7)";
    let s = Script::parse(source).unwrap();
    let p = Record(
        "Point".into(),
        vec![("x".into(), Int(1)), ("y".into(), Int(2))],
    );
    let expected = Record(
        "Pixel".into(),
        vec![
            ("x".into(), Int(1)),
            ("y".into(), Int(7)),
            ("name".into(), Str("one".into())),
        ],
    );
    assert_eq!(s.call_typed("pick", vec![p.clone()]).unwrap(), expected);
    assert_eq!(s.call("pick", vec![p]).unwrap(), expected);
}

#[test]
fn list_operations_tuple_binding_and_collection_keep_the_same_order() {
    let s = Script::parse(
        "fn order(values: List[str]) -> (List[str], int):
\tvar items = values
\titems.push!('a')
\titems.insert!(0, 'c')
\titems.sort!()
\treturn items, 10

fn labels(values: List[str]) -> List[str]:
\tlet items, first = order(values)
\tlet labels: List[str]
\t\tfor i, item in first.., items:
\t\t\tlet name = '{item}'
\t\t\t'{i}. {name}'
\treturn labels",
    )
    .unwrap();
    let args = vec![List(vec![Str("b".into())])];
    let expected = List(["10. a", "11. b", "12. c"].map(|s| Str(s.into())).into());
    assert_eq!(s.call("labels", args.clone()).unwrap(), expected);
    assert_eq!(s.call_typed("labels", args).unwrap(), expected);
}

#[test]
fn mutation_requires_a_variable_and_bounds_are_checked() {
    let source = "fn faulty(i: int) -> List[int]:\n\tvar xs = [4]\n\txs.insert!(i, 1)\n\treturn xs";
    let p = Script::parse(source).unwrap();
    for i in [-1, 2, i64::MAX] {
        assert!(p
            .call_typed("faulty", vec![Int(i)])
            .unwrap_err()
            .contains("bounds.index"));
    }
    let immutable = source.replace("var xs", "let xs");
    let error = match Script::parse(&immutable) {
        Ok(p) => p.typed("faulty").unwrap_err(),
        Err(e) => e,
    };
    assert!(error.contains("edit.immutable"), "{error}");
}
