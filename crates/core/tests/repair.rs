use qwain_core::script::{project::Snapshot, RepairMode, RepairProposal, Script, Value, WhyAction};
use RepairMode::{Inspect, Probe};

#[test]
fn a_tied_tournament_keeps_the_decisive_comparison_inside_the_probe_budget() {
    let cup = include_str!("../../../examples/quasimodo/tournament.qwain");
    let broken = cup.replace("peak > other_peak", "peak < other_peak");
    let script = Script::parse(&broken).unwrap();
    let result = script.repair(200, Probe).unwrap();
    assert_eq!((result.total, result.failures), (28, 1));
    let [site] = result.sites.as_slice() else {
        panic!("{result:?}")
    };
    assert_eq!(site.line, 204);
    assert!(site.tried <= 6 && !result.limited);
    let fixed = site.replacement.as_ref().unwrap();
    assert_eq!(broken.replacen(&site.original, fixed, 1), cup);
    let rank = script
        .expression_targets()
        .unwrap()
        .rank_examples(true)
        .unwrap();
    assert_eq!(rank.sites[0].witness.as_ref(), Some(fixed));
    assert!(rank.probes <= 6 && !rank.limited);
}

#[test]
fn equality_and_direction_are_distinct_hints_for_ordered_integers() {
    for (before, left, want, after) in [
        (">", 3, true, ">="),
        (">", 1, true, "<"),
        (">=", 3, false, ">"),
        (">=", 1, true, "<="),
        ("<", 3, true, "<="),
        ("<", 4, true, ">"),
        ("<=", 3, false, "<"),
        ("<=", 4, true, ">="),
    ] {
        let src = format!(
            "fn test(n: int) -> bool:\n\texamples:\n\t\t{left} => {want}\n\treturn n {before} 3"
        );
        let script = Script::parse(&src).unwrap();
        let result = script.repair(3, Probe).unwrap();
        assert_eq!(result.probes, 1, "{src}");
        assert_eq!(result.sites[0].replacement, Some(format!("n {after} 3")));
    }
}

#[test]
fn identical_operator_and_line_in_two_modules_keep_their_own_observations() {
    let main = "import thresholds.other
fn rule(n: int) -> bool:
    examples:
        4 => true
    return n > 4 or other(n)";
    let module = "# imported
# same operator
# different operands
pub fn other(n: int) -> bool:
    return n > 5";
    let snapshot =
        Snapshot::parse("main.qw", &[("main.qw", main), ("thresholds.qw", module)]).unwrap();
    let report = snapshot.repair("main.qw", 4, Probe).unwrap();
    assert_eq!((report.sites.len(), report.probes), (2, 2));
    for (path, expected) in [
        ("main.qw", "n >= 4 or other(n)"),
        ("thresholds.qw", "n < 5"),
    ] {
        let site = report.sites.iter().find(|s| s.path == path).unwrap();
        assert_eq!((site.line, site.tried), (5, 1));
        assert_eq!(site.replacement.as_deref(), Some(expected));
    }
}

#[test]
fn repeated_tokens_and_mixed_operands_keep_the_original_trial_order() {
    let source = "fn either(a: int, b: int) -> bool:
    examples:
        (4, 1) => false
    return a > 3 or b > 3";
    let result = Script::parse(source).unwrap().repair(3, Probe).unwrap();
    assert_eq!(result.probes, 2);
    assert_eq!(
        result.sites[0].replacement.as_deref(),
        Some("a < 3 or b > 3")
    );

    let source = "fn above(n: int) -> bool:
    return n > 3
fn agrees(n: int) -> bool:
    examples:
        4 => true
    return above(n) == above(3)";
    let result = Script::parse(source).unwrap().repair(5, Probe).unwrap();
    let site = result.sites.iter().find(|s| s.function == "above").unwrap();
    assert_eq!((site.hits, site.tried), (2, 1));
    assert_eq!(site.replacement.as_deref(), Some("n >= 3"));
}

