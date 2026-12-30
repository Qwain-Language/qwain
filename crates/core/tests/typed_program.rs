use qwain_core::script::{Script, Value::*};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

#[test]
fn shared_worker_isolates_budgets_defaults_and_errors() {
    use qwain_core::script::Value;
    let script =
        Script::parse("fn at(xs: List[int], i: int = 0) -> int:\n    return xs[i]").unwrap();
    let plan = script.typed("at").unwrap();
    let parent = std::thread::current().id();
    let check = |call: &dyn Fn(Vec<Value>) -> Result<Value, String>| {
        assert_ne!(std::thread::current().id(), parent);
        assert!(call(vec![]).unwrap_err().ends_with("call.arity"));
        assert!(call(vec![List([Int(7)].into()), Int(2)])
            .unwrap_err()
            .ends_with("bounds.index"));
        assert_eq!(call(vec![List([Int(1), Int(9)].into()), Int(1)])?, Int(9));
        // The host charge alone exceeds a single run's budget in aggregate.
        let input = List(vec![Int(17); 4096].into());
        for _ in 0..400 {
            assert_eq!(call(vec![input.clone()])?, Int(17));
        }
        call(vec![List([Int(23)].into())])
    };
    assert_eq!(script.with_caller("at", check).unwrap(), Int(23));
    assert_eq!(plan.with_caller(check).unwrap(), Int(23));
    assert_eq!(
        script
            .call_typed("at", vec![List([Int(23)].into())])
            .unwrap(),
        Int(23)
    );
}

#[test]
fn shared_worker_has_no_implicit_file_access() {
    let script = Script::parse(
        r#"fn main() -> Result[Unit, IoError] uses [files.read]:
    let lines = runtime.files.read_lines("private.txt") else return
    return Ok(())"#,
    )
    .unwrap();
    let expected = script.call("main", vec![]).unwrap_err();
    let plan = script.typed_entry().unwrap();
    assert_eq!(
        script.with_caller("main", |call| call(vec![])).unwrap_err(),
        expected
    );
    assert_eq!(
        plan.with_caller(|call| call(vec![])).unwrap_err(),
        plan.call(vec![]).unwrap_err()
    );
}

#[test]
fn tournament_draw_combines_generic_aggregation_defaults_and_recursion() {
    let source = Script::parse(include_str!("../../../examples/bracket.qw")).unwrap();
    assert_eq!(source.run(&[], |_| panic!()).unwrap(), "3");
    assert_eq!(source.run_typed(&[], |_| panic!()).unwrap(), "3");
    let rows = source.test_typed_all().unwrap();
    assert_eq!(rows.len(), 9);
    assert!(rows.iter().all(|row| row.passed()));
}

#[test]
fn the_complete_tournament_uses_the_host_only_for_the_permitted_read() {
    let source = Script::parse(CUP).unwrap();
    let plan = source.typed_entry().unwrap();
    assert!(plan.to_string().contains("runtime.files.read_lines"));
    assert!(plan
        .call(vec![])
        .unwrap_err()
        .contains("effect.runtime_scope"));
    let mut reads = vec![];
    let result = source
        .run_typed(&[], |path| {
            reads.push(path.to_owned());
            Ok(include_str!("../../../examples/quasimodo/cup.txt").into())
        })
        .unwrap();
    assert_eq!(reads, ["cup.txt"]);
    assert_eq!(
        result,
        include_str!("../../../examples/quasimodo/expected.txt").replace("\r\n", "\n")
    );
    let error = source
        .run_typed(&["denied".into()], |_| Err("no-access".into()))
        .unwrap_err();
    assert!(
        error.contains("main.error") && error.contains("no-access"),
        "{error}"
    );
}

#[test]
fn lowering_is_complete_before_any_effect() {
    let wrong = CUP.replace("if old != place:", "if old != false:");
    assert!(Script::parse(&wrong)
        .unwrap_err()
        .contains("type.comparison int != bool"));
    let wrong = CUP.replace("if old != place:", "if old != Some(place):");
    assert!(Script::parse(&wrong)
        .unwrap_err()
        .contains("type.comparison int != Option[int]"));
    let wrong = CUP.replace(
        "if old != place:",
        "let invalid = {}.get('key') else {}\n\t\t\t\tif old != place:",
    );
    let source = Script::parse(&wrong).unwrap();
    let error = source
        .run_typed(&[], |_| panic!("executed before validation"))
        .unwrap_err();
    assert!(error.contains("typed.dict_annotation"), "{error}");
}

