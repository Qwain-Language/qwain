use super::*;
use crate::script::Value;

#[test]
fn lower_reachable_calls_once_including_defaults_and_contracts() {
    let source = "fn f(n: int = a(0)) -> int where b(result) > 0:\n\
                  \treturn b(n)\n\
                  fn a(n: int) -> int:\n\
                  \treturn c(n)\n\
                  fn b(n: int) -> int:\n\
                  \treturn c(n)\n\
                  fn c(n: int) -> int:\n\
                  \treturn n + 1\n\
                  fn unused(n: int) -> int:\n\
                  \treturn unused(n)";
    let script = Script::parse(source).unwrap();
    let plan = script.typed("f").unwrap();
    assert_eq!(
        plan.callees().map(|p| p.name()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(Arc::ptr_eq(
        &plan.callees["a"].callees["c"],
        &plan.callees["b"].callees["c"]
    ));
    assert_eq!(plan.call(vec![]).unwrap(), Value::Int(2));
    assert!(plan.to_string().contains("calls b (line 5)"));
    assert!(script
        .typed("unused")
        .unwrap_err()
        .contains("typed.call_cycle"));
}

fn reject(source: &str, message: &str) {
    let script = Script::parse(source).unwrap();
    let error = script.typed("f").unwrap_err();
    assert!(error.contains(message), "expected {message}, got {error}");
}

#[test]
fn detect_cycles_even_in_a_default_or_dead_callee() {
    reject("fn f(n: int) -> int:\n\tif false:\n\t\treturn g(n)\n\treturn n\nfn g(n: int = f(0)) -> int:\n\treturn n", "typed.call_cycle");
    reject("fn f(n: int) -> int:\n\treturn g(n)\nfn g(n: int) -> int:\n\tif false:\n\t\tlet ys = [n, false]\n\treturn n", "5 typed.expected Int");
}

#[test]
fn depth_limit_counts_already_compiled_paths() {
    use std::fmt::Write;
    let mut source = String::from("fn f(n: int) -> int:\n\treturn a(n) + z0(n)\nfn a(n: int) -> int:\n\treturn aa(n)\nfn aa(n: int) -> int:\n\treturn n\n");
    // The dependency named "a" gets linked first, along a shorter path.
    for i in 0..44 {
        writeln!(source, "fn z{i}(n: int) -> int:\n\treturn z{}(n)", i + 1).unwrap();
    }
    source += "fn z44(n: int) -> int:\n\treturn a(n)\n";
    let script = Script::parse(&source).unwrap();
    assert_eq!(script.typed("f").unwrap().call_depth, MAX_CALL_DEPTH);
    source = source.replace(
        "fn z44(n: int) -> int:\n\treturn a(n)",
        "fn z44(n: int) -> int:\n\treturn z45(n)\nfn z45(n: int) -> int:\n\treturn a(n)",
    );
    reject(&source, "limit.calls");
}

#[test]
fn nominal_records_and_nested_lists_have_distinct_shapes() {
    let declarations = "type First:\n\tx: int\ntype Second:\n\tx: int\n";
    for body in [
        "fn f(item: First) -> Second:\n\treturn item",
        "fn f(items: List[First]) -> int:\n\treturn take(items)\nfn take(xs: List[Second]) -> int:\n\treturn 0",
        "fn f(xs: List[int]) -> int:\n\treturn Second(x: xs).x",
        "fn f(xs: List[First]) -> List[First]:\n\treturn [xs[0], Second(x: 0)]",
        "fn f(items: List[First]) -> int:\n\tfor item in items:\n\t\tlet other: Second = item\n\treturn 0",
    ] {
        reject(&format!("{declarations}{body}"), "typed.expected");
    }
    reject(&format!("{declarations}fn f(items: List[First]) -> int:\n\tfor item in items:\n\t\treturn item.unknown\n\treturn 0"), "name.unknown_field unknown");
}

#[test]
fn empty_lists_receive_context_and_records_support_block_construction() {
    let script = Script::parse(
        "import std.stats.count\n\
         type Row:\n\
         \tscore: int\n\
         fn f() -> Row:\n\
         \tlet items: List[Row] = []\n\
         \tlet row: Row\n\
         \t\tscore: size([]) + size(items) + size([Row(score: 2)])\n\
         \treturn row\n\
         fn size(rows: List[Row]) -> int:\n\
         \treturn count(rows)",
    )
    .unwrap();
    let result = script.call("f", vec![]).unwrap();
    assert_eq!(script.call_typed("f", vec![]).unwrap(), result);
    assert_eq!(
        result,
        Value::Record("Row".into(), vec![("score".into(), Value::Int(1))])
    );
}

#[test]
fn loop_lowering_checks_even_unvisited_bodies_and_iteration_shapes() {
    reject(
        "fn f(n: int) -> int:\n\tfor i in 0..n:\n\t\treturn i",
        "typed.missing_return",
    );
    reject(
        "fn f() -> int:\n\tfor i in 0..0:\n\t\treturn [i]\n\treturn 0",
        "typed.expected Int",
    );
    reject(
        "fn f() -> int:\n\tfor i in 0..:\n\t\treturn i\n\treturn 0",
        "loop.unbounded",
    );
    reject(
        "fn f(n: int) -> int:\n\tfor i in n:\n\t\treturn i\n\treturn 0",
        "typed.expected_list",
    );
    reject(
        "fn f(xs: List[int]) -> int:\n\tfor i, j in xs:\n\t\treturn j\n\treturn 0",
        "typed.loop_arity",
    );
}
