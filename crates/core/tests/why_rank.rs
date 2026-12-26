use qwain_core::script::{Script, WhyRanking};

const SHOP: &str = include_str!("../../../examples/shop/boundary.qw");

fn rank(source: &str, probes: bool) -> WhyRanking {
    Script::parse(source)
        .unwrap()
        .expression_targets()
        .unwrap()
        .rank_examples(probes)
        .unwrap()
}

#[test]
fn trial_edit_must_pass_both_engines_and_keep_the_same_requirements() {
    let report = rank(SHOP, false);
    assert_eq!((report.failures, report.total, report.probes), (1, 3, 0));
    assert_eq!(report.sites[0].line, 9);
    assert!(report.sites.iter().all(|s| s.witness.is_none()));
    let report = rank(SHOP, true);
    let s = &report.sites[0];
    assert_eq!((s.first, s.last, s.line), (1, 1, 7));
    assert_eq!(s.target.as_deref(), Some("e1"));
    assert_eq!(s.witness.as_deref(), Some("total >= 50"));
    assert_eq!((s.failing, s.passing), (1, 2));
    let dependent = format!("{SHOP}\nfn dependent(x: int) -> int:\n\texamples:\n\t\t50 => shipping(50)\n\treturn shipping(x)\n");
    let report = rank(&dependent, true);
    assert!(report.sites.iter().all(|s| s.witness.is_none()));
    assert_eq!(
        report.sites.iter().find(|s| s.line == 7).unwrap().passing,
        3
    );
}

#[test]
fn no_fault_is_inferred_from_passing_or_absent_examples() {
    for s in [
        "fn f(x: int) -> int:\n\treturn x",
        include_str!("../../../examples/shop/edit.qw"),
    ] {
        let r = rank(s, true);
        assert!(r.sites.is_empty());
        assert_eq!((r.probes, r.failures), (0, 0));
    }
}

#[test]
fn one_vote_per_example_and_honest_ties() {
    let r = rank("fn sum_up(n: int) -> int:\n\texamples:\n\t\t3 => 4\n\t\t2 => 1\n\tvar total = 0\n\tfor i in 0..n:\n\t\ttotal = total + i\n\treturn total\n", false);
    assert_eq!(r.sites.len(), 3);
    for s in r.sites {
        assert_eq!((s.first, s.last, s.failing, s.passing), (1, 3, 1, 1));
    }
}

#[test]
fn uneditable_arm_is_visible_and_never_used_as_an_edit_address() {
    let src = include_str!("../../../examples/quasimodo/tournament.qwain")
        .replace("\t\t\t3 => \"бронза\"", "\t\t\t3 => \"золото\"");
    let r = rank(&src, true);
    let arm = r.sites.iter().find(|s| s.line == 331).unwrap();
    assert!(arm.target.is_none() && arm.witness.is_none());
    assert_eq!(arm.tried, 0);
}

#[test]
fn only_disagreeing_state_fields_supply_failure_votes() {
    let src = include_str!("../../../examples/quasimodo/tournament.qwain")
        .replace("attempts: self.attempts - 1", "attempts: self.attempts");
    let r = rank(&src, false);
    assert_eq!(r.failures, 1);
    let first = &r.sites[0];
    assert_eq!((first.line, first.first, first.last), (288, 1, 1));
    assert!(!r.sites.iter().any(|s| s.line == 287));
}

#[test]
fn truncated_and_excessive_suites_cannot_return_partial_rankings() {
    let long="fn add(n: int) -> int:\n\texamples:\n\t\t200 => 19900\n\tvar total = 0\n\tfor i in 0..n:\n\t\ttotal = total + i\n\treturn total\n";
    let many = format!(
        "fn f(x: int) -> int:\n\texamples:\n{}\treturn x\n",
        "\t\t1 => 1\n".repeat(65)
    );
    for (s, err) in [
        (long, "why.incomplete_trace"),
        (many.as_str(), "why.example_limit"),
    ] {
        let code = Script::parse(s).unwrap();
        assert_eq!(
            code.expression_targets()
                .unwrap()
                .rank_examples(true)
                .unwrap_err(),
            err
        );
    }
}

#[test]
fn a_partial_probe_round_never_favours_the_first_source_lines() {
    let mut source =
        String::from("fn f(x: int) -> int:\n\texamples:\n\t\t1 => 99\n\tvar y = x + 1\n");
    source.push_str(&"\ty = y + 1\n".repeat(24));
    source.push_str("\treturn y\n");
    let r = rank(&source, true);
    assert!(r.limited);
    assert_eq!(r.probes, 0);
    assert_eq!(r.sites.len(), 26);
}

#[test]
fn unrelated_computations_and_quoted_tokens_are_never_probed() {
    let r = rank("fn f(x: int) -> str:\n\texamples:\n\t\t1 => \"ok\"\n\tlet unused = x + 1\n\treturn \"n + 4 >= 3\"\n",true);
    assert_eq!(r.sites.len(), 1);
    assert_eq!((r.sites[0].line, r.probes), (5, 0));
}