#[test]
fn inserted_text_never_becomes_another_interpolation() {
    let s = Script::parse(
        "fn show(n: int, b: bool, value: str) -> str:\n\treturn '{{{value}}} {n} {b}'",
    )
    .unwrap();
    let args = vec![Int(12), Bool(true), Str("{no_such.name}".into())];
    let expected = Str("{{no_such.name}} 12 true".into());
    assert_eq!(s.call("show", args.clone()).unwrap(), expected);
    assert_eq!(s.call_typed("show", args).unwrap(), expected);
    assert!(Script::parse("fn show(n: int) -> str:\n\treturn '{n + 1}'")
        .unwrap_err()
        .contains("syntax.interpolation"));
}

#[test]
fn guarded_cases_do_not_prove_exhaustiveness_and_nested_cases_check_all_payloads() {
    let missing = CUP.replace("BadScore(.raw) =>", "BadScore(.raw) if raw != \"\" =>");
    assert!(Script::parse(&missing)
        .unwrap_err()
        .contains("match.missing BadScore"));
    let missing = CUP.replace(
        "\t\t\tErr(NoGain) => \"сумма не выросла, попытка сохранена\"\n",
        "",
    );
    assert!(Script::parse(&missing)
        .unwrap_err()
        .contains("match.missing Err"));
    let src = Script::parse(CUP).unwrap();
    for raw in ["", "{raw}", "{{", "10001"] {
        let v = vec![Variant("BadScore".into(), vec![Str(raw.into())])];
        assert_eq!(
            src.call("problem", v.clone()).unwrap(),
            src.call_typed("problem", v).unwrap()
        );
    }
}

#[test]
fn record_spread_evaluates_once_with_explicit_overrides() {
    let source = "type Point:\n\tx: int\n\ty: int\n\
        type Pixel:\n\tx: int\n\ty: int\n\tname: str\n\
        fn pick(p: Point) -> Pixel:\n\tlet shifted = Point(..p, y: 7)\n\treturn Pixel(..shifted, +name: 'one')";
    let old = source.replace("..shifted, +name: 'one'", "..p, +name: 'one', y: 7");
    assert!(Script::parse(&old)
        .unwrap_err()
        .contains("call.spread_override y"));
    let s = Script::parse(source).unwrap();
    let p = Record(
        "Point".into(),
        vec![("x".into(), Int(1)), ("y".into(), Int(2))],
    );
    let expected = Record(
        "Pixel".into(),
        vec![
            ("x".into(), Int(1)),
            ("y".into(), Int(7)),
            ("name".into(), Str("one".into())),
        ],
    );
    assert_eq!(s.call_typed("pick", vec![p.clone()]).unwrap(), expected);
    assert_eq!(s.call("pick", vec![p]).unwrap(), expected);
}

