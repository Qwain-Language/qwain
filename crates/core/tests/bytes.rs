use qwain_core::script::{
    Bytes, Script, Value,
    Value::{Int, Str, Variant},
};

fn data(raw: &[u8]) -> Value {
    Value::Bytes(Bytes::new(raw.to_vec()).unwrap())
}

fn wrap(name: &str, item: Value) -> Value {
    Variant(name.into(), vec![item])
}

fn both(s: &Script, name: &str, args: Vec<Value>, expected: Value) {
    assert_eq!(s.call(name, args.clone()).unwrap(), expected);
    assert_eq!(s.call_typed(name, args).unwrap(), expected);
}

#[test]
fn executable_examples_agree() {
    let program = Script::parse(include_str!("../../../examples/bytes.qw")).unwrap();
    for rows in [program.test().unwrap(), program.test_typed_all().unwrap()] {
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|row| row.passed()));
    }
}

#[test]
fn all_octets_round_trip_without_a_text_conversion() {
    let s = Script::parse(
        r#"fn parse(text: str) -> Result[Bytes, str]:
    return Bytes.from_hex(text)
fn pack(xs: List[int]) -> Result[Bytes, str]:
    return Bytes.from_list(xs)
fn hex(data: Bytes) -> str:
    return data.to_hex()"#,
    )
    .unwrap();
    let raw: Vec<u8> = (0..=255).collect();
    let hex = raw
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    both(&s, "hex", vec![data(&raw)], Str(hex.clone()));
    both(
        &s,
        "parse",
        vec![Str(hex.to_uppercase())],
        wrap("Ok", data(&raw)),
    );
    both(
        &s,
        "pack",
        vec![Value::List((0..=255).map(Int).collect())],
        wrap("Ok", data(&raw)),
    );
    for bad in ["0x42", "00 1", "gg", "é", "a", "00\n0"] {
        both(
            &s,
            "parse",
            vec![Str(bad.into())],
            wrap("Err", Str("Expected pairs of hexadecimal digits".into())),
        );
    }
    for bad in [-1, 256, i64::MIN, i64::MAX] {
        both(
            &s,
            "pack",
            vec![Value::List([Int(42), Int(bad)].into())],
            wrap("Err", Str("Expected an integer in 0..=255".into())),
        );
    }
}

#[test]
fn utf8_is_strict_and_preserves_nuls_and_combining_characters() {
    let s = Script::parse(
        r#"fn encode(text: str) -> Bytes:
    return text.bytes()
fn decode(packet: Bytes) -> Result[str, str]:
    return packet.to_utf8()"#,
    )
    .unwrap();
    for text in ["", "\0", "é", "e\u{301}", "И🙂\0\u{feff}"] {
        both(&s, "encode", vec![Str(text.into())], data(text.as_bytes()));
        both(
            &s,
            "decode",
            vec![data(text.as_bytes())],
            wrap("Ok", Str(text.into())),
        );
    }
    for raw in [
        b"\x80".as_slice(),
        b"\xc0\x80",
        b"\xed\xa0\x80",
        b"\xf0\x9f\x99",
        b"\xf4\x90\x80\x80",
    ] {
        both(
            &s,
            "decode",
            vec![data(raw)],
            wrap("Err", Str("Invalid UTF-8".into())),
        );
    }
}

#[test]
fn ranges_membership_and_index_bounds_match_in_both_engines() {
    let s = Script::parse(
        r#"type Packet = Bytes
fn pick(p: Packet, i: int) -> Option[int]:
    return p.get(i)
fn item(p: Packet, i: int) -> int:
    return p[i]
fn tail(p: Packet, start: int) -> Option[Bytes]:
    return p.get(start..)
fn valid(p: Packet) -> bool:
    let head = p[0..=1]
    return 0 in head and 256 not in head and 255 not in head and head == p[0..2] and head != p
fn weighted(p: Packet) -> int:
    var sum = 0
    for i, b in 1.., p:
        sum = sum + i * b
    return sum"#,
    )
    .unwrap();
    let p = data(&[0, 97, 255]);
    both(&s, "pick", vec![p.clone(), Int(2)], wrap("Some", Int(255)));
    both(&s, "tail", vec![p.clone(), Int(3)], wrap("Some", data(&[])));
    both(&s, "valid", vec![p.clone()], Value::Bool(true));
    both(&s, "weighted", vec![p.clone()], Int(959));
    for i in [-1, 3, i64::MAX] {
        let args = vec![p.clone(), Int(i)];
        both(&s, "pick", args.clone(), Variant("None".into(), vec![]));
        for fail in [s.call("item", args.clone()), s.call_typed("item", args)] {
            assert!(fail.unwrap_err().contains("bounds.index"));
        }
    }
}

