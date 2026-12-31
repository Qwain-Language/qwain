use qwain_core::script::{project::Snapshot, MutationOutcome, Script};

fn snapshot(source: &str) -> Snapshot {
    Snapshot::parse("entry.qw", &[("entry.qw", source)]).unwrap()
}

#[test]
fn an_empty_input_can_hide_a_dropped_branch_value() {
    let text = "## Копии\nfn copies(items: int in 0..=4, limit: int in 0..=4) -> int:
\texamples:
\t\t(0, 1) => 0
\t\t(4, 2) => 2
\treturn if items < limit: items else: limit"
        .replace('\n', "\r\n");
    let base = snapshot(&text);
    let report = base.mutation_audit(None).unwrap();
    assert_eq!(report.changes.len(), 2);
    let lost = &report.changes[0];
    assert_eq!(lost.offset, text.find("items else:").unwrap());
    assert_eq!((&*lost.before, &*lost.after), ("items", "0"));
    let MutationOutcome::Uncovered { witness, .. } = &lost.outcome else {
        panic!("{lost:?}")
    };
    assert_eq!(witness.changed_result, "0");
    let other = &report.changes[1];
    assert_eq!(other.offset, text.rfind("limit").unwrap());
    assert!(matches!(
        other.outcome,
        MutationOutcome::Detected { line: 5, .. }
    ));
    let with_example = text.replace("\treturn", &format!("\t\t{}\r\n\treturn", witness.example));
    let checked = snapshot(&with_example).mutation_audit(None).unwrap();
    assert_eq!(checked.counts().detected, 2);
    assert_eq!(base.file("entry.qw").unwrap().source(), text);
}

#[test]
fn dropping_a_branch_requires_two_distinct_integer_bindings() {
    for (ty, expr, arg) in [
        ("str", "if ok: x else: y", "\"x\""),
        ("int", "if ok: x else: x", "1"),
        ("int", "if ok: x else: 0", "1"),
        ("int", "if ok: x else: y * 2", "1"),
        ("int", "if ok: x else: if ok: y else: x", "1"),
    ] {
        let src = format!("fn pick(ok: bool, x: {ty}, y: {ty}) -> {ty}:\n\texamples:\n\t\t(true, {arg}, {arg}) => {arg}\n\treturn {expr}");
        let report = snapshot(&src).mutation_audit(None).unwrap();
        assert_eq!(report.status(), "no_changes", "{expr}");
    }
}

