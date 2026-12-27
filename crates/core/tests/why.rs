use qwain_core::script::{Script, Value, WhyAction};

const SOURCE: &str = include_str!("../../../examples/shop/boundary.qw");

#[test]
fn why_keeps_taken_arms_and_separator_writes_in_order() {
    let script = Script::parse(
        r#"fn render() -> str:
    var n = 0
    for x in [2,0,3]:
        if x > 0:
            n = n + x
        else:
            n = n - 1
    var s = ""
    for i, part in 0.., ["a", "b"]:
        if i > 0:
            s = s + "|"
        s = s + part
    return "{s}/{n}""#,
    )
    .unwrap();
    let why = script.why("render()").unwrap();
    assert_eq!(why.actual, Value::Str("a|b/4".into()));
    let writes: Vec<_> = why
        .steps
        .iter()
        .filter(|s| matches!(s.action, WhyAction::Assign(_)))
        .map(|s| s.value.clone().unwrap())
        .collect();
    assert_eq!(
        writes,
        [
            Value::Int(2),
            Value::Int(1),
            Value::Int(4),
            Value::Str("a".into()),
            Value::Str("a|".into()),
            Value::Str("a|b".into())
        ]
    );
}

#[test]
fn why_observes_counter_assignments_and_long_text_uses_the_same_budget() {
    let code = Script::parse(
        r#"agg tally[T](x: T) -> int:
    var n = 0
    each:
        n = n + 1
    return n

fn size() -> int:
    return tally([3, 4, 5])

fn build(part: str) -> str:
    var text = ""
    for i in 0..10000:
        text = text + part
    return text"#,
    )
    .unwrap();
    let why = code.why("size()").unwrap();
    let values: Vec<_> = why
        .steps
        .iter()
        .filter(|s| matches!(s.action, WhyAction::Assign(_)))
        .map(|s| s.value.clone().unwrap())
        .collect();
    assert_eq!(values, [Value::Int(1), Value::Int(2), Value::Int(3)]);
    let trace = code.why("build(\"ab\")").unwrap();
    assert_eq!(trace.actual, Value::Str("ab".repeat(10000)));
    assert!(trace.truncated);
}

#[test]
fn why_keeps_each_accumulator_write_even_when_execution_can_batch_it() {
    let src = r#"fn report(n: int) -> str:
    let row = [n, -1]
    var total = 0
    for i in [0, 1, 0]:
        total = total + row[i]
    var text = ""
    let mark = "!"
    for i in 0..2:
        text = text + mark
    return "{total}{text}""#;
    let why = Script::parse(src).unwrap().why("report(4)").unwrap();
    assert_eq!(why.actual, Value::Str("7!!".into()));
    let writes: Vec<_> = why
        .steps
        .iter()
        .filter(|s| matches!(s.action, WhyAction::Assign(_)))
        .map(|s| s.value.clone().unwrap())
        .collect();
    assert_eq!(
        writes,
        [
            Value::Int(4),
            Value::Int(3),
            Value::Int(7),
            Value::Str("!".into()),
            Value::Str("!!".into())
        ]
    );
}

#[test]
fn the_failed_example_explains_the_taken_path_and_rechecks_the_edit() {
    let code = Script::parse(SOURCE).unwrap();
    let r = code.why("shipping(50)").unwrap();
    assert!(r.failed());
    assert_eq!(r.expectation, Some((4, Value::Int(0))));
    assert_eq!(r.actual, Value::Int(5));
    assert_eq!(r.steps.len(), 2);
    let branch = &r.steps[0];
    assert_eq!(branch.line, 7);
    assert_eq!(branch.action, WhyAction::Branch);
    assert_eq!(branch.value, Some(Value::Bool(false)));
    let op = branch.operation.as_ref().unwrap();
    assert_eq!(
        (&op.left, op.operator.as_str(), &op.right),
        (&Some(Value::Int(50)), ">", &Some(Value::Int(50)))
    );
    assert_eq!(r.steps[1].action, WhyAction::Return);
    assert_eq!(r.steps[1].line, 9);
    assert_eq!(r.suggestions.len(), 1);
    let edit = &r.suggestions[0];
    assert_eq!(edit.examples, 3);
    assert_eq!(edit.replacement, "total >= 50");
    let targets = code.expression_targets().unwrap();
    let first = &targets.items()[0];
    assert_eq!(
        branch.site.as_ref(),
        Some(&(first.id.clone(), first.expression.clone()))
    );
    assert_eq!(first.id, edit.target);
    let patched = targets.replace(&edit.target, &edit.replacement).unwrap();
    assert_eq!(patched, SOURCE.replace("> 50", ">= 50"));
    assert_eq!(
        code.call("shipping", vec![Value::Int(50)]).unwrap(),
        Value::Int(5)
    );
}