#[test]
fn selecting_a_record_field_keeps_its_producer_without_dragging_in_its_sibling() {
    let src = "type Pair:\n\tx: int\n\ty: int\n\
fn make(n: int) -> Pair:\n\treturn Pair(x: n + 1, y: n + 7)\n\
fn first(n: int) -> int:\n\texamples:\n\t\t3 => 5\n\t\t4 => 6\n\tlet a = make(n)\n\treturn a.x";
    let script = Script::parse(src).unwrap();
    let fix = "Pair(x: n + 2, y: n + 7)";
    let report = script.repair(8, check("", "e1", fix)).unwrap();
    let site = &report.sites[0];
    assert_eq!(site.replacement.as_deref(), Some(fix));
    assert_eq!(site.function, "make");
    assert_eq!(site.hits, 1);
    let why = script.why_example(8).unwrap();
    let step = &why.steps[site.event - 1];
    assert_eq!(step.action, WhyAction::Compute);
    assert_eq!(step.value, Some(Value::Int(4)));
    assert!(!why
        .slice(None)
        .unwrap()
        .iter()
        .any(|s| s.value == Some(Value::Int(10))));
}

#[test]
fn an_index_can_be_changed_independently_on_the_selected_lookup_only() {
    let src = "fn item(xs: List[int], i: int) -> int:
    examples:
        ([8, 5, 6], 1) => 8
        ([8, 5, 6], 2) => 5
    let ignored = xs[i]
    return xs[i]";
    let script = Script::parse(src).unwrap();
    let report = script.repair(3, check("", "e4", "i - 1")).unwrap();
    let [root, index] = report.sites.as_slice() else {
        panic!("{report:?}")
    };
    assert_eq!(index.parent.as_ref(), Some(&root.target));
    assert_eq!(index.event, root.event);
    assert_eq!(index.original, "i");
    assert_eq!(index.offset, src.rfind("[i]").unwrap() + 1);
    assert!(root.replacement.is_none());
    assert_eq!(
        script.repair(3, check("", "e2", "i - 1")).unwrap_err(),
        "repair.outside_slice"
    );
}

#[test]
fn whole_probe_rounds_and_complete_suites_have_separate_limits() {
    let chain = |n| {
        format!(
            "fn f(x: int) -> int:\n\texamples:\n\t\t1 => 99\n\tvar y = x + 1\n{}\treturn y\n",
            "\ty = y + 1\n".repeat(n)
        )
    };
    let script = Script::parse(&chain(24)).unwrap();
    let report = script.repair(3, Probe).unwrap();
    assert!(report.limited);
    assert_eq!(report.probes, 0);
    let explanation = script.repair(3, RepairMode::Explain(&[])).unwrap();
    assert!(explanation.limited && explanation.trials.is_empty());
    assert_eq!(
        script.repair(3, check("", "e1", "x + 74")).unwrap().probes,
        1
    );
    assert_eq!(
        Script::parse(&chain(63))
            .unwrap()
            .repair(3, Inspect)
            .unwrap_err(),
        "repair.site_limit"
    );
    let many = format!(
        "fn f(x: int) -> int:\n\texamples:\n{}\treturn x\n",
        "\t\t1 => 2\n".repeat(257)
    );
    assert_eq!(
        Script::parse(&many).unwrap().repair(3, Probe).unwrap_err(),
        "repair.example_limit"
    );
    let long = "fn f(x: int) -> int:\n\texamples:\n\t\t1 => 2\n\tvar n = 0\n\tfor i in 0..9000:\n\t\tn = n + 1\n\treturn n\n";
    assert_eq!(
        Script::parse(long).unwrap().repair(3, Probe).unwrap_err(),
        "why.incomplete_trace"
    );
}

fn check<'a>(path: &'a str, target: &'a str, replacement: &'a str) -> RepairMode<'a> {
    RepairMode::Check {
        path,
        target,
        replacement,
    }
}