#[test]
fn byte_count_limits_apply_after_utf8_encoding_and_before_hex_decoding() {
    let s = Script::parse(
        r#"fn encode(text: str) -> Bytes:
    return text.bytes()
fn parse(text: str) -> Result[Bytes, str]:
    return Bytes.from_hex(text)"#,
    )
    .unwrap();
    assert_eq!(Bytes::new(vec![42; 65537]).unwrap_err(), "limit.collection");
    let full = "é".repeat(32768);
    both(&s, "encode", vec![Str(full.clone())], data(full.as_bytes()));
    both(
        &s,
        "parse",
        vec![Str("42".repeat(65536))],
        wrap("Ok", data(&vec![66; 65536])),
    );
    for (name, input) in [("encode", full + "a"), ("parse", "00".repeat(65537))] {
        for error in [
            s.call(name, vec![Str(input.clone())]),
            s.call_typed(name, vec![Str(input)]),
        ] {
            assert!(error.unwrap_err().contains("limit.collection"));
        }
    }
}

#[test]
fn check_rejects_mutation_and_implicit_text_or_numeric_operations() {
    for (expr, code) in [
        ("v[0] = 9", "edit.immutable"),
        ("v.push!(1)", "edit.immutable"),
        ("let n = v[false]", "type.expected"),
        ("let n = v.get(\"0\")", "type.expected"),
        ("let n = v + v", "type.arithmetic"),
        ("let n = v -> str", "type.cast"),
        ("let n = \"{v}\"", "type.expected_scalar"),
        ("let n = v < v", "type.comparison"),
        ("let n = v == \"x\"", "type.comparison"),
        ("let n = \"x\" in v", "type.expected"),
        ("let n = v[0..1].to_json()", "json.unsupported_type"),
        ("let n = Bytes.from_list([true])", "type.expected"),
        ("let n = Bytes.from_hex(7)", "type.expected"),
        ("for b in v:\n        let n = b + true", "type.arithmetic"),
    ] {
        let src = format!("fn f() -> Bytes:\n    var v = \"x\".bytes()\n    {expr}\n    return v");
        let err = Script::parse(&src).unwrap_err();
        assert!(err.contains(code), "{expr}: {err}");
    }
    assert!(Script::parse("type Bytes = str")
        .unwrap_err()
        .contains("name.duplicate_type"));
}

#[test]
fn record_methods_keep_their_own_signatures_and_views_work_in_lists() {
    let program = Script::parse(
        r#"type Packet:
    payload: Bytes
fn Packet.len(extra: int) -> int:
    return self.payload.len() + extra
fn Packet.bytes() -> Bytes:
    return self.payload
fn code() -> int:
    examples:
        () => 6
    let row = Packet("é".bytes())
    let chunks = [row.bytes(), row.payload[1..]]
    return row.len(3) + chunks[1].len()"#,
    )
    .unwrap();
    both(&program, "code", vec![], Int(6));
}

#[test]
fn raw_input_requires_an_explicit_host_and_is_checked_before_effects() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [files.read, files.save]:
    let data = runtime.files.read_bytes("input") else return
    return runtime.files.save_bytes("output", data)"#;
    let s = Script::parse(source).unwrap();
    let no_read =
        |_: &str| -> Result<String, String> { panic!("binary call fell through to a text host") };
    for result in [
        s.run_with_host(&[], no_read),
        s.run_typed_with_host(&[], no_read),
    ] {
        assert!(result.unwrap_err().contains("effect.read_denied"));
    }
    for (from, to, error) in [
        ("files.read, ", "", "effect.denied files.read"),
        (", files.save]", "]", "effect.denied files.save"),
        (
            "read_bytes(\"input\")",
            "read_bytes(42)",
            "type.expected str",
        ),
        (
            "save_bytes(\"output\", data)",
            "save_bytes(\"output\", \"ff\")",
            "type.expected Bytes",
        ),
        (
            "save_bytes(\"output\", data)",
            "save(\"output\", data)",
            "type.expected str",
        ),
        (
            "save_bytes(\"output\", data)",
            "save_bytes(data, data)",
            "type.expected str",
        ),
        (
            "save_bytes(\"output\", data)",
            "save_bytes(\"output\", [1])",
            "type.expected Bytes",
        ),
    ] {
        let message = Script::parse(&source.replace(from, to)).unwrap_err();
        assert!(message.contains(error), "{from} => {to}: {message}");
    }
}