#[test]
fn no_invented_requirements_or_fixes_for_passing_calls() {
    let code = Script::parse(include_str!("../../../examples/shop/edit.qw")).unwrap();
    let r = code.why("shipping(50)").unwrap();
    assert_eq!(r.expectation, None);
    assert!(!r.failed());
    assert!(r.suggestions.is_empty());
    let r = code.why("shipping(80)").unwrap();
    assert_eq!(r.expectation, Some((4, Value::Int(0))));
    assert!(!r.failed());
    assert!(r.suggestions.is_empty());
}

#[test]
fn another_function_can_veto_the_suggestion() {
    let code = Script::parse(&format!(
        "{SOURCE}\nfn legacy(x: int) -> int:\n\texamples:\n\t\t50 => 5\n\treturn shipping(x)\n"
    ))
    .unwrap();
    let r = code.why("shipping(50)").unwrap();
    assert!(r.failed());
    assert!(r.suggestions.is_empty());
}

#[test]
fn the_cause_can_be_in_a_helper() {
    let code = Script::parse("fn eligible(x: int) -> bool:\n\treturn x > 50\n\nfn price(x: int) -> int:\n\texamples:\n\t\t50 => 0\n\tif eligible(x):\n\t\treturn 0\n\treturn 5\n").unwrap();
    let r = code.why("price(50)").unwrap();
    assert_eq!(r.steps[0].function, "eligible");
    assert_eq!(r.steps[0].depth, 1);
    assert_eq!(r.steps[1].function, "price");
    assert_eq!(r.steps[1].line, 7);
    assert!(r.steps[1].operation.is_none());
    assert_eq!(r.suggestions[0].line, 2);
}

#[test]
fn a_change_to_an_oracle_does_not_count_as_repair() {
    let code = Script::parse(&format!("{SOURCE}\nfn dependent(x: int) -> int:\n\texamples:\n\t\t50 => shipping(50)\n\treturn shipping(x)\n")).unwrap();
    let r = code.why("shipping(50)").unwrap();
    assert!(r.failed());
    assert!(r.suggestions.is_empty());
}

#[test]
fn no_evaluation_of_a_short_circuited_operand() {
    let code = Script::parse("fn safe(x: int) -> bool:\n\treturn x == 0 or 10 // x > 1\n").unwrap();
    let r = code.why("safe(0)").unwrap();
    assert_eq!(r.actual, Value::Bool(true));
    assert_eq!(r.steps[1].action, WhyAction::SkipRight("or".into()));
    assert_eq!(r.steps.len(), 3);
    assert_eq!(r.steps[2].action, WhyAction::Return);
}

#[test]
fn executed_loops_have_a_bounded_trace_but_run_to_completion() {
    let code = Script::parse("fn add(n: int) -> int:\n\tvar total = 0\n\tfor i in 0..n:\n\t\ttotal = total + i\n\treturn total\n").unwrap();
    let r = code.why("add(200)").unwrap();
    assert_eq!(r.actual, Value::Int(19900));
    assert!(r.truncated);
    assert_eq!(r.steps.len(), 128);
    assert!(r.suggestions.is_empty());
}

#[test]
fn conflicting_examples_and_nonliteral_calls_are_explicit_errors() {
    let code = Script::parse(&SOURCE.replace("80 => 0", "50 => 5")).unwrap();
    assert!(code
        .why("shipping(50)")
        .unwrap_err()
        .contains("why.conflicting_examples"));
    for call in [
        "shipping(shipping(50))",
        "shipping(2 + 3)",
        "shipping(x)",
        "shipping(runtime.args)",
        "shipping(\"{x}\")",
        "shipping(1)\n",
        "main()",
        "shipping",
    ] {
        assert!(code.why(call).is_err(), "{call}");
    }
}

#[test]
fn empty_args_and_negative_integers_use_the_example_convention() {
    let code = Script::parse("fn five() -> int:\n\texamples:\n\t\t() => 5\n\treturn 5\n\nfn abs(x: int) -> int:\n\texamples:\n\t\t-5 => 5\n\treturn -x\n").unwrap();
    for call in ["five()", "abs(-5)"] {
        let r = code.why(call).unwrap();
        assert_eq!(r.expectation.unwrap().1, Value::Int(5));
        assert_eq!(r.actual, Value::Int(5));
    }
}
#[test]
fn inner_predicates_are_not_mistaken_for_the_enclosing_target() {
    let code = Script::parse("fn value(x: int) -> int:\n\treturn if x > 0: 1 else: 0\n").unwrap();
    let r = code.why("value(0)").unwrap();
    assert_eq!(r.steps[0].action, WhyAction::Select);
    assert_eq!(r.steps[0].value, Some(Value::Bool(false)));
    assert!(r.steps[0].site.is_none());
    assert_eq!(r.steps[1].action, WhyAction::Return);
    let code = Script::parse("fn value(x: int) -> int:\n\tlet fee: int\n\t\tmatch x:\n\t\t\t0 => 10\n\t\t\t_ => 20\n\treturn fee\n").unwrap();
    let r = code.why("value(1)").unwrap();
    assert_eq!(r.steps[0].action, WhyAction::Match(2));
    assert_eq!(r.actual, Value::Int(20));
}