#[test]
fn a_passing_constant_can_remove_the_only_input_on_the_result_path() {
    let source = "fn choose(value: int) -> int:
    return value - 1

fn predict(image: int) -> int:
    examples:
        8 => 8
    return choose(image)";
    let script = Script::parse(source).unwrap();
    let report = script.repair(6, check("", "e1", "8")).unwrap();
    let site = report.sites.iter().find(|s| s.target == "e1").unwrap();
    assert_eq!(site.replacement.as_deref(), Some("8"));
    let diff = site.trace.as_ref().unwrap();
    assert_eq!(diff.removed_inputs, ["image"]);
    assert!(diff.added_inputs.is_empty());
    assert!(diff.before_events > diff.after_events);
    let genuine = script.repair(6, check("", "e1", "value")).unwrap();
    let diff = genuine.sites.iter().find_map(|s| s.trace.as_ref()).unwrap();
    assert!(diff.removed_inputs.is_empty());
    assert!(diff.added_inputs.is_empty());
    let expanded = Script::parse(&source.replace("8 => 8", "8 => 8\n        9 => 9")).unwrap();
    assert!(expanded
        .repair(6, check("", "e1", "8"))
        .unwrap_err()
        .contains("repair.example_failed"));
}

#[test]
fn repaired_code_can_bring_an_input_onto_the_result_path() {
    let script = Script::parse(
        "fn amount(n: int, offset: int) -> int:
    examples:
        (2, 1) => 3
    return n",
    )
    .unwrap();
    let report = script.repair(3, check("", "e1", "n + offset")).unwrap();
    let diff = report.sites[0].trace.as_ref().unwrap();
    assert_eq!(diff.added_inputs, ["offset"]);
    assert!(diff.removed_inputs.is_empty());
}

#[test]
fn an_oversized_edited_trace_never_produces_a_partial_dependency_comparison() {
    let script = Script::parse(
        "fn f(n: int) -> int:
    examples:
        3 => 9000
    return n
fn count_up(n: int) -> int:
    var k = 0
    for i in 0..9000:
        k = k + 1
    return k",
    )
    .unwrap();
    let report = script.repair(3, check("", "e1", "count_up(n)")).unwrap();
    assert_eq!(report.sites[0].replacement.as_deref(), Some("count_up(n)"));
    assert!(report.sites[0].trace.is_none());
}

#[test]
fn a_proposal_can_fix_both_live_calls_beyond_the_probe_search() {
    let source = "fn seconds(minutes: int, extra: int) -> int:
    return minutes + extra

fn round_trip(minutes: int, extra: int) -> int:
    examples:
        (2, 3) => 246
        (1, 0) => 120
        (0, 7) => 14
    let scratch = seconds(minutes, extra)
    let outward = seconds(extra: extra, minutes: minutes)
    return outward + seconds(minutes, extra)";
    let script = Script::parse(source).unwrap();
    let report = script.repair(6, Inspect).unwrap();
    assert_eq!((report.total, report.failures, report.probes), (3, 2, 0));
    assert!(report
        .sites
        .iter()
        .all(|s| s.replacement.is_none() && s.tried == 0));
    let trace = script.why_example(6).unwrap();
    let events: Vec<_> = trace
        .steps
        .iter()
        .filter(|s| s.function == "seconds" && s.action == WhyAction::Return)
        .map(|s| s.node.as_ref().unwrap().id)
        .collect();
    assert_eq!(events.len(), 3);
    let helper = report.sites.iter().find(|s| s.target == "e1").unwrap();
    assert_eq!((helper.event, helper.hits), (events[1], 2));
    assert_eq!(helper.value, Some(Value::Int(5)));
    assert_eq!(helper.expected, "int");
    assert_eq!(
        &source[helper.offset..helper.offset + helper.original.len()],
        "minutes + extra"
    );
    assert_eq!(
        script.repair(6, check("", "e2", "123")).unwrap_err(),
        "repair.outside_slice"
    );

    let search = script.repair(6, Probe).unwrap();
    assert!(search.probes > 0 && search.sites.iter().all(|s| s.replacement.is_none()));
    let fix = "minutes * 60 + extra";
    let checked = script.repair(6, check("", "e1", fix)).unwrap();
    assert_eq!(checked.probes, 1);
    let sites: Vec<_> = checked
        .sites
        .iter()
        .filter(|s| s.replacement.is_some())
        .collect();
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].target, "e1");
    assert_eq!(sites[0].replacement.as_deref(), Some(fix));
    assert_eq!(script.source(), source);
    assert!(!script.test_example(6).unwrap().passed());
}

