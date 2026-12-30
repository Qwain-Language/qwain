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
    let shared: Vec<_> = plan.callees().map(|p| p.plan().callees["c"]).collect();
    assert_eq!(shared[0], shared[1]);
    assert_eq!(plan.graph.len(), 4);
    assert_eq!(plan.call(vec![]).unwrap(), Value::Int(2));
    assert!(plan.to_string().contains("calls b (line 5)"));
    let recursive = script.typed("unused").unwrap();
    assert_eq!(recursive.graph.len(), 1);
    assert_eq!(recursive.plan().callees["unused"], recursive.index);
    let weak = std::sync::Arc::downgrade(&recursive.graph);
    drop(recursive);
    assert!(weak.upgrade().is_none());
}

fn reject(source: &str, message: &str) {
    let script = Script::parse(source).unwrap();
    let error = script.typed("f").unwrap_err();
    assert!(error.contains(message), "expected {message}, got {error}");
}

#[test]
fn link_defaults_and_check_even_dead_recursive_branches() {
    let source = "fn f(n: int) -> int:\n\tif false:\n\t\treturn g(n)\n\treturn n\nfn g(n: int = f(0)) -> int:\n\treturn n";
    let script = Script::parse(source).unwrap();
    let g = script.typed("f").unwrap().callees().next().unwrap();
    assert_eq!(g.call(vec![]).unwrap(), Value::Int(0));
    assert_eq!(g.callees().next().unwrap().name(), "f");
    assert_eq!(
        Script::parse(&source.replace("f(0)", "f(0) + [true]")).unwrap_err(),
        "5 type.arithmetic +",
    );
    assert_eq!(Script::parse("fn f(n: int) -> int:\n\treturn g(n)\nfn g(n: int) -> int:\n\tif false:\n\t\tlet ys = [n, [false][0]]\n\treturn n").unwrap_err(), "5 type.expected int");
}

#[test]
fn recursive_calls_have_fresh_slots_and_a_shared_depth_limit() {
    let src = "fn sum(n: int) -> int where result >= 0:
\tif n == 0:
\t\treturn 0
\tlet rest = sum(n - 1)
\treturn rest + n
fn even(n: int) -> bool:
\tif n == 0:
\t\treturn true
\treturn odd(n - 1)
fn odd(n: int) -> bool:
\tif n == 0:
\t\treturn false
\treturn even(n - 1)";
    let script = Script::parse(src).unwrap();
    for (name, expected) in [("sum", Value::Int(15)), ("even", Value::Bool(false))] {
        let plan = script.typed(name).unwrap();
        let limit = MAX_CALL_DEPTH as i64;
        let args = vec![Value::Int(limit - 1)];
        assert_eq!(
            plan.call(args.clone()).unwrap(),
            script.call(name, args).unwrap()
        );
        let args = vec![Value::Int(limit)];
        let error = script.call(name, args.clone()).unwrap_err();
        assert!(error.ends_with("limit.calls"), "{error}");
        assert_eq!(plan.call(args).unwrap_err(), error);
        assert_eq!(plan.call(vec![Value::Int(5)]).unwrap(), expected);
    }
    let broken = Script::parse(&src.replace("result >= 0", "result != 3")).unwrap();
    let inputs = vec![Value::Int(5)];
    let err = broken.call("sum", inputs.clone()).unwrap_err();
    assert!(err.contains("contract.failed sum"));
    assert_eq!(broken.call_typed("sum", inputs).unwrap_err(), err);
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
    assert_eq!(script.typed("f").unwrap().plan().call_depth, MAX_CALL_DEPTH);
    source = source.replace(
        "fn z44(n: int) -> int:\n\treturn a(n)",
        "fn z44(n: int) -> int:\n\treturn z45(n)\nfn z45(n: int) -> int:\n\treturn a(n)",
    );
    reject(&source, "limit.calls");
}

#[test]
fn repeated_type_parameters_share_the_expansion_budget() {
    let script = Script::parse("fn f() -> int:\n\treturn 1").unwrap();
    let mut budget = 4;
    assert_eq!(
        Type::expand(
            &script,
            "(T, T)",
            Some(&Type::Tuple(vec![Type::Int, Type::Bool])),
            &mut budget
        ),
        Err("limit.type_size".into())
    );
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
        let err = Script::parse(&format!("{declarations}{body}")).unwrap_err();
        assert!(err.contains("type.expected ") || err.contains("type.list_item "), "{err}");
    }
    assert_eq!(Script::parse(&format!("{declarations}fn f(items: List[First]) -> int:\n\tfor item in items:\n\t\treturn item.unknown\n\treturn 0")).unwrap_err(), "7 name.unknown_field unknown");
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
    assert_eq!(
        Script::parse("fn f(n: int) -> int:\n\tfor i in 0..n:\n\t\treturn i").unwrap_err(),
        "1 return.missing f",
    );
    assert_eq!(
        Script::parse("fn f() -> int:\n\tfor i in 0..0:\n\t\treturn [i]\n\treturn 0").unwrap_err(),
        "3 type.expected int",
    );
    for (header, expected) in [
        ("i in 0..", "2 loop.unbounded"),
        ("i in n", "2 type.iterable int"),
        ("i, j in xs", "2 loop.arity expected 1 got 2"),
    ] {
        let source = format!(
            "fn f(n: int, xs: List[int]) -> int:\n\tfor {header}:\n\t\treturn i\n\treturn 0"
        );
        assert_eq!(Script::parse(&source).unwrap_err(), expected);
    }
}

#[test]
fn multiple_roots_share_one_graph_and_resolve_imports_in_their_own_modules() {
    let tabs = concat!(
        "import saved.restore\n",
        "fn close(n: int) -> int:\n\treturn helper(n)\n",
        "fn next(n: int) -> int:\n\treturn helper(n) + 1\n",
        "fn helper(n: int) -> int:\n\treturn n - 1",
    );
    let saved = concat!(
        "pub fn restore(n: int) -> int:\n\treturn helper(n)\n",
        "fn helper(n: int) -> int:\n\treturn n + 4",
    );
    let source =
        Script::parse_project("tabs.qw", &[("tabs.qw", tabs), ("saved.qw", saved)]).unwrap();
    let entries = compile_roots(&source, &["restore", "next", "close"]).unwrap();
    assert_eq!(entries.len(), 3);
    let next = &entries["next"];
    let close = &entries["close"];
    let restore = &entries["restore"];
    assert_eq!(next.graph.len(), 5);
    assert!(std::sync::Arc::ptr_eq(&next.graph, &restore.graph));
    let helper = |p: &TypedFunction<'_>| p.plan().callees["helper"];
    assert_eq!(helper(next), helper(close));
    assert_ne!(helper(next), helper(restore));
    let weak = std::sync::Arc::downgrade(&next.graph);
    drop(entries);
    assert!(weak.upgrade().is_none());
    source
        .with_typed_functions(&["restore", "next", "close"], |call| {
            assert_eq!(call("restore", vec![Value::Int(3)])?, Value::Int(7));
            assert_eq!(call("close", vec![Value::Int(3)])?, Value::Int(2));
            assert_eq!(call("next", vec![Value::Int(3)])?, Value::Int(3));
            assert_eq!(
                call("helper", vec![Value::Int(3)]).unwrap_err(),
                "typed.not_selected"
            );
            Ok(())
        })
        .unwrap();
}
