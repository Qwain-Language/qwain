use qwain_core::script::{FileHost, Script};
use std::io::{BufRead, Cursor};

#[test]
fn shipment_examples_and_ir_do_not_require_the_journal() {
    let script = Script::parse(include_str!("../../../examples/orders/ship.qw")).unwrap();
    let cases = script.test_typed_all().unwrap();
    assert_eq!(cases.len(), 8);
    assert!(cases.iter().all(|case| case.passed()), "{cases:?}");
    let ir = script.typed_entry().unwrap().to_string();
    assert!(
        ir.contains("runtime.files.save") && ir.contains(".to_json()"),
        "{ir}"
    );
    let conflict = &cases[2];
    let why = script.why_example(conflict.line).unwrap();
    assert!(!why.truncated);
    assert_eq!(why.actual, conflict.expected);
}

const SAVE: &str = r#"fn main() -> Result[Unit, IoError] uses [files.read, files.save, console.write]:
    let text = runtime.files.read_text("state") else return
    let staged = runtime.files.save("state", text + "!") else return
    return runtime.out.write("done")"#;

struct Host<'a> {
    events: &'a mut Vec<String>,
    fail: bool,
}

impl FileHost for Host<'_> {
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>, String> {
        assert_eq!(path, "state");
        Ok(Box::new(Cursor::new(b"first\r\n")))
    }

    fn observed_text(&mut self, path: &str, text: &str) {
        assert_eq!((path, text), ("state", "first\r\n"));
        self.events.push("read".into());
    }

    fn check_save(&mut self, path: &str) -> Result<(), String> {
        assert_eq!(path, "state");
        self.events.push("check".into());
        Ok(())
    }

    fn save(&mut self, path: &str, text: &str) -> Result<(), String> {
        assert_eq!((path, text), ("state", "first\r\n!"));
        self.events.push("commit".into());
        if self.fail {
            return Err("save.changed".into());
        }
        Ok(())
    }
}

fn run(source: &str, fail: bool, expected: &[&str]) -> Result<String, String> {
    let program = Script::parse(source).unwrap();
    let mut events = Vec::new();
    let out = program.run_with_host(
        &[],
        Host {
            events: &mut events,
            fail,
        },
    );
    assert_eq!(events, expected, "{out:?}");
    events.clear();
    let typed = program.run_typed_with_host(
        &[],
        Host {
            events: &mut events,
            fail,
        },
    );
    assert_eq!(events, expected, "{typed:?}");
    assert_eq!(out, typed);
    out
}

#[test]
fn the_host_only_receives_the_payload_after_success() {
    let events = &["read", "check", "commit"];
    assert_eq!(run(SAVE, false, events).unwrap(), "done");
    assert_eq!(
        run(SAVE, true, events).unwrap_err(),
        "main.error save.changed"
    );
    let program = Script::parse(SAVE).unwrap();
    for typed in [false, true] {
        let read = |_: &str| Ok("public".into());
        let result = if typed {
            program.run_typed(&[], read)
        } else {
            program.run(&[], read)
        };
        assert_eq!(result.unwrap_err(), "main.error effect.save_denied");
    }
}

#[test]
fn errors_contracts_and_limits_discard_the_pending_save() {
    let replace = |last| SAVE.replace(r#"return runtime.out.write("done")"#, last);
    for (source, reason) in [
        (replace("return Err('cancel')"), "main.error cancel"),
        (
            replace("let n = 1 // 0\n    return runtime.out.write('done')"),
            "runtime.division_by_zero",
        ),
        (
            SAVE.replace(" uses", " where false uses"),
            "contract.failed main",
        ),
        (
            replace("return runtime.files.save('state', 'second')"),
            "limit.save",
        ),
    ] {
        let err = run(&source, false, &["read", "check"]).unwrap_err();
        assert!(err.contains(reason), "{source}: {err}");
    }
}

#[test]
fn save_is_an_explicit_main_only_effect_even_in_dead_code() {
    for (source, reason) in [
        (SAVE.replace("files.save, ", ""), "effect.denied files.save"),
        (SAVE.replace("main()", "helper()"), "effect.runtime_scope"),
        (SAVE.replace("text + \"!\"", "42"), "type.expected str"),
        (SAVE.replace("text + \"!\"", "[1]"), "type.expected str"),
        (
            SAVE.replace("read_text(\"state\")", "read_text(42)"),
            "type.expected str",
        ),
        (
            SAVE.replace("read_text(\"state\")", "read_text([])"),
            "type.expected str",
        ),
        (
            SAVE.replace("save(\"state\"", "save({}"),
            "type.expected str",
        ),
        (
            SAVE.replace("text + \"!\"", "body: text"),
            "call.unexpected_label",
        ),
        (SAVE.replace(", text + \"!\"", ""), "call.arity"),
        (
            "fn f() -> int:\n    if false:\n        runtime.files.save('x', 'y')\n    return 0"
                .into(),
            "effect.runtime_scope",
        ),
    ] {
        let err = Script::parse(&source).unwrap_err();
        assert!(err.contains(reason), "{source}: {err}");
    }
}
