use qwain_core::script::{Explanation, Script, Value, WhyAction};
use std::collections::BTreeSet;

const CHECKOUT: &str = include_str!("../../../examples/shop/checkout.qw");
const STOCK: &str = include_str!("../../../examples/warehouse.qw");
const HOLD: &str = "Stock(free: 10, held: 2).reserve!(3)";
const REFUSED: &str = "Stock(free: 10, held: 2).reserve!(11)";

#[test]
fn list_and_matrix_writes_retain_the_decision_that_caused_them() {
    for (initial, write, read) in [
        ("[[0, 0]]", "m[0][i] = v", "m[0][i]"),
        ("[0, 0]", "m[i] = v", "m[i]"),
        ("[0]", "m.push!(v)", "m.get(i) else 0"),
    ] {
        let src = format!(
            "fn choose(i: int, v: int, yes: bool) -> int:\n\tvar m = {initial}\n\tif yes:\n\t\t{write}\n\tlet answer = {read}\n\treturn answer\n"
        );
        let code = Script::parse(&src).unwrap();
        let pair = code
            .why_compare_views("choose(1,7,true)", "choose(1,7,false)", None)
            .unwrap();
        let (yes, no) = pair.decision.unwrap();
        assert_eq!(pair.left.actual, Value::Int(7));
        assert_eq!(pair.right.actual, Value::Int(0));
        assert_eq!(pair.left.steps[yes - 1].value, Some(Value::Bool(true)));
        assert_eq!(pair.right.steps[no - 1].value, Some(Value::Bool(false)));
        let steps = pair.left.slice(Some("m")).unwrap();
        let step = steps.last().unwrap();
        assert_eq!(step.action, WhyAction::Update("m".into()));
        assert!(step.node.as_ref().unwrap().control.contains(&yes));
        assert!(steps
            .iter()
            .any(|s| s.action == WhyAction::Input("v".into())));
        check_edges(&pair.left, None);
    }
}

#[test]
fn edit_traces_the_lookup_on_both_paths_and_preserves_a_shadowed_local() {
    let code = Script::parse(concat!(
        "fn change(i: int, value: int) -> int:\n",
        "\tvar grid = [[0]]\n\tlet row = 99\n",
        "\tedit grid[i] as row:\n\t\trow[0] = value\n",
        "\telse:\n\t\treturn -1\n\treturn grid[0][0]\n",
        "fn early(i: int, x: int) -> int:\n",
        "\tvar m = [42]\n\tlet a = x\n",
        "\tedit m[i] as a:\n\t\treturn a\n\telse:\n\t\treturn -1\n",
    ))
    .unwrap();
    let pair = code
        .why_compare_views("change(0,7)", "change(1,7)", None)
        .unwrap();
    let (found, missed) = pair.decision.unwrap();
    for (r, id, answer) in [(&pair.left, found, 7), (&pair.right, missed, -1)] {
        assert_eq!(r.actual, Value::Int(answer));
        assert_eq!(r.steps[id - 1].action, WhyAction::Edit("row".into()));
        assert!(r
            .slice(None)
            .unwrap()
            .iter()
            .any(|s| s.action == WhyAction::Input("i".into())));
        check_edges(r, None);
    }
    let update = pair.left.slice(Some("grid")).unwrap();
    assert_eq!(update.last().unwrap().line, 4);
    assert!(update.iter().all(|s| s.value != Some(Value::Int(99))));
    let early = code.why_view("early(0,17)").unwrap();
    let alias = early.slice(Some("a")).unwrap();
    assert_eq!(alias.last().unwrap().value, Some(Value::Int(42)));
    assert!(alias.iter().all(|s| s.value != Some(Value::Int(17))));
}

#[test]
fn record_writes_replace_just_the_changed_field_producer() {
    let code = Script::parse(concat!(
        "type Pair:\n\tleft: int\n\tright: int\n",
        "fn assign(x: int, y: int) -> int:\n\tvar p = Pair(x, y)\n",
        "\tp.left = 7\n\tlet other = p.right\n\treturn p.left\n",
    ))
    .unwrap();
    let r = code.why_view("assign(10,20)").unwrap();
    let changed = r.slice(None).unwrap();
    assert_eq!(r.actual, Value::Int(7));
    assert!(changed
        .iter()
        .any(|s| s.action == WhyAction::Assign("p.left".into())));
    assert!(!changed
        .iter()
        .any(|s| matches!(s.action, WhyAction::Input(_))));
    let other = r.slice(Some("other")).unwrap();
    assert!(other
        .iter()
        .any(|s| s.action == WhyAction::Input("y".into())));
    assert!(!other
        .iter()
        .any(|s| s.action == WhyAction::Input("x".into())));
    check_edges(&r, None);
}

