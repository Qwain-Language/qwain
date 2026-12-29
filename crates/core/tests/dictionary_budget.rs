use qwain_core::script::{FileHost, Script, Usage, Value};
use std::io::BufRead;

struct Measure<'a>(&'a mut Usage);

impl FileHost for Measure<'_> {
    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        Err("effect.read_denied".into())
    }

    fn report_usage(&mut self, usage: Usage) {
        *self.0 = usage;
    }
}

fn both(source: &str) -> (Result<String, String>, Usage) {
    let program = Script::parse(source).unwrap();
    let mut usage = Usage::default();
    let a = program.run_with_host(&[], Measure(&mut usage));
    let mut typed_usage = Usage::default();
    let b = program.run_typed_with_host(&[], Measure(&mut typed_usage));
    assert_eq!(a, b);
    assert_eq!(usage, typed_usage);
    (a, usage)
}

#[test]
fn single_key_operations_do_not_copy_the_table_or_modify_previous_versions() {
    let source = r#"type Amount = int in 0..=9999
type Stock = Dict[str, Amount]

fn main() -> Result[Unit, IoError] uses [console.write]:
    var stock: Stock = {}
    for i in 0..1000:
        let key = i -> str
        stock[key] = i
    let before = stock
    for i in 0..1000:
        let key = (i + 0) -> str
        if key not in stock:
            return Err("missing")
        let current = stock.get(key) else return Err("missing")
        stock[key] = current + 1
        edit stock[key] as n:
            n = n + 1
        else:
            return Err("missing")
        if stock[key] != before[key] + 2:
            return Err("changed snapshot")
    return runtime.out.write((before["999"] + stock["999"]) -> str)"#;
    let (result, usage) = both(source);
    assert_eq!(result.unwrap(), "2000");
    assert!(usage.main_bytes < 4 << 20, "{usage:?}");
    assert!(usage.steps > 100_000, "{usage:?}");
}

#[test]
fn a_long_unsuccessful_search_still_spends_the_shared_step_budget() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var numbers: Dict[str, int] = {}
    for n in 0..1000:
        numbers[n -> str] = n
    for i in 0..40000:
        if "none" in numbers:
            return Err("unexpected")
    return runtime.out.write("done")"#;
    let (result, usage) = both(source);
    assert_eq!(result.unwrap(), "done");
    assert_eq!(usage.dict_lookups, 41000);
    assert!(usage.dict_steps > 0 && usage.steps < 1_000_000);
    assert!(usage.step_failure.is_none());
    let (result, usage) = both(&source.replace("none", &"m".repeat(96)));
    assert!(result.unwrap_err().ends_with("limit.steps"), "{usage:?}");
    assert!(usage.main_bytes < 16 << 20);
    let failure = usage.step_failure.unwrap();
    assert_eq!(failure.operation, "dict_lookup");
    assert_eq!(failure.line, 6);
    assert!(failure.requested_steps > failure.remaining_steps);
    assert_eq!(usage.steps + failure.remaining_steps as u64, 2_000_000);
}

#[test]
fn inserts_replacements_and_edits_keep_nested_alias_constraints() {
    for lines in [
        "stock['a'] = 0",
        "stock['b'] = 0",
        "edit stock['a'] as qty:\n        qty = 0\n    else:\n        return Err('missing')",
    ] {
        let src = format!(
            r#"type Qty = int in 1..=4
type Prices = Dict[str, Qty]
type Stock = Prices

fn main() -> Result[Unit, IoError] uses [console.write]:
    var stock: Stock = {{}}
    stock["a"] = 1
    {lines}
    return runtime.out.write("invalid")"#
        );
        let (err, _) = both(&src);
        assert!(err.unwrap_err().ends_with("type.expected Stock"));
    }
}

#[test]
fn indexed_writes_keep_the_whole_value_type_after_the_first_comma() {
    let source = r#"type Quantity = int in 0..=42
type Code = int in 1..=3
type Results = Dict[ str , Result[Quantity, Code] ]

fn main() -> Result[Unit, IoError] uses [console.write]:
    var results: Results = {}
    for i in 0..40:
        results[i -> str] = Ok(i)
    results["1"] = Err(1)
    results["new"] = Ok(42)
    return runtime.out.write("done")"#;
    assert_eq!(both(source).0.unwrap(), "done");
    for invalid in [
        source.replace("Ok(42)", "Ok(43)"),
        source.replace("Err(1)", "Err(4)"),
    ] {
        assert!(both(&invalid)
            .0
            .unwrap_err()
            .ends_with("type.expected Results"));
    }
}

#[test]
fn computed_keys_preserve_order_trace_and_the_single_evaluation_rule() {
    let source = r#"type Cursor:
    calls: int

fn Cursor.advance!() -> str:
    return "a"
        calls: self.calls + 1

fn inspect(n: int) -> int:
    examples:
        7 => 16
    var c = Cursor(0)
    var d = {}
    d["a"] = n
    let first = d[c.advance!()]
    let second = d.get(c.advance!()) else return 0
    if "a" in d:
        return first + second + c.calls
    return 0"#;
    let program = Script::parse(source).unwrap();
    let cases = program.test_typed_all().unwrap();
    assert!(cases[0].passed(), "{cases:?}");
    let why = program.why_example(cases[0].line).unwrap();
    assert!(!why.truncated);
    assert_eq!(why.actual, Value::Int(16));
}

#[test]
fn computing_read_only_keys_inline_does_not_copy_the_dictionary() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var d: Dict[str, int] = {}
    for n in 0..1000:
        d[n -> str] = n
    var total = 0
    for i in 0..1000:
        let key = i.to_json()
        let x = d.get(KEY) else return Err("missing")
        total = total + d[KEY] + x
    return runtime.out.write(total -> str)"#;
    for key in ["key", "i.to_json()"] {
        let (output, usage) = both(&source.replace("KEY", key));
        assert_eq!(output.unwrap(), "999000");
        assert!(usage.main_bytes < 4 << 20, "{key}: {usage:?}");
    }
}
