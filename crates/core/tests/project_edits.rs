use qwain_core::script::{project::Snapshot, Value};

const ENTRY: &str = "import lib.bridge.adjust\n\
fn answer(n: int) -> int:\n\texamples:\n\t\t4 => 10\n\treturn adjust(n) * 2\n";
const BRIDGE: &str = "import lib.math.inc\npub fn adjust(n: int) -> int:\n\treturn inc(n)\n";
const MATH: &str = "import common.one\r\n## Δ\r\n\
pub fn inc(n: int) -> int:\r\n\treturn n + one()  # n + one()\r\n";
const COMMON: &str = "pub fn one() -> int:\n\treturn 1";

fn project() -> Snapshot {
    Snapshot::parse(
        "main.qw",
        &[
            ("lib/math.qwain", MATH),
            ("unreachable.qw", "invalid"),
            ("lib/bridge.qw", BRIDGE),
            ("main.qw", ENTRY),
            ("common.qw", COMMON),
        ],
    )
    .unwrap()
}

#[test]
fn a_transitive_edit_preserves_file_local_ids_imports_and_source_bytes() {
    let original = project();
    let path = "lib/math.qwain";
    let edited = original
        .replace_expression(path, "e1", "n - one()")
        .unwrap();
    assert_eq!(edited.entry(), original.entry());
    assert_eq!(edited.files().count(), 4);
    for (p, script) in original.files() {
        assert_eq!(script.expression_targets().unwrap().items()[0].id, "e1");
        if p == path {
            assert_eq!(original.file(p).unwrap().source(), MATH);
            assert_eq!(
                edited.file(p).unwrap().source(),
                MATH.replacen("n + one()", "n - one()", 1)
            );
        } else {
            assert_eq!(edited.file(p).unwrap().source(), script.source());
        }
    }

    // Both interpreters must follow the edited binding through the bridge.
    let answer = |snapshot: &Snapshot| {
        snapshot
            .file(snapshot.entry())
            .unwrap()
            .test_typed_all()
            .unwrap()
            .pop()
            .unwrap()
            .actual
    };
    assert_eq!(answer(&edited), Value::Int(6));
    assert_eq!(answer(&original), Value::Int(10));
    let next = edited
        .replace_expression("lib/bridge.qw", "e1", "inc(n) + 1")
        .unwrap();
    assert_eq!(answer(&next), Value::Int(8));
    assert_eq!(answer(&edited), Value::Int(6));
}

#[test]
fn targets_are_scoped_to_the_exact_reachable_path_and_lexical_imports() {
    let snapshot = project();
    for path in ["unreachable.qw", "missing.qw", "lib/math.qw"] {
        let error = format!("project.unreachable {path}");
        assert_eq!(
            snapshot.replace_expression(path, "e1", "1").unwrap_err(),
            error
        );
    }
    let path = "lib/bridge.qw";
    assert_eq!(
        snapshot.replace_expression(path, "e2", "1").unwrap_err(),
        "edit.unknown_target"
    );
    for text in ["false", "one()", "inc(false)", "n\n\treturn 0", "n # hide"] {
        assert!(
            snapshot.replace_expression(path, "e1", text).is_err(),
            "{text}"
        );
    }
    assert_eq!(
        snapshot
            .replace_expression(path, "e1", "inc( n )")
            .unwrap_err(),
        "edit.unchanged"
    );
    assert_eq!(snapshot.file(path).unwrap().source(), BRIDGE);
}

#[test]
fn a_local_binding_keeps_its_inferred_type_even_if_unused() {
    let source = "import common.one\nfn f(n: int) -> int:\n\tlet unused = one()\n\treturn n\n\
fn unrelated() -> int:\n\tlet invalid = {}.get('key') else {}\n\treturn unrelated()";
    let snapshot =
        Snapshot::parse("entry.qw", &[("entry.qw", source), ("common.qw", COMMON)]).unwrap();
    assert!(!snapshot.index().complete());
    assert_eq!(
        snapshot
            .replace_expression("entry.qw", "e1", "false")
            .unwrap_err(),
        "edit.type_changed"
    );
    let edited = snapshot
        .replace_expression("entry.qw", "e1", "one() + n")
        .unwrap();
    assert_eq!(
        edited.file("entry.qw").unwrap().source(),
        source.replace("= one()", "= one() + n")
    );
}