#[test]
fn the_selected_row_is_unambiguous_even_when_arguments_repeat() {
    let source = "fn size(n: int) -> int:
    examples:
        4 => 4
        4 => 5
    return n";
    let script = Script::parse(source).unwrap();
    assert_eq!(script.repair(3, Inspect).unwrap_err(), "3 repair.passed");
    assert_eq!(script.repair(5, Inspect).unwrap_err(), "5 example.unknown");
    let report = script.repair(4, Inspect).unwrap();
    assert_eq!(report.failure.line, 4);
    assert_eq!(report.failure.expected, Value::Int(5));
    assert_eq!(
        script.repair(4, check("", "e1", "n + 1")).unwrap_err(),
        "3 repair.example_failed"
    );
}

#[test]
fn evaluating_example_inputs_does_not_authorize_edits_to_their_producers() {
    let source = "fn twice(n: int) -> int:
    return n * 2
fn increment(n: int) -> int:
    examples:
        twice(4) => 9
    return n";
    let script = Script::parse(source).unwrap();
    assert!(script.why("increment(8)").unwrap().expectation.is_none());
    let report = script.repair(5, check("", "e2", "n + 1")).unwrap();
    assert_eq!(report.failure.inputs, [Value::Int(8)]);
    assert_eq!(report.sites.len(), 1);
    assert_eq!(report.sites[0].target, "e2");
    assert_eq!(
        script.repair(5, check("", "e1", "n * 2 + 1")).unwrap_err(),
        "repair.outside_slice"
    );
}

#[test]
fn a_passing_replay_cannot_change_any_example_requirement_via_a_helper() {
    let prefix = "fn scale(n: int) -> int:
    examples:
        4 => 5
    return n - 1
fn anchor(n: int) -> int:
    return scale(n)
";
    for other in [
        "fn positive(n: int) -> bool:
    examples:
        anchor(4) => true
    return n > 0",
        "fn echo(n: int) -> int:
    examples:
        4 => anchor(4)
    return scale(n)",
        "type Counter:
    value: int
fn Counter.clear!(n: int) -> int:
    examples:
        Counter(value: anchor(4)):
            0 => 0
                value: 0
    return 0
        value: 0",
        "type Counter:
    value: int
fn Counter.set!(n: int) -> int:
    examples:
        Counter(value: 2):
            4 => 0
                value: anchor(4)
    return 0
        value: scale(n)",
    ] {
        let script = Script::parse(&format!("{prefix}{other}")).unwrap();
        let edited = script
            .expression_targets()
            .unwrap()
            .replace("e1", "n + 1")
            .unwrap();
        let rows = Script::parse(&edited).unwrap().test_typed_all().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.passed()), "{other}");
        let trial = script
            .repair(3, RepairMode::Explain(&[proposal("e1", "n + 1")]))
            .unwrap();
        let error = script.repair(3, check("", "e1", "n + 1")).unwrap_err();
        assert_eq!(trial.trials[0].outcome.as_ref().unwrap_err(), &error);
        assert_eq!(
            error,
            format!("{} repair.changed_example", rows[1].line),
            "{other}"
        );
        let search = script.repair(3, Probe).unwrap();
        assert!(
            search.probes > 0 && search.sites.iter().all(|s| s.replacement.is_none()),
            "{other}"
        );
    }
}

