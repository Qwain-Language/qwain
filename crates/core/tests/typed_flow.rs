use qwain_core::script::{
    Script,
    Value::{self, *},
};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");
const STOCK: &str = include_str!("../../../examples/warehouse.qw");

fn same(source: &str, name: &str, args: Vec<Value>, expected: Value) {
    let script = Script::parse(source).unwrap();
    assert_eq!(script.call(name, args.clone()).unwrap(), expected);
    assert_eq!(script.call_typed(name, args).unwrap(), expected);
}

#[test]
fn collection_equality_infers_both_operands_without_reordering_evaluation() {
    let src = r#"fn compare(n: int) -> bool:
    let empty = []
    let numbers: List[int] = empty
    let blank = {}
    let copy = blank
    var labels: Dict[str, List[str]] = {}
    labels["item"] = ["tea"]
    let rows = [[], [n]]
    return EXPR"#;
    for (expr, expected) in [
        ("{} == {}", true),
        ("{} != {}", false),
        ("{} == copy != labels", true),
        ("labels == {}", false),
        ("[] == ['tea']", false),
        ("['tea'] != empty", true),
        ("numbers == []", true),
        ("[] == [] != [true]", true),
        ("[{}] == [copy]", true),
        ("[{}] == [labels]", false),
        ("([], labels) == (['tea'], {})", false),
        ("(Some([]), Ok({})) != (Some(['tea']), Ok(labels))", true),
        ("[[], [n]] == rows", true),
        ("[n] == [] == [rows[20][0]]", false),
        ("'item' not in {}", true),
        ("{} in [blank, labels]", true),
        ("[n] in rows", true),
        ("[n] in [[]]", false),
        ("[] in [['tea']]", false),
    ] {
        same(
            &src.replace("EXPR", expr),
            "compare",
            vec![Int(7)],
            Bool(expected),
        );
    }
}

#[test]
fn dictionary_equality_preserves_key_order_and_value_types() {
    let src = r#"fn compare() -> bool:
    var left = {}
    left["a"] = 1
    left["b"] = 2
    var right = {}
    right["b"] = 2
    right["a"] = 1
    return left == right"#;
    same(src, "compare", vec![], Bool(false));
    same(
        &src.replace("return left == right", "return left == left"),
        "compare",
        vec![],
        Bool(true),
    );
}

#[test]
fn collection_comparisons_reject_conflicts_on_skipped_paths_in_either_order() {
    let src = "fn pair() -> bool:\n\treturn 1 in (1, 2)";
    assert_eq!(
        Script::parse(src).unwrap_err(),
        "2 type.membership expected a collection, got (int, int)"
    );
    for (expr, reason) in [
        ("n == [n]", "int == List[int]"),
        ("[n] == n", "List[int] == int"),
        ("n == (n, n)", "int == (int, int)"),
        ("[n] != (n, n)", "List[int] != (int, int)"),
        ("(n, n) == (n, true)", "(int, int) == (int, bool)"),
        ("(n, n, n) == (n, n)", "(int, int, int) == (int, int)"),
        ("{} == []", "{} == []"),
        ("[n] == [] == [false]", "List[int] == List[bool]"),
        (
            "[([], n)] == [([n], 'x')]",
            "List[([], int)] == List[(List[int], str)]",
        ),
        ("saved == n", "{} == int"),
        ("[{}] == [[]]", "List[{}] == List[[]]"),
        ("n == 0 == [n]", "int == List[int]"),
    ] {
        let src = format!("fn compare(n: int) -> bool:\n\tlet blank = {{}}\n\tlet saved = blank\n\tif false:\n\t\treturn {expr}\n\treturn true");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            format!("5 type.comparison {reason}"),
            "{expr}"
        );
    }
}

#[test]
fn later_writes_resolve_the_original_comparison_in_its_own_scope() {
    for (init, other, write, reason) in [
        ("[]", "['a']", "items.push!(1)", "List[int] == List[str]"),
        (
            "{}",
            "words",
            "items['x'] = 1",
            "Dict[str, int] == Dict[str, str]",
        ),
    ] {
        let src = format!("fn f() -> bool:\n\tlet words: Dict[str, str] = {{}}\n\tvar items = {init}\n\tlet saved = items\n\tlet ok = saved == {other}\n\tif false:\n\t\t{write}\n\treturn ok");
        for case in [src.clone(), src.replace("saved ==", "items ==")] {
            assert_eq!(
                Script::parse(&case).unwrap_err(),
                format!("5 type.comparison {reason}")
            );
        }
        same(
            &src.replace(write, &format!("let items = {init}")),
            "f",
            vec![],
            Bool(init == "{}"),
        );
    }
}

#[test]
fn complementary_constructors_preserve_the_taken_value_and_propagate_only_errors() {
    let src = r#"type Reply = Result[int, str]
fn choose(n: int) -> Reply:
    let hit = Ok(n)
    let miss = Err("missing")
    let reply = if n > 0: hit else: miss
    let rows = [miss, reply, hit]
    let value = rows[1] else return
    return Ok(value + 1)"#;
    for program in [
        src.to_owned(),
        src.replace("n > 0: hit else: miss", "n <= 0: miss else: hit")
            .replace("[miss, reply, hit]", "[hit, reply, miss]"),
    ] {
        same(
            &program,
            "choose",
            vec![Int(7)],
            Variant("Ok".into(), vec![Int(8)]),
        );
        same(
            &program,
            "choose",
            vec![Int(0)],
            Variant("Err".into(), vec![Str("missing".into())]),
        );
    }
}

#[test]
fn nested_wrappers_join_at_each_level_without_implicit_unwrapping() {
    let src = r#"fn check(n: int) -> bool:
    let first = Some(Ok(n)) else Err("missing")
    let second = Ok(Some(n)) else return false
    let pair = if n > 0: (None, Some(n)) else: (Some(true), None)
    let value = pair[1] else 0
    let rows = [Err("bad"), Ok(None), Ok(Some(n))]
    let last = rows.get(2) else return false
    return first == Ok(n) and second == Some(n) and last == Ok(Some(n)) and value == n and Ok(n) != Err("bad") and None != Some(n) and Ok(n) in [Err("bad"), first]"#;
    for n in [0, 7] {
        same(src, "check", vec![Int(n)], Bool(true));
    }
    let src = r#"fn change() -> Result[int, str]:
    var reply: Result[int, str] = Ok(7)
    reply = Err("later")
    return reply"#;
    same(
        src,
        "change",
        vec![],
        Variant("Err".into(), vec![Str("later".into())]),
    );
}

#[test]
fn a_missing_payload_never_erases_evidence_or_changes_the_wrapper_kind() {
    for (body, reason) in [
        ("let b = n == Some(n)", "type.comparison"),
        ("let b = Ok(()) == Ok(n)", "type.comparison"),
        (
            "let a, b = (Ok(n), Err('x'))\nlet c = a == Some(n)",
            "type.comparison",
        ),
        (
            "var xs = [Ok(n), Err('x')]\nxs[0] = Ok(false)",
            "type.expected Result[int, str]",
        ),
        (
            "var xs = [Ok(n), Err('x')]\nxs.push!(Err(n))",
            "type.expected Result[int, str]",
        ),
        (
            "let xs = [Ok(n), Err('x')]\nlet b = xs.get(0) else Err(n)",
            "type.expected Result[int, str]",
        ),
        (
            "for x in [Ok(n), Err('x')]:\n\tlet b = x == n",
            "type.comparison",
        ),
        ("let b = Some(n) != n", "type.comparison"),
        ("let b = Ok(n) >= Ok(2)", "type.comparison"),
        ("let b = Ok(n) == Err('') == Ok(false)", "type.comparison"),
        ("let b = None == Some(n) == Some(false)", "type.comparison"),
        ("let b = Err(n) in [Ok(1), Err('')]", "type.comparison"),
        (
            "let b = if true: Some(Ok(n)) else: Some(Ok(false))",
            "type.branch",
        ),
        ("let b = [Err(n), Ok(n), Err(false)]", "type.list_item"),
        ("let b = Ok(n) else false", "type.expected int"),
        ("let b = Some(n) else return", "type.propagation"),
        ("let x = Err(n)\nlet b = x else return", "type.propagation"),
        ("let x = Ok(false)\nreturn x", "type.expected Reply"),
        ("var r = Ok(n)\nr = Err('bad')", "type.result_annotation r"),
    ] {
        let body = body.replace('\n', "\n\t\t");
        let src = format!("type Reply = Result[int, str]\nfn f(n: int) -> Reply:\n\tif false:\n\t\t{body}\n\treturn Ok(n)");
        let err = Script::parse(&src).unwrap_err();
        assert!(err.contains(reason), "{body}: {err}");
    }
}

