use qwain_core::script::{GapReport, Script, Value};

const SHOP: &str = include_str!("../../../examples/shop/gaps.qw");
const CART: &str = include_str!("../../../examples/shop/cart.qw");

fn search(source: &str, name: &str) -> GapReport {
    Script::parse(source).unwrap().gaps(name).unwrap()
}

#[test]
fn ask_for_the_threshold_then_its_neighbor_and_stop_when_both_are_known() {
    let report = search(CART, "shipping");
    assert_eq!((report.examples, report.probes, report.skipped), (2, 2, 0));
    assert!(!report.limited);
    assert_eq!(report.questions.len(), 1);
    let q = &report.questions[0];
    assert_eq!((q.kind, q.line), ("boundary", 6));
    assert_eq!(q.example, "50 => ?");
    let more = CART.replace("80 => 0", "50 => 0\n\t\t80 => 0");
    assert_eq!(search(&more, "shipping").questions[0].example, "49 => ?");
    let full = more.replace("50 => 0", "49 => 5\n\t\t50 => 0");
    let done = search(&full, "shipping");
    assert!(done.questions.is_empty());
    assert_eq!(done.probes, 0);
}

#[test]
fn interaction_requires_four_valid_cells_and_a_change_in_behavior() {
    let report = search(SHOP, "discount");
    assert_eq!(report.probes, 2);
    let q = &report.questions[0];
    assert_eq!(q.kind, "combination");
    assert_eq!(q.example, "(69, true) => ?");
    assert!(q.reason.contains("card") && q.reason.contains("total = 70"));
    assert_eq!(report.questions.len(), 2);
    assert_eq!(report.questions[1].example, "(70, false) => ?");
    let redundant = SHOP.replace("and card:", "and (card or not card):");
    let report = search(&redundant, "discount");
    assert!(report.questions.iter().all(|q| q.kind == "boundary"));
}

#[test]
fn a_reversal_can_expose_a_wrong_requirement_without_a_second_implementation() {
    let report = search(SHOP, "vote");
    let q = &report.questions[0];
    assert_eq!(q.kind, "argument_order");
    assert_eq!(q.example, "(3, 7) => ?");
    assert_eq!(q.inputs, [Value::Int(3), Value::Int(7)]);
    for (i, q) in report.questions.iter().enumerate() {
        assert!(report.questions[..i].iter().all(|p| p.inputs != q.inputs));
    }
    let fixed = SHOP.replace("x >= 7 and y", "x >= 3 and y");
    let report = search(&fixed, "vote");
    assert!(report.questions.iter().all(|q| q.kind != "argument_order"));
    let answered = SHOP.replace("(7, 3) => 1", "(7, 3) => 1\n\t\t(3, 7) => 1");
    let error = Script::parse(&answered).unwrap().gaps("vote").unwrap_err();
    assert!(error.ends_with("gaps.failing_example"));
}

#[test]
fn try_ties_and_handle_reversed_comparisons_and_integer_extremes() {
    let src = "fn f(a: int, b: int) -> bool:\n\texamples:\n\t\t(5, 2) => true\n\treturn a >= b";
    let report = search(src, "f");
    let tie = report
        .questions
        .iter()
        .find(|q| q.kind == "equality")
        .unwrap();
    assert_eq!(tie.example, "(2, 2) => ?");
    for (test, question) in [
        ("-3 < x", "-3 => ?"),
        ("x != -9223372036854775808", "-9223372036854775808 => ?"),
        ("x != 9223372036854775807", "9223372036854775807 => ?"),
    ] {
        let src = format!("fn f(x: int) -> bool:\n\texamples:\n\t\t0 => true\n\treturn {test}");
        assert_eq!(search(&src, "f").questions[0].example, question);
    }
}

#[test]
fn invalid_inputs_supply_no_evidence_and_unrelated_failures_do_not_run() {
    let src = "fn f(x: int in 0..=9) -> bool:\n\texamples:\n\t\t2 => true\n\treturn x >= 0";
    let report = search(src, "f");
    assert_eq!(report.skipped, 1);
    assert!(report.questions.is_empty());
    let src = "fn f(x: int) -> bool:\n\texamples:\n\t\t2 => true\n\treturn x > 0 or 1 // x > 0";
    let report = search(src, "f");
    assert_eq!(report.skipped, 1);
    assert!(report.questions.is_empty());
    let src = format!("{CART}\nfn bad(x: int) -> int:\n\texamples:\n\t\t2 => 1\n\treturn x\n");
    let script = Script::parse(&src).unwrap();
    assert!(script.can_find_gaps("bad"));
    let error = script.gaps("bad").unwrap_err();
    assert!(error.ends_with("gaps.failing_example"));
    assert_eq!(script.gaps("shipping").unwrap().questions.len(), 1);
}

