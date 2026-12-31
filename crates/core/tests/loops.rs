use qwain_core::script::{
    Script,
    Value::{self, *},
    WhyAction,
};

const PODIUM: &str = include_str!("../../../examples/podium.qw");
const COUNTDOWN: &str = include_str!("../../../examples/countdown.qw");

fn same(source: &str, name: &str, args: Vec<Value>, expected: Value) {
    let script = Script::parse(source).unwrap();
    assert_eq!(script.call(name, args.clone()).unwrap(), expected);
    assert_eq!(script.call_typed(name, args).unwrap(), expected);
}

fn reject(source: &str, message: &str) {
    let error = Script::parse(source).unwrap_err();
    assert!(error.contains(message), "expected {message}, got {error}");
}

fn both_reject(source: &str, name: &str, args: Vec<Value>, message: &str) {
    let s = Script::parse(source).unwrap();
    for error in [s.call(name, args.clone()), s.call_typed(name, args)] {
        let e = error.unwrap_err();
        assert!(e.contains(message), "expected {message}, got {e}");
    }
}

#[test]
fn executable_examples_agree_and_keep_the_original_record() {
    for (source, count) in [(PODIUM, 11), (COUNTDOWN, 12)] {
        let s = Script::parse(source).unwrap();
        for rows in [s.test().unwrap(), s.test_typed_all().unwrap()] {
            assert_eq!(rows.len(), count);
            assert!(rows.iter().all(|row| row.passed()));
        }
    }
}

#[test]
fn flat_for_keeps_each_result_in_order_and_skips_empty_sources() {
    let src = "fn collect(xs: List[int]) -> List[int]:
    let results: List[int]
        for x in xs:
            x + 1
    return results";
    for len in 0..=4 {
        let xs = List((0..len).map(Int).collect());
        let expected = List((1..=len).map(Int).collect());
        same(src, "collect", vec![xs], expected);
    }
}

#[test]
fn loop_locals_expire_on_continue_and_break_and_restore_outer_names() {
    let source = "fn sum() -> int:
    var i = 30
    var base: int in 0..=8 = 5
    var total = 0
    for i in 0..6:
        let base = base + i
        if i == 1:
            continue
        var item = base
        item = item + 10
        if i == 4:
            break
        total = total + item
    base = base + 1
    i = i + 1
    return total + base + i";
    same(source, "sum", vec![], Int(87));
    let graph = Script::parse(source).unwrap().why_graph("sum()").unwrap();
    assert_eq!(graph.actual, Int(87));
    let captured: Vec<_> = graph
        .steps
        .iter()
        .filter(|s| s.line == 6 && matches!(&s.action, WhyAction::Bind(k) if k == "base"))
        .map(|s| s.value.clone().unwrap())
        .collect();
    assert_eq!(captured, [Int(5), Int(6), Int(7), Int(8), Int(9)]);
}

#[test]
fn a_zip_recreates_block_bindings_and_mutable_snapshots_for_each_result() {
    let source = "fn collect() -> List[int]:
    let values = [10]
    let result: List[int]
        for i, x in 0.., [2, 4, 8]:
            var values = values
            values.push!(x)
            let pos: int
                if i == 1:
                    0
                else:
                    1
            values[pos]
    return result";
    same(
        source,
        "collect",
        vec![],
        List(vec![Int(2), Int(10), Int(8)].into()),
    );
    reject(
        &source.replace(
            "var values = values",
            "let i = 0\n            var values = values",
        ),
        "name.duplicate_variable i",
    );
}

#[test]
fn a_block_binding_alone_requires_a_new_scope_on_every_row() {
    let source = "fn first(xs: List[int]) -> int:
    var n: int in 0..=3 = 2
    for x in xs:
        let n: int
            x + n
        if n > 3:
            return n
    n = n + 1
    return n";
    same(
        source,
        "first",
        vec![List(vec![Int(1), Int(1)].into())],
        Int(3),
    );
    same(
        source,
        "first",
        vec![List(vec![Int(0), Int(4)].into())],
        Int(6),
    );
    let invalid = source.replace("n = n + 1", "n = n + 2");
    both_reject(
        &invalid,
        "first",
        vec![List(vec![Int(1), Int(1)].into())],
        "type.expected int in 0..=3",
    );
}