#[test]
fn nested_constructor_inference_respects_scope_and_type_limits() {
    let src = r#"fn check(n: int) -> bool:
    let a = Ok(n)
    if true:
        let a = Some(n)
        if a != Some(n):
            return false
    return a == Ok(n) and a not in []"#;
    same(src, "check", vec![Int(2)], Bool(true));

    let mut source = String::from("fn f(n: int) -> int:\n\tlet x0 = Ok(n)\n");
    for i in 1..=42 {
        source.push_str(&format!("\tlet x{i} = Some(x{})\n", i - 1));
    }
    source.push_str("\treturn n");
    assert!(Script::parse(&source)
        .unwrap_err()
        .contains("limit.type_depth"));
}

#[test]
fn zip_width_counts_dictionary_fields_even_for_empty_inputs() {
    for (header, expected) in [
        ("a, b in 0..0", "1 got 2"),
        ("a, b in [(1, 2)]", "1 got 2"),
        ("k in {}", "2 got 1"),
        ("k in prices", "2 got 1"),
        ("i, k in 0.., prices", "3 got 2"),
        ("i, x, y in prices, prices", "4 got 3"),
        ("i, x in xs", "1 got 2"),
        ("x, y in raw", "1 got 2"),
    ] {
        let source = format!("type Prices = Dict[str, int]\ntype Row = List[int]\nfn f(xs: Row, prices: Prices, raw: Bytes) -> int:\n\tif false:\n\t\tfor {header}:\n\t\t\treturn 1\n\treturn 0");
        assert_eq!(
            Script::parse(&source).unwrap_err(),
            format!("5 loop.arity expected {expected}"),
            "{header}"
        );
    }
    for (stmt, line) in [
        ("let d = {for a, b in []: last 'x' => a}", 2),
        ("let ys: List[int]\n\t\tfor a, b in [1]:\n\t\t\ta", 3),
    ] {
        let src = format!("fn f() -> int:\n\t{stmt}\n\treturn 0");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            format!("{line} loop.arity expected 1 got 2")
        );
    }
}

#[test]
fn a_finite_source_bounds_a_zip_and_a_filter_can_skip_rows() {
    let src = "fn f() -> List[int]:
\tvar prices: Dict[str, int] = {}
\tprices['a'] = 5
\tprices['b'] = 7
\tfor k, v in {}:
\t\treturn []
\tlet out: List[int]
\t\tfor i, k, v, n in 0.., prices, [2, 3]:
\t\t\tif i > 0:
\t\t\t\tv + n
\treturn out";
    same(src, "f", vec![], List(vec![Int(10)].into()));
}

#[test]
fn match_guards_do_not_cover_the_other_outcome() {
    for (ty, arms, error) in [
        ("int", "0 => 2", "match.else"),
        ("int", "let x if x > 0 => x", "match.else"),
        (
            "bool",
            "true => 1\nfalse if true => 0",
            "match.missing false",
        ),
        (
            "Option[int]",
            "Some(let x) if x > 0 => x\nNone => 0",
            "match.missing Some",
        ),
        (
            "Option[bool]",
            "Some(true) => 1\nNone => 0",
            "match.missing Some",
        ),
        (
            "Result[Option[int], str]",
            "Ok(None) => 1\nErr(_) => 2",
            "match.missing Ok",
        ),
    ] {
        let arms = arms.replace('\n', "\n\t\t\t\t");
        let src=format!("fn f(n: {ty}) -> int:\n\tif false:\n\t\tlet x: int\n\t\t\tmatch n:\n\t\t\t\t{arms}\n\treturn 1");
        assert_eq!(Script::parse(&src).unwrap_err(), format!("4 {error}"));
    }
}

#[test]
fn literal_statements_and_value_matches_share_selection_and_scope() {
    let src = "fn f(n: int) -> int:
\tmatch n:
\t\t-1 => return 7
\t\telse:
\t\t\tlet x: int
\t\t\t\tmatch n:
\t\t\t\t\t0 => 0
\t\t\t\t\tlet m if m > 2 => m + 3
\t\t\t\t\tlet m => m + 1
\t\t\treturn x";
    for (n, v) in [(-1, 7), (0, 0), (1, 2), (4, 7)] {
        same(src, "f", vec![Int(n)], Int(v));
    }
    let src = "fn f(flag: bool) -> int:
\tlet out: int
\t\tmatch Some(flag):
\t\t\tSome(true) => 1
\t\t\tSome(false) => 0
\t\t\tNone => 1 // 0
\treturn out";
    for b in [true, false] {
        same(src, "f", vec![Bool(b)], Int(i64::from(b)));
    }
}

#[test]
fn terminal_values_are_checked_in_context_before_a_skipped_branch_can_run() {
    for (body, reason) in [
        (
            "let x: int\n\tmatch n:\n\t\t0 => false\n\t\telse => n",
            "6 type.expected int",
        ),
        (
            "let x: int\n\tif true:\n\t\t1\n\telse:\n\t\tlet b = 0",
            "8 block.missing_value",
        ),
        (
            "let x: int\n\twhile false:\n\t\tbreak true\n\telse: 1",
            "6 type.expected int",
        ),
        (
            "let x: int\n\twhile true:\n\t\tbreak 2\n\telse: false",
            "7 type.expected int",
        ),
        (
            "let xs: List[int]\n\tfor i in 0..0:\n\t\tfalse",
            "6 type.expected int",
        ),
        ("while Some(let a) = n:\n\tbreak", "4 match.pattern"),
        (
            "while Some(let a) = Some(2):\n\tfor i in a:\n\t\tbreak",
            "5 type.iterable int",
        ),
    ] {
        let body = body.replace('\n', "\n\t\t");
        let src = format!("fn f(n: int) -> int:\n\tlet z = n\n\tif false:\n\t\t{body}\n\treturn n");
        assert_eq!(Script::parse(&src).unwrap_err(), reason, "{body}");
    }
}

#[test]
fn conditional_arms_use_the_same_type_even_when_one_arm_is_unreachable() {
    for (expr, reason) in [
        (
            "if true: [1] else: [false]",
            "type.branch List[int] vs List[bool]",
        ),
        (
            "if false: [false] else: [1]",
            "type.branch List[bool] vs List[int]",
        ),
        ("if true: [] else: 0", "type.branch [] vs int"),
        (
            "if true: (None, 1) else: (Some(1), false)",
            "type.branch (Option[Never], int) vs (Option[int], bool)",
        ),
        (
            "if true: (1, []) else: ('x', [false])",
            "type.branch (int, []) vs (str, List[bool])",
        ),
        (
            "if true: [None] else: [1]",
            "type.branch List[Option[Never]] vs List[int]",
        ),
        (
            "if true: Some(1) else: Some(false)",
            "type.branch Option[int] vs Option[bool]",
        ),
    ] {
        let src = format!("fn f() -> int:\n\tlet a = {expr}\n\treturn 1");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            format!("2 {reason}"),
            "{expr}"
        );
    }
    for expr in [
        "if flag: [] else: [false]",
        "if flag: [false] else: []",
        "if flag: [[]] else: [[false]]",
        "if flag: {} else: {}",
        "if flag: [None] else: [Some(true)]",
        "if flag: (None, false) else: (Some(1), true)",
        "if flag: ([], [1]) else: ([true], [])",
    ] {
        let src = format!("fn f(flag: bool) -> int:\n\tlet a = {expr}\n\treturn 1");
        for flag in [true, false] {
            same(&src, "f", vec![Bool(flag)], Int(1));
        }
    }
}

