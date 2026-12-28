use qwain_core::script::{Script, Value, Value::*};

fn decoder(declarations: &str, ty: &str) -> Script {
    let source = format!(
        "{declarations}\nfn read(raw: str) -> Result[{ty}, str]:\n    return {ty}.from_json(raw)"
    );
    Script::parse(&source).unwrap()
}

fn both(script: &Script, raw: &str) -> Value {
    let args = vec![Str(raw.into())];
    let actual = script.call("read", args.clone()).unwrap();
    assert_eq!(script.call_typed("read", args).unwrap(), actual);
    actual
}

fn ok(v: Value) -> Value {
    Variant("Ok".into(), vec![v])
}

fn error(script: &Script, raw: &str) -> String {
    let v = both(script, raw);
    let Variant(tag, args) = &v else {
        panic!("{v:?}")
    };
    assert_eq!(tag, "Err", "{v:?}");
    let [Str(message)] = args.as_slice() else {
        panic!("{v:?}")
    };
    message.clone()
}

#[test]
fn the_warehouse_example_runs_from_the_same_snapshot_in_both_engines() {
    let program = Script::parse(include_str!("../../../examples/orders/pick.qw")).unwrap();
    let cases = program.test_typed_all().unwrap();
    assert_eq!(cases.len(), 6);
    assert!(cases.iter().all(|r| r.passed()), "{cases:?}");
    let bad = cases
        .iter()
        .find(|r| matches!(&r.expected, Variant(tag, _) if tag == "Err"))
        .unwrap();
    let why = program.why_example(bad.line).unwrap();
    assert_eq!(why.actual, bad.expected);
    assert!(!why.truncated);
    assert!(program
        .typed("pick")
        .unwrap()
        .to_string()
        .contains("Orders.from_json("));
    let input = include_str!("../../../examples/orders/paid.json");
    let args = ["paid.json".to_string()];
    let read = |key: &str| {
        assert_eq!(key, "paid.json");
        Ok(input.to_string())
    };
    assert_eq!(program.run(&args, read).unwrap(), "Pick 5 units\n");
    assert_eq!(program.run_typed(&args, read).unwrap(), "Pick 5 units\n");
}

