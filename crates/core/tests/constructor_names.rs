use qwain_core::script::{Script, Value};

#[test]
fn concrete_types_cannot_capture_an_aggregate_item_parameter() {
    let agg = "agg size[T](item: T) -> int:\n    return 0";
    for declaration in ["type T = int", "type T:\n    n: int", "type T:\n    Small"] {
        for src in [
            format!("{agg}\n{declaration}"),
            format!("{declaration}\n{agg}"),
        ] {
            let error = Script::parse(&src).unwrap_err();
            assert!(
                error.ends_with("name.duplicate_type T (aggregate size[T])"),
                "{error}"
            );
        }
    }
    let src = "type T = int\nfn echo(n: T) -> T:\n    return n";
    let program = Script::parse(src).unwrap();
    assert_eq!(
        program.call_typed("echo", vec![Value::Int(3)]),
        Ok(Value::Int(3))
    );
    let imported = "import std.stats.count\ntype T = int\nfn size() -> int:\n    return count([1])";
    assert_eq!(
        Script::parse(imported).unwrap_err(),
        "name.duplicate_type T (aggregate count[T])"
    );
}

#[test]
fn a_record_and_a_variant_cannot_share_a_constructor_in_either_order() {
    let record = "type A:\n\tn: int = 7";
    let event = "type Event:\n\tMiss\n\tA(n: int = 8)";
    let read = "fn read() -> int:\n\tmatch A():\n\t\tA(let n) => return n\n\t\telse => return 0";
    for (first, second, line) in [(record, event, 5), (event, record, 4)] {
        let source = format!("{first}\n{second}\n{read}");
        assert_eq!(
            Script::parse(&source).unwrap_err(),
            format!("{line} name.duplicate_constructor A (record A, variant Event.A)")
        );
    }
}

#[test]
fn built_in_constructors_cannot_be_redefined() {
    for (owner, name) in [
        ("ConvertError", "InvalidInteger"),
        ("ConvertError", "TooLong"),
        ("ConvertError", "OutOfRange"),
        ("TextError", "EmptySeparator"),
        ("Option", "Some"),
        ("Option", "None"),
        ("Result", "Ok"),
        ("Result", "Err"),
    ] {
        let record = format!("type {name}:\n\tn: int = 7");
        assert_eq!(
            Script::parse(&record).unwrap_err(),
            format!("1 name.duplicate_constructor {name} (record {name}, variant {owner}.{name})")
        );
        let variant = format!("type Event:\n\t{name}\nfn read() -> int:\n\treturn 7");
        assert_eq!(
            Script::parse(&variant).unwrap_err(),
            format!("2 name.duplicate_variant {name} ({owner}.{name}, Event.{name})")
        );
        let function = format!("fn {name}() -> int:\n\treturn 7");
        assert_eq!(
            Script::parse(&function).unwrap_err(),
            format!(
                "1 name.duplicate_constructor {name} (variant {owner}.{name}, function {name})"
            )
        );
    }
}

#[test]
fn a_constructor_cannot_intercept_the_entry_function() {
    let main = "fn main() -> Result[Unit, IoError] uses [console.write]:
\treturn runtime.out.write(\"7\")";
    for (declaration, constructor) in [
        ("type main:\n\tn: int = 0", "record main"),
        ("type Event:\n\tmain", "variant Event.main"),
    ] {
        for (first, second, line) in [(declaration, main, 3), (main, declaration, 1)] {
            let source = format!("{first}\n{second}");
            let error =
                format!("{line} name.duplicate_constructor main ({constructor}, function main)");
            assert_eq!(Script::parse(&source).unwrap_err(), error);
            assert_eq!(
                Script::parse_project("main.qw", &[("main.qw", &source)]).unwrap_err(),
                error
            );
        }
    }
}

#[test]
fn functions_and_aggregates_share_the_constructor_namespace() {
    for (declaration, constructor) in [
        ("type A:\n\tn: int", "record A"),
        ("type Event:\n\tA(n: int)", "variant Event.A"),
    ] {
        for (keyword, kind) in [("fn", "function"), ("agg", "aggregate")] {
            let callable = format!("{keyword} A(n: int) -> int:\n\treturn 7");
            for (first, second, line) in [
                (declaration, callable.as_str(), 3),
                (callable.as_str(), declaration, 1),
            ] {
                let source = format!("{first}\n{second}");
                assert_eq!(
                    Script::parse(&source).unwrap_err(),
                    format!("{line} name.duplicate_constructor A ({constructor}, {kind} A)")
                );
            }
        }
    }
}

#[test]
fn a_standard_import_conflict_does_not_report_a_library_line_as_local() {
    for (import, name) in [
        ("import std.stats.sum", "sum"),
        ("import std.text.join", "join"),
    ] {
        for declaration in [
            format!("type {name}:\n\tn: int"),
            format!("type Event:\n\t{name}"),
        ] {
            for source in [
                format!("{import}\n{declaration}"),
                format!("{declaration}\n{import}"),
            ] {
                assert_eq!(
                    Script::parse(&source).unwrap_err(),
                    format!("import.conflict {name}")
                );
            }
        }
    }
}

#[test]
fn only_visible_constructors_conflict() {
    let model = "pub type A:\n\tn: int\npub fn read() -> int:\n\treturn A(3).n";
    for root in [
        "import model.A\ntype Event:\n\tA",
        "type Event:\n\tA\nimport model.A",
    ] {
        let error = Script::parse_project("main.qw", &[("main.qw", root), ("model.qw", model)])
            .unwrap_err();
        assert!(error.contains("import.conflict A"), "{error}");
    }

    // Importing read does not bring its module's record constructor into scope.
    let root = "import model.read
type A:
\tA(n: int = 4)
fn total() -> int:
\tmatch A():
\t\tA(let n) => return n + read()";
    let script =
        Script::parse_project("main.qw", &[("main.qw", root), ("model.qw", model)]).unwrap();
    assert_eq!(script.call("total", vec![]).unwrap(), Value::Int(7));
    assert_eq!(script.call_typed("total", vec![]).unwrap(), Value::Int(7));
}

#[test]
fn type_aliases_do_not_introduce_constructors() {
    let source = "type Amount = int
type Event:
\tAmount(n: Amount)
fn read() -> Amount:
\tmatch Amount(7):
\t\tAmount(let n) => return n";
    let script = Script::parse(source).unwrap();
    assert_eq!(script.call("read", vec![]).unwrap(), Value::Int(7));
    assert_eq!(script.call_typed("read", vec![]).unwrap(), Value::Int(7));
}

#[test]
fn type_and_qualified_method_names_are_not_bare_constructors() {
    let source = "type Event:
\tHit(n: int)
type Counter:
\tn: int
fn Event(n: int) -> int:
\treturn n
fn Counter.Hit() -> int:
\treturn self.n
fn total() -> int:
\tlet counter = Counter(5)
\tmatch Hit(2):
\t\tHit(let n) => return Event(n) + counter.Hit()";
    let script = Script::parse(source).unwrap();
    assert_eq!(script.call("total", vec![]).unwrap(), Value::Int(7));
    assert_eq!(script.call_typed("total", vec![]).unwrap(), Value::Int(7));
}