#[test]
fn a_later_row_can_fail_after_an_earlier_assignment() {
    let src = "fn divide(xs: List[int]) -> int:
    var n = 24
    for x in xs:
        n = n // x
    return n";
    both_reject(
        src,
        "divide",
        vec![List(vec![Int(3), Int(0), Int(2)].into())],
        "runtime.division_by_zero",
    );
}

#[test]
fn empty_skips_the_body_and_first_does_not_consume_the_item() {
    let source = "agg total(n: int) -> int else None:
\tvar sum = 10 // first
\teach:
\t\tsum = sum + n
\treturn sum";
    same(
        source,
        "total",
        vec![List(vec![].into())],
        Variant("None".into(), vec![]),
    );
    same(
        source,
        "total",
        vec![List(vec![Int(2), Int(3)].into())],
        Variant("Some".into(), vec![Int(10)]),
    );
    reject(
        "fn f() -> int:\n\treturn first",
        "name.unknown_variable first",
    );
    reject("fn f() -> int else None:\n\treturn 1", "agg.outside");
}

#[test]
fn extrema_are_source_definitions_and_option_results_compose() {
    let src = "import std.stats.minimum
import std.stats.maximum
fn span(xs: List[int]) -> Option[int]:
\tlet low = minimum(xs) else return
\tlet high = maximum(xs) else return
\treturn Some(high - low)";
    same(
        src,
        "span",
        vec![List(vec![].into())],
        Variant("None".into(), vec![]),
    );
    same(
        src,
        "span",
        vec![List(vec![Int(8), Int(-2), Int(3)].into())],
        Variant("Some".into(), vec![Int(10)]),
    );
}

#[test]
fn contract_is_nominal_and_checks_narrowed_fields_and_hidden_names() {
    reject(
        &PODIUM.replace(
            "type Team @Scored:\n\tscore: Score",
            "type Team @Scored:\n\tscore: int",
        ),
        "contract.field Team.score",
    );
    reject(
        &PODIUM.replace("type Player @Scored:", "type Player:"),
        "contract.required Player @Scored",
    );
    reject(
        &PODIUM.replace("left.score", "left.appeals"),
        "contract.unknown_field Scored.appeals",
    );
    reject(
        &PODIUM.replace("T @Scored", "T @Missing"),
        "contract.unknown Missing",
    );
    reject(&PODIUM.replace("return best", "return 42"), "typed.");
}

#[test]
fn public_entry_points_check_untrusted_records_and_one_type_per_call() {
    let team = |n| {
        Record(
            "Team".into(),
            vec![("score".into(), Int(n)), ("appeals".into(), Int(1))],
        )
    };
    let player = Record(
        "Player".into(),
        vec![
            ("name".into(), Str("A".into())),
            ("team".into(), Str("B".into())),
            ("score".into(), Int(90)),
        ],
    );
    both_reject(
        PODIUM,
        "champion",
        vec![List(vec![team(101)].into())],
        "type.expected Team",
    );
    both_reject(
        PODIUM,
        "champion",
        vec![List(vec![team(99), player.clone()].into())],
        "type.generic_mismatch",
    );
    both_reject(
        PODIUM,
        "better",
        vec![team(90), player],
        "type.generic_mismatch",
    );
    both_reject(
        PODIUM,
        "champion",
        vec![List(vec![Int(9)].into())],
        "contract.required",
    );
}

#[test]
fn computed_list_keys_cost_the_same_list_reads_as_named_keys() {
    let xs = List((0..1000).map(Int).collect());
    for read in [
        "total = total + xs[i + 1]",
        "let j = i + 1\n\t\t\ttotal = total + xs[j]",
        "total = total + xs[next(i)]",
        "total = total + xs[(i * 2 + 2) // 2]",
    ] {
        let source = format!("fn next(i: int) -> int:\n\treturn i + 1\n\n\
            fn sum(xs: List[int]) -> int:\n\tvar total = 0\n\tfor k in 0..10:\n\t\tfor i in 0..999:\n\t\t\t{read}\n\treturn total");
        same(&source, "sum", vec![xs.clone()], Int(4_995_000));
    }
}