#[test]
fn each_suggestion_replays_as_written_even_in_a_nested_call() {
    // A numeric row and a nested record. The shorter input returns before
    // either boundary. Only one seed has a usable delimiter.
    let text = r#"import std.stats.count

type Ledger:
	cells: List[List[int]]

type Store:
	ledger: Ledger
	open: bool
	total: int

fn tally(s: Store, line: str) -> Result[int, str]:
	examples:
		(Store(ledger: Ledger(cells: []), open: true, total: 3), "oops") => Err("length")
		(Store(ledger: Ledger(cells: []), open: false, total: 3), "1;2") => Err("length")
	let fields = split(line, ";") else return Err("split")
	if count(fields) != 4:
		return Err("length")
	let n = fields[3] -> int else return Err("parse")
	if n < -2 or n > 7:
		return Err("bad {{value}}")
	if s.open:
		let extra = s.ledger.cells[1][0]
		return Ok(s.total + 1)
	return Ok(s.total + n)
"#
    .replace('\n', "\r\n");
    let base = snapshot(&text);
    let result = base.mutation_audit(Some("tally")).unwrap();
    assert_eq!(result.status(), "uncovered", "{result:?}");
    assert_eq!(result.changes.len(), 4);
    let mut examples = Vec::new();
    for change in &result.changes {
        let MutationOutcome::Uncovered { witness: w, .. } = &change.outcome else {
            panic!("{change:?}")
        };
        assert_eq!(
            &text[change.offset..change.offset + change.before.len()],
            change.before
        );
        let mut changed = text.clone();
        changed.replace_range(
            change.offset..change.offset + change.before.len(),
            &change.after,
        );
        let insert = |source: &str| {
            source.replace(
                "\tlet fields",
                &format!("\t\t{}\r\n\tlet fields", w.example),
            )
        };
        for (src, passes) in [(&text, true), (&changed, false)] {
            let rows = Script::parse(&insert(src))
                .unwrap()
                .test_typed_all()
                .unwrap();
            assert_eq!(rows.len(), 3);
            assert!(rows[..2].iter().all(|r| r.passed()));
            assert_eq!(rows[2].passed(), passes);
        }
        examples.push(w.example.as_str());
    }
    assert!(examples[0].contains(r#""0;0;0;-3") => Err("bad {{value}}")"#));
    assert!(examples[1].contains(r#""0;0;0;8")"#));
    assert!(examples[2].contains("cells: [[0], [0]]"));
    assert_eq!(base.file("entry.qw").unwrap().source(), text);
    let all = text.replace(
        "\tlet fields",
        &format!("\t\t{}\r\n\tlet fields", examples.join("\r\n\t\t")),
    );
    let final_report = snapshot(&all).mutation_audit(None).unwrap();
    assert_eq!(final_report.status(), "detected", "{final_report:?}");
    assert_eq!(final_report.examples, 6);
}

#[test]
fn escaped_newlines_stay_inside_a_single_executable_example() {
    let source = r#"import std.stats.count

fn whole(text: str) -> bool:
	examples:
		"first\nsecond" => false
	let parts = split(text, "\n") else return false
	let n = count(parts)
	return n > 2
"#;
    let r = snapshot(source).mutation_audit(None).unwrap();
    let MutationOutcome::Uncovered { witness: w, .. } = &r.changes[0].outcome else {
        panic!("{r:?}")
    };
    assert_eq!(w.example, r#""first\nfirst\nsecond" => true"#);
    assert_eq!(w.changed_result, "false");
}

#[test]
fn two_matching_records_can_expose_a_missing_increment() {
    let source = r#"type Reading:
	n: int

type Pair:
	a: Reading
	b: Reading

fn matches(rows: List[Pair]) -> int:
	examples:
		[Pair(Reading(2), Reading(3))] => 0
	var n = 0
	for row in rows:
		if row.a.n == row.b.n:
			n = n + 1
	return n
"#;
    let r = snapshot(source).mutation_audit(None).unwrap();
    let MutationOutcome::Uncovered { witness: w, .. } = &r.changes[0].outcome else {
        panic!("{r:?}")
    };
    assert_eq!(w.example, "[Pair(a: Reading(n: 3), b: Reading(n: 3))] => 1");
    assert_eq!(w.changed_result, "0");
}

#[test]
fn no_wrapped_bound_or_partial_operand_and_no_changes_to_literals() {
    let source = r#"fn price(x: int) -> bool:
    examples:
        2 => false
    let label = "x < 0 and x + 1"
    return x > 9223372036854775807 or x < 1 * 2 or x >= 5
"#;
    let report = snapshot(source).mutation_audit(None).unwrap();
    assert_eq!(report.changes.len(), 1, "{report:?}");
    assert_eq!(report.changes[0].before, "x >= 5");
}

#[test]
fn names_must_be_unique_in_the_reachable_graph() {
    let a = "pub fn cost(x: int) -> int:\n\texamples:\n\t\t0 => 1\n\treturn x + 1\n";
    let p = Snapshot::parse(
        "main.qw",
        &[
            (
                "main.qw",
                "import left.a\nimport right.b\nfn f(n: int) -> int:\n\treturn a(n) + b(n)",
            ),
            (
                "left.qw",
                &format!("{a}pub fn a(x: int) -> int:\n\treturn cost(x)"),
            ),
            (
                "right.qw",
                &format!("{a}pub fn b(x: int) -> int:\n\treturn cost(x)"),
            ),
        ],
    )
    .unwrap();
    assert_eq!(
        p.mutation_audit(Some("cost")).unwrap_err(),
        "mutations.ambiguous_function"
    );
    assert_eq!(
        p.mutation_audit(Some("f")).unwrap_err(),
        "mutations.no_examples"
    );
    let report = p.mutation_audit(None).unwrap();
    assert_eq!(report.changes.len(), 2);
    assert_eq!(report.status(), "detected");
}

fn one_change(source: &str) -> MutationOutcome {
    let report = snapshot(source).mutation_audit(None).unwrap();
    assert_eq!(report.changes.len(), 1, "{report:?}");
    report.changes.into_iter().next().unwrap().outcome
}

#[test]
fn enumeration_reaches_a_joint_boundary_on_the_last_of_256_inputs() {
    let src = "type Level = int in 0..16
fn mark(a: Level, b: Level) -> int:
	examples:
		(0, 0) => 0
	if a == 15 and b == 15:
		return a + 1
	return a";
    let out = one_change(src);
    let MutationOutcome::Uncovered { search, witness } = out else {
        panic!("{out:?}")
    };
    assert_eq!(search.domain_size, Some(256));
    assert_eq!((search.probes, search.compared), (256, 256));
    assert_eq!(witness.example, "(15, 15) => 16");
    assert_eq!(witness.changed_result, "15");
    // All endpoints have to be considered even if the body contains no
    // branch and examples cover only one combination.
    assert!(matches!(
        one_change(&src.replace("a + 1", "a + 0")),
        MutationOutcome::Equivalent { inputs: 256 }
    ));
}

#[test]
fn aliases_flat_records_and_flags_determine_the_exact_domain() {
    let src = "type Lots = int in 1..=12
type Colors = int in 1..4
type Order:
	lots: Lots
	colors: Colors
	dark: bool

fn fee(order: Order, repeat: bool) -> int:
	examples:
		(Order(1, 1, false), true) => 1
	return order.lots + 0";
    let out = one_change(src);
    assert!(
        matches!(out, MutationOutcome::Equivalent { inputs: 144 }),
        "{out:?}"
    );
    let out=one_change(&src.replace("return order.lots + 0","if repeat and order.dark and order.colors == 3 and order.lots == 12:\n\t\treturn order.lots + 1\n\treturn order.lots"));
    let MutationOutcome::Uncovered { search, witness } = out else {
        panic!("{out:?}")
    };
    assert_eq!(search.compared, 144);
    assert_eq!(
        witness.example,
        "(Order(lots: 12, colors: 3, dark: true), true) => 13"
    );
}

#[test]
fn cardinalities_never_wrap_or_round_down_to_the_cap() {
    let cases = [
        ("x: int in 0..=256", "0", Some(257)),
        ("x: int", "0", None),
        (
            "x: int in 0..4294967296, y: int in 0..4294967296",
            "(0, 0)",
            None,
        ),
    ];
    for (params, seed, expected) in cases {
        let out = one_change(&format!(
            "fn f({params}) -> int:\n\texamples:\n\t\t{seed} => 0\n\treturn x + 0"
        ));
        let MutationOutcome::Unknown { search, reason } = out else {
            panic!("{out:?}")
        };
        assert_eq!(search.domain_size, expected);
        assert!(search.probes <= 64);
        assert_eq!(reason, "domain_too_large");
    }
    for (ty, seed, size) in [
        ("int in -2..2", "0", 4),
        (
            "int in 9223372036854775806..=9223372036854775807",
            "9223372036854775806",
            2,
        ),
    ] {
        let out = one_change(&format!(
            "fn f(x: {ty}) -> int:\n\texamples:\n\t\t{seed} => {seed}\n\treturn x + 0"
        ));
        assert!(
            matches!(out,MutationOutcome::Equivalent{inputs} if inputs==size),
            "{out:?}"
        );
    }
}

#[test]
fn a_trap_in_either_or_both_programs_leaves_the_proof_open() {
    for body in [
        "if x == 0:\n\t\treturn 1 // x\n\treturn x + 0",
        "if x <= 0:\n\t\treturn 0\n\treturn 1 // x",
    ] {
        let out = one_change(&format!(
            "fn f(x: int in 0..=1) -> int:\n\texamples:\n\t\t1 => 1\n\t{body}"
        ));
        let MutationOutcome::Unknown { search, reason } = out else {
            panic!("{out:?}")
        };
        assert_eq!(reason, "evaluation_failed");
        assert_eq!(search.domain_size, Some(2));
        assert_eq!((search.probes, search.compared), (2, 1));
    }
}

#[test]
fn an_execution_limit_is_not_equivalence() {
    let src = "fn f(x: int in 0..=1) -> int:
	examples:
		1 => 1
	if x == 0:
		return f(x)
	return x + 0";
    let out = one_change(src);
    assert!(
        matches!(
            out,
            MutationOutcome::Unknown {
                reason: "execution_limit",
                ..
            }
        ),
        "{out:?}"
    );
}

#[test]
fn an_empty_argument_list_has_one_call_and_defaults_are_not_a_proof() {
    let out = one_change("fn fee() -> int:\n\texamples:\n\t\t() => 5\n\treturn 5 + 0");
    assert!(
        matches!(out, MutationOutcome::Equivalent { inputs: 1 }),
        "{out:?}"
    );
    let out =
        one_change("fn fee(x: bool = true) -> int:\n\texamples:\n\t\ttrue => 5\n\treturn 5 + 0");
    assert!(
        matches!(
            out,
            MutationOutcome::Unknown {
                reason: "unsupported_domain",
                ..
            }
        ),
        "{out:?}"
    );
}

#[test]
fn actual_calls_cross_module_boundaries_and_keep_the_catching_example_separate() {
    let source = "import shop.bill
fn receipt(total: int) -> int:
    examples:
        35 => 5
        50 => 0
    return bill(total)";
    let shop = "import rates.free
pub fn bill(total: int) -> int:
    return if free(total): 0 else: 5";
    let rates = "pub fn free(x: int) -> bool:\n    return x >= 50";
    let base = Snapshot::parse(
        "app.qw",
        &[
            ("app.qw", source),
            ("shop.qw", shop),
            ("rates.qwain", rates),
        ],
    )
    .unwrap();
    let r = base.mutation_audit(Some("free")).unwrap();
    assert_eq!(r.examples, 2);
    assert_eq!(r.changes.len(), 1);
    let change = &r.changes[0];
    assert_eq!(change.path, "rates.qwain");
    let via = change.via.as_ref().unwrap();
    assert_eq!(
        (&*via.path, &*via.function, via.line),
        ("app.qw", "receipt", 4)
    );
    assert!(
        matches!(&change.outcome, MutationOutcome::Detected {path, line:5} if path == "app.qw")
    );
    assert_eq!(base.file("rates.qwain").unwrap().source(), rates);
}

#[test]
fn a_masked_result_can_be_caught_by_the_first_example_on_the_helper() {
    // At 73 the customer has a coupon. The fee changes but the bill does not.
    let src = "fn fee(subtotal: int, surcharge: int = 2) -> int:
    return subtotal + surcharge

fn bill(total: int) -> int:
    examples:
        73 => 0
    let amount = fee(total)
    return if total == 73: 0 else: amount"
        .replace('\n', "\r\n");
    let r = snapshot(&src).mutation_audit(None).unwrap();
    assert_eq!(r.changes.len(), 1, "{r:?}");
    let m = &r.changes[0];
    assert_eq!(m.function, "fee");
    let MutationOutcome::Uncovered { search, witness } = &m.outcome else {
        panic!("{r:?}")
    };
    assert_eq!(search.probes, 1);
    assert_eq!(witness.example, "(73, 2) => 75");
    assert_eq!(witness.changed_result, "73");
    let updated = src.replace(
        "    return subtotal",
        &format!(
            "    examples:\r\n        {}\r\n    return subtotal",
            witness.example
        ),
    );
    let after = snapshot(&updated).mutation_audit(None).unwrap();
    assert_eq!(after.status(), "detected");
    assert!(after.changes[0].via.is_none());
}

#[test]
fn setup_expectations_and_skipped_calls_do_not_grant_coverage() {
    let src = "fn setup(x: int) -> int:
    return x + 1
fn oracle(x: int) -> int:
    return x + 2
fn skipped(x: int) -> int:
    return x + 3
fn bill(x: int) -> int:
    examples:
        setup(0) => oracle(0)
    if x == 0:
        return skipped(x)
    return x + 1";
    let base = snapshot(src);
    let r = base.mutation_audit(None).unwrap();
    assert_eq!(r.changes.len(), 1);
    assert_eq!(r.changes[0].function, "bill");
    for name in ["setup", "oracle", "skipped"] {
        assert_eq!(
            base.mutation_audit(Some(name)).unwrap_err(),
            "mutations.no_examples"
        );
    }
}

#[test]
fn changing_an_assertion_is_not_a_detection() {
    let src = "fn fee(x: int) -> int:
    return x + 1
fn bill(x: int) -> int:
    examples:
        0 => fee(0)
    let ignored = fee(x)
    return 1";
    let out = one_change(src);
    assert!(
        matches!(&out, MutationOutcome::Incomplete(e) if e.contains("mutations.changed_example")),
        "{out:?}"
    );
}

#[test]
fn only_the_invoked_module_owns_the_hidden_function_and_its_domain() {
    let main = "import left.a\nimport right.b\nfn pick(flag: bool) -> int:\n\texamples:\n\t\ttrue => 3\n\treturn if flag: a(3) else: b(3)";
    let left = "fn cost(x: int in 1..=4) -> int:\n\treturn x + 0\npub fn a(x: int) -> int:\n\treturn cost(x)";
    let right =
        "fn cost(x: int) -> int:\n\treturn x + 1\npub fn b(x: int) -> int:\n\treturn cost(x)";
    let base = Snapshot::parse(
        "entry.qw",
        &[("entry.qw", main), ("left.qw", left), ("right.qw", right)],
    )
    .unwrap();
    let r = base.mutation_audit(None).unwrap();
    assert_eq!(r.changes.len(), 1, "{r:?}");
    assert_eq!(r.changes[0].path, "left.qw");
    assert!(matches!(
        r.changes[0].outcome,
        MutationOutcome::Equivalent { inputs: 4 }
    ));
    assert_eq!(
        base.mutation_audit(Some("cost")).unwrap_err(),
        "mutations.ambiguous_function"
    );
}

#[test]
fn observed_lists_and_named_arguments_keep_their_values_and_parameter_order() {
    let source = "fn fee(amounts: List[int], extra: int) -> int:
    let amount = amounts[0]
    return amount + extra
fn order(n: int) -> int:
    examples:
        79 => 81
    var items = [n]
    let ignored = fee(extra: 7, amounts: items)
    items[0] = 81
    return items[0]";
    let out = one_change(source);
    let MutationOutcome::Uncovered { witness, .. } = out else {
        panic!("{out:?}")
    };
    assert_eq!(witness.example, "([79], 7) => 86");
    assert_eq!(witness.changed_result, "79");
}

#[test]
fn an_oversized_argument_does_not_hide_the_call_or_claim_equivalence() {
    let src = format!(
        "fn fee(code: str, x: int) -> int:
    return x + 1
fn bill(x: int) -> int:
    examples:
        2 => 2
    let amount = fee(\"{}\", x)
    return x",
        "a".repeat(4096)
    );
    let out = one_change(&src);
    assert!(
        matches!(
            out,
            MutationOutcome::Unknown {
                reason: "no_sample",
                ..
            }
        ),
        "{out:?}"
    );
    let out = one_change(
        &src.replace("2 => 2", "2 => 3")
            .replace("x)\n    return x", "x)\n    return amount"),
    );
    assert!(matches!(out, MutationOutcome::Detected { .. }), "{out:?}");
}

#[test]
fn exposure_is_checked_across_imports_and_a_shifted_subtotal() {
    let source = "import shop.bill
pub fn receipt(n: int) -> int:
    examples:
        10 => 5
    return bill(n)";
    let shop = "import costs.delivery
pub fn bill(n: int) -> int:
    return delivery(n + 17)";
    let costs = "pub fn delivery(total: int) -> int:
    if total >= 80:
        return 0
    return 5";
    let p = Snapshot::parse(
        "entry.qw",
        &[
            ("entry.qw", source),
            ("shop.qw", shop),
            ("costs.qwain", costs),
        ],
    )
    .unwrap();
    let r = p.mutation_audit(Some("delivery")).unwrap();
    assert_eq!(r.status(), "uncovered", "{r:?}");
    let m = &r.changes[0];
    assert_eq!(m.path, "costs.qwain");
    let [impact] = m.callers.as_slice() else {
        panic!("{m:?}")
    };
    assert_eq!(impact.caller.path, "entry.qw");
    assert_eq!(impact.caller.function, "receipt");
    let MutationOutcome::Uncovered { witness, .. } = &impact.outcome else {
        panic!("{m:?}")
    };
    assert_eq!(witness.example, "63 => 0");
    assert_eq!(witness.changed_result, "5");
    assert_eq!(witness.same_input, Some(true));
    assert_eq!(p.file("entry.qw").unwrap().source(), source);
    assert_eq!(p.file("costs.qwain").unwrap().source(), costs);
}

#[test]
fn full_mask_partial_search_and_a_different_exposed_input_stay_distinct() {
    let src = "fn fee(x: int) -> int:
    return x + 7

fn bill(x: int in 0..4) -> int:
    examples:
        0 => 10
    let amount = fee(x)
    return 10";
    let run = |source: &str| {
        let r = snapshot(source).mutation_audit(Some("fee")).unwrap();
        assert_eq!(r.status(), "uncovered", "{r:?}");
        let m = r.changes.into_iter().next().unwrap();
        assert!(matches!(m.outcome, MutationOutcome::Uncovered { .. }));
        m.callers.into_iter().next().unwrap().outcome
    };
    assert!(matches!(
        run(src),
        MutationOutcome::Equivalent { inputs: 4 }
    ));
    assert!(matches!(
        run(&src.replace("int in 0..4", "int")),
        MutationOutcome::Unknown {
            reason: "domain_too_large",
            ..
        }
    ));
    let shown = run(&src.replace("return 10", "return if x == 0: 10 else: amount"));
    let MutationOutcome::Uncovered { witness, .. } = shown else {
        panic!("{shown:?}")
    };
    assert_eq!(witness.example, "1 => 8");
    assert_eq!(witness.changed_result, "1");
    assert_eq!(witness.same_input, Some(false));
    let trapped = run(&src.replace("return 10", "return 10 // (1 - x)"));
    assert!(
        matches!(
            trapped,
            MutationOutcome::Unknown {
                reason: "evaluation_failed",
                ..
            }
        ),
        "{trapped:?}"
    );
}

#[test]
fn prefer_public_examples_and_continue_after_an_insensitive_caller() {
    let src = "fn fee(x: int) -> int:
    examples:
        5 => 1
    return if x >= 50: 0 else: 1

fn a_local(n: int) -> int:
    examples:
        5 => 1
    return fee(n)

pub fn b_mask(n: int in 0..4) -> int:
    examples:
        2 => 0
    let amount = fee(n)
    return 0

pub fn c_bill(n: int) -> int:
    examples:
        5 => 1
    return fee(n)

pub fn d_skipped(n: int) -> int:
    examples:
        0 => 0
    return if n == 0: 0 else: fee(n)";
    let r = snapshot(src).mutation_audit(Some("fee")).unwrap();
    assert_eq!(r.changes.len(), 1);
    let m = &r.changes[0];
    assert!(m.via.is_none());
    let [first, second] = m.callers.as_slice() else {
        panic!("{m:?}")
    };
    assert_eq!(first.caller.function, "b_mask");
    assert!(matches!(
        first.outcome,
        MutationOutcome::Equivalent { inputs: 4 }
    ));
    assert_eq!(second.caller.function, "c_bill");
    assert!(
        matches!(&second.outcome,MutationOutcome::Uncovered{witness,..} if witness.example=="50 => 0" && witness.same_input==Some(true))
    );
}

#[test]
fn a_string_witness_replaces_one_argument_and_keeps_context() {
    let src = r#"import std.stats.count
fn label(text: str) -> bool:
    examples:
        "abc\ndef" => false
    let lines = split(text, "\n") else return false
    let n = count(lines)
    return n > 2

fn select(prefix: str, text: str) -> str:
    examples:
        ("ready", "ok") => "no"
    return if label(text): prefix else: "no""#;
    let r = snapshot(src).mutation_audit(Some("label")).unwrap();
    let impact = &r.changes[0].callers[0];
    let MutationOutcome::Uncovered { witness, .. } = &impact.outcome else {
        panic!("{r:?}")
    };
    assert_eq!(witness.example, r#"("ready", "abc\nabc\ndef") => "ready""#);
    assert_eq!(witness.changed_result, r#""no""#);
    assert_eq!(witness.same_input, Some(true));
}

#[test]
fn caller_probes_share_the_remaining_project_budget_after_local_checks() {
    let mut src = (0..16)
        .map(|i| {
            format!("fn f{i}(x: int in 0..=255) -> int:\n\texamples:\n\t\t0 => 0\n\treturn x + 0\n")
        })
        .collect::<String>();
    src.insert_str(0,"fn fee(x: int in 0..2) -> bool:\n\texamples:\n\t\t0 => false\n\treturn x >= 1\nfn bill(n: int in 0..2) -> bool:\n\texamples:\n\t\t0 => false\n\treturn fee(n)\n");
    let r = snapshot(&src).mutation_audit(None).unwrap();
    assert_eq!(r.counts().equivalent, 15);
    let impact = &r.changes[0].callers[0];
    let MutationOutcome::Unknown { search, reason } = &impact.outcome else {
        panic!("{impact:?}")
    };
    assert_eq!(*reason, "pair_limit");
    assert_eq!(search.probes, 0);
    assert_eq!(r.counts().unknown, 1);
}

#[test]
fn a_flag_can_hide_a_boundary_in_every_existing_order() {
    let source = "type Order:
    total: int
    member: bool
fn shipping(total: int) -> int:
    return if total >= 93: 0 else: 4
fn bill(order: Order) -> int:
    examples:
        Order(15, true) => 0
    let amount = shipping(order.total)
    return if order.member: 0 else: amount";
    let r = snapshot(source).mutation_audit(None).unwrap();
    let impact = &r.changes[0].callers[0];
    let MutationOutcome::Uncovered { witness, .. } = &impact.outcome else {
        panic!("{r:?}")
    };
    assert_eq!(witness.example, "Order(total: 93, member: false) => 0");
    assert_eq!(witness.changed_result, "4");
    assert_eq!(witness.same_input, Some(true));
}

#[test]
fn a_recursive_caller_and_multiple_examples_do_not_multiply_the_search() {
    let mut src = String::from("fn cost(x: int) -> int:\n\treturn x + 7\n");
    for i in 0..6 {
        let visibility = if i == 5 { "pub " } else { "" };
        src.push_str(&format!("{visibility}fn bill{i}(x: int in 0..3) -> int:\n\texamples:\n\t\t2 => 0\n\t\t1 => 0\n\tlet ignored = cost(x)\n\treturn if x == 0: 0 else: bill{i}(x - 1)\n"));
    }
    let r = snapshot(&src).mutation_audit(Some("cost")).unwrap();
    let checks = &r.changes[0].callers;
    let names = checks
        .iter()
        .map(|c| c.caller.function.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["bill5", "bill0", "bill1", "bill2"]);
    assert!(checks
        .iter()
        .all(|c| matches!(c.outcome, MutationOutcome::Equivalent { inputs: 3 })));
}

#[test]
fn contrast_changes_just_one_bounded_field_and_preserves_a_single_finding() {
    let src = "type Order:
    total: int in 1..=4
    charge: int in 0..=2
fn fee(total: int) -> int:
    return if total >= 3: 0 else: 4
pub fn bill(order: Order) -> int:
    examples:
        Order(1, 0) => 4
    return fee(order.total) + order.charge";
    let report = snapshot(src).mutation_audit(Some("fee")).unwrap();
    let m = &report.changes[0];
    assert!(m.contrast.is_none());
    let imp = &m.callers[0];
    let MutationOutcome::Uncovered {
        witness: first,
        search,
    } = &imp.outcome
    else {
        panic!("{m:?}")
    };
    let Some(MutationOutcome::Uncovered {
        witness: next,
        search: extra,
    }) = &imp.contrast
    else {
        panic!("{m:?}")
    };
    assert_eq!(first.example, "Order(total: 3, charge: 0) => 0");
    assert_eq!(next.example, "Order(total: 3, charge: 1) => 1");
    assert_eq!(next.varied.as_deref(), Some("order.charge"));
    assert_eq!(next.changed_result, "5");
    assert_eq!(next.same_input, Some(true));
    assert!(search.probes + extra.probes <= 12 && extra.domain_size.is_none());
    assert_eq!(report.counts().uncovered, 1);
}

#[test]
fn same_output_pair_is_not_a_contrast_even_with_a_new_input() {
    let src = "fn fee(x: int) -> int:
    return if x >= 5: 1 else: 0
pub fn cost(x: int, b: bool) -> int:
    examples:
        (0, false) => 0
    return fee(x)";
    let report = snapshot(src).mutation_audit(Some("fee")).unwrap();
    let impact = &report.changes[0].callers[0];
    assert!(
        matches!(&impact.contrast,Some(MutationOutcome::Unknown{reason:"no_contrast",search}) if search.compared>0),
        "{impact:?}"
    );
}

#[test]
fn followup_carries_the_entire_record_into_both_versions() {
    let src = "type State:
    seen: int
    hits: int
fn add(s: State, hit: bool) -> Result[State, str]:
    examples:
        (State(0, 0), false) => Err(\"skip\")
    if not hit:
        return Err(\"skip\")
    let hits = s.hits + 1
    return Ok(State(hits, hits))";
    let report = snapshot(src).mutation_audit(None).unwrap();
    let m = &report.changes[0];
    let Some(MutationOutcome::Uncovered { witness, .. }) = &m.contrast else {
        panic!("{report:?}")
    };
    assert!(witness.from_result);
    assert_eq!(witness.varied.as_deref(), Some("s"));
    assert_eq!(
        witness.example,
        "(State(seen: 1, hits: 1), true) => Ok(State(seen: 2, hits: 2))"
    );
    assert_eq!(witness.changed_result, "Ok(State(seen: 1, hits: 1))");
    assert!(witness.same_input.is_none());
}

#[test]
fn contrast_is_last_in_the_shared_budget() {
    let mut src=String::from("fn fee(x: int in 0..2) -> int:\n\texamples:\n\t\t0 => 0\n\treturn if x >= 1: 4 else: 0\nfn bill(n: int in 0..2, b: int in 0..2) -> int:\n\texamples:\n\t\t(0, 0) => 0\n\treturn fee(n) + b\n");
    // Reserve four pairs: two direct checks, then two at the caller.
    for i in 0..16 {
        let n = if i == 0 { 252 } else { 256 };
        src.push_str(&format!(
            "fn f{i}(x: int in 0..{n}) -> int:\n\texamples:\n\t\t0 => 0\n\treturn x + 0\n"
        ));
    }
    let report = snapshot(&src).mutation_audit(None).unwrap();
    let m = report.changes.iter().find(|m| m.function == "fee").unwrap();
    let caller = &m.callers[0];
    assert!(
        matches!(caller.outcome, MutationOutcome::Uncovered { .. }),
        "{m:?}"
    );
    assert!(
        matches!(&caller.contrast,Some(MutationOutcome::Unknown{reason:"pair_limit",search}) if search.probes==0),
        "{m:?}"
    );
}

#[test]
fn two_answers_can_require_a_third_implementation() {
    let source = include_str!("../../../examples/shop/trays.qw");
    let base = snapshot(source);
    let pair = base.mutation_pair(Some("tray_setup"), 1).unwrap();
    let q = pair.prompt();
    assert_eq!(q.function, "packing_minutes");
    assert_eq!(q.inputs, ["(16, 0, 0)", "(16, 0, 1)"]);
    for (answers, want) in [
        (["21", "22"], "original"),
        (["25", "26"], "changed"),
        (["21", "26"], "neither"),
        (["25", "22"], "neither"),
        (["42", "42"], "neither"),
    ] {
        let d = pair.answer(answers).unwrap();
        assert_eq!(d.verdict(), want);
        assert_eq!(d.total, 5);
        assert_eq!(d.candidate.is_some(), want != "neither");
        if let Some(winner) = d.candidate {
            assert!(d.repair.unwrap().is_none());
            assert!(Script::parse(&winner)
                .unwrap()
                .test_typed("packing_minutes")
                .unwrap()
                .iter()
                .all(|r| r.passed()));
        } else if answers == ["21", "26"] {
            assert_eq!(d.original_pass, [true, false]);
            assert_eq!(d.changed_pass, [false, true]);
            let third = d.repair.unwrap().expect("check the missing term");
            assert_eq!(third.replacement, "(3 * wide + 2 * narrow) + tag");
            assert_eq!(
                third.source,
                d.requirements
                    .replace("3 * wide + 2 * narrow", &third.replacement)
            );
            let tests = Script::parse(&third.source)
                .unwrap()
                .test_typed("packing_minutes")
                .unwrap();
            assert!(tests.len() == 5 && tests.iter().all(|r| r.passed()));
        } else {
            assert!(d.repair.unwrap().is_none());
        }
    }
    assert!(pair.answer(["21", "25 + 1"]).is_err());
    assert!(pair.answer(["21", "26\n\t\t(7, 0, 1) => 0"]).is_err());
    assert_eq!(base.file("entry.qw").unwrap().source(), source);
}

#[test]
fn the_two_new_rows_cannot_overrule_an_existing_requirement() {
    // At 47 occupied slots this order has two tags.
    // This older requirement rules out the obvious third expression.
    let src = include_str!("../../../examples/shop/trays.qw")
        .replace("tag: int in 0..=1", "tag: int in 0..=2")
        .replace("(15, 2, 1) => 27", "(15, 2, 1) => 27\n\t\t(15, 1, 2) => 23");
    let base = snapshot(&src);
    let pair = base.mutation_pair(Some("tray_setup"), 1).unwrap();
    assert_eq!(pair.prompt().inputs, ["(16, 0, 0)", "(16, 0, 1)"]);
    let d = pair.answer(["21", "26"]).unwrap();
    assert_eq!(d.verdict(), "neither");
    assert_eq!(d.total, 6);
    assert!(d.candidate.is_none());
    assert!(d.repair.unwrap().is_none());
}

#[test]
fn pair_text_is_data_and_the_next_function_keeps_its_examples() {
    let code = r#"fn fee(x: int) -> int:
    return if x >= 3: 1 else: 0

fn report(x: int in 1..=4, tag: int in 0..=1) -> str:
    examples:
        (1, 0) => "0#0"
    let n = fee(x)
    return "{n}#{tag}"

fn other(x: int) -> int:
    examples:
        2 => 4
    return x * 2
"#
    .replace('\n', "\r\n");
    let base = snapshot(&code);
    let pair = base.mutation_pair(Some("fee"), 1).unwrap();
    assert_eq!(pair.prompt().kind, "str");
    assert_eq!(pair.prompt().inputs, ["(3, 0)", "(3, 1)"]);
    let d = pair.answer(["1#0", "1#1"]).unwrap();
    assert_eq!(d.verdict(), "original");
    assert_eq!(d.total, 4);
    assert!(d
        .requirements
        .contains("        (3, 0) => \"1#0\"\r\n        (3, 1) => \"1#1\"\r\n"));
    let d = pair.answer(["", "a \"{tag}\" \\ ? #"]).unwrap();
    assert_eq!(d.verdict(), "neither");
    assert_eq!(d.total, 4);
    assert!(pair.answer(["a", "new\nrow"]).is_err());
    assert!(pair.answer(["a", &"x".repeat(2049)]).is_err());
}

#[test]
fn bool_and_structured_answers_are_checked_in_their_own_domains() {
    let source = r#"fn fee(x: int) -> bool:
	return x >= 3

fn screen(x: int in 1..=4, tag: bool) -> bool:
	examples:
		(1, false) => false
	return fee(x) != tag
"#;
    let base = snapshot(source);
    let pair = base.mutation_pair(Some("fee"), 1).unwrap();
    assert_eq!(pair.prompt().kind, "bool");
    assert_eq!(pair.answer(["true", "true"]).unwrap().verdict(), "neither");
    assert!(pair.answer(["true", "0"]).is_err());

    let source = source
        .replace("tag: bool) -> bool:", "tag: bool) -> Result[bool, str]:")
        .replace("=> false", "=> Ok(false)")
        .replace("return fee(x) != tag", "return Ok(fee(x) != tag)");
    let base = snapshot(&source);
    let pair = base.mutation_pair(Some("fee"), 1).unwrap();
    assert_eq!(pair.prompt().kind, "choice");
    let d = pair.answer(["changed", "original"]).unwrap();
    assert_eq!(d.verdict(), "neither");
    assert_eq!(d.shared_call.as_deref(), Some("fee(3)"));
    assert!(d.candidate.is_none() && d.repair.unwrap().is_none());
    assert!(pair.answer(["original", "Ok(true)"]).is_err());
    assert_eq!(
        pair.answer(["changed", "changed"]).unwrap().verdict(),
        "changed"
    );
}

#[test]
fn a_contract_can_veto_two_votes_for_either_version() {
    let source = include_str!("../../../examples/shop/queue.qw");
    let base = snapshot(source);
    let pair = base.mutation_pair(Some("setup_time"), 1).unwrap();
    assert_eq!(pair.prompt().inputs, ["(7, 1, 2)", "(7, 1, 3)"]);
    for answers in [["25", "32"], ["20", "27"]] {
        let d = pair.answer(answers).unwrap();
        assert_eq!(d.verdict(), "neither");
        assert!(d.original_pass == [true; 2] || d.changed_pass == [true; 2]);
        assert!(d.contracts.unwrap().shared);
        assert!(d.candidate.is_none() && d.repair.unwrap().is_none());
    }
    let corrected = snapshot(&source.replace("jobs % nodes", "(peak * nodes - jobs)"));
    let pair = corrected.mutation_pair(Some("setup_time"), 1).unwrap();
    let d = pair.answer(["25", "32"]).unwrap();
    assert_eq!(d.verdict(), "changed");
    assert_eq!(d.contracts.unwrap().status(), "no_counterexample");
    assert!(d.candidate.unwrap().contains("if x < 7:"));
}

#[test]
fn a_third_formula_that_passes_the_two_answers_can_still_break_a_contract() {
    let src = include_str!("../../../examples/shop/trays.qw");
    // All five examples are compatible. A different order on the very
    // same boundary has a separate requirement that blocks the proposal.
    let source = src.replace(
        "-> int:\n\texamples:",
        "-> int where wide != 14 or narrow != 3 or tag != 1 or result == 23:\n\texamples:",
    );
    let source = source
        .replace("1..=18", "13..=16")
        .replace("0..=13", "0..=9")
        .replace("(4, 6, 1) => 16", "(13, 0, 0) => 18");
    let base = snapshot(&source);
    let pair = base.mutation_pair(Some("tray_setup"), 1).unwrap();
    let inputs = &pair.prompt().inputs;
    assert_eq!(inputs, &["(16, 0, 0)", "(16, 0, 1)"]);
    let d = pair.answer(["21", "26"]).unwrap();
    assert_eq!(d.verdict(), "neither");
    assert!(d.contracts.unwrap().right.is_some());
    assert!(d.repair.unwrap().is_none());
}
