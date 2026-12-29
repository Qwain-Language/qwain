use qwain_core::script::{Script, Value, Value::*};

fn codec(declarations: &str, ty: &str) -> Script {
    let source = format!(
        "{declarations}\nfn write(data: {ty}) -> str:\n    return data.to_json()\n\
         fn read(text: str) -> Result[{ty}, str]:\n    return {ty}.from_json(text)"
    );
    Script::parse(&source).unwrap()
}

fn run(script: &Script, name: &str, input: Value) -> Result<Value, String> {
    let answer = script.call(name, vec![input.clone()]);
    assert_eq!(script.call_typed(name, vec![input]), answer);
    answer
}

fn round_trip(script: &Script, value: Value, expected: &str) {
    let encoded = run(script, "write", value.clone()).unwrap();
    assert_eq!(encoded, Str(expected.into()));
    let got = run(script, "read", encoded).unwrap();
    assert_eq!(got, Variant("Ok".into(), vec![value]));
}

#[test]
fn scalars_controls_and_unicode_survive_both_directions() {
    let numbers = codec("", "int");
    for n in [i64::MIN, -1, 0, i64::MAX] {
        round_trip(&numbers, Int(n), &n.to_string());
    }
    let bools = codec("", "bool");
    round_trip(&bools, Bool(false), "false");
    round_trip(&bools, Bool(true), "true");
    let text = codec("", "str");
    round_trip(
        &text,
        Str("К🙂\"\\/\0\u{8}\u{c}\n\r\t\u{1f}{path}".into()),
        r#""К🙂\"\\/\u0000\b\f\n\r\t\u001f{path}""#,
    );
    for code in 0..=31 {
        let v = Str(format!("a{}b", char::from(code as u8)));
        let Str(encoded) = run(&text, "write", v.clone()).unwrap() else {
            panic!()
        };
        assert!(!encoded.bytes().any(|b| b < 32));
        assert_eq!(
            run(&text, "read", Str(encoded)).unwrap(),
            Variant("Ok".into(), vec![v])
        );
    }
}

#[test]
fn a_dictionary_keeps_key_order_and_never_uses_an_unescaped_key() {
    let script = codec("type Names = Dict[str, Option[str]]", "Names");
    round_trip(&script, Dict(vec![].into()), "{}");
    round_trip(
        &script,
        Dict(
            vec![
                ("é\"\n".into(), Variant("None".into(), vec![])),
                ("a".into(), Variant("Some".into(), vec![Str("a\\b".into())])),
            ]
            .into(),
        ),
        r#"{"é\"\n":null,"a":"a\\b"}"#,
    );
    let entry = ("secret".into(), Variant("None".into(), vec![]));
    let err = run(&script, "write", Dict(vec![entry.clone(), entry].into())).unwrap_err();
    assert!(
        err.ends_with("json.duplicate") && !err.contains("secret"),
        "{err}"
    );
}

#[test]
fn record_fields_are_emitted_in_declaration_order_without_calling_methods() {
    let script = Script::parse(r#"type Item:
    name: str
    qty: int in 1..=99
type Basket:
    items: List[Item]
    active: bool

fn Item.to_json() -> str:
    return "custom"

fn explicit(item: Item) -> str:
    return item.to_json()

fn rewrite(text: str) -> Result[str, str]:
    examples:
        '{{"active":true,"items":[{{"qty":1,"name":"X"}}]}}' => Ok('{{"items":[{{"name":"X","qty":1}}],"active":true}}')
    let basket = Basket.from_json(text) else return
    return Ok(basket.to_json())"#).unwrap();
    let item = Record(
        "Item".into(),
        vec![("name".into(), Str("X".into())), ("qty".into(), Int(1))],
    );
    assert_eq!(
        run(&script, "explicit", item).unwrap(),
        Str("custom".into())
    );
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 1);
    assert!(cases[0].passed(), "{cases:?}");
    let why = script.why_example(cases[0].line).unwrap();
    assert_eq!(why.actual, cases[0].expected);
    assert!(script
        .typed("rewrite")
        .unwrap()
        .to_string()
        .contains(".to_json()"));
}