#[test]
fn bounded_search_is_deterministic_and_does_not_confuse_limits_with_coverage() {
    let mut src = String::from("fn f(x: int) -> int:\n\texamples:\n\t\t90 => 90\n");
    for i in 1..=34 {
        src.push_str(&format!("\tif x < {i}:\n\t\treturn {i}\n"));
    }
    src.push_str("\treturn 90\n");
    let report = search(&src, "f");
    assert_eq!(report.questions.len(), 6);
    assert!(report.limited && report.probes <= 256);
    let short = Script::parse("fn f(x: int) -> int:\n\treturn x").unwrap();
    assert!(!short.can_find_gaps("f"));
    assert_eq!(short.gaps("f").unwrap_err(), "example.none");
    let cases: String = (0..65).map(|i| format!("\t\t{i} => {i}\n")).collect();
    let src = format!("fn f(x: int) -> int:\n\texamples:\n{cases}\treturn x");
    let long = Script::parse(&src).unwrap();
    assert_eq!(long.gaps("f").unwrap_err(), "gaps.example_limit");
}

#[test]
fn a_new_input_can_be_useful_even_when_search_has_no_question() {
    let source = "fn pool(x: int in 0..=10, y: int in 0..=10) -> int:\r\n    examples where symmetric(x, y):\r\n        (2, 4) => 3\r\n    # Keep me here\r\n    return x // 2 + y // 2";
    let script = Script::parse(source).unwrap();
    assert!(script.gaps("pool").unwrap().questions.is_empty());
    let q = script.ask_example("pool", "5,5").unwrap();
    assert_eq!(q.example(), "(5, 5) => ?");
    let r = q.answer("5", &mut None).unwrap();
    assert_eq!(r.row.actual, Value::Int(4));
    assert!(!r.row.passed());
    assert_eq!(
        r.source,
        source.replace("    #", "        (5, 5) => 5\r\n    #")
    );
    assert_eq!(script.source(), source);
    assert!(q.answer("4", &mut None).unwrap().row.passed());
    for input in [
        "(2, 4)",
        "11,0",
        "0,false",
        "1",
        "2,4,0",
        "1, 2+3",
        "(3,4) => 7",
        "1, 0\n",
    ] {
        assert!(script.ask_example("pool", input).is_err(), "{input}");
    }
    for value in [
        "true",
        "3 # comment",
        "1\n\t\t(7, 7) => 5",
        "1 + 1",
        "9223372036854775808",
    ] {
        assert!(q.answer(value, &mut None).is_err(), "{value}");
    }
}

#[test]
fn checking_a_requirement_is_local_and_preserves_full_width_scalar_values() {
    let source = "fn old(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\treturn x\nfn keep(x: int, yes: bool) -> bool:\n\texamples:\n\t\t(0, true) => true\n\treturn yes";
    let s = Script::parse(source).unwrap();
    assert!(s.ask_example("old", "3").is_err());
    let q = s
        .ask_example("keep", "(-9223372036854775808, false)")
        .unwrap();
    let r = q.answer("false", &mut None).unwrap();
    assert_eq!(r.example, "(-9223372036854775808, false) => false");
    assert!(r.row.passed());
    assert!(q.answer("0", &mut None).is_err());
    assert!(s.ask_example("keep", "0, true").is_err());
    let limited =
        Script::parse("fn f(x: int) -> int in 0..=2:\n\texamples:\n\t\t0 => 0\n\treturn 0")
            .unwrap();
    assert!(limited
        .ask_example("f", "5")
        .unwrap()
        .answer("3", &mut None)
        .is_err());
}

#[test]
fn a_full_block_is_searchable_but_has_no_room_for_an_answer() {
    let cases: String = (0..64).map(|i| format!("\t\t{i} => {i}\n")).collect();
    let src = format!("fn f(x: int) -> int:\n\texamples:\n{cases}\treturn x");
    let script = Script::parse(&src).unwrap();
    assert!(script.can_find_gaps("f"));
    assert!(matches!(script.ask_example("f", "80"), Err(e) if e == "gaps.example_limit"));
}