#[test]
fn additions_require_a_declared_new_field_and_a_single_source() {
    let prefix = "type Data:\n\tid: int\ntype Row:\n\tid: int\n\tline: int\n\
                  fn attach(d: Data, line: int) -> Row:\n\treturn ";
    for (fields, code) in [
        ("..d, line: 7", "call.add_required line"),
        ("..d, .line", "call.add_required line"),
        ("..d, +line, id: 2", "call.spread_override id"),
        ("..d, +line, +id: 2", "call.field_exists id"),
        ("..d, +line, +line", "call.duplicate_argument line"),
        ("..d, +other: 1", "name.unknown_field other"),
        ("..d, ..d, +line", "call.spread_order"),
        ("id: 0, +line", "call.add_without_spread line"),
        ("..d", "typed.missing_field line"),
    ] {
        let err = Script::parse(&format!("{prefix}Row({fields})")).unwrap_err();
        assert!(err.contains(code), "{fields}: {err}");
    }
    let valid = format!("{prefix}Row(..d, +line)");
    for (source, code) in [
        (
            valid.replace("line: int)", "n: int)"),
            "name.unknown_variable line",
        ),
        (
            valid.replace("type Row:", "\told: int\ntype Row:"),
            "name.unknown_field old",
        ),
        (
            valid.replace("type Row:", "\tline: int\ntype Row:"),
            "call.field_exists line",
        ),
        (
            valid.replace("type Row:", "\tline: Option[int]\ntype Row:"),
            "call.field_exists line",
        ),
        (
            valid.replace("type Row:", "\tline: int = 0\ntype Row:"),
            "call.field_exists line",
        ),
    ] {
        let err = Script::parse(&source).unwrap_err();
        assert!(err.contains(code), "{source}\n{err}");
    }
    for malformed in ["..d, +line:", "..d, +line + 1", "+line, ..d", "..d, +.line"] {
        assert!(Script::parse(&format!("{prefix}Row({malformed})")).is_err());
    }
    assert!(Script::parse("fn f(n: int) -> int:\n\treturn f(+n)")
        .unwrap_err()
        .contains("call.add_without_spread n"));
}

#[test]
fn a_block_checks_the_physical_field_line_and_keeps_arithmetic_and_aliases() {
    let src = "type Data:\n\tid: int\ntype Row:\n\tid: int\n\tline: int\ntype Alias = Row\n\
        fn attach(line: int) -> int:\n\tlet data = Data(id: 1)\n\tlet row: Alias\n\
        \t\t..data\n\t\t+line: line + 1\n\tlet copy: Row\n\t\t..row\n\t\tline: row.line + 1\n\treturn copy.line";
    let script = Script::parse(src).unwrap();
    assert_eq!(script.call("attach", vec![Int(5)]).unwrap(), Int(7));
    assert_eq!(script.call_typed("attach", vec![Int(5)]).unwrap(), Int(7));
    for (source, code) in [
        (
            src.replace("type Row:", "\tline: int\ntype Row:")
                .replace("Data(id: 1)", "Data(id: 1, line: 42)"),
            "12 call.field_exists line",
        ),
        (src.replace("+line:", "line:"), "11 call.add_required line"),
        (
            src.replace("line: row.line", "+line: row.line"),
            "14 call.field_exists line",
        ),
    ] {
        let err = Script::parse(&source).unwrap_err();
        assert!(err.contains(code), "{err}");
    }
}

#[test]
fn late_bound_spreads_recheck_field_origin_in_both_engines() {
    for (fields, code) in [
        ("+line: 7", "call.field_exists line"),
        ("line: 7", "call.spread_override line"),
    ] {
        let script = Script::parse(&format!(
            "type Data:\n\tline: int\ntype Row:\n\tline: int\n\
            fn attach() -> Row:\n\tvar d = Data(line: 1)\n\treturn Row(..d, {fields})"
        ))
        .unwrap();
        for error in [
            script.call("attach", vec![]).unwrap_err(),
            script.call_typed("attach", vec![]).unwrap_err(),
        ] {
            assert!(error.contains(code), "{error}");
        }
    }
}

#[test]
fn an_added_value_respects_field_bounds_in_either_form() {
    let prefix = "type Score = int in 0..=100\ntype Person:\n\tid: int\ntype Player:\n\tid: int\n\tscore: Score\n\
        fn debut(score: int) -> Player:\n\tlet p = Person(id: 1)\n\t";
    for body in [
        "return Player(..p, +score)",
        "let player: Player\n\t\t..p\n\t\t+score: score + 1\n\treturn player",
    ] {
        let script = Script::parse(&format!("{prefix}{body}")).unwrap();
        for error in [
            script.call("debut", vec![Int(101)]).unwrap_err(),
            script.call_typed("debut", vec![Int(101)]).unwrap_err(),
        ] {
            assert!(error.contains("type.expected Score"), "{error}");
        }
    }
}