#[test]
fn unsupported_shapes_and_lossy_nulls_never_produce_a_document() {
    for (ty, expr, reason) in [
        ("str", "x.to_json(1)", "call.arity"),
        ("str", "x.to_json(a: 1)", "call.unexpected_label"),
        ("Result[int, str]", "x.to_json()", "json.unsupported_type"),
        (
            "List[Tuple[int, int]]",
            "x.to_json()",
            "json.unsupported_type",
        ),
    ] {
        let s =
            format!("fn write(x: {ty}) -> str:\n    if false:\n        {expr}\n    return \"\"");
        let err = Script::parse(&s).unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    let script = codec("type Two = Option[Option[int]]", "Two");
    let none = Variant("None".into(), vec![]);
    let some = |v| Variant("Some".into(), vec![v]);
    round_trip(&script, none.clone(), "null");
    round_trip(&script, some(some(Int(7))), "7");
    let err = run(&script, "write", some(none)).unwrap_err();
    assert!(err.ends_with("json.ambiguous_null"), "{err}");
}

#[test]
fn generic_aggregate_results_are_encoded_with_their_actual_items() {
    let source = r#"agg copies[T](item: T) -> List[T]:
    let value = first else return []
    return [value, value]

fn write(items: List[int]) -> str:
    return copies(items).to_json()

fn unsupported(items: List[Result[int, str]]) -> str:
    return copies(items).to_json()"#;
    let script = Script::parse(source).unwrap();
    assert_eq!(
        run(&script, "write", List(vec![].into())).unwrap(),
        Str("[]".into())
    );
    assert_eq!(
        run(&script, "write", List(vec![Int(17)].into())).unwrap(),
        Str("[17,17]".into())
    );
    let wrong = List(vec![Variant("Ok".into(), vec![Int(2)])].into());
    let error = run(&script, "unsupported", wrong).unwrap_err();
    assert!(error.ends_with("json.unsupported_type"), "{error}");

    let concrete = "type T = Unit\nfn write(items: List[T]) -> str:\n    return items.to_json()";
    let error = Script::parse(concrete).unwrap_err();
    assert!(error.ends_with("json.unsupported_type Unit"), "{error}");
}

#[test]
fn escaped_bytes_and_nested_values_are_bounded() {
    let text = codec("", "str");
    let inside = "\n".repeat((1 << 19) - 1);
    let Str(out) = run(&text, "write", Str(inside.clone())).unwrap() else {
        panic!()
    };
    assert_eq!(out.len(), 1 << 20);
    let e = run(&text, "write", Str(inside + "a")).unwrap_err();
    assert!(e.ends_with("limit.text"), "{e}");

    let script = codec("type Tree:\n    children: List[Tree]", "Tree");
    let tree = |children: Vec<Value>| {
        Record(
            "Tree".into(),
            vec![("children".into(), List(children.into()))],
        )
    };
    let v = (0..20).fold(tree(vec![]), |child, _| tree(vec![child]));
    let e = run(&script, "write", v).unwrap_err();
    assert!(e.ends_with("limit.json_depth"), "{e}");
}

#[test]
fn the_actual_receiver_selects_the_encoder_even_in_a_generic_aggregate() {
    let source = r#"type Row:
    qty: int

fn Row.to_json(prefix: str = "row") -> str:
    return "{prefix}-{self.qty}"

agg encode[T](item: T) -> str:
    let x = first else return "empty"
    return x.to_json()

fn show(n: int) -> str:
    examples:
        2 => "row-2 / row-2 / row-2 / 2"
    let rows = [Row(n)]
    return encode(rows) + " / " + Row(n).to_json() + " / " + rows[0].to_json() + " / " + encode([n])

fn empty(n: int) -> str:
    examples:
        1 => "null/[]/{{}}"
    return None.to_json() + "/" + [].to_json() + "/" + {}.to_json()"#;
    let script = Script::parse(source).unwrap();
    for case in script.test_typed_all().unwrap() {
        assert!(case.passed(), "{case:?}");
        let why = script.why_example(case.line).unwrap();
        assert_eq!(why.actual, case.expected);
    }
}

#[test]
fn a_contract_resolves_a_type_even_when_the_body_has_a_same_named_local() {
    let source = r#"type N = int

fn read(raw: str) -> Result[N, str] where result == N.from_json(raw):
    examples:
        "1" => Ok(1)
    let N = N.from_json(raw) else return
    return Ok(N)"#;
    let script = Script::parse(source).unwrap();
    let value = run(&script, "read", Str("1".into())).unwrap();
    assert_eq!(value, Variant("Ok".into(), vec![Int(1)]));
    let case = &script.test_typed_all().unwrap()[0];
    assert!(case.passed());
    assert_eq!(script.why_example(case.line).unwrap().actual, case.expected);
}

#[test]
fn forwarding_an_opaque_item_keeps_the_callers_encoder_in_dictionary_writes() {
    let source = r#"type Row:
    n: int

fn Row.to_json() -> int:
    return self.n

agg head[T](item: T) -> T:
    let empty: List[T] = []
    let x = first else empty[0]
    return x

agg save[T](item: T) -> str:
    let p = first else return "empty"
    let x = head([p])
    var d = {}
    d["n"] = x.to_json()
    return d["n"]

agg mixed[T](item: T) -> str:
    let p = first else return "empty"
    let x = head([p])
    let another = x
    var dynamic = {}
    dynamic["n"] = another.to_json()
    var scalar = {}
    scalar["n"] = head([2]).to_json()
    var direct = {}
    direct["n"] = p.to_json()
    return dynamic.to_json() + "/" + scalar.to_json() + "/" + direct.to_json()

fn show(n: int) -> str:
    examples:
        2 => "2"
    return save([n])

fn record(n: int) -> str:
    return mixed([Row(n)])

fn number(n: int) -> str:
    return mixed([n])"#;
    let script = Script::parse(source).unwrap();
    assert!(script.test_typed_all().unwrap()[0].passed());
    assert_eq!(
        run(&script, "record", Int(3)).unwrap(),
        Str(r#"{"n":3}/{"n":"2"}/{"n":3}"#.into())
    );
    assert_eq!(
        run(&script, "number", Int(3)).unwrap(),
        Str(r#"{"n":"3"}/{"n":"2"}/{"n":"3"}"#.into())
    );
}
#[test]
fn forwarding_a_value_through_a_local_keeps_its_encoder_and_dictionary_type() {
    let source = r#"type Row:
    n: int

fn Row.to_json() -> int:
    return self.n

agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

fn lookup(n: int) -> str:
    examples:
        2 => "2"
    let x = head([n])
    var d = {}
    d["n"] = x.to_json()
    return d["n"]

fn custom(n: int) -> int:
    examples:
        2 => 2
    let x = head([Row(n)])
    var d = {}
    d["n"] = x.to_json()
    return d["n"]"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 2);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
}
#[test]
fn binding_a_method_result_changes_the_guard_only_in_its_own_frame() {
    let source = r#"type Row:
    n: int

fn Row.to_json() -> Result[str, str]:
    if self.n == 0:
        return Ok("ok")
    return Err("bad")

agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

agg encode[T](item: T) -> str:
    let x = first else return "0"
    let p = x.to_json()
    let a, b = each head in [[p], [p]] else return "0"
    return "1"

fn show(n: int) -> str:
    examples:
        2 => "101"
        0 => "111"
    let plain = encode([n])
    let checked = encode([Row(n)])
    return plain + checked + encode([n])"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 2);
    for case in cases {
        assert!(case.passed(), "{case:?}");
        assert_eq!(script.why_example(case.line).unwrap().actual, case.expected);
    }
}

#[test]
fn a_record_forwarded_by_generic_head_remains_a_dictionary_value() {
    let source = r#"type Row:
    n: int

fn Row.to_json() -> int:
    return self.n

agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

fn lookup(n: int) -> int:
    examples:
        2 => 2
    var d = {}
    d["seed"] = 1
    d["n"] = head([Row(n)]).to_json()
    return d["n"]"#;
    let script = Script::parse(source).unwrap();
    assert_eq!(run(&script, "lookup", Int(2)).unwrap(), Int(2));
    let inferred = source.replace("    d[\"seed\"] = 1", "");
    let script = Script::parse(&inferred).unwrap();
    assert_eq!(run(&script, "lookup", Int(2)).unwrap(), Int(2));
}

#[test]
fn dictionary_writes_infer_the_result_of_decoding_and_encoding() {
    let source = r#"fn read(raw: str) -> Result[int, str]:
    examples:
        "1" => Ok(1)
    var d = {}
    d["n"] = int.from_json(raw)
    return d["n"]

fn emit(xs: List[int]) -> str:
    examples:
        [1] => "1"
    var d = {}
    for x in xs:
        d[x -> str] = x.to_json()
    return d["1"]"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 2);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
}

#[test]
fn a_generic_call_preserves_the_result_and_dependencies_of_each_override() {
    let source = r#"type Row:
    qty: int
type Payload:
    qty: int
type Legacy:
    code: int

fn Row.to_json() -> Payload:
    return Payload(self.qty)

fn Payload.to_json() -> str:
    return self.qty -> str

fn Legacy.to_json() -> str:
    match self.code:
        0 => return "null"
        else => return "other"

fn legacy_text(code: int) -> str:
    return Legacy(code).to_json()

agg encode[T](item: T) -> str:
    let x = first else return "null"
    let payload = x.to_json()
    return payload.to_json()

fn show(n: int) -> str:
    examples:
        2 => "2"
    return encode([Row(n)])

fn all(n: int) -> List[str]:
    examples:
        2 => ["2", "3"]
    return each encode in [[Row(n)], [Row(n + 1)]]

agg direct[T](item: T) -> str:
    let x = first else return "null"
    return x.to_json()

fn number(n: int) -> str:
    examples:
        2 => "2"
    return direct([n])"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 3);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
    let row = Record("Row".into(), vec![("qty".into(), Int(2))]);
    let input = List(vec![row].into());
    let expected = Str("2".into());
    assert_eq!(run(&script, "encode", input.clone()).unwrap(), expected);
    let plan = script.typed("encode").unwrap();
    assert_eq!(plan.call(vec![input]).unwrap(), expected);
    let bound = script.typed("show").unwrap().callees().next().unwrap();
    assert_eq!(bound.name(), "encode");
    assert_eq!(
        bound.callees().map(|f| f.name()).collect::<Vec<_>>(),
        ["Payload.to_json", "Row.to_json"]
    );
    let numeric = script.typed("number").unwrap().callees().next().unwrap();
    assert_eq!(numeric.callees().count(), 0);
    for (code, expected) in [(0, "null"), (7, "other")] {
        assert_eq!(
            script.call("legacy_text", vec![Int(code)]).unwrap(),
            Str(expected.into())
        );
        assert_eq!(
            script.call_typed("legacy_text", vec![Int(code)]).unwrap(),
            Str(expected.into())
        );
    }
    let info = script.function_info();
    assert!(info.iter().any(|entry| entry.declaration.name == "show"));
}

#[test]
fn both_first_and_each_can_return_a_custom_result() {
    let source = r#"type Row:
    qty: int

fn Row.to_json() -> Result[str, str]:
    return Ok(self.qty -> str)

agg direct[T](item: T) -> Result[str, str]:
    examples:
        [Row(2)] => Ok("2")
    let x = first else return Err("none")
    return x.to_json()

agg looped[T](item: T) -> Result[str, str]:
    examples:
        [Row(2)] => Ok("2")
    each:
        return item.to_json()
    return Err("none")

fn show(rows: List[Row]) -> Result[str, str]:
    examples:
        [Row(2)] => Ok("2")
        [] => Err("none")
    return direct(rows)

fn again(rows: List[Row]) -> Result[str, str]:
    examples:
        [Row(2)] => Ok("2")
        [] => Err("none")
    return looped(rows)"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 6);
    assert_eq!(script.test_typed("looped").unwrap().len(), 1);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
    let row = Record("Row".into(), vec![("qty".into(), Int(2))]);
    let result = run(&script, "direct", List(vec![row].into())).unwrap();
    assert_eq!(result, Variant("Ok".into(), vec![Str("2".into())]));
}

#[test]
fn aliases_empty_literals_and_generic_values_can_supply_dictionary_evidence() {
    let source = r#"type Key = str
type Row:
    key: str

fn Row.to_json() -> Key:
    return self.key

type Units:
    value: int

fn Units.to_json() -> int:
    return self.value

fn lookup(row: Row) -> int:
    examples:
        Row("A") => 1
    var d = {}
    d[row.to_json()] = 1
    return d["A"]

agg last_json[T](item: T) -> Dict[str, str]:
    var d = {}
    each:
        d["last"] = item.to_json()
    return d

fn show(n: int) -> str:
    examples:
        1 => "null/1"
    var d = {}
    d["empty"] = None.to_json()
    return d["empty"] + "/" + last_json([n])["last"]

agg last_value[T](item: T) -> Dict[str, int]:
    var d = {}
    each:
        d["last"] = item.to_json()
    return d

fn units(n: int) -> int:
    examples:
        3 => 3
    return last_value([Units(n)])["last"]"#;
    let script = Script::parse(source).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 3);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
}

#[test]
fn the_synthetic_first_is_out_of_scope_in_aggregate_contracts() {
    let source = r#"type first = int

agg read(item: int) -> Result[int, str] where result == first.from_json("1"):
    return Ok(1)

fn show(n: int) -> Result[int, str]:
    examples:
        1 => Ok(1)
    return read([n])"#;
    let script = Script::parse(source).unwrap();
    let case = &script.test_typed_all().unwrap()[0];
    assert!(case.passed());
    assert_eq!(script.why_example(case.line).unwrap().actual, case.expected);
}