#[test]
fn guarded_records_keep_their_type_in_dictionaries_and_across_modules() {
    let source = r#"import model.Price
fn read(raw: str) -> Result[int, str]:
    let price = Price.from_json(raw) else return
    var values = {}
    values["p"] = price
    return Ok(values["p"].amount)"#;
    let schema = "pub type Price:\n    amount: int";
    let script =
        Script::parse_project("main.qw", &[("main.qw", source), ("model.qw", schema)]).unwrap();
    assert_eq!(both(&script, r#"{"amount":42}"#), ok(Int(42)));
    let incompatible = source.replace("return Ok", "values[\"q\"] = 1\n    return Ok");
    let err = Script::parse_project(
        "main.qw",
        &[("main.qw", &incompatible), ("model.qw", schema)],
    )
    .unwrap_err();
    assert!(
        err.contains("type.dict_conflict values got int (line 5 wrote Price)"),
        "{err}"
    );
}

#[test]
fn a_local_with_the_same_name_as_a_type_keeps_its_instance_method() {
    let source = r#"type Reader:
    fallback: int

fn Reader.from_json(raw: str) -> int:
    return self.fallback

fn read(raw: str) -> int:
    let Reader = Reader(42)
    return Reader.from_json(raw)"#;
    let script = Script::parse(source).unwrap();
    assert_eq!(both(&script, "not JSON"), Int(42));
}

#[test]
fn record_fields_are_ordered_by_the_schema_and_data_stays_data() {
    let script = decoder(
        "type Row:\n    id: str\n    active: bool\n    note: Option[str]",
        "Row",
    );
    let value = both(
        &script,
        r#"{"note":null,"active":true,"id":"{runtime.args}"}"#,
    );
    assert_eq!(
        value,
        ok(Record(
            "Row".into(),
            vec![
                ("id".into(), Str("{runtime.args}".into())),
                ("active".into(), Bool(true)),
                ("note".into(), Variant("None".into(), vec![])),
            ]
        ))
    );
    let script = decoder("type Notes = Dict[str, Option[str]]", "Notes");
    assert_eq!(
        both(&script, r#"{"b":null,"a":"Q"}"#),
        ok(Dict(
            vec![
                ("b".into(), Variant("None".into(), vec![])),
                ("a".into(), Variant("Some".into(), vec![Str("Q".into())])),
            ]
            .into()
        ))
    );
}

#[test]
fn missing_duplicate_and_unknown_fields_are_distinct_and_never_echo_data() {
    let script = decoder("type Row:\n    qty: int = 5", "Row");
    assert_eq!(
        error(&script, "{}"),
        "json.missing $.qty at 1:2 required field"
    );
    assert_eq!(
        error(&script, r#"{"qty":5,"q\u0074y":7}"#),
        "json.duplicate $.qty at 1:10 duplicate key"
    );
    assert_eq!(
        error(&script, r#"{"private-key":"private-value"}"#),
        "json.unknown $ at 1:2 unexpected field"
    );
    let script = decoder("type Map = Dict[str, int]", "Map");
    let message = error(&script, r#"{"private-key":"private-value"}"#);
    assert!(message.starts_with("json.type $.* at "));
    assert!(!message.contains("private"));
    assert!(error(&script, r#"{"a":1,"\u0061":2}"#).starts_with("json.duplicate $.* "));
}

#[test]
fn nested_ranges_report_the_index_and_count_unicode_scalars() {
    let schema = "type Score = int in 1..=5\ntype Review:\n    name: str\n    score: Score\ntype Reviews = List[Review]";
    let script = decoder(schema, "Reviews");
    let row = r#"{"name":"Я🙂","score":0}"#;
    let col = row[..row.find('0').unwrap()].chars().count() + 1;
    for end in ["\r\n", "\n", "\r"] {
        let data = format!("[{{\"name\":\"a\",\"score\":5}},{end}{row}]");
        assert_eq!(
            error(&script, &data),
            format!("json.range $[1].score at 2:{col} expected int in 1..=5")
        );
    }
    assert!(error(&script, r#"[{"name":"b","score":6}]"#).starts_with("json.range $[0].score "));
    assert!(error(&script, r#"[{"name":"b","score":"5"}]"#).ends_with("expected int, got str"));
}

#[test]
fn integers_are_exact_and_unquoted() {
    let script = decoder("", "int");
    for (raw, n) in [
        ("-0", 0),
        ("  0 \n", 0),
        ("9223372036854775807", i64::MAX),
        ("-9223372036854775808", i64::MIN),
    ] {
        assert_eq!(both(&script, raw), ok(Int(n)));
    }
    for raw in ["9223372036854775808", "-9223372036854775809"] {
        assert!(error(&script, raw).starts_with("json.range "));
    }
    for raw in ["1.0", "1e2", "-2.1e+9", r#""1""#, "false", "null"] {
        assert!(error(&script, raw).starts_with("json.type "), "{raw}");
    }
    for raw in [
        "", "+1", "-", "01", "-01", "1.", "1e", "1e+", "1 2", "0x2", "NaN", "1\u{a0}",
    ] {
        assert!(error(&script, raw).starts_with("json.syntax "), "{raw}");
    }
}

#[test]
fn unicode_escapes_surrogate_pairs_and_invalid_strings() {
    let script = decoder("", "str");
    assert_eq!(
        both(&script, r#""Я\u044f\uD83D\uDE42\u0000\"\\\/\b\f\n\r\t""#),
        ok(Str("Яя🙂\0\"\\/\u{8}\u{c}\n\r\t".into()))
    );
    for raw in [
        r#""\uD800""#,
        r#""\uDC00""#,
        r#""\uDBFF\u0058""#,
        r#""\u1ы23""#,
        r#""\x01""#,
        "\"a\nb\"",
        "\"",
        "\"\\",
        "\"\0\"",
    ] {
        assert!(error(&script, raw).starts_with("json.syntax "), "{raw}");
    }
}

#[test]
fn malformed_separators_nulls_and_trailing_content_fail_closed() {
    let script = decoder("type Row:\n    flags: List[bool]", "Row");
    for raw in [
        r#"{"flags":[false,]}"#,
        r#"{"flags":[true false]}"#,
        r#"{"flags":[true],}"#,
        r#"{flags:[]}"#,
        r#"{"flags":[]}"extra""#,
        r#"{"flags" []}"#,
        r#"{"flags":[tru]}"#,
    ] {
        assert!(error(&script, raw).starts_with("json.syntax "), "{raw}");
    }
    assert!(error(&script, r#"{"flags":[null]}"#).starts_with("json.type $.flags[0] "));
}

#[test]
fn invalid_schemas_and_wrong_arguments_fail_before_execution() {
    for (call, reason) in [
        ("Record.from_json(1)", "type.expected str"),
        ("Record.from_json()", "call.arity"),
        ("Record.from_json(raw: raw)", "call.unexpected_label"),
        ("Unknown.from_json(raw)", "type.unknown Unknown"),
        (
            "Bad.from_json(raw)",
            "json.unsupported_type Result[int, str]",
        ),
    ] {
        let source = format!(
            "type Record:\n    n: int\ntype Bad = List[Result[int, str]]\n\
             fn read(raw: str) -> int:\n    if false:\n        {call}\n    return 0"
        );
        let err = Script::parse(&source).unwrap_err();
        assert!(err.contains(reason), "{call} {err}");
    }
}

#[test]
fn recursive_records_and_overlong_lists_stop_at_vm_limits() {
    let script = decoder("type Tree:\n    children: List[Tree]", "Tree");
    assert!(matches!(both(&script,r#"{"children":[]}"#),Variant(tag,_) if tag=="Ok"));
    let deep = format!("{}{}", r#"{"children":["#.repeat(30), "]}".repeat(30));
    let script2 = decoder("type Numbers = List[int]", "Numbers");
    let many = format!("[{}0]", "0,".repeat(65_536));
    for (program, input, limit) in [
        (script, deep, "limit.json_depth"),
        (script2, many, "limit.collection"),
    ] {
        let args = vec![Str(input)];
        let e = program.call("read", args.clone()).unwrap_err();
        assert!(e.ends_with(limit), "{e}");
        assert_eq!(program.call_typed("read", args).unwrap_err(), e);
    }
}