#[test]
fn record_initializers_keep_only_the_selected_field_dependencies() {
    for init in [
        "let p = Pair(n, y, 0)",
        "let p: Pair\n\t\tleft: n\n\t\tright: y\n\t\tz: 0",
        "let p = Pair(right: y, left: n)",
        "let p = Outer(Pair(n, y), 2).inner",
        "let base = Pair(n, y)\n\tlet p = Pair(..base)",
        "let base = Pair(n, y)\n\tlet p = Pair(..base, left: 3)",
        "let base = Pair(n, y)\n\tlet p: Pair\n\t\t..base\n\t\tleft: 3",
    ] {
        let src = format!(
            "type Pair:\n\tleft: int\n\tright: int\n\tz: int = 0\n\
             type Outer:\n\tinner: Pair\n\tcount: int\n\
             fn choose(flag: bool, y: int) -> int:\n\tlet n = if flag: 1 else: 2\n\
             \t{init}\n\tvar q = p\n\tq.left = 7\n\treturn q.right\n"
        );
        let code = Script::parse(&src).unwrap();
        let pair = code
            .why_compare_views("choose(true,4)", "choose(false,9)", None)
            .unwrap();
        assert_eq!(pair.decision, None, "{init}");
        for (report, answer) in [(&pair.left, 4), (&pair.right, 9)] {
            assert_eq!(report.actual, Value::Int(answer));
            let inputs: Vec<_> = report
                .slice(None)
                .unwrap()
                .into_iter()
                .filter_map(|s| match &s.action {
                    WhyAction::Input(name) => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(inputs, ["y"]);
            check_edges(report, None);
        }
    }
}

#[test]
fn omitted_record_parameters_trace_earlier_inputs_before_evaluating_defaults() {
    let src = r#"type Pair:
    left: int
    right: int = left + 1

fn choose(flag: bool, y: int, p: Pair = Pair(y)) -> int:
    return p.right"#;
    for (default, left, right) in [("Pair(y)", 5, 10), ("Pair(if flag: 1 else: 2, y)", 4, 9)] {
        let code = Script::parse(&src.replace("Pair(y)", default)).unwrap();
        let pair = code
            .why_compare_views("choose(true,4)", "choose(false,9)", None)
            .unwrap();
        assert_eq!(pair.decision, None);
        for (report, expected) in [(&pair.left, left), (&pair.right, right)] {
            assert_eq!(report.actual, Value::Int(expected));
            let slice = report.slice(None).unwrap();
            assert!(slice
                .iter()
                .any(|s| s.action == WhyAction::Input("y".into())));
            assert!(!slice
                .iter()
                .any(|s| s.action == WhyAction::Input("flag".into())));
            check_edges(report, None);
        }
    }
}

#[test]
fn selecting_a_record_keeps_the_guard_and_only_the_read_field() {
    let src = r#"type Pair:
    left: int
    right: int
fn choose(flag: bool, y: int) -> int:
    let n = if flag: 1 else: 2
    let p = if y > 0: Pair(n, y) else: Pair(2, 0)
    return p.right"#;
    let compare = |src: &str| {
        Script::parse(src)
            .unwrap()
            .why_compare_views("choose(true,4)", "choose(false,9)", None)
            .unwrap()
    };
    let pair = compare(src);
    assert_eq!(pair.decision, None);
    for report in [&pair.left, &pair.right] {
        let slice = report.slice(None).unwrap();
        assert!(slice
            .iter()
            .any(|s| s.action == WhyAction::Select && s.line == 6));
        assert!(slice.iter().all(|s| s.line != 5));
        assert!(!slice
            .iter()
            .any(|s| s.action == WhyAction::Input("flag".into())));
    }
    let pair = compare(&src.replace("y > 0", "flag"));
    let (a, b) = pair.decision.unwrap();
    assert_eq!(pair.left.steps[a - 1].line, 6);
    assert_eq!(pair.right.steps[b - 1].line, 6);
    for (report, answer) in [(&pair.left, 4), (&pair.right, 0)] {
        assert_eq!(report.actual, Value::Int(answer));
        let slice = report.slice(None).unwrap();
        assert!(slice
            .iter()
            .any(|s| s.action == WhyAction::Input("flag".into())));
        assert_eq!(
            slice
                .iter()
                .any(|s| s.action == WhyAction::Input("y".into())),
            answer == 4
        );
        check_edges(report, None);
    }
}

#[test]
fn a_record_from_an_if_block_keeps_the_branch_without_its_sibling_input() {
    let src = r#"type Pair:
    left: int
    right: int
fn choose(flag: bool, y: int) -> int:
    let p: Pair
        if flag:
            Pair(0, y)
        else:
            Pair(y, 0)
    return p.right"#;
    let code = Script::parse(src).unwrap();
    let pair = code
        .why_compare_views("choose(true,4)", "choose(false,9)", None)
        .unwrap();
    let (a, b) = pair.decision.unwrap();
    for (report, branch, expected) in [(&pair.left, a, 4), (&pair.right, b, 0)] {
        assert_eq!(report.steps[branch - 1].line, 6);
        assert_eq!(report.actual, Value::Int(expected));
        let slice = report.slice(None).unwrap();
        assert!(slice
            .iter()
            .any(|s| s.action == WhyAction::Input("flag".into())));
        assert_eq!(
            slice
                .iter()
                .any(|s| s.action == WhyAction::Input("y".into())),
            expected == 4
        );
        check_edges(report, None);
    }
}

#[test]
fn nested_field_reads_retain_the_branch_and_the_default_input() {
    let src = r#"type Pair:
    left: int
    right: int = left + 1

type Outer:
    pair: Pair

fn build(flag: bool, y: int) -> Outer:
    if flag:
        return Outer(Pair(y))
    else:
        return Outer(Pair(0))

fn choose(flag: bool, y: int) -> int:
    let record = build(flag, y)
    let copy = Outer(..record)
    return copy.pair.right"#;
    let code = Script::parse(src).unwrap();
    let pair = code
        .why_compare_views("choose(true,4)", "choose(false,9)", None)
        .unwrap();
    let (a, b) = pair.decision.unwrap();
    for (report, branch, expected, reads_y) in
        [(&pair.left, a, 5, true), (&pair.right, b, 1, false)]
    {
        assert_eq!(report.actual, Value::Int(expected));
        assert_eq!(report.steps[branch - 1].action, WhyAction::Branch);
        let selected = report.slice(None).unwrap();
        assert_eq!(
            selected
                .iter()
                .any(|s| s.action == WhyAction::Input("y".into())),
            reads_y
        );
        check_edges(report, None);
    }
}

#[test]
fn folded_assignments_pay_the_same_name_budget_as_plain_ones() {
    let f = "f".repeat(100);
    let x = "x".repeat(100);
    for expression in ["i", "i + 1"] {
        // 5,240 iterations leave room for a 75-byte name at exactly 1 MiB.
        for length in [75, 76] {
            let z = "z".repeat(length);
            let src = format!(
                "fn {f}(n: int) -> int:\n\tvar {x} = 0\n\tlet {z} = 0\n\tfor i in 0..n:\n\t\t{x} = {expression}\n\treturn {x}\n"
            );
            let r = Script::parse(&src)
                .unwrap()
                .why_view(&format!("{f}(5240)"))
                .unwrap();
            assert_eq!(r.truncated, length > 75);
            if r.truncated {
                assert_eq!(r.views(None).unwrap_err(), "why.incomplete_trace");
            } else {
                check_edges(&r, None);
            }
        }
    }
}

#[test]
fn automatic_reports_keep_early_guards_and_only_check_short_repairs() {
    let src = "fn fee(n: int) -> int:
    examples:
        0 => 0
        200 => 200
    var total = 0
    if n > 0:
        for i in 0..n:
            total = total + 1
    else:
        return 5
    return total";
    let script = Script::parse(src).unwrap();
    let short = script.why_auto("fee(0)").unwrap();
    assert!(short.failed() && !short.is_long() && !short.suggestions.is_empty());
    let long = script.why_auto("fee(200)").unwrap();
    assert!(long.is_long() && !long.failed());
    let views = long.views(None).unwrap();
    let ids = views.overview();
    assert!(ids.len() <= 7 && ids.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(ids.last(), Some(&long.steps.len()));
    assert!(ids.iter().all(|i| views.selected.contains(i)));
    assert!(ids.contains(&views.decisions[0]));
    assert!(views.decisions[0] < 128);
    let late = script.why_auto("fee(8188)").unwrap();
    assert_eq!(late.steps.len(), 8192);
    assert!(!late.truncated);
    check_edges(&late, None);
    let limited = script.why_auto("fee(8189)").unwrap();
    assert!(limited.truncated && limited.steps.is_empty() && limited.suggestions.is_empty());
    assert_eq!(limited.views(None).unwrap_err(), "why.incomplete_trace");
}

#[test]
fn automatic_reports_drop_oversize_labels_and_skip_long_boundary_fixes() {
    let code = format!(
        "fn work(n: int) -> int:\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x +{}1\n\treturn x\n",
        " ".repeat(300)
    );
    let script = Script::parse(&code).unwrap();
    let limited = script.why_auto("work(3800)").unwrap();
    assert_eq!(limited.actual, Value::Int(3800));
    assert!(limited.truncated && limited.steps.is_empty());
    assert_eq!(
        script.why_view("work(3800)").unwrap_err(),
        "why.incomplete_trace"
    );

    let boundary = Script::parse(
        "fn late(n: int) -> int:\n\texamples:\n\t\t160 => 1\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x + 1\n\tif x > 160:\n\t\treturn 1\n\treturn 0",
    ).unwrap();
    let failed = boundary.why_auto("late(160)").unwrap();
    assert!(failed.failed() && failed.is_long() && !failed.truncated);
    assert!(failed.suggestions.is_empty());
}

#[test]
fn views_retain_long_loops_and_fail_closed_on_overflow() {
    let code = Script::parse(
        "fn total(n: int) -> int:\n\texamples:\n\t\t4200 => 4200\n\tvar x = 0\n\tfor i in 0..n:\n\t\tx = x + 1\n\treturn x\n",
    ).unwrap();
    for r in [
        code.why_selection("@3").unwrap(),
        code.why_view("total(4200)").unwrap(),
    ] {
        assert_eq!(r.actual, Value::Int(4200));
        assert!(!r.truncated && !r.failed());
        let view = r.views(None).unwrap();
        assert_eq!(view.roots, [r.steps.len()]);
        assert!(view.selected.len() > 4200);
        assert_eq!(r.views(Some("#4000")).unwrap().roots, [4000]);
        check_edges(&r, None);
    }
    let r = code.why_view("total(9000)").unwrap();
    assert_eq!(r.actual, Value::Int(9000));
    assert!(r.truncated);
    assert_eq!(r.views(None).unwrap_err(), "why.incomplete_trace");
    assert_eq!(
        code.why_compare_views("total(1)", "total(9000)", None)
            .unwrap_err(),
        "why.incomplete_trace"
    );
}

#[test]
fn comparisons_align_late_iterations_by_occurrence() {
    let code = Script::parse(
        "fn find(key: int) -> int:\n\tfor i in 0..400:\n\t\tif i == key:\n\t\t\treturn i\n\treturn -1\n",
    ).unwrap();
    let pair = code
        .why_compare_views("find(330)", "find(350)", None)
        .unwrap();
    let (a, b) = pair.decision.unwrap();
    assert!(a > 128 && b > 128);
    assert_eq!(pair.left.steps[a - 1].value, Some(Value::Bool(true)));
    assert_eq!(pair.right.steps[b - 1].value, Some(Value::Bool(false)));
    assert_eq!(
        pair.left.steps[a - 1].operation.as_ref().unwrap().left,
        Some(Value::Int(330))
    );
    assert_eq!(
        pair.right.steps[b - 1].operation.as_ref().unwrap().left,
        Some(Value::Int(330))
    );
    // Each prior failed early return guards the remaining iterations.
    // This dense path hits the edge budget well before the event budget.
    let dense = code.why_view("find(390)").unwrap();
    assert!(dense.steps.len() < 400 && dense.truncated);
    assert_eq!(dense.views(None).unwrap_err(), "why.incomplete_trace");
}

#[test]
fn views_keep_independent_decisions_and_original_ids_even_with_a_focus() {
    let report = Script::parse(CHECKOUT)
        .unwrap()
        .why_graph("checkout(25,4)")
        .unwrap();
    let all = report.views(None).unwrap();
    assert_eq!(all.decisions, [4, 7]);
    assert_eq!(all.roots, [11]);
    assert_eq!(all.layers, [vec![1, 2], vec![3], vec![6, 9], vec![11]]);
    let delivery = report.views(Some("delivery")).unwrap();
    assert_eq!(delivery.decisions, [7]);
    assert_eq!(delivery.selected, [1, 2, 3, 7, 8, 9]);
    assert_eq!(delivery.layers, [vec![1, 2], vec![3], vec![9]]);
    assert_eq!(report.steps.len(), 11);
    assert_eq!(report.views(Some("#4")).unwrap().roots, [4]);
    assert_eq!(
        report.views(Some("missing")).unwrap_err(),
        "why.unknown_focus missing"
    );
}

#[test]
fn xor_views_preserve_both_neurons_and_the_output_threshold() {
    let code = Script::parse(include_str!("../../../examples/why-xor/xor.qw")).unwrap();
    let pair = code
        .why_compare_selections("@9", "predict(1,1,1,-2,0)")
        .unwrap();
    assert_eq!(pair.decision, Some((19, 19)));
    assert_eq!(pair.left.actual, Value::Int(1));
    assert_eq!(pair.right.actual, Value::Int(0));
    for r in [&pair.left, &pair.right] {
        let view = r.views(None).unwrap();
        assert_eq!(
            view.layers,
            [vec![1, 2, 3, 4, 5], vec![9, 14], vec![18], vec![21]]
        );
        assert_eq!(view.decisions, [19]);
        assert_eq!(view.selected.len(), 21);
        assert!(!r.failed());
    }
}

#[test]
fn view_indexes_require_a_complete_recording_and_drop_dead_assignments() {
    let s = Script::parse("fn f(x: int) -> int:\n\tvar y = x + 1\n\ty = 5\n\treturn y").unwrap();
    let mut r = s.why_graph("f(1)").unwrap();
    let view = r.views(None).unwrap();
    assert!(view.decisions.is_empty());
    assert!(view.selected.len() < r.steps.len());
    assert!(view.selected.iter().all(|i| !matches!(
        r.steps[i - 1].action,
        WhyAction::Input(_) | WhyAction::Bind(_)
    )));
    r.truncated = true;
    assert_eq!(r.views(None).unwrap_err(), "why.incomplete_trace");
    r.truncated = false;
    r.steps[0].node.as_mut().unwrap().data.push(10_000);
    assert_eq!(r.views(None).unwrap_err(), "why.invalid_graph");
}

#[test]
fn state_roots_and_exact_oracles_survive_view_selection() {
    let r = Script::parse(STOCK).unwrap().why_graph(HOLD).unwrap();
    assert_eq!(r.views(None).unwrap().roots.len(), 3);
    let held = r.views(Some("after.held")).unwrap();
    assert_eq!(held.roots.len(), 1);
    assert!(
        matches!(&r.steps[held.roots[0]-1].action,WhyAction::After(field) if field.name == "held")
    );
    let s = Script::parse("fn f(x: int) -> int:\n\texamples:\n\t\t1 => 1\n\t\t1 => 2\n\treturn x")
        .unwrap();
    let pair = s.why_compare_selections("@3", "@4").unwrap();
    assert!(!pair.changed && !pair.left.failed() && pair.right.failed());
    assert_eq!(pair.decision, None);
}

fn check_edges(report: &Explanation, name: Option<&str>) {
    let mut seen = BTreeSet::new();
    for step in report.slice(name).unwrap() {
        let node = step.node.as_ref().unwrap();
        for edge in node.data.iter().chain(&node.control) {
            assert!(seen.contains(edge) && *edge < node.id, "{node:?}");
        }
        assert!(seen.insert(node.id));
    }
}

#[test]
fn slice_keeps_values_and_early_returns_only_on_the_selected_path() {
    let code = Script::parse(CHECKOUT).unwrap();
    let r = code.why_graph("checkout(25,4)").unwrap();
    let delivery = r.slice(Some("delivery")).unwrap();
    assert!(r
        .slice(None)
        .unwrap()
        .iter()
        .any(|s| s.function == "discount"));
    assert!(!delivery.iter().any(|s| s.function == "discount"));
    assert_eq!(delivery.len(), 6);
    assert_eq!(delivery[2].node.as_ref().unwrap().data, vec![1, 2]);
    assert_eq!(delivery[4].node.as_ref().unwrap().control, vec![7]);
    assert_eq!(delivery[5].value, Some(Value::Int(5)));
    assert_eq!(r.actual, Value::Int(105));
    assert_eq!(r.actual, code.why("checkout(25,4)").unwrap().actual);
    check_edges(&r, None);
    check_edges(&r, Some("delivery"));
    assert!(r.slice(Some("undefined")).is_err());
    assert_eq!(r.slice(Some("#3")).unwrap().len(), 3);
}

#[test]
fn only_live_versions_contribute_to_the_selected_value() {
    let code=Script::parse("fn f(x: int) -> int:\n\tvar y = x + 5\n\ty = 10\n\tif x > 0:\n\t\tlet y = x + 100\n\treturn y\n").unwrap();
    let r = code.why_graph("f(1)").unwrap();
    let steps = r.slice(None).unwrap();
    assert_eq!(steps.iter().map(|s| s.line).collect::<Vec<_>>(), [3, 6]);
    assert_eq!(r.actual, Value::Int(10));
    let code = Script::parse(
        "fn f(n: int) -> int:\n\tvar a = 0\n\tfor i in 0..n:\n\t\ta = a + i\n\treturn a\n",
    )
    .unwrap();
    let r = code.why_graph("f(4)").unwrap();
    let steps = r.slice(None).unwrap();
    assert_eq!(steps.iter().filter(|s| s.line == 4).count(), 4);
    assert_eq!(r.actual, Value::Int(6));
    check_edges(&r, None);
    let r = code.why_graph("f(200)").unwrap();
    assert!(r.truncated);
    assert_eq!(r.actual, Value::Int(19900));
    assert_eq!(r.slice(None).unwrap_err(), "why.incomplete_trace");
}

#[test]
fn repeated_calls_use_position_and_bind_named_arguments_independently() {
    let code=Script::parse("fn first(a: int, b: int) -> int:\n\treturn a\n\nfn f(x: int, y: int) -> int:\n\tlet a = first(x,y)\n\tlet b = first(b: x, a: y)\n\treturn a + b\n").unwrap();
    let r = code.why_graph("f(1,1)").unwrap();
    let s = r.slice(Some("b")).unwrap();
    assert_eq!(s[0].action, WhyAction::Input("y".into()));
    assert_eq!(s.len(), 3);
    assert_ne!(
        s[1].node.as_ref().unwrap().call,
        r.slice(Some("a")).unwrap()[1].node.as_ref().unwrap().call
    );
    check_edges(&r, None);
}

#[test]
fn fields_keep_their_own_origins_across_modules() {
    let code = Script::parse_project(
        "main.qw",
        &[
            (
                "main.qw",
                include_str!("../../../examples/receipts/main.qw"),
            ),
            (
                "receipts.qw",
                include_str!("../../../examples/receipts/receipts.qw"),
            ),
        ],
    )
    .unwrap();
    let r = code.why_graph("print_line([30,45,30])").unwrap();
    let s = r.slice(Some("sum.total")).unwrap();
    assert_eq!(s.last().unwrap().value, Some(Value::Int(105)));
    assert!(!s
        .iter()
        .any(|s| s.function == "count" || s.function == "join"));
    let s = r.slice(Some("summary.total")).unwrap();
    let read = s.last().unwrap().node.as_ref().unwrap();
    assert_eq!(read.data.len(), 1);
    assert_eq!(r.steps[read.data[0] - 1].function, "sum");
    assert_eq!(r.steps[read.control[0] - 1].action, WhyAction::Branch);
    check_edges(&r, Some("summary.total"));
}

#[test]
fn compare_finds_relevant_decision_not_the_first_different_input() {
    let code = Script::parse(CHECKOUT).unwrap();
    let cmp = code
        .why_compare("checkout(25,4)", "checkout(25,6)", Some("delivery"))
        .unwrap();
    let (a, b) = cmp.decision.unwrap();
    assert!(cmp.changed);
    assert_eq!(cmp.left.steps[a - 1].function, "shipping");
    assert_eq!(cmp.right.steps[b - 1].function, "shipping");
    assert!(
        !code
            .why_compare("checkout(25,4)", "checkout(20,5)", None)
            .unwrap()
            .changed
    );
    assert!(code
        .why_compare("shipping(10)", "discount(10)", None)
        .is_err());
    assert!(code
        .why_compare("shipping(10)", "shipping(20)", Some("#1"))
        .is_err());
}

#[test]
fn no_fabricated_decision_when_values_are_equal_or_only_arithmetic_differs() {
    let code =
        Script::parse("fn f(x: int) -> int:\n\tif x > 0:\n\t\tlet ignored = 7\n\treturn x * 2\n")
            .unwrap();
    let cmp = code.why_compare("f(0)", "f(1)", None).unwrap();
    assert!(cmp.changed && cmp.decision.is_none());
    let code =
        Script::parse("fn f(x: int) -> int:\n\tif x > 0:\n\t\treturn 7\n\treturn 7\n").unwrap();
    let cmp = code.why_compare("f(0)", "f(1)", None).unwrap();
    assert!(!cmp.changed && cmp.decision.is_none());
}

#[test]
fn changed_retained_and_explicitly_unchanged_are_distinct() {
    let code = Script::parse(STOCK).unwrap();
    let cmp = code.why_compare(HOLD, REFUSED, Some("after.held")).unwrap();
    assert!(!cmp.left.failed() && !cmp.right.failed());
    assert_eq!(cmp.left.steps[cmp.decision.unwrap().0 - 1].line, 33);
    for (r, changed, expected) in [(&cmp.left, true, 5), (&cmp.right, false, 2)] {
        let steps = r.slice(Some("after.held")).unwrap();
        let event = steps.last().unwrap();
        let WhyAction::After(field) = &event.action else {
            panic!()
        };
        assert_eq!(field.before, Some(Value::Int(2)));
        assert_eq!(field.changed, changed);
        assert_eq!(field.written, changed);
        assert_eq!(event.value, Some(Value::Int(expected)));
        assert!(!steps
            .iter()
            .any(|s| s.action == WhyAction::Write("free".into())));
        assert_eq!(r.slice(Some("before.held")).unwrap().len(), 1);
        check_edges(r, Some("after.held"));
    }
    let code = Script::parse(
        "type Counter:\n\tn: int\n\nfn Counter.set!(n: int) -> int:\n\treturn 0\n\t\tn: n\n",
    )
    .unwrap();
    let cmp = code
        .why_compare("Counter(n: 2).set!(2)", "Counter(n: 2).set!(3)", None)
        .unwrap();
    assert!(cmp.changed && cmp.decision.is_none());
    let s = cmp.left.slice(Some("after.n")).unwrap();
    assert!(matches!(&s.last().unwrap().action, WhyAction::After(f) if f.written && !f.changed));
}

#[test]
fn receiver_state_is_checked_even_if_the_return_value_matches() {
    let code = Script::parse(&STOCK.replacen("free: 7", "free: 8", 1)).unwrap();
    let r = code.why(HOLD).unwrap();
    assert_eq!(r.expectation.as_ref().unwrap().1, r.actual);
    assert!(r.failed());
    assert!(r.suggestions.is_empty());
    let code =
        Script::parse(&STOCK.replace("after.held >= before.held", "after.held == before.held"))
            .unwrap();
    assert!(code
        .why_graph(HOLD)
        .unwrap_err()
        .contains("contract.failed"));
    assert!(code
        .why_graph("Stock(free: f(), held: 2).reserve!(3)")
        .is_err());
    assert!(code
        .why_graph("Stock(free: 10, held: 2).reserve!(runtime.args)")
        .is_err());
}
#[test]
fn the_selected_inline_value_has_a_location_without_an_edit_handle() {
    let code = Script::parse(include_str!("../../../examples/quasimodo/tournament.qwain")).unwrap();
    let r = code.why_graph("medal(3)").unwrap();
    let slice = r.slice(None).unwrap();
    let row = slice
        .iter()
        .find(|s| s.action == WhyAction::BlockValue)
        .unwrap();
    assert_eq!(row.line, 331);
    assert_eq!(row.value, Some(Value::Str("бронза".into())));
    assert!(row.site.is_none());
    assert!(!slice.iter().any(|s| matches!(s.line, 329 | 330 | 332)));
    check_edges(&r, None);
}

#[test]
fn a_large_postcondition_cannot_exhaust_the_graph_or_publish_invalid_state() {
    let src = include_str!("../../../examples/quasimodo/tournament.qwain");
    let query =
        "Team(card: [[8,9,10],[4,5,6],[1,2,3]], attempts: 1).revise!(2, [[7,8,9],[9,10,11]])";
    let r = Script::parse(src).unwrap().why_graph(query).unwrap();
    assert!(!r.truncated && !r.failed());
    check_edges(&r, Some("after.attempts"));
    assert_eq!(
        r.slice(Some("after.attempts"))
            .unwrap()
            .last()
            .unwrap()
            .value,
        Some(Value::Int(0))
    );
    let invalid = src.replace(
        "tally(after.card).total >= tally(before.card).total",
        "tally(after.card).total < tally(before.card).total",
    );
    let error = Script::parse(&invalid)
        .unwrap()
        .why_graph(query)
        .unwrap_err();
    assert!(error.contains("contract.failed Team.revise!"), "{error}");
}

#[test]
fn value_break_carries_its_input_through_an_inner_branch() {
    let code = Script::parse(
        "fn f(x: int, y: int) -> int:
\tlet n: int
\t\twhile y > 0 limit 1:
\t\t\tif y == 1:
\t\t\t\tbreak x
\t\telse: 0
\treturn n",
    )
    .unwrap();
    let r = code.why_graph("f(42,1)").unwrap();
    check_edges(&r, None);
    assert_eq!(r.actual, Value::Int(42));
    let steps = r.slice(None).unwrap();
    for key in ["x", "y"] {
        assert!(steps
            .iter()
            .any(|s| s.action == WhyAction::Input(key.into())));
    }
    let chosen = steps
        .iter()
        .find(|s| s.action == WhyAction::BlockValue)
        .unwrap();
    assert!(!chosen.node.as_ref().unwrap().control.is_empty());
    assert_eq!(chosen.node.as_ref().unwrap().data, vec![1]);
}

#[test]
fn continue_guard_controls_both_break_and_loop_fallback() {
    let code = Script::parse(
        "fn f(x: int, skip: bool) -> int:
\tlet n: int
\t\twhile true limit 1:
\t\t\tif skip:
\t\t\t\tcontinue
\t\t\tbreak x
\t\telse: 0
\treturn n",
    )
    .unwrap();
    for (query, expected) in [("f(42,true)", 0), ("f(42,false)", 42)] {
        let r = code.why_graph(query).unwrap();
        check_edges(&r, None);
        assert_eq!(r.actual, Value::Int(expected));
        let steps = r.slice(None).unwrap();
        assert!(steps
            .iter()
            .any(|s| s.action == WhyAction::Input("skip".into())));
        assert!(steps
            .iter()
            .any(|s| s.action == WhyAction::Branch && s.line == 4));
        assert_eq!(
            steps
                .iter()
                .any(|s| s.action == WhyAction::Input("x".into())),
            expected == 42
        );
    }
    let countdown = Script::parse(include_str!("../../../examples/countdown.qw")).unwrap();
    let r = countdown
        .why_graph("first_low_within([75,42,95],2)")
        .unwrap();
    check_edges(&r, None);
    assert_eq!(
        r.slice(None)
            .unwrap()
            .iter()
            .filter(|s| s.line == 28 && s.action == WhyAction::Branch)
            .count(),
        2
    );
}

#[test]
fn aggregate_result_depends_on_input_even_when_empty() {
    let code = Script::parse(
        "agg init(n: int) -> int else None:
\tvar x = first
\teach:
\t\tbreak
\treturn x
fn f(xs: List[int]) -> Option[int]:
\treturn init(xs)",
    )
    .unwrap();
    for query in ["f([])", "f([42])"] {
        let r = code.why_graph(query).unwrap();
        check_edges(&r, None);
        assert!(r
            .slice(None)
            .unwrap()
            .iter()
            .any(|s| s.action == WhyAction::Input("xs".into())));
    }
}