#[test]
fn flat_records_keep_sibling_fields_and_validate_literal_answers() {
    let source = "type Id = int in 6..=7\ntype Bill:\n\trecipient: Id\n\tmarked: bool\nfn unchanged(p: Bill, tag: int) -> bool:\n\texamples:\n\t\t(Bill(7, true), 12) => true\n\treturn p.recipient == 7 and p.marked";
    let script = Script::parse(source).unwrap();
    let report = script.gaps("unchanged").unwrap();
    assert!(!report.no_strategy);
    assert!(report
        .questions
        .iter()
        .any(|q| q.example == "(Bill(6, true), 12) => ?" && q.reason.contains("p.recipient")));
    assert!(report
        .questions
        .iter()
        .any(|q| q.example == "(Bill(7, false), 12) => ?"));
    for question in &report.questions {
        let input = question.example.strip_suffix(" => ?").unwrap();
        assert!(!input.contains("Bill(8,"));
        let q = script.ask_example("unchanged", input).unwrap();
        assert_eq!(q.example(), question.example);
        assert!(q.answer("false", &mut None).unwrap().row.passed());
    }
    for text in [
        "Bill(8, true), 12",
        "Bill(6, 1), 12",
        "Bill(2+4, true), 12",
        "Other(6, true), 12",
        "Bill(6, true),\n12",
        "Bill(6), 12",
        "Bill(6, true), echo()",
    ] {
        assert!(script.ask_example("unchanged", text).is_err(), "{text}");
    }
    let nested = "type Leaf:\n\tn: int\ntype Block:\n\titem: Leaf\nfn keep(a: Block) -> bool:\n\texamples:\n\t\tBlock(Leaf(1)) => true\n\treturn true";
    let script = Script::parse(nested).unwrap();
    assert!(!script.can_find_gaps("keep"));
    assert_eq!(script.gaps("keep").unwrap_err(), "gaps.unsupported a Block");
}

#[test]
fn quotient_probes_follow_euclidean_steps_and_stay_inside_the_domain() {
    let src = "fn units(bytes: int) -> int:\n\texamples:\n\t\t5500 => 1\n\t\t6500 => 2\n\treturn (bytes + 6143) // 6144";
    let report = search(src, "units");
    assert_eq!(
        (report.probes, report.skipped, report.questions.len()),
        (2, 0, 1)
    );
    assert_eq!(report.questions[0].example, "6144 => ?");
    let first = src.replace("6500 => 2", "6500 => 2\n\t\t6144 => 1");
    assert_eq!(search(&first, "units").questions[0].example, "6145 => ?");
    let both = first.replace("6144 => 1", "6144 => 1\n\t\t6145 => 2");
    let done = search(&both, "units");
    assert!(!done.no_strategy && done.questions.is_empty() && done.probes == 0);
    for (domain, row, expected) in [
        ("int", "-11 => -2", "-10 => ?"),
        ("int in 0..=10", "0 => 0", "9 => ?"),
        ("int in -9..=0", "-2 => -1", "-1 => ?"),
        (
            "int",
            "9223372036854775807 => 922337203685477580",
            "9223372036854775799 => ?",
        ),
        (
            "int",
            "-9223372036854775808 => -922337203685477581",
            "-9223372036854775801 => ?",
        ),
    ] {
        let source = format!("fn f(n: {domain}) -> int:\n\texamples:\n\t\t{row}\n\treturn n // 10");
        let report = search(&source, "f");
        assert_eq!(report.skipped, 0);
        assert_eq!(report.questions[0].example, expected);
    }
    let unknown = search(
        "fn f(n: int) -> int:\n\texamples:\n\t\t3 => 1\n\treturn 3 // n",
        "f",
    );
    assert!(unknown.no_strategy && unknown.probes == 0);
    let unchanged = search(
        "fn f(n: int) -> int:\n\texamples:\n\t\t3 => 1\n\tlet q = n // 2\n\treturn 1",
        "f",
    );
    assert!(unchanged.questions.is_empty() && unchanged.probes > 0);
}

#[test]
fn a_tariff_field_changes_without_changing_the_other_arguments() {
    let source = "type Invoice:\n\tbytes: int\n\tflag: bool\nfn fee(x: int, p: Invoice, y: int) -> int:\n\texamples:\n\t\t(7, Invoice(5500, false), 9) => 1\n\treturn (p.bytes + 6143) // 6144";
    let report = search(source, "fee");
    let q = &report.questions[0];
    assert_eq!(q.example, "(7, Invoice(6144, false), 9) => ?");
    let script = Script::parse(source).unwrap();
    let ask = script
        .ask_example("fee", "(7, Invoice(6144, false), 9)")
        .unwrap();
    assert!(ask.answer("1", &mut None).unwrap().row.passed());
}
