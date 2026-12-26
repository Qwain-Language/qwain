use qwain_core::script::{Script, Value, MAX_MODULE_FILES};

fn fail(files: &[(&str, &str)], expected: &str) {
    let message = Script::parse_project("main.qw", files).unwrap_err();
    assert!(message.contains(expected), "{message} lacked {expected}");
}

#[test]
fn private_names_and_defaults_have_lexical_owners_in_both_engines() {
    let root = "import a.first\nimport b.second\n\
                fn helper() -> int:\n\treturn 100\n\
                fn total() -> int:\n\treturn first() + second() + helper()";
    let left = "fn helper() -> int:\n\treturn 1\n\
                pub fn first(x: int = helper()) -> int where result == helper():\n\treturn x";
    let right = "fn helper() -> int:\n\treturn 2\n\
                 pub fn second() -> int:\n\treturn helper()";
    let mut files = [("a.qwain", left), ("b.qw", right), ("main.qw", root)];
    for _ in 0..2 {
        let script = Script::parse_project("main.qw", &files).unwrap();
        assert_eq!(script.call("total", vec![]).unwrap(), Value::Int(103));
        assert_eq!(script.call_typed("total", vec![]).unwrap(), Value::Int(103));
        assert_eq!(script.typed("first").unwrap().module_name(), "a");
        assert_eq!(
            script.local_function_names().collect::<Vec<_>>(),
            ["helper", "total"]
        );
        files.reverse();
    }
}

#[test]
fn runtime_errors_keep_the_originating_module_and_line() {
    let app = "import lib.divide\nfn f() -> int:\n\treturn divide(0)";
    let lib = "pub fn divide(n: int) -> int:\n\treturn 30 // n";
    let script = Script::parse_project("main.qw", &[("main.qw", app), ("lib.qw", lib)]).unwrap();
    let source = script.call("f", vec![]).unwrap_err();
    assert!(source.starts_with("lib:2 "), "{source}");
    assert_eq!(source, script.call_typed("f", vec![]).unwrap_err());
}

#[test]
fn changing_a_default_only_changes_callers_that_omit_it() {
    let app = "import score.passes\nfn f() -> (bool, bool):\n\treturn (passes(70), passes(70, 70))";
    for (limit, expected) in [(70, true), (75, false)] {
        let lib =
            format!("pub fn passes(n: int, limit: int = {limit}) -> bool:\n\treturn n >= limit");
        let script =
            Script::parse_project("main.qw", &[("main.qw", app), ("score.qw", &lib)]).unwrap();
        let pair = Value::Tuple(vec![Value::Bool(expected), Value::Bool(true)]);
        assert_eq!(script.call("f", vec![]).unwrap(), pair);
        assert_eq!(script.call_typed("f", vec![]).unwrap(), pair);
    }
}

#[test]
fn nested_imports_share_one_snapshot_and_keep_std_names_private() {
    let main = "import a.sum\nimport a.extra\nimport b.size\n\
                fn total() -> int:\n\treturn sum() + extra() + size()";
    let a = "import b.size\npub fn sum() -> int:\n\treturn 2 * size()\n\
             pub fn extra() -> int:\n\treturn 1";
    let b = "import std.stats.count\npub fn size() -> int:\n\texamples:\n\t\t() => 3\n\treturn count([1, 2, 3])";
    let script =
        Script::parse_project("main.qw", &[("main.qw", main), ("a.qw", a), ("b.qw", b)]).unwrap();
    let deps: Vec<_> = script.imported_modules().collect();
    assert_eq!(deps.len(), 2);
    let a = deps.iter().find(|m| m.module_name() == "a").unwrap();
    let b = deps.iter().find(|m| m.module_name() == "b").unwrap();
    assert!(std::ptr::eq(a.imported_modules().next().unwrap(), *b));
    assert_eq!(script.call("total", vec![]).unwrap(), Value::Int(10));
    assert_eq!(script.call_typed("total", vec![]).unwrap(), Value::Int(10));
    assert!(script.call("count", vec![]).is_err());
    assert!(script.test().unwrap().is_empty());
    assert!(b.test_typed_all().unwrap()[0].passed());
}

#[test]
fn unknown_private_transitive_and_conflicting_names_fail_closed() {
    let lib = "fn hidden() -> int:\n\treturn 1\npub fn public() -> int:\n\treturn hidden()";
    for (app, expected) in [
        ("import lib.hidden", "import.private lib.hidden"),
        ("import lib.missing", "import.unknown lib.missing"),
        ("import other.public", "import.unknown other.public"),
        (
            "import lib.public\nfn public() -> int:\n\treturn 2",
            "name.duplicate_function public",
        ),
        (
            "import lib.public\ntype public = int",
            "import.conflict public",
        ),
        (
            "import lib.public\nfn f() -> int:\n\treturn hidden()",
            "name.unknown_function hidden",
        ),
        ("pub import lib.public", "syntax.import"),
    ] {
        fail(&[("main.qw", app), ("lib.qw", lib)], expected);
    }
    fail(
        &[
            ("main.qw", "import facade.public"),
            ("facade.qw", "import lib.public"),
            ("lib.qw", lib),
        ],
        "import.private facade.public",
    );
    fail(
        &[
            (
                "main.qw",
                "import lib.public\nfn hidden() -> int:\n\treturn 3",
            ),
            ("lib.qw", "pub fn public() -> int:\n\treturn hidden()"),
        ],
        "lib.qw:2 name.unknown_function hidden",
    );
}

#[test]
fn import_cycles_and_ambiguous_extensions_report_both_ends() {
    fail(
        &[
            ("main.qw", "import a.x"),
            ("a.qw", "import b.y"),
            ("b.qw", "import a.x"),
        ],
        "import.cycle a -> b -> a",
    );
    fail(
        &[("main.qw", "import a.x"), ("a.qw", "import main.y")],
        "import.cycle main -> a -> main",
    );
    fail(
        &[("main.qw", "import a.x"), ("a.qw", ""), ("a.qwain", "")],
        "module.duplicate a.qw a.qwain",
    );
}

#[test]
fn snapshot_paths_and_source_bounds_are_checked_before_linking() {
    for path in [
        "../bad.qw",
        "/a.qw",
        "a//b.qw",
        "a.b.qw",
        "C:\\bad.qw",
        "a.txt",
    ] {
        fail(&[("main.qw", ""), (path, "")], "module.path");
    }
    fail(&[("main.qw", ""), ("std/stats.qw", "")], "module.reserved");
    fail(&[("main.qwain", "")], "module.entry");
    fail(&[("main.qw", ""); MAX_MODULE_FILES + 1], "limit.modules");
    fail(
        &[
            ("main.qw", ""),
            ("lib.qw", &"x".repeat(qwain_core::MAX_SOURCE + 1)),
        ],
        "limit.source",
    );
}

#[test]
fn only_pure_functions_can_be_linked() {
    for (source, expected) in [
        (
            "pub fn f() -> int uses [console.write]:\n\treturn 1",
            "effect.runtime_scope",
        ),
        (
            "pub fn f() -> List[str]:\n\treturn runtime.args",
            "effect.runtime_scope",
        ),
        (
            "pub fn main() -> Unit:\n\treturn ()",
            "module.unsupported_function",
        ),
        (
            "type Number = int\npub fn f() -> Number:\n\treturn 0",
            "module.unsupported_type",
        ),
    ] {
        fail(&[("main.qw", "import lib.f"), ("lib.qw", source)], expected);
    }
}