#[test]
fn the_editor_cannot_turn_an_addition_into_an_implicit_override() {
    let src = include_str!("../../../examples/records.qw");
    let script = Script::parse(src).unwrap();
    assert!(script
        .typed("register")
        .unwrap()
        .to_string()
        .contains("+#2:"));
    let map = script.expression_targets().unwrap();
    let target = map
        .items()
        .iter()
        .find(|t| t.expression == "Player(..person, +team, +score)")
        .unwrap();
    assert!(map
        .replace(&target.id, "Player(..person, team: team, +score)")
        .is_err());
    assert_eq!(
        map.replace(&target.id, "Player(..person, +team: team, +score)")
            .unwrap_err(),
        "edit.unchanged"
    );
    assert!(map
        .replace(&target.id, "Player(..person, +team, +score: 0)")
        .is_ok());
}

#[test]
fn spread_checks_declared_fields_even_for_empty_values_and_overrides() {
    for (from, to, input, override_field) in [
        ("str", "int", "'draft'", ", x: 7"),
        ("int", "Score", "7", ""),
        ("Score", "int in 0..=90", "7", ", x: 7"),
        ("List[Score]", "List[int]", "[]", ""),
        ("List[Score]", "List[int in 0..100]", "[]", ", x: []"),
    ] {
        let source = format!(
            "type Score = int in 0..=100\ntype Source:\n\tx: {from}\ntype Dest:\n\tx: {to}\n\
             fn copy() -> Dest:\n\tlet item = Source(x: {input})\n\treturn Dest(..item{override_field})\n"
        );
        if !override_field.is_empty() {
            assert!(Script::parse(&source)
                .unwrap_err()
                .contains("call.spread_override x"));
        }
        let plain = source.replace(override_field, "");
        assert!(Script::parse(&plain)
            .unwrap_err()
            .contains("typed.spread_field x"));
        // Mutable unannotated locals defer this check to lowering or execution.
        let script = Script::parse(&plain.replace("let item", "var item")).unwrap();
        for error in [
            script.call("copy", vec![]).unwrap_err(),
            script.call_typed("copy", vec![]).unwrap_err(),
        ] {
            assert!(error.contains("typed.spread_field x"), "{source}\n{error}");
        }
    }
}

#[test]
fn spread_resolves_nested_aliases_and_equivalent_integer_bounds() {
    let script = Script::parse(
        "type Score = int in 0..=100\ntype Marks = List[Score]\n\
         type Source:\n\tx: Marks\ntype Dest:\n\tx: List[int in 0..101]\n\
         fn copy() -> Dest:\n\tlet item = Source(x: [0, 100])\n\treturn Dest(..item)\n",
    )
    .unwrap();
    let expected = Record(
        "Dest".into(),
        vec![("x".into(), List(vec![Int(0), Int(100)].into()))],
    );
    assert_eq!(script.call("copy", vec![]).unwrap(), expected);
    assert_eq!(script.call_typed("copy", vec![]).unwrap(), expected);
}

#[test]
fn list_operations_tuple_binding_and_collection_keep_the_same_order() {
    let s = Script::parse(
        "fn order(values: List[str]) -> (List[str], int):
\tvar items = values
\titems.push!('a')
\titems.insert!(0, 'c')
\titems.sort!()
\treturn items, 10

fn labels(values: List[str]) -> List[str]:
\tlet items, first = order(values)
\tlet labels: List[str]
\t\tfor i, item in first.., items:
\t\t\tlet name = '{item}'
\t\t\t'{i}. {name}'
\treturn labels",
    )
    .unwrap();
    let args = vec![List(vec![Str("b".into())].into())];
    let expected = List(["10. a", "11. b", "12. c"].map(|s| Str(s.into())).into());
    assert_eq!(s.call("labels", args.clone()).unwrap(), expected);
    assert_eq!(s.call_typed("labels", args).unwrap(), expected);
}

#[test]
fn mutation_requires_a_variable_and_bounds_are_checked() {
    let source = "fn faulty(i: int) -> List[int]:\n\tvar xs = [4]\n\txs.insert!(i, 1)\n\treturn xs";
    let p = Script::parse(source).unwrap();
    for i in [-1, 2, i64::MAX] {
        assert!(p
            .call_typed("faulty", vec![Int(i)])
            .unwrap_err()
            .contains("bounds.index"));
    }
    let immutable = source.replace("var xs", "let xs");
    let error = match Script::parse(&immutable) {
        Ok(p) => p.typed("faulty").unwrap_err(),
        Err(e) => e,
    };
    assert!(error.contains("edit.immutable"), "{error}");
}