#[test]
fn only_the_wrong_field_contributes_when_the_return_value_matches() {
    let source = "type Meter:
    count: int
    seen: int
fn Meter.tick!(delta: int) -> int:
    examples:
        Meter(count: 3, seen: 1):
            3 => 1
                seen: 2
        Meter(count: 4, seen: 1):
            3 => 1
                seen: 2
    return 1
        count: delta
        seen: self.seen + 1";
    let script = Script::parse(source).unwrap();
    let report = script.repair(10, check("", "e2", "self.count")).unwrap();
    assert_eq!((report.total, report.failures), (2, 1));
    let row = report.failure;
    assert_eq!(row.actual, row.expected);
    assert_ne!(row.actual_receiver, row.expected_receiver);
    assert_eq!(report.sites.len(), 1);
    let site = &report.sites[0];
    let change = script
        .repair(10, RepairMode::Explain(&[proposal("e2", "4")]))
        .unwrap();
    let impact = change.trials[0].outcome.as_ref().unwrap();
    assert_eq!(
        (impact.fixed, impact.regressed, impact.remaining),
        (1, 1, 0)
    );
    let regression = impact.regression.as_ref().unwrap();
    assert_eq!(regression.field.as_deref(), Some("count"));
    assert_eq!(regression.after, Some(Value::Int(4)));
    assert_eq!(regression.expected, Some(Value::Int(3)));
    assert_eq!(
        impact.selected.as_ref().unwrap().field.as_deref(),
        Some("count")
    );
    assert_eq!(site.action, WhyAction::Write("count".into()));
    assert_eq!(site.value, Some(Value::Int(3)));
    assert_eq!(site.replacement.as_deref(), Some("self.count"));
    let diff = site.trace.as_ref().unwrap();
    assert_eq!(diff.removed_inputs, ["delta"]);
    // Both after.count events already carry the starting field value.
    // The unrelated return and seen update stay outside both slices.
    assert!(diff.added_inputs.is_empty());
    assert_eq!((diff.before_events, diff.after_events), (4, 3));
    for target in ["e1", "e3"] {
        assert_eq!(
            script.repair(10, check("", target, "0")).unwrap_err(),
            "repair.outside_slice"
        );
    }
}

#[test]
fn a_guard_is_editable_but_its_untaken_branch_is_not() {
    let source = "fn eligible(n: int) -> bool:
    examples:
        3 => false
        4 => true
        5 => true
    if n > 4:
        return true
    return false";
    let script = Script::parse(source).unwrap();
    let report = script.repair(4, Probe).unwrap();
    let guard = report
        .sites
        .iter()
        .find(|s| s.action == WhyAction::Branch)
        .unwrap();
    assert_eq!(guard.expected, "bool");
    assert_eq!(guard.replacement.as_deref(), Some("n >= 4"));
    assert_eq!(
        script.repair(4, check("", "e2", "false")).unwrap_err(),
        "repair.outside_slice"
    );
    for (replacement, reason) in [
        ("n > 4", "edit.unchanged"),
        ("4", "type.expected"),
        ("n >= 4\n        return false", "edit.invalid_expression"),
    ] {
        let error = script.repair(4, check("", "e1", replacement)).unwrap_err();
        assert!(error.contains(reason), "{replacement}: {error}");
    }
}

#[test]
fn a_passing_caller_can_veto_an_edit_through_its_result_or_a_contract() {
    let source = "fn scale(n: int) -> int where result <= 5:
    examples:
        3 => 4
    return n
fn positive(n: int) -> bool:
    examples:
        5 => true
    return scale(n) > 0";
    let script = Script::parse(source).unwrap();
    let error = script.repair(3, check("", "e1", "n + 1")).unwrap_err();
    assert!(error.contains("contract.failed scale"), "{error}");
    // Both proposals return 4 for scale(3). The second returns 0 for scale(5).
    assert_eq!(
        script.repair(3, check("", "e1", "10 - n * 2")).unwrap_err(),
        "7 repair.example_failed"
    );
}

