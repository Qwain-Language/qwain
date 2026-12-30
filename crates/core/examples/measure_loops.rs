//! Time repeated pure calls on one worker per function and engine.
//! Parse and link before starting the clock. Each invocation gets a fresh VM.
use qwain_core::script::{Script, Value};
use std::time::Instant;

const READ: &str = "fn read() -> int:
\tvar xs: List[int] = []
\tfor i in 0..1000:
\t\txs.push!(i)
\tvar total = 0
\tfor j in 0..25:
\t\tfor i in 0..999:
\t\t\ttotal = total + xs[i + 1]
\treturn total
";

const CONVERT: &str = "fn convert() -> str:
\tvar value = \"\"
\tfor i in 0..32000:
\t\tlet key = i -> str
\t\tvalue = key
\treturn value
";

const INSERT: &str = "fn insert() -> int:
\tvar ids: Dict[str,int] = {}
\tfor i in 0..32000:
\t\tlet key = i -> str
\t\tids[key] = i
\tlet value = ids.get(\"31999\") else return -1
\treturn value
";

fn measure(
    case: &str,
    name: &str,
    source: &str,
    expected: Value,
    check: bool,
) -> Result<(), String> {
    let script = Script::parse(source)?;
    let plan = script.typed(name)?;
    for engine in ["source", "typed"] {
        let run = |call: &dyn Fn(Vec<Value>) -> Result<Value, String>| {
            // Check the warm-up too. A fast error is never a timing sample.
            assert_eq!(call(vec![])?, expected, "{case} {engine}");
            if check {
                return Ok(());
            }
            for trial in 1..=3 {
                let start = Instant::now();
                let actual = call(vec![])?;
                let ns = start.elapsed().as_nanos();
                assert_eq!(actual, expected, "{case} {engine}");
                println!(r#"{{"case":"{case}","engine":"{engine}","trial":{trial},"ns":{ns}}}"#);
            }
            Ok(())
        };
        if engine == "source" {
            script.with_caller(name, run)?;
        } else {
            plan.with_caller(run)?;
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let check = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [arg] if arg == "--check" => true,
        _ => return Err("Usage: measure_loops [--check]".into()),
    };
    // Keep list construction in the arithmetic controls as well.
    let expected = 25 * (1..1000).sum::<i64>();
    for (case, line) in [
        ("index", "total = total + xs[i + 1]"),
        (
            "index_local",
            "let pos = i + 1\n\t\t\ttotal = total + xs[pos]",
        ),
        ("sum", "total = total + (i + 1)"),
        ("sum_local", "let pos = i + 1\n\t\t\ttotal = total + pos"),
    ] {
        let source = READ.replace("total = total + xs[i + 1]", line);
        measure(case, "read", &source, Value::Int(expected), check)?;
    }
    // Keep an outer name live in every control. The shadow initializer
    // must read it afresh, even after the preceding iteration wrote a local.
    let locals = READ.replace("\tvar total", "\tlet step = 1\n\tvar total");
    for (case, line) in [
        ("literal", "total = total + (i + 1)"),
        ("lookup", "total = total + (i + step)"),
        ("discard", "let _ = 1\n\t\t\ttotal = total + (i + 1)"),
        ("unused", "let pos = 1\n\t\t\ttotal = total + (i + 1)"),
        ("local", "let pos = 1\n\t\t\ttotal = total + (i + pos)"),
        ("shadow", "let step = i + step\n\t\t\ttotal = total + step"),
        ("branch", "if i >= 0:\n\t\t\t\ttotal = total + (i + 1)"),
        (
            "branch_local",
            "if i >= 0:\n\t\t\t\tlet pos = i + 1\n\t\t\t\ttotal = total + pos",
        ),
    ] {
        let source = locals.replace("total = total + xs[i + 1]", line);
        measure(case, "read", &source, Value::Int(expected), check)?;
    }
    measure(
        "convert",
        "convert",
        CONVERT,
        Value::Str("31999".into()),
        check,
    )?;
    measure("dictionary", "insert", INSERT, Value::Int(31999), check)
}
