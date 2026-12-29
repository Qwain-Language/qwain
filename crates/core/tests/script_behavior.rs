use qwain_core::script::{BehaviorSide, Script, Value};

const REPAIRS: &str = include_str!("../../../examples/quasimodo/repairs.qw");

fn checked(source: &str) -> Script {
    let program = Script::parse(source).unwrap();
    assert!(program.test().unwrap().iter().all(|row| row.passed()));
    program
}

#[test]
fn returned_and_stored_predicates_have_the_same_threshold_as_an_if() {
    for body in [
        "return x + y >= 33",
        "return if x + y >= 33: true else: false",
        "let eligible = (x + y >= 33)\n\treturn eligible",
        "var ok = false\n\tok = not (x + y < 33)\n\treturn ok",
        "return (x + y >= 33 and y >= 0) or x > 49",
    ] {
        let a = format!("fn eligible(x: int, y: int) -> bool:\n\texamples:\n\t\t(0, 0) => false\n\t\t(50, 50) => true\n\t{body}");
        let b = a.replace(">= 33", "> 33").replace("< 33", "<= 33");
        let (left, right) = (checked(&a), checked(&b));
        let q = left.distinguish(&right, "eligible").unwrap();
        assert_eq!(q.example(), "(33, 0) => ?");
        let accepted = left.confirm(&right, &q, true).unwrap();
        assert_eq!(accepted.candidate.unwrap().0, BehaviorSide::Left);
    }
}

#[test]
fn a_small_joint_domain_includes_interior_points_and_negative_aliases() {
    let a = "type X = int in -12..4\nfn ok(x: X, y: int in 10..=25) -> bool:\n\texamples:\n\t\t(-12, 10) => false\n\treturn x == 3 and y == 25";
    let b = a.replace("x == 3 and y == 25", "false");
    let (left, right) = (checked(a), checked(&b));
    let q = left.distinguish(&right, "ok").unwrap();
    assert_eq!(q.example(), "(3, 25) => ?");
}

#[test]
fn bounded_sampling_varies_both_inputs_and_is_replayable() {
    let a = "fn ok(x: int in 0..=50, y: int in 0..=50) -> bool:\n\texamples:\n\t\t(0, 0) => false\n\t\t(50, 50) => false\n\treturn x in 20..30 and y in 10..20";
    let b = a.replace("x in 20..30 and y in 10..20", "false");
    let (left, right) = (checked(a), checked(&b));
    let q = left.distinguish(&right, "ok").unwrap();
    assert_eq!(q.example(), "(25, 17) => ?");
    assert_eq!(
        right.distinguish(&left, "ok").unwrap().example(),
        q.example()
    );
    assert_eq!(
        left.confirm(&right, &q, false)
            .unwrap()
            .candidate
            .unwrap()
            .0,
        BehaviorSide::Right
    );
}

#[test]
fn distant_signed_guard_literals_supply_thresholds_without_adjacent_seeds() {
    for boundary in [50, i64::MIN] {
        let source = format!("fn fee(n: int) -> int:\n\texamples:\n\t\t80 => 1\n\tif n >= {boundary}:\n\t\treturn 1\n\treturn 2");
        let left = checked(&source);
        let right = checked(&source.replace(">=", ">"));
        let q = left.distinguish(&right, "fee").unwrap();
        assert_eq!(q.example(), format!("{boundary} => ?"));
        let result = left.confirm(&right, &q, 1).unwrap();
        let (side, source) = result.candidate.unwrap();
        assert_eq!(side, BehaviorSide::Left);
        assert_eq!(checked(&source).test().unwrap().len(), 2);
    }
}

#[test]
fn boundary_examples_distinguish_the_two_hidden_mutations() {
    let left = checked(REPAIRS);
    for (name, old, new, prompt, answer) in [
        (
            "pages",
            "items + size - 1",
            "items + size - 2",
            "(1, 10) => ?",
            1,
        ),
        ("overtime", "hour >= 18", "hour > 18", "(18, false) => ?", 2),
    ] {
        let changed = REPAIRS.replace(old, new);
        let right = checked(&changed);
        let q = left.distinguish(&right, name).unwrap();
        assert_eq!(q.example(), prompt);
        assert!(q.field().is_none());
        let d = left.confirm(&right, &q, answer).unwrap();
        assert_eq!(d.example, prompt.replace('?', &answer.to_string()));
        assert_eq!(
            d.candidate,
            Some((BehaviorSide::Left, d.requirements.clone()))
        );
        assert_eq!(checked(&d.requirements).test().unwrap().len(), 27);
        let (side, source) = left
            .confirm(&right, &q, answer - 1)
            .unwrap()
            .candidate
            .unwrap();
        assert_eq!(side, BehaviorSide::Right);
        assert!(source.contains(new));
        assert_eq!(checked(&source).test().unwrap().len(), 27);
        // Neither version is privileged. An author's third answer remains
        // executable as a currently failing requirement.
        let d = left.confirm(&right, &q, 9).unwrap();
        assert!(d.candidate.is_none());
        let rows = Script::parse(&d.requirements).unwrap().test().unwrap();
        let failures: Vec<_> = rows.iter().filter(|r| !r.passed()).collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].expected, Value::Int(9));
    }
}

