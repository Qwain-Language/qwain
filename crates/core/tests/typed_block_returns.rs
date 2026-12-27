use qwain_core::script::{FileHost, MemoryProfile, Script, Usage, Value};
use std::io::BufRead;

struct Meter<'a>(&'a mut Usage, &'a mut MemoryProfile);

impl FileHost for Meter<'_> {
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        Some(self.1)
    }

    fn report_usage(&mut self, usage: Usage) {
        *self.0 = usage;
    }

    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        panic!("no file effects in block tests")
    }
}

fn compare(source: &str, expected: Result<&str, &str>) {
    let program = Script::parse(source).unwrap();
    let mut plain = Usage::default();
    let mut typed = Usage::default();
    let mut plain_lines = MemoryProfile::default();
    let mut typed_lines = MemoryProfile::default();
    let output = program.run_with_host(&[], Meter(&mut plain, &mut plain_lines));
    assert_eq!(
        output.as_deref().map_err(String::as_str),
        expected,
        "{source}"
    );
    let actual = program.run_typed_with_host(&[], Meter(&mut typed, &mut typed_lines));
    assert_eq!(actual, output, "{source}");
    assert_eq!(typed, plain, "{source}");
    assert_eq!(typed_lines, plain_lines, "{source}");
}

#[test]
fn nested_guard_exits_only_the_current_call_and_skips_the_block_tail() {
    let source = r#"fn pick(input: Option[int]) -> int:
    let value: int
        let x: int
            while true:
                let n = input else return 7
                break n
            else: 0
        x + 1
    return value

fn main() -> Result[Unit, IoError] uses [console.write]:
    let a = pick(None)
    let b = pick(Some(8))
    return runtime.out.write("{a} {b}")"#;
    compare(source, Ok("7 9"));
    let skipped = source
        .replace("x + 1", "1 // 0")
        .replace("pick(Some(8))", "pick(None)");
    compare(&skipped, Ok("7 7"));
}

#[test]
fn chosen_branches_and_loop_fallback_forward_early_returns() {
    let source = r#"fn pick() -> int:
    let value: int
        while false:
            break 1
        else:
            if true:
                match Some(7):
                    Some(let n) if n > 0:
                        let x: int
                            while true:
                                return 7
                            else: 0
                        x
                    else => 2
            else:
                3
    return value

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(pick() -> str)"#;
    compare(source, Ok("7"));
    compare(&source.replace("n > 0", "n < 0"), Ok("2"));
    compare(&source.replace("if true", "if false"), Ok("3"));
    let literal = source
        .replace("Some(7)", "7")
        .replace("Some(let n) if n > 0", "7");
    compare(&literal, Ok("7"));
}

#[test]
fn early_return_discards_a_partial_collection_without_charging_the_finished_list() {
    let source = r#"fn pick(stop: int) -> int:
    let values: List[int]
        for i in [1, 2, 3]:
            let x: int
                while i == stop:
                    return i
                else: i + 10
            x
    return values[2]

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(pick(2) -> str)"#;
    compare(source, Ok("2"));
    compare(&source.replace("pick(2)", "pick(0)"), Ok("13"));
}

#[test]
fn terminal_branches_forward_the_function_return_even_without_a_value() {
    let src = r#"fn choose(n: int) -> int:
    let price: int
        let value = 2 * n
        if value > 0:
            return value
        else:
            match Some(n):
                Some(let x) if x < 0 => return 7
                else => 1
    return price + 10

fn main() -> Result[Unit, IoError] uses [console.write]:
    let a = choose(3)
    let b = choose(-2)
    let c = choose(0)
    return runtime.out.write("{a} {b} {c}")"#;
    compare(src, Ok("6 7 11"));
    let direct = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let unused: int
        return runtime.out.write("4")
    return runtime.out.write("skipped")"#;
    compare(direct, Ok("4"));
    let literal = src
        .replace("Some(n)", "n")
        .replace("Some(let x) if x < 0", "-2");
    compare(&literal, Ok("6 7 11"));
}

#[test]
fn while_value_and_its_fallback_keep_their_lexical_exit_and_loop_counters() {
    let src = r#"fn choose(n: int) -> int:
    let price: int
        while true limit 1:
            let local: int
                if n == 1:
                    break 9
                else:
                    continue
            break local
        else:
            match n:
                2 => return 12
                else:
                    let k = n + 4
                    while k < 0:
                        return 27
                    else: k
    return price + 10

fn main() -> Result[Unit, IoError] uses [console.write]:
    let a = choose(1)
    let b = choose(2)
    let c = choose(3)
    let d = choose(-6)
    return runtime.out.write("{a} {b} {c} {d}")"#;
    compare(src, Ok("19 12 17 27"));
}

#[test]
fn a_non_unit_binding_needs_a_value_on_every_path_that_continues() {
    let src = "fn choose(n: int) -> int:\n    let answer: int\n        if n > 0:\n            return n\n    return answer";
    let script = Script::parse(src).unwrap();
    assert_eq!(
        script.call("choose", vec![Value::Int(2)]),
        Ok(Value::Int(2))
    );
    let error = script.typed("choose").err().unwrap();
    assert_eq!(
        error,
        "3 typed.initializer (add an else branch that yields int or exits)"
    );
}

#[test]
fn a_nested_last_statement_can_skip_break_or_yield_to_the_outer_collection() {
    let src = r#"import std.stats.sum
fn main() -> Result[Unit, IoError] uses [console.write]:
    let values: List[int]
        for i in 0..5:
            let price: int
                if i == 2:
                    continue
                else:
                    i + 1
            while i < 2 limit 1:
                continue
            else:
                if i == 4:
                    break
                else:
                    price
    return runtime.out.write(sum(values) -> str)"#;
    compare(src, Ok("7"));
    compare(&src.replace("if i == 4:", "if i == 0:"), Ok("0"));
    compare(
        &src.replace(
            "while i < 2 limit 1:\n                continue",
            "while i < 2:\n                break",
        ),
        Ok("4"),
    );
}

const METHOD: &str = r#"type Code = int in 1..=4
type Outcome = Result[int, Code]
type Counter:
    x: int
fn Counter.set!(n: int = 7) -> Outcome where after.x == n:
    let k: int
        let v: int
            while true:
                let response: Result[int, int] = Ok(n)
                return response
                    x: n
            else: 0
        v
    return Ok(k)

fn main() -> Result[Unit, IoError] uses [console.write]:
    var obj = Counter(0)
    let value = obj.set!() else 0
    return runtime.out.write("{value} {obj.x}")"#;

#[test]
fn returned_update_is_committed_only_after_result_and_contract_checks() {
    compare(METHOD, Ok("7 7"));
    for (from, to, error) in [
        ("Ok(n)", "Err(n)", "10 type.expected Outcome"),
        ("Ok(n)", "Err(3)", "10 edit.invalid_return"),
        ("x: n", "x: 0", "5 contract.failed Counter.set!"),
    ] {
        let source = METHOD.replace(from, to);
        compare(&source, Err(error));
        let program = Script::parse(&source).unwrap();
        let plan = program.typed("Counter.set!").unwrap();
        let initial = Value::Record("Counter".into(), vec![("x".into(), Value::Int(0))]);
        let mut receiver = initial.clone();
        assert_eq!(plan.call_method(&mut receiver, vec![]).unwrap_err(), error);
        assert_eq!(receiver, initial);
    }
}