fn project(expected: i64) -> Snapshot {
    // All three modules have a private sample at line 3 with local target e1.
    let entry = "import first.measure
fn sample(n: int) -> int:
    return n + 4
fn display(n: int) -> int:
    examples:
        2 => 10
    let scratch = sample(n)
    return measure(n)";
    let first = "import second.adjust
fn sample(n: int) -> int:
    return adjust(n)
pub fn measure(n: int) -> int:
    return sample(n)";
    let second = format!(
        "# leaf
fn sample(n: int) -> int:
    return n + 7
fn independent(n: int) -> int:
    examples:
        2 => {expected}
    return n
pub fn adjust(n: int) -> int:
    return sample(n)"
    );
    Snapshot::parse(
        "main.qw",
        &[
            ("main.qw", entry),
            ("first.qw", first),
            ("second.qw", &second),
        ],
    )
    .unwrap()
}

#[test]
fn nested_calls_and_examples_with_matching_locations_keep_their_own_paths() {
    let snapshot = project(2);
    let edit = check("second.qw", "e1", "n + 8");
    let report = snapshot.repair("main.qw", 6, edit).unwrap();
    assert_eq!((report.files, report.total, report.failures), (3, 2, 1));
    let mut helpers: Vec<_> = report
        .sites
        .iter()
        .filter(|s| s.function == "sample")
        .map(|s| {
            (
                s.path.as_str(),
                s.target.as_str(),
                s.line,
                s.replacement.as_deref(),
            )
        })
        .collect();
    helpers.sort();
    assert_eq!(
        helpers,
        [
            ("first.qw", "e1", 3, None),
            ("second.qw", "e1", 3, Some("n + 8"))
        ]
    );
    assert_eq!(
        snapshot
            .repair("main.qw", 6, check("main.qw", "e1", "n + 8"))
            .unwrap_err(),
        "repair.outside_slice"
    );
    assert_eq!(
        snapshot
            .file("main.qw")
            .unwrap()
            .repair(6, Inspect)
            .unwrap_err(),
        "repair.project_required"
    );

    // The uncalled function also has an example on line 6. Its failure survives the edit.
    let broken = project(3);
    let report = broken.repair("main.qw", 6, Probe).unwrap();
    assert_eq!(report.failures, 2);
    assert!(report.sites.iter().all(|s| s.replacement.is_none()));
    assert_eq!(
        broken.repair("main.qw", 6, edit).unwrap_err(),
        "second.qw:6 repair.example_failed"
    );
}

fn proposal<'a>(target: &'a str, replacement: &'a str) -> RepairProposal<'a> {
    RepairProposal {
        path: "",
        target,
        replacement,
    }
}