#[test]
fn an_index_that_mutates_the_list_runs_once_after_the_snapshot() {
    let source = "fn first(ignored: Unit) -> int:
    return 0

fn read() -> int:
    var xs = [3, 5]
    let before = xs[first(xs.insert!(0, 7))]
    return before * 100 + xs[0] * 10 + xs[1]";
    same(source, "read", vec![], Int(373));
    both_reject(
        "fn read(xs: List[int]) -> int:\n\treturn xs[0 + 1]",
        "read",
        vec![List(vec![Int(2)].into())],
        "bounds.index",
    );
}

#[test]
fn list_copies_and_nested_writes_are_isolated() {
    let s = Script::parse(include_str!("../../../examples/list-values.qw")).unwrap();
    for rows in [s.test().unwrap(), s.test_typed_all().unwrap()] {
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|row| row.passed()));
    }
    let src = "fn f(i: int, j: int) -> int:
    var m: List[List[int in 0..5]] = [[1, 2], [3, 4]]
    m[i][j] = 9
    return m[1][1]";
    both_reject(src, "f", vec![Int(0), Int(0)], "type.expected");
    both_reject(src, "f", vec![Int(2), Int(0)], "bounds.index");
    both_reject(src, "f", vec![Int(1), Int(2)], "bounds.index");
    reject(&src.replace("var m:", "let m:"), "edit.immutable m");
}

#[test]
fn zero_and_last_tick_do_not_read_past_the_end() {
    let src = "fn read(xs: List[int], ticks: int) -> int:
\tvar i = 0
\twhile xs[i] > 0 limit ticks:
\t\ti = i + 1
\t\tcontinue
\telse:
\t\treturn i
\treturn -1";
    same(src, "read", vec![List(vec![].into()), Int(0)], Int(0));
    same(src, "read", vec![List(vec![Int(1)].into()), Int(1)], Int(1));
    both_reject(
        src,
        "read",
        vec![List(vec![].into()), Int(-1)],
        "type.expected int in 0..",
    );
}

#[test]
fn limit_is_evaluated_once_and_inner_break_skips_only_its_else() {
    let src = "fn count() -> int:
\tvar ticks = 3
\tvar n = 0
\twhile true limit ticks:
\t\tticks = 0
\t\twhile true:
\t\t\tn = n + 1
\t\t\tbreak
\t\telse:
\t\t\treturn -1
\telse:
\t\tn = n + 10
\treturn n";
    same(src, "count", vec![], Int(13));
    same(
        "fn f() -> int:\n\twhile true:\n\t\treturn 9\n\treturn 0",
        "f",
        vec![],
        Int(9),
    );
}

#[test]
fn control_transfer_is_lexical_and_patterns_do_not_escape() {
    reject("fn f() -> int:\n\tcontinue\n\treturn 0", "loop.outside");
    reject("fn f() -> int:\n\tbreak\n\treturn 0", "loop.outside");
    reject(
        "fn f() -> int:\n\twhile true:\n\t\tbreak 3\n\treturn 0",
        "loop.break_value",
    );
    reject(
        "fn f() -> int:\n\tlet n: int\n\t\twhile true:\n\t\t\tbreak 3\n\treturn n",
        "loop.missing_else",
    );
    reject(
        "fn f(xs: List[int]) -> int:\n\twhile Some(let x) = xs.get(0):\n\t\tbreak\n\treturn x",
        "name.unknown_variable x",
    );
}

#[test]
fn pattern_copies_use_the_same_memory_budget() {
    let src = "fn f(xs: List[str]) -> int:
\twhile Some(let val) = xs.get(0) limit 2300:
\t\tcontinue
\treturn 0";
    both_reject(
        src,
        "f",
        vec![List(vec![Str("a".repeat(10_000))].into())],
        "limit.memory",
    );
}

#[test]
fn explicit_option_constructors_respect_call_depth() {
    for value in ["Some(42)", "None"] {
        let src = format!(
            "fn f(n: int) -> Option[int]:\n\tif n == 0:\n\t\treturn {value}\n\treturn f(n - 1)"
        );
        both_reject(&src, "f", vec![Int(47)], "limit.calls");
        let s = Script::parse(&src).unwrap();
        assert_eq!(
            s.call("f", vec![Int(46)]).unwrap(),
            s.call_typed("f", vec![Int(46)]).unwrap()
        );
    }
}
