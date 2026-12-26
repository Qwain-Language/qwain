use qwain_core::script::{Script, Value};
use qwain_core::Operator::*;

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

fn broken() -> String {
    CUP.replace("peak > other_peak", "peak < other_peak")
}

#[test]
fn the_vm_and_projection_agree_on_the_path_that_failed() {
    let source = broken();
    let script = Script::parse(&source).unwrap();
    let report = script.diagnose().unwrap();
    assert_eq!((report.passed, report.total), (27, 28));
    assert!(report.unsupported.is_empty());
    assert_eq!(report.predicates.len(), 1);
    let p = &report.predicates[0];
    assert_eq!(p.function, "leads");
    assert_eq!(p.cases.len(), 4);
    assert_eq!(p.cases[0].steps.len(), 1); // No invented observations after short-circuit.
    let case = &p.cases[1];
    assert_eq!(case.args, [183, 94, 183, 92]);
    assert!(case.expected && !case.actual);
    assert_eq!(case.steps.len(), 3);
    let last = case.steps[2];
    assert_eq!(
        (last.index, last.left, last.right, last.result),
        (2, 94, 92, false)
    );
    let patch = script.preview_comparison("leads", 3, Lt, Gt).unwrap();
    assert_eq!(patch.fixed, [case.line]);
    assert_eq!(patch.source, CUP);
    assert_eq!(patch.edit.apply(&source).unwrap(), CUP);
    assert!(patch.edit.apply(CUP).is_err());
    let clean = Script::parse(CUP).unwrap();
    assert!(clean.diagnose().unwrap().predicates.is_empty());
    assert!(clean.preview_comparison("leads", 3, Gt, Lt).is_err());
}

#[test]
fn neither_an_invented_site_nor_an_ineffective_edit_can_be_applied() {
    let script = Script::parse(&broken()).unwrap();
    for (name, ordinal, old, new, code) in [
        ("standings", 3, Gt, Ge, "preview.no_failing_predicate"),
        ("leads", 0, Lt, Gt, "preview.ordinal"),
        ("leads", 4, Lt, Gt, "preview.ordinal"),
        ("leads", 3, Gt, Lt, "preview.operator_mismatch"),
        ("leads", 3, Lt, Lt, "preview.unchanged"),
        (
            "leads",
            2,
            Eq,
            Ge,
            "183 == 183 and 183 >= 183 both return true",
        ),
        ("leads", 1, Gt, Ge, "preview.example_failed"),
    ] {
        let error = script
            .preview_comparison(name, ordinal, old, new)
            .unwrap_err();
        assert!(error.contains(code), "{error}");
    }
}

#[test]
fn a_control_that_passes_all_examples_still_ranks_the_weaker_team_first() {
    let s = Script::parse(&broken()).unwrap();
    let run = |op| {
        let p = s.preview_comparison("leads", 3, Lt, op).unwrap();
        assert_eq!(p.total, 28);
        let args = [183, 92, 183, 94].map(Value::Int).to_vec();
        Script::parse(&p.source)
            .unwrap()
            .call("leads", args)
            .unwrap()
    };
    assert_eq!(run(Gt), Value::Bool(false));
    assert_eq!(run(Ne), Value::Bool(true));
}

#[test]
fn reject_a_candidate_that_changes_the_meaning_of_an_example() {
    for case in [
        "fn g(x: int) -> bool:\n\texamples:\n\t\t2 => f(2)\n\treturn f(x)",
        "fn g(x: bool) -> bool:\n\texamples:\n\t\tf(2) => true\n\treturn true",
    ] {
        let source =
            format!("fn f(x: int) -> bool:\n\texamples:\n\t\t2 => true\n\treturn x < 1\n{case}");
        let err = Script::parse(&source)
            .unwrap()
            .preview_comparison("f", 1, Lt, Gt)
            .unwrap_err();
        assert_eq!(err, "preview.examples_changed");
    }
}

#[test]
fn formatting_changes_only_comparison_spacing() {
    let src =
        "# 👀 <\r\nfn f(x: int) -> bool:\r\n\treturn 1<=x  <  9 or (x==12 and x!=13)  #  x>3\r\n";
    let rendered = Script::parse(src).unwrap().format_comparisons("f").unwrap();
    let wanted = src
        .replace("1<=x  <  9", "1 <= x < 9")
        .replace("x==12", "x == 12")
        .replace("x!=13", "x != 13");
    assert_eq!(rendered, wanted);
    assert_eq!(
        Script::parse(&rendered)
            .unwrap()
            .format_comparisons("f")
            .unwrap(),
        wanted
    );
}

#[test]
fn an_unreached_branch_cannot_explain_a_mismatch() {
    let src = "fn f(x: int) -> bool:\n\texamples:\n\t\t0 => true\n\treturn x > 0 and x < 2";
    let s = Script::parse(src).unwrap();
    assert!(s
        .preview_comparison("f", 2, Lt, Ge)
        .unwrap_err()
        .contains("preview.unobserved"));
    assert!(s.preview_comparison("f", 1, Gt, Ge).is_ok());
}

#[test]
fn unsupported_functions_remain_visible() {
    let src = "fn f(x: str) -> str:\n\texamples:\n\t\t\"a\" => \"b\"\n\treturn x";
    let report = Script::parse(src).unwrap().diagnose().unwrap();
    assert_eq!((report.total, report.passed), (1, 0));
    assert!(report.predicates.is_empty());
    assert_eq!(report.unsupported[0].0, "f");
    assert_eq!(report.unsupported[0].1, 3);
}