#[test]
fn a_tuple_position_selects_its_own_type_and_bounds_stay_lazy() {
    let src = r#"type Row = (int, str)
fn name(row: Row) -> str:
    return row[(1)]
fn choose(i: int) -> int:
    let pair = (5, 9)
    let x = pair.get(i) else -1
    return x
fn first(n: int) -> int:
    return (n, 2)[0]
fn lazy(take: bool) -> int:
    return if take: (1, "x")[2] else: 7
fn absent() -> str:
    let text = (1, "x").get(9) else "none"
    return text"#;
    same(
        src,
        "name",
        vec![Tuple(vec![Int(7), Str("tea".into())])],
        Str("tea".into()),
    );
    same(src, "first", vec![Int(6)], Int(6));
    for (i, answer) in [(-1, -1), (0, 5), (1, 9), (2, -1)] {
        same(src, "choose", vec![Int(i)], Int(answer));
    }
    same(src, "absent", vec![], Str("none".into()));
    same(src, "lazy", vec![Bool(false)], Int(7));
    let program = Script::parse(src).unwrap();
    let err = program.call("lazy", vec![Bool(true)]).unwrap_err();
    assert!(err.contains("bounds.index"), "{err}");
    assert_eq!(
        err,
        program.call_typed("lazy", vec![Bool(true)]).unwrap_err()
    );
}

#[test]
fn tuple_shape_errors_are_shared_but_list_length_is_checked_on_read() {
    for (body, error) in [
        ("let a, b = (1, 2, 3)", "pattern.arity"),
        ("let a, b = Some((1, 2, 3)) else return 0", "pattern.arity"),
        ("let a, b, ..mid, c = (1, 2)", "pattern.arity"),
        (
            "let a, b = if true: (1, [], 2) else: (3, [], 4)",
            "pattern.arity",
        ),
        ("let a, b = (1, 2, 3) else return 0", "pattern.arity"),
        ("let a, b, c = row", "pattern.arity"),
        ("let x = row[false]", "type.expected int"),
        ("let x = row[0..1]", "type.expected int"),
        ("let x = row[n]", "type.tuple_index"),
        ("let x = row.get(n)", "type.tuple_index"),
        ("let x = (1, false)[0 + 1]", "type.tuple_index"),
        ("let x: int = row[1]", "type.expected int"),
        ("var copy = row\ncopy[0] = 4", "edit.immutable Tuple"),
    ] {
        let body = body.replace('\n', "\n\t\t");
        let src = format!("type Row = (int, str)\nfn f(n: int, row: Row) -> int:\n\tif false:\n\t\t{body}\n\treturn n");
        let err = Script::parse(&src).unwrap_err();
        assert!(err.ends_with(error), "{body}: {err}");
    }
    same(
        "fn f() -> int:\n\tlet a, b = [1] else return 8\n\treturn a + b",
        "f",
        vec![],
        Int(8),
    );
}

#[test]
fn return_coverage_requires_both_paths_and_preserves_a_final_fallback() {
    for body in [
        "if n > 0:\n\treturn n",
        "if n > 0:\n\treturn n\nelse:\n\tif n < 0:\n\t\treturn 0",
        "for i in 0..n:\n\treturn i",
        "while n > 0:\n\treturn n",
        "let x = [n].get(0) else return n",
        "var xs = [n]\nedit xs[0] as x:\n\treturn n\nelse:\n\tlet x = n",
    ] {
        let src = format!("fn f(n: int) -> int:\n\t{}", body.replace('\n', "\n\t"));
        assert_eq!(Script::parse(&src).unwrap_err(), "1 return.missing f");
        Script::parse(&format!("{src}\n\treturn 0"))
            .unwrap()
            .typed("f")
            .unwrap();
    }
    same(
        "fn f(n: int) -> int:\n\tif n > 0:\n\t\treturn n\n\telse:\n\t\treturn 0",
        "f",
        vec![Int(0)],
        Int(0),
    );
}

#[test]
fn rest_checks_only_the_captured_fields_before_execution() {
    let prefix =
        "type Row = (bool, int, str, int)\nfn unpack(row: Row) -> int:\n    if false:\n        ";
    for expr in [
        "row",
        "(true, 2, 'x', 7)",
        "Some(row) else return 0",
        "Ok((true, 2, 'x', 7)) else return 0",
    ] {
        for pattern in [
            "first, ..items, last",
            "_, .._, _",
            "first, ..items, last: int",
        ] {
            let src = format!("{prefix}let {pattern} = {expr}\n    return 7");
            let err = Script::parse(&src).unwrap_err();
            assert_eq!(
                err, "4 type.rest_type field 3 expected int got str",
                "{src}"
            );
        }
    }
    for body in [
        "let _, ..xs, _ = ('a', [], [1], true)",
        "let _, ..xs, _ = ('a', [1], [], true)",
        "let _, ..xs, _ = ('a', true)",
        "let _, ..xs, _ = ('a', {}, {}, true)",
        "let _, x, y, _ = ('a', 1, 's', true)",
    ] {
        let src = format!("fn unpack() -> int:\n    {body}\n    return 7");
        same(&src, "unpack", vec![], Int(7));
    }
}

#[test]
fn dictionary_key_checks_follow_the_binding_across_reads_writes_and_snapshots() {
    for body in [
        "let x = d.get(n) else return 0",
        "let x = (d)[false]",
        "let x = d.get(if true: 'a' else: n) else return 0",
        "let bad = n in d",
        "let bad = n not in d",
        "let bad = d.get(0..1) else return 0",
        "let bad = d.get([]) else return 0",
        "var copy = d\ncopy[n] = 2",
        "let copy, v = (d, n)\nlet bad = copy.get(v) else return 0",
        "let x = Some(d) else return 0\nlet bad = x.get(n) else return 0",
        "let rows = [({}, n)]\nlet x, i = rows[0]\nlet bad = x.get(i) else return 0",
        "let rows = [({}, n)]\nlet x, i = rows.get(0) else return 0\nlet bad = x[i]",
        "let other: Dict[str, int] = {}\nlet rows = [({}, n), (other, n)]\nlet x, i = rows[0]\nlet bad = x[i]",
        "let saved = if true: Some(d) else: None\nlet x = saved else return 0\nlet bad = x[n]",
        "let rows = [d]\nfor x in rows:\n    let bad = x.get(n) else return 0",
        "let rows = {for k in 0..3: last k => n}",
    ] {
        let src = format!(
            "fn f(n: int) -> int:\n    let d = {{}}\n    if false:\n        {}\n    return n",
            body.replace('\n', "\n        ")
        );
        let err = Script::parse(&src).unwrap_err();
        assert!(err.contains("type.dict_key "), "{src}\n{err}");
    }
    let src = r#"type Data = Dict[str, int]
fn f(n: int) -> int:
    var d: Data = {}
    d["x"] = n
    if n > 0:
        let d = [n]
        let item = d.get(0) else return 0
        if item != n:
            return 0
    let value = d.get("x") else return 0
    return value"#;
    same(src, "f", vec![Int(7)], Int(7));
    let err = Script::parse(&src.replace("d.get(\"x\")", "d.get(0)")).unwrap_err();
    assert_eq!(err, "10 type.dict_key d expected str got int");
}