#[test]
fn state_is_asked_even_when_the_return_value_is_correct() {
    let crlf = REPAIRS
        .replace("\r\n", "\n")
        .replace('\t', "    ")
        .replace('\n', "\r\n");
    let left = checked(&crlf);
    let right = checked(&crlf.replace("self.held + amount", "self.held + 3"));
    let q = left.distinguish(&right, "Stock.reserve!").unwrap();
    assert_eq!(q.args(), [Value::Int(1)]);
    assert_eq!(q.field(), Some("held"));
    assert_eq!(
        q.example(),
        "Stock(free: 10, held: 2):\n\t1 => true\n\t\tfree: 9\n\t\theld: ?"
    );
    let d = left.confirm(&right, &q, 3).unwrap();
    assert_eq!(
        d.candidate,
        Some((BehaviorSide::Left, d.requirements.clone()))
    );
    assert!(d.requirements.contains("        Stock(free: 10, held: 2):\r\n            1 => true\r\n                free: 9\r\n                held: 3\r\n"));
    assert_eq!(checked(&d.requirements).test().unwrap().len(), 27);
    let (side, source) = left.confirm(&right, &q, 5).unwrap().candidate.unwrap();
    assert_eq!(side, BehaviorSide::Right);
    checked(&source);
}

#[test]
fn probes_also_vary_the_initial_receiver_and_keep_unmodified_fields_explicit_when_asked() {
    let left = checked(REPAIRS);
    let right = checked(&REPAIRS.replace("self.events + 1", "4"));
    let q = left.distinguish(&right, "Counter.add!").unwrap();
    assert_eq!(
        q.example(),
        "Counter(total: 7, events: 1):\n\t5 => 12\n\t\ttotal: 12\n\t\tevents: ?"
    );
    let d = left.confirm(&right, &q, 1).unwrap();
    assert!(d.candidate.is_none());
    assert!(d.requirements.contains("\t\t\t\tevents: 1"));
    let d = left.confirm(&right, &q, 2).unwrap();
    checked(&d.candidate.unwrap().1);
}

#[test]
fn changed_snapshot_on_either_side_fails_closed() {
    let left = checked(REPAIRS);
    let other = REPAIRS.replace("items + size - 1", "items + size - 2");
    let right = checked(&other);
    let q = left.distinguish(&right, "pages").unwrap();
    let changed = checked(&format!("# edit\n{REPAIRS}"));
    let changed_right = checked(&format!("{other}\n"));
    for (a, b) in [(&changed, &right), (&left, &changed_right), (&right, &left)] {
        assert_eq!(a.confirm(b, &q, 1).unwrap_err(), "question.stale_revision");
    }
}

#[test]
fn ambiguous_differences_never_silently_fill_another_unknown() {
    let left = checked(REPAIRS);
    let right = checked(
        &REPAIRS
            .replace("self.held + amount", "self.held + 3")
            .replace("self.free - amount", "self.free - 3"),
    );
    assert_eq!(
        left.distinguish(&right, "Stock.reserve!").unwrap_err(),
        "behavior.ambiguous"
    );
    assert_eq!(
        left.distinguish(&left, "pages").unwrap_err(),
        "behavior.no_witness"
    );
}

#[test]
fn incompatible_or_already_failing_examples_are_not_questions() {
    let left = checked(REPAIRS);
    let changed = checked(&REPAIRS.replace("(23, 10) => 3", "(24, 10) => 3"));
    assert_eq!(
        left.distinguish(&changed, "pages").unwrap_err(),
        "behavior.examples_changed"
    );
    let broken = Script::parse(&REPAIRS.replace("items + size - 1", "items")).unwrap();
    assert_eq!(
        left.distinguish(&broken, "pages").unwrap_err(),
        "behavior.failing_example"
    );
    assert_eq!(
        left.distinguish(&left, "at_place").unwrap_err(),
        "behavior.unsupported_type"
    );
}