#[test]
fn a_host_can_switch_functions_without_sharing_invocation_state() {
    let program = Script::parse(concat!(
        "fn at(xs: List[int], i: int = 0) -> int:\n\treturn xs[i]\n",
        "fn check(n: int in 0..=4) -> int where result > 0:\n\treturn n\n",
        "fn sum(n: int) -> int:\n\treturn if n == 0: 0 else: n + sum(n - 1)",
    ))
    .unwrap();
    let expected_error = program.call_typed("sum", vec![Int(100)]).unwrap_err();
    assert!(
        expected_error.contains("limit.expression_depth"),
        "{expected_error}"
    );
    let thread = std::thread::current().id();
    let result = program
        .with_typed_functions(&["at", "sum", "check"], |call| {
            assert_ne!(std::thread::current().id(), thread);
            assert!(call("check", vec![Int(0)])
                .unwrap_err()
                .contains("contract.failed"));
            assert!(call("check", vec![Int(5)]).is_err());
            assert!(call("at", vec![]).unwrap_err().ends_with("call.arity"));
            assert!(call("at", vec![List([Int(1)].into()), Int(2)])
                .unwrap_err()
                .ends_with("bounds.index"));
            let failure = call("sum", vec![Int(100)]).unwrap_err();
            assert_eq!(failure, expected_error);
            assert_eq!(call("sum", vec![Int(5)])?, Int(15));
            let input = List(vec![Int(7); 4096].into());
            for _ in 0..400 {
                assert_eq!(call("at", vec![input.clone()])?, Int(7));
                assert_eq!(call("check", vec![Int(3)])?, Int(3));
            }
            call("at", vec![List([Int(42)].into())])
        })
        .unwrap();
    assert_eq!(result, Int(42));
}

#[test]
fn invalid_entries_stop_before_the_event_loop_and_dispatch_has_no_fallback() {
    let program = Script::parse(concat!(
        "fn main() -> Result[Unit, IoError] uses [files.read]:\n",
        "\tlet lines = runtime.files.read_lines(\"private.txt\") else return\n",
        "\treturn Ok(())\n",
        "fn id(n: int) -> int:\n\treturn n",
    ))
    .unwrap();
    for names in [&[][..], &["id", "main"], &["id", "missing"], &["id", "id"]] {
        assert!(program
            .with_typed_functions::<()>(names, |_| panic!("unexpected callback"))
            .is_err());
    }
    program
        .with_typed_functions(&["id"], |call| {
            for name in ["main", "missing", ""] {
                assert_eq!(call(name, vec![]).unwrap_err(), "typed.not_selected");
            }
            assert_eq!(call("id", vec![Int(9)])?, Int(9));
            Ok(())
        })
        .unwrap();
}

#[test]
fn restore_and_focus_can_alternate_across_an_invalid_event() {
    let source = concat!(
        include_str!("../../../examples/tabs.qw"),
        "\nfn after_close(left: int in 0..=31, right: int in 0..=31) -> int where result < left + right:\n",
        "\treturn if right > 0: left else: left - 1"
    );
    let script = Script::parse(source).unwrap();
    let wrong = script
        .call_typed("after_close", vec![Int(1), Int(-1)])
        .unwrap_err();
    script
        .with_typed_functions(&["restore", "after_close"], |call| {
            assert_eq!(call("restore", vec![Int(9), Int(3), Bool(false)])?, Int(3));
            assert_eq!(call("after_close", vec![Int(1), Int(1)])?, Int(1));
            assert_eq!(
                call("after_close", vec![Int(1), Int(-1)]).unwrap_err(),
                wrong
            );
            assert_eq!(call("restore", vec![Int(4), Int(8), Bool(true)])?, Int(0));
            assert_eq!(call("after_close", vec![Int(0), Int(0)])?, Int(-1));
            Ok(())
        })
        .unwrap();
}
