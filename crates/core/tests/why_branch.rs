use qwain_core::script::{RepairMode, Script, Value, WhyAction};

const QUALIFY: &str = "fn qualify(n: int) -> bool:
    examples:
        3 => false
        4 => true
        5 => true
    var qualifies = false
    if n > 4:
        qualifies = true
    return qualifies";

#[test]
fn retaining_a_local_has_a_data_source_and_a_separate_guard() {
    let script = Script::parse(QUALIFY).unwrap();
    for report in [
        script.why_graph("qualify(4)").unwrap(),
        script.why_view("qualify(4)").unwrap(),
        script.why_example(4).unwrap(),
    ] {
        assert_eq!(report.actual, Value::Bool(false));
        let view = report.views(None).unwrap();
        assert_eq!(view.selected, [1, 2, 3, 4]);
        assert_eq!(view.decisions, [3]);
        assert_eq!(report.steps[2].action, WhyAction::Branch);
        assert_eq!(report.steps[3].action, WhyAction::Return);
        let node = report.steps[3].node.as_ref().unwrap();
        assert_eq!(node.data, [2]);
        assert_eq!(node.control, [3]);
        assert!(report.steps.iter().all(|s| s.line != 8));
    }
}

#[test]
fn repair_can_change_the_guard_but_not_the_skipped_assignment() {
    let script = Script::parse(QUALIFY).unwrap();
    let fix = RepairMode::Check {
        path: "",
        target: "e2",
        replacement: "n >= 4",
    };
    for mode in [RepairMode::Probe, fix] {
        let report = script.repair(4, mode).unwrap();
        assert_eq!((report.total, report.failures), (3, 1));
        let guard = report.sites.iter().find(|s| s.target == "e2").unwrap();
        assert_eq!(guard.action, WhyAction::Branch);
        assert_eq!(guard.replacement.as_deref(), Some("n >= 4"));
        assert!(report.sites.iter().all(|s| s.target != "e3"));
    }
}

#[test]
fn a_skipped_else_does_not_control_unrelated_reads_or_evaluate_its_rhs() {
    let source = "fn pick(flag: bool, a: int, b: int) -> int:
    var answer = a
    if flag:
        let scratch = 7
    else:
        answer = b // (b - b)
    let sibling = b + 1
    return answer";
    let script = Script::parse(source).unwrap();
    let report = script.why_view("pick(true, 3, 5)").unwrap();
    let view = report.views(None).unwrap();
    assert_eq!(view.decisions.len(), 1);
    assert!(report
        .slice(None)
        .unwrap()
        .iter()
        .all(|s| s.action != WhyAction::Input("b".into()) && !matches!(s.line, 4 | 6 | 7)));
    let sibling = report.views(Some("sibling")).unwrap();
    assert!(sibling.decisions.is_empty());
}

#[test]
fn shadowed_writes_do_not_guard_the_outer_binding() {
    let source = "fn pick(flag: bool, a: int) -> int:
    var answer = a
    if flag:
        var answer = 0
        answer = 1
    return answer";
    let script = Script::parse(source).unwrap();
    for query in ["pick(false, 4)", "pick(true, 4)"] {
        let report = script.why_view(query).unwrap();
        assert_eq!(report.actual, Value::Int(4));
        assert!(report.views(None).unwrap().decisions.is_empty());
    }
}

#[test]
fn a_later_write_replaces_the_guard_but_an_earlier_copy_keeps_it() {
    let source = "fn pick(flag: bool, a: int, b: int) -> int:
    var answer = a
    if flag:
        answer = 7
    let saved = answer
    answer = b
    return answer";
    let script = Script::parse(source).unwrap();
    let report = script.why_view("pick(false, 3, 5)").unwrap();
    assert_eq!(report.views(Some("saved")).unwrap().decisions.len(), 1);
    assert!(report.views(None).unwrap().decisions.is_empty());
}

#[test]
fn a_guard_crosses_calls_only_through_arguments_the_callee_reads() {
    let source = "fn first(a: int, b: int) -> int:
    return a
fn pick(flag: bool, a: int, b: int) -> int:
    var answer = a
    if flag:
        answer = 7
    let saved = first(answer, b)
    return first(b, answer)";
    let script = Script::parse(source).unwrap();
    let report = script.why_view("pick(false, 3, 5)").unwrap();
    let saved = report.views(Some("saved")).unwrap();
    assert_eq!(saved.decisions.len(), 1);
    let selected = report.slice(Some("saved")).unwrap();
    let call = selected.iter().find(|s| s.function == "first").unwrap();
    assert_eq!(call.node.as_ref().unwrap().control, saved.decisions);
    assert!(report.views(None).unwrap().decisions.is_empty());
}

#[test]
fn each_skipped_write_guards_the_current_version_only() {
    let source = "fn pick(a: bool, b: bool) -> int:
    var answer = 0
    if a:
        answer = 1
    if b:
        answer = 2
    return answer";
    let script = Script::parse(source).unwrap();
    for (query, expected) in [
        ("pick(false, false)", vec![3, 5]),
        ("pick(true, false)", vec![3, 5]),
        ("pick(false, true)", vec![5]),
        ("pick(true, true)", vec![5]),
    ] {
        let report = script.why_view(query).unwrap();
        let lines: Vec<_> = report
            .views(None)
            .unwrap()
            .decisions
            .iter()
            .map(|&id| report.steps[id - 1].line)
            .collect();
        assert_eq!(lines, expected, "{query}");
    }
}