#[test]
fn domain_errors_are_skipped_and_answer_respects_declared_range() {
    let original = "type Score = int in 0..=100\nfn award(n: int) -> Score:\n\texamples:\n\t\t2 => 10\n\treturn 20 // n";
    let left = checked(original);
    let right = checked(&original.replace("20 // n", "20 // n + (n - 2) * (n - 1)"));
    let q = left.distinguish(&right, "award").unwrap();
    assert_eq!(q.example(), "3 => ?");
    assert!(left
        .confirm(&right, &q, 101)
        .unwrap_err()
        .contains("type.expected Score"));
    let d = left.confirm(&right, &q, 6).unwrap();
    checked(&d.candidate.unwrap().1);
}

#[test]
fn while_conditions_contribute_thresholds_to_the_same_search_budget() {
    let source = "fn fee(n: int) -> int:\n\texamples:\n\t\t80 => 0\n\twhile n >= 50 limit 1:\n\t\treturn 0\n\treturn 5";
    let left = checked(source);
    let right = checked(&source.replace(">=", ">"));
    assert_eq!(
        left.distinguish(&right, "fee").unwrap().example(),
        "50 => ?"
    );
}

#[test]
fn a_missed_square_root_is_not_evidence_of_equivalence() {
    let source = "fn square(n: int) -> int:\n\texamples:\n\t\t0 => 0\n\tif n * n == 49:\n\t\treturn 1\n\treturn 0";
    let left = checked(source);
    let right = checked(&source.replace("return 1", "return 2"));
    assert_eq!(
        left.distinguish(&right, "square").unwrap_err(),
        "behavior.no_witness"
    );
    assert_ne!(
        left.call("square", vec![Value::Int(7)]).unwrap(),
        right.call("square", vec![Value::Int(7)]).unwrap()
    );
}

#[test]
fn reverse_two_arguments_without_assuming_the_result_is_symmetric() {
    let source = "fn pair(x: int, y: int) -> int:\n\texamples:\n\t\t(7, 3) => 0\n\treturn 0";
    let other = source.replace("return 0", "return if x == 3 and y == 7: 1 else: 0");
    let left = checked(source);
    let right = checked(&other);
    let q = left.distinguish(&right, "pair").unwrap();
    assert_eq!(q.example(), "(3, 7) => ?");
    let answer = left.confirm(&right, &q, 1).unwrap();
    let (side, revised) = answer.candidate.unwrap();
    assert_eq!(side, BehaviorSide::Right);
    assert_eq!(checked(&revised).test().unwrap().len(), 2);
    assert!(left.confirm(&right, &q, 9).unwrap().candidate.is_none());
}

#[test]
fn a_reversal_does_not_need_literals_in_the_guard() {
    let source = "fn pair(x: int, y: int) -> int:\n\texamples:\n\t\t(7, 3) => 0\n\treturn 0";
    let other = source.replace("return 0", "return if x + y == 10 and x < y: 1 else: 0");
    let left = checked(source);
    let q = left.distinguish(&checked(&other), "pair").unwrap();
    assert_eq!(q.example(), "(3, 7) => ?");
}

#[test]
fn a_single_vote_repair_suggests_the_same_missing_input_as_a_group() {
    use qwain_core::script::RepairMode;

    let source = concat!(
        "fn vote(x: int, y: int) -> int:\n\texamples:\n",
        "\t\t(2, 8) => 0\n\t\t(7, 3) => 1\n\t\t(6, 6) => 0\n\t\t(9, 1) => 0\n",
        "\treturn if x >= 7 or y >= 7: 1 else: 0",
    );
    let script = Script::parse(source).unwrap();
    let proposals = [
        "if x >= 7 and y >= 3 and (x >= 7 or y >= 7): 1 else: 0",
        "if (x >= 7 and y >= 3) or (y >= 7 and x >= 3): 1 else: 0",
    ]
    .map(|replacement| RepairMode::Check {
        path: "",
        target: "e1",
        replacement,
    });
    let checked = script.repair(3, proposals[0]).unwrap();
    let trace = checked.sites[0].trace.as_ref().unwrap();
    assert_eq!(trace.missing_swap.as_deref(), Some("(3, 7) => ?"));
    assert_eq!(checked.total, 4);
    let group = script.narrow_repairs(3, "vote", &proposals, &[]).unwrap();
    assert_eq!(group.question, trace.missing_swap);
    assert!(group.source.is_none());
    let answers = [("(3, 7) => ?", 1)];
    let result = script
        .narrow_repairs(3, "vote", &proposals, &answers)
        .unwrap();
    assert_eq!(result.remaining, [1]);
    let covered = source.replace("\treturn", "\t\t(3, 7) => 1\n\treturn");
    let script = Script::parse(&covered).unwrap();
    let report = script.repair(3, proposals[1]).unwrap();
    let trace = report.sites[0].trace.as_ref().unwrap();
    assert!(trace.missing_swap.is_none());
}