#[test]
fn tuple_leaves_can_take_context_without_retyping_their_neighbours() {
    let source = r#"fn labels(pair: (Dict[str, str], int)) -> int:
    let d, n = pair
    return n
fn prices(pair: (Dict[str, int], int)) -> int:
    let d, n = pair
    return n
fn test(n: int) -> int:
    let pair = ({}, n)
    let nested = (pair, ([], true))
    let saved, _ = nested
    let result, flag = Some((saved, true)) else return 0
    return labels(result) + prices(saved)"#;
    same(source, "test", vec![Int(3)], Int(6));
    for rows in [
        r#"[(1, []), (2, [1]), (3, ["text"])]"#,
        r#"[(1, ["text"]), (2, [1]), (3, [])]"#,
        r#"[(1, []), (2, {})]"#,
        r#"[(1, {}), (2, [])]"#,
    ] {
        let bad =
            format!("fn test() -> int:\n    if false:\n        let rows = {rows}\n    return 1");
        let error = Script::parse(&bad).err().unwrap();
        assert!(
            error.contains("3 type.collection_shape incompatible tuple field 2"),
            "{error}"
        );
    }
}

#[test]
fn empty_literals_use_the_declared_context_at_their_own_binding() {
    let source = r#"type Labels = Dict[str, List[str]]

fn take(items: List[str]) -> List[str]:
    return items

fn labels(flag: bool) -> Labels:
    let data = ({})
    if flag:
        let data = []
        let words = take(data)
        let names: List[str] = data
    return data

fn words() -> List[str]:
    let empty = []
    return (empty)"#;
    for flag in [true, false] {
        same(source, "labels", vec![Bool(flag)], Dict(Default::default()));
    }
    same(source, "words", vec![], List(Default::default()));
    let program = Script::parse(source).unwrap();
    let plan = program.typed("labels").unwrap();
    let slots: Vec<_> = plan
        .slots()
        .iter()
        .filter(|s| s.name == "data")
        .map(|s| s.ty.to_string())
        .collect();
    assert_eq!(slots, ["Dict[str, List[str]]", "List[str]"]);
}

#[test]
fn an_immutable_empty_value_can_satisfy_distinct_uses_in_either_order() {
    let src = r#"fn f(flag: bool) -> int:
    examples:
        true => 1
        false => 1
    let d = {}
    if flag:
        let yes: Dict[str, int] = d
    else:
        let no: Dict[str, str] = d
    let again: Dict[str, int] = d
    return 1"#;
    for src in [
        src.to_owned(),
        src.replace("int] = d", "swap] = d")
            .replace("str] = d", "int] = d")
            .replace("swap] = d", "str] = d"),
    ] {
        let p = Script::parse(&src).unwrap();
        assert!(p.test().unwrap().iter().all(|e| e.passed()));
        let rows = p.test_typed_all().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|e| e.passed()));
        let list = src.replace("= {}", "= []").replace("Dict[str, ", "List[");
        let p = Script::parse(&list).unwrap();
        let rows = p.test_typed_all().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|e| e.passed()));
    }
}

#[test]
fn empty_mutable_collections_can_take_context_from_a_return_or_parameter() {
    let source = r#"type Tags = Dict[str, List[str]]
fn pass(d: Tags) -> Tags:
    return d

fn tags(flag: bool) -> Tags:
    var labels = {}
    if flag:
        var labels = {}
        labels["used"] = true
        if not labels["used"]:
            return {}
    return pass(labels)

fn names() -> List[str]:
    var empty = []
    return empty"#;
    for flag in [true, false] {
        same(source, "tags", vec![Bool(flag)], Dict(Default::default()));
        same(
            &source.replace("return pass(labels)", "return labels"),
            "tags",
            vec![Bool(flag)],
            Dict(Default::default()),
        );
    }
    same(source, "names", vec![], List(Default::default()));
}

#[test]
fn incompatible_assignments_are_checked_across_branches_without_running_them() {
    let base =
        "fn f() -> int:\n    var seen = 0\n    if false:\n        seen = 'bad'\n    return seen";
    for src in [
        base.to_owned(),
        base.replace("if false:", "for n in 0..0:"),
        base.replace("if false:", "while false:"),
    ] {
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            "4 type.assignment seen expected int got str (line 2)"
        );
    }
    let shadow = base.replace("seen = 'bad'", "var seen = 'ok'\n        seen = 'fine'");
    same(&shadow, "f", vec![], Int(0));
    let wrong = shadow.replace("seen = 'fine'", "seen = true");
    assert_eq!(
        Script::parse(&wrong).unwrap_err(),
        "5 type.assignment seen expected str got bool (line 4)"
    );
    let template =
        "fn f() -> int:\n    var d = {}\n    if false:\n        let msg = '{d}'\n    return 0";
    assert_eq!(
        Script::parse(template).unwrap_err(),
        "4 type.expected_scalar"
    );
}

#[test]
fn whole_variable_and_item_writes_share_a_declaration() {
    let source = r#"fn lookup(items: Dict[str, int], take: bool) -> int:
    var d = {}
    if take:
        d = items
    else:
        d["x"] = 1
    return d["x"]

fn f(flag: bool) -> int:
    var data = {}
    data["x"] = 12
    return lookup(data, flag)"#;
    same(source, "f", vec![Bool(true)], Int(12));
    same(source, "f", vec![Bool(false)], Int(1));
    let bad = source.replace("] = 1\n", "] = true\n");
    assert_eq!(
        Script::parse(&bad).unwrap_err(),
        "6 type.dict_conflict d got bool (line 4 wrote int)"
    );
    let reverse = bad
        .replace("d = items", "d[\"other\"] = true")
        .replace("d[\"x\"] = true", "d = items");
    assert_eq!(
        Script::parse(&reverse).unwrap_err(),
        "6 type.dict_conflict d got int (line 4 wrote bool)"
    );
    let list = "fn f() -> str:\n    var xs = []\n    xs = ['abc']\n    return xs[0]";
    same(list, "f", vec![], Str("abc".into()));
}

#[test]
fn replacing_a_dictionary_preserves_the_declared_domain_across_writes() {
    let source = r#"type Digit = int in 0..=9
fn change(seed: Dict[str, Digit], n: int) -> int:
    var d = {}
    d = seed
    d["x"] = n
    return d["x"]"#;
    let inputs = |n| vec![Dict(Default::default()), Int(n)];
    same(source, "change", inputs(7), Int(7));
    let p = Script::parse(source).unwrap();
    let err = p.call("change", inputs(10)).unwrap_err();
    assert_eq!(err, "5 type.expected Dict[str, Digit]");
    assert_eq!(p.call_typed("change", inputs(10)).unwrap_err(), err);
}

#[test]
fn an_expected_return_type_never_restricts_an_earlier_temporary_value() {
    let source = r#"type Digit = int in 0..=9
fn digits(flag: bool) -> Dict[str, Digit]:
    var d = {}
    if flag:
        return d
    d["n"] = 42
    d["n"] = 8
    return d

fn f() -> int:
    return digits(false)["n"]"#;
    same(source, "f", vec![], Int(8));
    let bad = source.replace("d[\"n\"] = 8", "d[\"n\"] = 10");
    let script = Script::parse(&bad).unwrap();
    assert!(script.call("f", vec![]).is_err());
    assert!(script.call_typed("f", vec![]).is_err());
}

#[test]
fn nested_literals_take_context_from_a_signature_but_never_a_sibling() {
    let source = r#"fn labels() -> (List[Dict[str, int]], List[str]):
    let refs = {}
    let names = []
    return ([refs], names)"#;
    same(
        source,
        "labels",
        vec![],
        Tuple(vec![
            List(vec![Dict(Default::default())].into()),
            List(Default::default()),
        ]),
    );
    for (expr, expected) in [
        ("([{}], [false])", "str"),
        ("([true], [])", "Dict[str, int]"),
    ] {
        let bad = source.replace("([refs], names)", expr);
        assert_eq!(
            Script::parse(&bad).unwrap_err(),
            format!("4 type.expected {expected}")
        );
    }
}