#[test]
fn explanations_replay_every_guess_against_the_same_unmodified_original() {
    let source = include_str!("../../../examples/shop/boundary.qw");
    let script = Script::parse(source).unwrap();
    let inputs = [
        proposal("e1", "total >= 50"),
        proposal("e3", "0"),
        proposal("e1", "total > 51"),
        proposal("e1", "1"),
        proposal("e1", "total > 50"),
        proposal("e1", "total > 49"),
    ];
    let report = script.repair(4, RepairMode::Explain(&inputs)).unwrap();
    assert_eq!(report.probes, inputs.len());
    assert!(report.sites.iter().all(|s| s.replacement.is_none()));
    let outcomes = &report.trials;
    assert!(outcomes[0].outcome.as_ref().unwrap().verified());
    let partial = outcomes[1].outcome.as_ref().unwrap();
    assert!(!partial.verified());
    assert_eq!(
        (partial.fixed, partial.regressed, partial.remaining),
        (1, 1, 0)
    );
    let fixed = partial.selected.as_ref().unwrap();
    assert_eq!(
        (fixed.line, &fixed.before, &fixed.after),
        (4, &Some(Value::Int(5)), &Some(Value::Int(0)))
    );
    let broken = partial.regression.as_ref().unwrap();
    assert_eq!(broken.line, 3);
    assert_eq!(broken.inputs, Some(vec![Value::Int(35)]));
    assert_eq!(broken.expected, Some(Value::Int(5)));
    assert_eq!(outcomes[2].outcome.as_ref().unwrap().remaining, 1);
    assert!(outcomes[3].outcome.is_err());
    assert_eq!(outcomes[4].outcome.as_ref().unwrap_err(), "edit.unchanged");
    assert!(outcomes[5].outcome.as_ref().unwrap().verified());
    assert_eq!(script.source(), source);
    assert!(!script.test_example(4).unwrap().passed());
    for (p, error) in [
        (proposal("e2", "3"), "repair.outside_slice"),
        (proposal("e1", "x\nreturn true"), "edit.invalid_expression"),
    ] {
        assert_eq!(
            script
                .repair(4, RepairMode::Explain(&[inputs[0], p]))
                .unwrap_err(),
            error
        );
    }
    assert_eq!(
        script
            .repair(4, RepairMode::Explain(&[inputs[0]; 9]))
            .unwrap_err(),
        "repair.proposal_limit"
    );
}

#[test]
fn automatic_trials_keep_nested_errors_and_the_observed_boundary() {
    let script = Script::parse(include_str!("../../../examples/shop/distance.qw")).unwrap();
    let report = script.repair(9, RepairMode::Explain(&[])).unwrap();
    let site = report
        .sites
        .iter()
        .find(|s| s.original == "km <= 0")
        .unwrap();
    let op = site.operation.as_ref().unwrap();
    assert_eq!(
        (op.operator.as_str(), &op.left, &op.right),
        ("<=", &Some(Value::Int(0)), &Some(Value::Int(0)))
    );
    let passed: Vec<_> = report
        .trials
        .iter()
        .filter(|t| t.outcome.as_ref().is_ok_and(|e| e.verified()))
        .collect();
    assert_eq!(passed.len(), 1);
    assert_eq!(passed[0].replacement, "km < 0");
    let selected = passed[0]
        .outcome
        .as_ref()
        .unwrap()
        .selected
        .as_ref()
        .unwrap();
    assert_eq!(
        selected.before,
        Some(Value::Variant(
            "Err".into(),
            vec![Value::Variant("NegativeDistance".into(), vec![])]
        ))
    );
    assert_eq!(
        selected.after,
        Some(Value::Variant("Ok".into(), vec![Value::Int(0)]))
    );
}

#[test]
fn unchanged_failure_in_another_module_prevents_verification() {
    let snapshot = project(3);
    let p = RepairProposal {
        path: "second.qw",
        target: "e1",
        replacement: "n + 8",
    };
    let report = snapshot
        .repair("main.qw", 6, RepairMode::Explain(&[p]))
        .unwrap();
    let impact = report.trials[0].outcome.as_ref().unwrap();
    assert_eq!(
        (impact.fixed, impact.regressed, impact.remaining),
        (1, 0, 1)
    );
    assert_eq!(impact.selected.as_ref().unwrap().path, "main.qw");
    assert_eq!(impact.unresolved.as_ref().unwrap().path, "second.qw");
    assert!(!impact.verified());
}

#[test]
fn an_error_on_a_later_input_never_leaves_partial_success_counts() {
    let source = "fn price(n: int) -> int:\n\texamples:\n\t\t1 => 2\n\t\t0 => 0\n\treturn n\n";
    let script = Script::parse(source).unwrap();
    let report = script
        .repair(
            3,
            RepairMode::Explain(&[proposal("e1", "2 // n"), proposal("e1", "2 * n")]),
        )
        .unwrap();
    assert!(report.trials[0].outcome.is_err());
    assert!(report.trials[1].outcome.as_ref().unwrap().verified());
}