#[test]
fn check_conversions_and_templates_before_selecting_a_branch() {
    for (expr, code) in [
        ("v -> str", "type.expected_scalar"),
        ("v -> int", "type.cast"),
        ("1 + v -> str", "type.expected_scalar"),
        ("[] -> int", "type.cast"),
        ("None -> int", "type.cast"),
        ("[1] - 1 -> str", "type.expected int"),
        ("1 - [1] -> str", "type.expected int"),
        ("{} -> str", "type.expected_scalar"),
        ("(1, true) -> int", "type.cast"),
        ("1 -> str -> int", "type.cast"),
        ("1 -> other", "type.cast"),
        (r#""{v}""#, "type.expected_scalar"),
        (r#""{row.values}""#, "type.expected_scalar"),
        (r#""{row.missing}""#, "name.unknown_field missing"),
        (r#""{v[0]}""#, "syntax.interpolation"),
    ] {
        let src = format!("type Row:\n    values: List[int]\nfn f(v: List[int], row: Row) -> int:\n    if false:\n        let x = {expr}\n    return 0");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            format!("5 {code}"),
            "{expr}"
        );
    }
    let source = r#"fn f(v: int) -> str:
    let text = true + v + (v + 1) -> str
    return "{{v}} = {v} / {text}""#;
    same(source, "f", vec![Int(2)], Str("{v} = 2 / true23".into()));
}

#[test]
fn dictionaries_collect_evidence_from_both_paths_before_execution() {
    let src = r#"fn price(flag: bool, n: int) -> int:
    var prices = {}
    let before = prices
    if flag:
        prices["coffee"] = n + 1
    else:
        prices["coffee"] = 150
    let saved = prices
    prices["coffee"] = 90
    if "coffee" in before:
        return -1
    return saved["coffee"] + prices["coffee"]"#;
    for (flag, expected) in [(true, 98), (false, 240)] {
        same(src, "price", vec![Bool(flag), Int(7)], Int(expected));
    }
    let program = Script::parse(src).unwrap();
    let plan = program.typed("price").unwrap();
    let slot = plan.slots().iter().find(|s| s.name == "prices").unwrap();
    assert_eq!(slot.ty.to_string(), "Dict[str, int]");
    assert!(plan.to_string().contains("Dict[str, int]"));
    let err = Script::parse(&src.replace("= 150", "= true")).unwrap_err();
    assert_eq!(
        err,
        "7 type.dict_conflict prices got bool (line 5 wrote int)"
    );
    let err = Script::parse(&src.replace("= n + 1", "= true")).unwrap_err();
    assert_eq!(
        err,
        "7 type.dict_conflict prices got int (line 5 wrote bool)"
    );
}

#[test]
fn dictionary_writes_distinguish_slices_from_elements_by_index_type() {
    let src = r#"fn pick() -> int:
    let xs = [2, 3, 4]
    let span = 0..2
    var groups = {}
    groups["b"] = xs
    groups["a"] = xs[span]
    return groups["a"][1]"#;
    for index in ["span", "(span)", "0..2", "0..=1"] {
        let case = src.replace("xs[span]", &format!("xs[{index}]"));
        same(&case, "pick", vec![], Int(3));
        let only_slice = case.replace("    groups[\"b\"] = xs\n", "");
        same(&only_slice, "pick", vec![], Int(3));
    }
    let conflict = src.replace("= xs[span]", "= xs[1]");
    assert_eq!(
        Script::parse(&conflict).unwrap_err(),
        "6 type.dict_conflict groups got int (line 5 wrote List[int])"
    );
}

#[test]
fn range_aliases_follow_scope_and_loop_bindings_in_dictionary_writes() {
    let src = r#"fn pick(flag: bool) -> int:
    let xs = [2, 3, 4]
    let span = if flag: 0..2 else: 1..3
    let window = span
    var groups = {}
    var last = {}
    for span in window:
        last["x"] = xs[span]
    groups["a"] = xs[span]
    groups["b"] = xs[window]
    return groups["a"][0] + groups["b"][1] + last["x"]"#;
    same(src, "pick", vec![Bool(true)], Int(8));
    same(src, "pick", vec![Bool(false)], Int(11));
}

#[test]
fn guarded_integer_indices_and_ranges_keep_their_shape() {
    let src = r#"fn pick() -> int:
    let xs = [2, 3, 4]
    let i = xs.get(0) else 0
    var values = {}
    values["a"] = xs[i]
    return values["a"]"#;
    for (guard, expected) in [
        ("xs.get(0) else 0", 4),
        ("xs.get(4) else 0", 2),
        ("xs.get(0) else return 0", 4),
        ("Some(1) else 0", 3),
        (r#""1" -> int else 0"#, 3),
    ] {
        let case = src.replace("xs.get(0) else 0", guard);
        same(&case, "pick", vec![], Int(expected));
    }
    let slice = src
        .replace("xs.get(0) else 0", "Some(0..2) else return 0")
        .replace("return values[\"a\"]", "return values[\"a\"][1]");
    same(&slice, "pick", vec![], Int(3));
}

#[test]
fn get_and_subscript_agree_on_slice_types_in_dictionary_writes() {
    let src = r#"fn pick() -> int:
    let xs = [2, 3, 4]
    let span = 0..2
    let part = xs.get(span) else return 0
    var groups = {}
    groups["b"] = xs
    groups["a"] = part
    return groups["a"][1]"#;
    for index in ["span", "0..2"] {
        let case = src.replace("get(span)", &format!("get({index})"));
        same(&case, "pick", vec![], Int(3));
    }
    let nested = r#"fn pick() -> int:
    var groups = {}
    groups["a"] = [[1], []]
    return groups["a"][0][0]"#;
    same(nested, "pick", vec![], Int(1));
    let wrapped = src.replace(
        "let part = xs.get(span) else return 0",
        "let saved = Some(span)\n    let i = saved else 0\n    let part = xs[i]",
    );
    assert!(Script::parse(&wrapped)
        .unwrap_err()
        .contains("type.expected Range[int]"));
}

#[test]
fn sliced_literals_distinguish_empty_items_from_missing_type_information() {
    let src = r#"fn pick() -> int:
    let xs = [0, []]
    var d = {}
    d["b"] = [[1]]
    d["a"] = xs[1..2]
    return d["b"][0][0]"#;
    for (item, seed) in [("[]", "[[1]]"), ("[[]]", "[[[1]]]"), ("None", "[Some(1)]")] {
        let case = src
            .replace("0, []", &format!("0, {item}"))
            .replace("[[1]]", seed)
            .replace("return d[\"b\"][0][0]", "return 1");
        assert!(Script::parse(&case)
            .unwrap_err()
            .starts_with("2 type.list_item 2 expected int got "));
    }
    assert_eq!(
        Script::parse(src).unwrap_err(),
        "2 type.list_item 2 expected int got []"
    );
    let nested = r#"fn pick() -> int:
    var d = {}
    d["a"] = [[[1]], [[]], []]
    return d["a"][0][0][0]"#;
    same(nested, "pick", vec![], Int(1));
}

#[test]
fn conditional_list_items_pass_context_to_both_branches() {
    let src = r#"fn pick(flag: bool) -> int:
    var d = {}
    d["a"] = [[1], if flag: [] else: [2]]
    d["b"] = [["x"]]
    return d["a"][0][0]"#;
    for expr in ["if flag: [] else: [2]", "if flag: [2] else: []"] {
        let case = src.replace("if flag: [] else: [2]", expr);
        assert_eq!(
            Script::parse(&case).unwrap_err(),
            "4 type.dict_conflict d got List[List[str]] (line 3 wrote List[List[int]])"
        );
        let valid = case.replace("    d[\"b\"] = [[\"x\"]]\n", "");
        for flag in [true, false] {
            same(&valid, "pick", vec![Bool(flag)], Int(1));
        }
    }
}

#[test]
fn slicing_does_not_hide_a_differently_typed_first_item() {
    let src = r#"fn pick() -> str:
    let xs = [0, "a", "b"]
    var groups = {}
    groups["b"] = ["a"]
    groups["a"] = xs[1..3]
    return groups["a"][1]"#;
    assert_eq!(Script::parse(src).unwrap_err(), "2 type.expected int");
    let dynamic = src.replace("[0,", "[[0][0],");
    assert_eq!(Script::parse(&dynamic).unwrap_err(), "2 type.expected int");
    let homogeneous = src.replace("[0,", r#"["zero","#);
    same(&homogeneous, "pick", vec![], Str("b".into()));
}

#[test]
fn writes_to_shadowing_names_never_supply_an_outer_type() {
    let src = r#"fn price(n: int) -> int:
    var d = {}
    if n > 0:
        var d = {}
        d["a"] = true
        if not d["a"]:
            return -1
    d["a"] = n
    return d["a"]"#;
    same(src, "price", vec![Int(12)], Int(12));
    let unused = src.replace("    d[\"a\"] = n\n    return d[\"a\"]", "    return n");
    let program = Script::parse(&unused).unwrap();
    assert_eq!(program.call("price", vec![Int(12)]).unwrap(), Int(12));
    assert_eq!(program.call_typed("price", vec![Int(12)]).unwrap(), Int(12));
    let plan = program.typed("price").unwrap();
    let slots: Vec<_> = plan
        .slots()
        .iter()
        .filter(|s| s.name == "d")
        .map(|s| s.ty.to_string())
        .collect();
    assert_eq!(slots, ["{}", "Dict[str, bool]"]);
}

#[test]
fn infer_dict_values_from_loops_records_and_empty_list_context() {
    let src = r#"type Product:
    price: int

fn price(xs: List[int]) -> int:
    var numbers = {}
    var items = {}
    var offers = {}
    offers["empty"] = []
    for i, x in 0.., xs:
        numbers["last"] = x + i
        items["last"] = Product(x)
        offers["last"] = [x -> str]
    if offers["last"][0] != "7":
        return -1
    let last = items["last"]
    return last.price + numbers["last"]"#;
    same(
        src,
        "price",
        vec![List(vec![Int(4), Int(7)].into())],
        Int(15),
    );
}

#[test]
fn context_dependent_writes_do_not_choose_a_default_element_type() {
    let src = r#"fn lookup(n: int) -> int:
    var d = {}
    d["empty"] = None
    d["full"] = Some(n)
    let v = d["full"] else 0
    return v"#;
    same(src, "lookup", vec![Int(12)], Int(12));
    let reversed = src
        .replace("None", "Some(n)")
        .replace("full\"] = Some(n)", "full\"] = None");
    same(&reversed, "lookup", vec![Int(12)], Int(0));
    for (empty, kind) in [("None", "Option"), ("[]", "List"), ("{}", "Dict")] {
        let invalid = src.replace("None", empty).replace("Some(n)", "n");
        assert_eq!(
            Script::parse(&invalid).unwrap_err(),
            format!("4 type.dict_conflict d got int (line 3 wrote {kind})")
        );
    }
}

#[test]
fn dictionary_diagnostics_preserve_key_types_and_explicit_constraints() {
    let src = r#"type Score = int in 0..=9
fn score(n: int) -> int:
    var d = {}
    d["a"] = n
    return d["a"]"#;
    assert_eq!(
        Script::parse(&src.replace("d[\"a\"] =", "d[0] =")).unwrap_err(),
        "4 type.dict_key d expected str got int"
    );
    let annotated = src.replace("var d =", "var d: Dict[str, Score] =");
    same(&annotated, "score", vec![Int(9)], Int(9));
    let p = Script::parse(&annotated).unwrap();
    let err = p.call("score", vec![Int(10)]).unwrap_err();
    assert_eq!(err, "4 type.expected Dict[str, Score]");
    assert_eq!(p.call_typed("score", vec![Int(10)]).unwrap_err(), err);
}

#[test]
fn field_defaults_see_earlier_fields_in_a_fresh_scope() {
    let src = "type Seed:
\tn: int
type Row:
\tn: int = 2
\tpoints: int = twice(n)
\ttotal: int = n + points
fn twice(n: int) -> int:
\treturn n * 2
fn score(n: int) -> int:
\tlet points = 500
\tlet a = Row()
\tlet b = Row(points: n, n: 1)
\tlet seed = Seed(n: n)
\tlet c: Row
\t\t..seed
\tlet d = Row(..c, n: 0)
\treturn a.total + b.total + c.total + d.total";
    same(src, "score", vec![Int(5)], Int(6 + 6 + 15 + 15));
    let s = Script::parse(src).unwrap();
    let plan = s.typed("score").unwrap();
    assert_eq!(plan.callees().next().unwrap().name(), "twice");
    let ir = plan.to_string();
    assert!(ir.contains("defaults Row {") && ir.contains("points: int = call twice(#0: %0)"));
    assert_eq!(plan.call(vec![Int(1)]).unwrap(), Int(6 + 2 + 3 + 3));
}

#[test]
fn defaults_are_lazy_and_nested_constructors_do_not_share_fields() {
    let src = "type Pair:
\tx: int
\ty: int = 1 // 0
\tz: int = Pair(x: 2, y: 1, z: 3).x + x
fn read(x: int) -> int:
\treturn Pair(x: x, y: 8).z";
    same(src, "read", vec![Int(7)], Int(9));
    let tag = "type Event:
\tHit(n: int, points: int = n + 3)
\tMiss
fn score(n: int) -> Event:
\treturn Hit(n)";
    same(
        tag,
        "score",
        vec![Int(4)],
        Variant("Hit".into(), vec![Int(4), Int(7)]),
    );
}

#[test]
fn a_recursive_field_default_is_bounded_and_can_be_overridden() {
    let src = "type Row:
\tn: int = Row().n
fn safe() -> int:
\treturn Row(n: 7).n
fn circular() -> int:
\treturn Row().n";
    let script = Script::parse(src).unwrap();
    assert_eq!(script.call_typed("safe", vec![]).unwrap(), Int(7));
    let error = script.call("circular", vec![]).unwrap_err();
    assert!(error.ends_with("limit.expression_depth"), "{error}");
    assert_eq!(script.call_typed("circular", vec![]).unwrap_err(), error);
}

#[test]
fn supplied_arguments_and_range_checks_precede_later_defaults() {
    for (arguments, expected) in [
        ("", "type.expected"),
        ("points: 9223372036854775807 + 1", "runtime.overflow"),
        ("n: 2", "zero"),
    ] {
        let src = format!(
            "type Row:
\tn: int in 0..3 = 3
\tpoints: int = 1 // 0
fn read() -> int:
\treturn Row({arguments}).points"
        );
        let s = Script::parse(&src).unwrap();
        let error = s.call("read", vec![]).unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert_eq!(s.call_typed("read", vec![]).unwrap_err(), error);
    }
}

#[test]
fn every_embedded_example_uses_both_engines() {
    for (source, count) in [
        (CUP, 28),
        (STOCK, 9),
        (include_str!("../../../examples/records.qw"), 3),
        (include_str!("../../../examples/quasimodo/repairs.qw"), 26),
    ] {
        let p = Script::parse(source).unwrap();
        let examples = p.test_typed_all().unwrap();
        assert_eq!(examples.len(), count);
        assert!(examples.iter().all(|e| e.passed()));
        assert!(examples.windows(2).all(|pair| pair[0].line < pair[1].line));
    }
    let increment = Script::parse(
        "fn increment(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\treturn x + 1 -> int",
    )
    .unwrap();
    assert!(increment.test().unwrap()[0].passed());
    assert!(increment.test_typed_all().unwrap()[0].passed());

    // Even examples that skip the conversion see the same error.
    let bad = "fn bad(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\tif x == 1:\n\t\treturn 2\n\treturn [true] -> int";
    assert_eq!(Script::parse(bad).unwrap_err(), "6 type.cast");
}

#[test]
fn integer_cast_distinguishes_numbers_from_fallible_sums() {
    for (expr, expected) in [
        ("10", 10),
        ("10 + 3 - 1", 12),
        ("10 - 3 - 2 + 5", 10),
        ("(1 + 2)", 3),
    ] {
        let src = format!("fn total() -> int:\n\treturn {expr} -> int");
        same(&src, "total", vec![], Int(expected));
    }
    for (expr, expected) in [
        ("10 + '20'", 30),
        ("'1' + '2'", 3),
        ("('1' + '2')", 12),
        ("10 + '20' + (10 + 30 -> str)", 1060),
        ("'8' + 7 - 3", 12),
        ("'8' + '-3'", 5),
        ("'bad' + 1 // 0", -1),
        ("'01' + 4", -1),
        ("2 + '9223372036854775808'", -1),
    ] {
        let src = format!("fn total() -> int:\n\tlet n = {expr} -> int else -1\n\treturn n");
        same(&src, "total", vec![], Int(expected));
    }
}

#[test]
fn integer_cast_stops_at_the_first_overflow() {
    for expr in ["x + 1 -> int", "x + '1' + 1 // 0 -> int else -1"] {
        let src = format!("fn total(x: int) -> int:\n\tlet n = {expr}\n\treturn n");
        let script = Script::parse(&src).unwrap();
        let args = vec![Int(i64::MAX)];
        for outcome in [
            script.call("total", args.clone()),
            script.call_typed("total", args),
        ] {
            let err = outcome.unwrap_err();
            assert!(err.contains("runtime.overflow"), "{err}");
        }
    }
}

#[test]
fn the_cup_checks_error_payloads_after_list_destructuring() {
    for (line, error, args) in [
        ("", "BadLayout", vec![]),
        ("спор|Риф", "BadLayout", vec![]),
        (
            "спор|Риф|2|1,2,3|0,-1,50",
            "BadScore",
            vec![Str("-1".into())],
        ),
        ("лист|A|1,2,3|1,2|4,5,6", "WrongJudges", vec![]),
        (
            "спор|Риф|999999999999999999999|0,1,2",
            "BadStart",
            vec![Str("999999999999999999999".into())],
        ),
    ] {
        same(
            CUP,
            "parse_entry",
            vec![Str(line.into())],
            Variant("Err".into(), vec![Variant(error.into(), args)]),
        );
    }
}

#[test]
fn a_dictionary_keeps_first_key_order_and_last_value() {
    let row = |team: &str| {
        Record(
            "Standing".into(),
            vec![
                ("team".into(), Str(team.into())),
                ("total".into(), Int(120)),
                ("peak".into(), Int(65)),
            ],
        )
    };
    same(
        CUP,
        "positions",
        vec![List(vec![row("B"), row("A"), row("B")].into())],
        Dict(vec![("B".into(), Int(3)), ("A".into(), Int(2))].into()),
    );
    same(
        CUP,
        "positions",
        vec![List(vec![].into())],
        Dict(vec![].into()),
    );
}

#[test]
fn optional_lookup_is_lazy_and_dictionary_writes_are_checked() {
    let src = "fn find(key: str) -> int:
\tvar table: Dict[str, int] = {}
\ttable['A'] = 1
\ttable['A'] = 9
\tlet v = table.get(key) else 7
\treturn v";
    same(src, "find", vec![Str("A".into())], Int(9));
    same(src, "find", vec![Str("Z".into())], Int(7));
    same(
        &src.replace("else 7", "else 1 // 0"),
        "find",
        vec![Str("A".into())],
        Int(9),
    );
    let src = src.replace("int]", "int in 0..5]");
    let s = Script::parse(&src).unwrap();
    for answer in [
        s.call("find", vec![Str("A".into())]),
        s.call_typed("find", vec![Str("A".into())]),
    ] {
        assert!(answer.unwrap_err().contains("type.expected Dict"));
    }
}

fn stock() -> Value {
    Record(
        "Stock".into(),
        vec![("free".into(), Int(10)), ("held".into(), Int(2))],
    )
}

#[test]
fn method_commits_only_after_success_and_valid_contracts() {
    let script = Script::parse(STOCK).unwrap();
    let plan = script.typed("Stock.reserve!").unwrap();
    let mut x = stock();
    assert!(plan
        .call(vec![Int(1)])
        .unwrap_err()
        .contains("call.receiver"));
    assert_eq!(
        plan.call_method(&mut x, vec![Int(11)]).unwrap(),
        Variant(
            "Err".into(),
            vec![Variant("InsufficientStock".into(), vec![])]
        )
    );
    assert_eq!(x, stock());
    assert_eq!(
        plan.call_method(&mut x, vec![Int(10)]).unwrap(),
        Variant("Ok".into(), vec![Int(12)])
    );
    assert_eq!(
        x,
        Record(
            "Stock".into(),
            vec![("free".into(), Int(0)), ("held".into(), Int(12))]
        )
    );

    for (rhs, diagnostic) in [
        ("self.free", "contract.failed"),
        ("-1", "type.expected Stock"),
        ("1 // 0", "zero"),
    ] {
        let source = STOCK.replace("free: self.free - amount", &format!("free: {rhs}"));
        let script = Script::parse(&source).unwrap();
        let mut x = stock();
        let e = script
            .typed("Stock.reserve!")
            .unwrap()
            .call_method(&mut x, vec![Int(2)])
            .unwrap_err();
        assert!(e.contains(diagnostic), "{e}");
        assert_eq!(x, stock());
    }
}

#[test]
fn an_indirect_err_cannot_commit_a_patch() {
    let source = STOCK.replace("return Ok(reserved)", "return refuse()")
        + "\nfn refuse() -> Result[int, Failure]:\n\treturn Err(InvalidAmount)\n";
    let script = Script::parse(&source).unwrap();
    let mut x = stock();
    let e = script
        .typed("Stock.reserve!")
        .unwrap()
        .call_method(&mut x, vec![Int(2)])
        .unwrap_err();
    assert!(e.contains("edit.invalid_return"), "{e}");
    assert_eq!(x, stock());
    assert!(script.test().unwrap_err().contains("edit.invalid_return"));
}

const EACH: &str = "fn convert(n: int) -> Result[int, int]:
\tif n < 0:
\t\treturn Err(n)
\treturn Ok(10 // n)

fn guarded(ns: List[int]) -> Result[List[int], int]:
\tlet items = each convert in ns else return
\treturn Ok(items)

fn plain(ns: List[int]) -> List[Result[int, int]]:
\treturn each convert in ns";

#[test]
fn each_stops_at_the_first_err_only_with_propagation() {
    let err = Variant("Err".into(), vec![Int(-4)]);
    same(
        EACH,
        "guarded",
        vec![List(vec![Int(1), Int(-4), Int(0)].into())],
        err.clone(),
    );
    same(
        EACH,
        "guarded",
        vec![List(vec![].into())],
        Variant("Ok".into(), vec![List(vec![].into())]),
    );
    same(
        EACH,
        "plain",
        vec![List(vec![Int(-4), Int(5)].into())],
        List(vec![err, Variant("Ok".into(), vec![Int(2)])].into()),
    );
}

#[test]
fn exhaustiveness_and_shadowing_are_checked_for_match() {
    let source = EACH.to_owned()
        + "
fn value(n: int) -> int:
\tlet amount: int
\t\tmatch convert(n):
\t\t\tOk(let n) => n
\t\t\tErr(_) => 0
\treturn n + amount

fn status(n: int) -> int:
\tmatch convert(n):
\t\tOk(let amount) => return amount
\t\tErr(let error) => return error";
    for (name, input, expected) in [
        ("value", 2, 7),
        ("value", -3, -3),
        ("status", 2, 5),
        ("status", -3, -3),
    ] {
        same(&source, name, vec![Int(input)], Int(expected));
    }
    let incomplete = source.replace("\n\t\tErr(let error) => return error", "");
    assert!(Script::parse(&incomplete)
        .unwrap_err()
        .contains("match.missing Err"));
}

#[test]
fn static_errors_fail_even_for_empty_or_untaken_paths() {
    for (src, name, expected) in [
        (
            STOCK.replace("var items:", "let items:"),
            "reserve",
            "edit.immutable",
        ),
        (
            STOCK.replace("items[product].held", "items[3].held"),
            "reserve",
            "type.dict_key items expected str got int",
        ),
        (
            STOCK.replace("name, item in items", "item in items"),
            "reserve",
            "loop.arity expected 2 got 1",
        ),
        (
            STOCK.replace("return Ok(reserved)", "return Ok(false)"),
            "Stock.reserve!",
            "type.expected Result[int, Failure]",
        ),
        (
            STOCK.replace("return Ok(reserved)", "return Err(InvalidAmount)"),
            "Stock.reserve!",
            "edit.invalid_return",
        ),
        (
            EACH.replace("Result[List[int], int]", "Result[List[int], str]"),
            "guarded",
            "type.propagation",
        ),
        (
            STOCK.replace(
                "let _ = stock.reserve!(amount) else return",
                "let _ = stock.reserve!(amount) else 'bad'",
            ),
            "reserve",
            "type.expected int",
        ),
    ] {
        let e = match Script::parse(&src) {
            Ok(program) => program.typed(name).unwrap_err(),
            Err(error) => error,
        };
        assert!(e.contains(expected), "expected {expected}, got {e}");
    }
}

#[test]
fn subtractions_inside_a_cast_share_one_level_of_expression_depth() {
    let src = "fn remaining(rounds: int) -> int:\n\
               \tif rounds <= 0:\n\
               \t\treturn 0\n\
               \treturn remaining(rounds - 1) - 1 - 1 -> int";
    same(src, "remaining", vec![Int(32)], Int(-64));
    same(
        "fn label() -> str:\n\treturn 'x' + 15 - 5 - (6 - 4) -> str",
        "label",
        vec![],
        Str("x8".into()),
    );
}

#[test]
fn explicit_string_conversion_keeps_groups_and_numeric_subtraction() {
    for (expr, expected) in [
        ("1 + 2 -> str", "12"),
        ("(1 + 2) -> str", "3"),
        ("42 + 'abc' -> str", "42abc"),
        ("true + 10 - 3 + 'x' -> str", "true7x"),
        ("(1 + 2 -> str) + 3 -> str", "123"),
        ("9223372036854775807 + 1 -> str", "92233720368547758071"),
    ] {
        same(
            &format!("fn f() -> str:\n\treturn {expr}"),
            "f",
            vec![],
            Str(expected.into()),
        );
    }
}

#[test]
fn empty_rows_get_types_from_their_siblings_without_changing_evaluation_order() {
    for rows in [r#"[[], ["a"]]"#, r#"[["a"], []]"#] {
        let src = format!("fn rows() -> str:\n    let xs = {rows}\n    return xs.to_json()");
        same(&src, "rows", vec![], Str(rows.replace(", ", ",")));
    }
    let source = r#"fn empty() -> str:
    var d = {}
    d["rows"] = []
    d["matrix"] = [[]]
    let xs = [[], [[]]]
    var pairs = []
    pairs.push!(([], {}))
    return d["matrix"].to_json() + xs.to_json()
"#;
    same(source, "empty", vec![], Str("[[]][[],[[]]]".into()));
    let reversed = source.replace(
        "d[\"rows\"] = []\n    d[\"matrix\"] = [[]]",
        "d[\"matrix\"] = [[]]\n    d[\"rows\"] = []",
    );
    same(&reversed, "empty", vec![], Str("[[]][[],[[]]]".into()));
    let alias = r#"fn read(xs: List[str]) -> int:
    return 3
fn f() -> int:
    let empty = []
    var data = {}
    data["pending"] = empty
    var other = empty
    other.push!(7)
    return read(empty) + other[0]"#;
    same(alias, "f", vec![], Int(10));
}

#[test]
fn nested_edits_refine_only_the_target_and_preserve_earlier_snapshots() {
    let source = r#"fn append(n: int) -> int:
    var data = {}
    data["a"] = {}
    edit data["a"] as row:
        row["v"] = []
        edit row["v"] as items:
            items.push!(n)
        else:
            return -1
    else:
        return -2
    return data["a"]["v"][0]"#;
    same(source, "append", vec![Int(37)], Int(37));
    for init in ["var m = [[]]", "var m = []\n    m.push!([])"] {
        let src = format!(
            r#"fn f() -> int:
    {init}
    let snapshot = m
    edit m[0] as m:
        m.push!(8)
    else:
        return -1
    if snapshot[0] != []:
        return -2
    return m[0][0]"#
        );
        same(&src, "f", vec![], Int(8));
    }
    let copy = r#"fn f() -> str:
    var d = {}
    d["pending"] = []
    var full = {}
    full["a"] = ["ok"]
    d = full
    return d["a"][0]"#;
    same(copy, "f", vec![], Str("ok".into()));
}

#[test]
fn a_bare_guard_must_preserve_the_failure_type_even_in_a_skipped_branch() {
    let prefix = r#"fn read(n: int) -> Result[int, str]:
    if n < 0:
        return Err("negative")
    return Ok(n)

fn f(n: int) -> Result[int, int]:
    if n < 0:
        let saved = read(n)
        let item = "#;
    for expr in ["read(n)", "saved", "each read in [n]", "[n].get(0)"] {
        let src = format!("{prefix}{expr} else return\n    return Ok(n)");
        assert_eq!(Script::parse(&src).unwrap_err(), "9 type.propagation");
        let mapped = src.replace("else return", "else return Err(4)");
        same(
            &mapped,
            "f",
            vec![Int(1)],
            Variant("Ok".into(), vec![Int(1)]),
        );
        if expr != "[n].get(0)" {
            same(
                &mapped,
                "f",
                vec![Int(-1)],
                Variant("Err".into(), vec![Int(4)]),
            );
        }
    }
}

#[test]
fn explicit_error_cannot_patch_a_receiver_even_before_a_call() {
    let src = r#"type Box:
    n: int
fn Box.add!(delta: int) -> Result[int, str]:
    if delta < 0:
        return Err("negative")
            n: 0
    return Ok(self.n)"#;
    assert_eq!(Script::parse(src).unwrap_err(), "5 edit.invalid_return");
    let safe = src.replace("            n: 0\n", "").replace(
        "return Ok(self.n)",
        "return Ok(self.n + delta)\n        n: self.n + delta",
    );
    let script = Script::parse(&safe).unwrap();
    let method = script.typed("Box.add!").unwrap();
    let mut receiver = Record("Box".into(), vec![("n".into(), Int(3))]);
    assert_eq!(
        method.call_method(&mut receiver, vec![Int(4)]).unwrap(),
        Variant("Ok".into(), vec![Int(7)])
    );
    let committed = receiver.clone();
    assert_eq!(
        method.call_method(&mut receiver, vec![Int(-2)]).unwrap(),
        Variant("Err".into(), vec![Str("negative".into())])
    );
    assert_eq!(receiver, committed);
    assert_eq!(receiver, Record("Box".into(), vec![("n".into(), Int(7))]));
}

#[test]
fn incompatible_empty_shapes_do_not_depend_on_the_order_of_writes() {
    for (a, b) in [("[[]]", "[{}]"), ("[[]]", "[1]"), ("[]", "7")] {
        for (first, last) in [(a, b), (b, a)] {
            for body in [
                format!("var rows = []\n    rows.push!({first})\n    if false:\n        rows.push!({last})"),
                format!("var rows = {{}}\n    rows['a'] = {first}\n    if false:\n        rows['b'] = {last}"),
            ] {
                let src = format!("fn f() -> int:\n    {body}\n    return 0");
                let err = Script::parse(&src).unwrap_err();
                assert!(["type.collection_shape", "type.dict_conflict", "type.expected"].iter().any(|key| err.contains(key)), "{src}\n{err}");
            }
        }
    }
}
