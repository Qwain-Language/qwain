use qwain_core::{script::Script, Operator};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");

fn tournament_rule(name: &str, args: &[i64]) -> bool {
    match (name, args) {
        ("leads", [a, b, c, d]) => (a, b) > (c, d),
        ("fits", [start, rounds, rest @ ..]) => {
            let capacity = rest.first().copied().unwrap_or(3);
            *start >= 1
                && *rounds >= 1
                && i128::from(*start) + i128::from(*rounds) - 1 <= i128::from(capacity)
        }
        _ => panic!("unexpected question {name} {args:?}"),
    }
}

#[test]
fn replay_ambiguous_tournament_mutations_with_independent_answers() {
    use Operator::*;
    let mut counts = [0; 3];
    for name in ["leads", "fits"] {
        let start = CUP.find(&format!("fn {name}(")).unwrap();
        let original = &CUP[start..][..CUP[start..].find("\nfn ").unwrap()];
        let sites = Script::parse(original)
            .unwrap()
            .predicate(name)
            .unwrap()
            .sites;
        for site in &sites {
            for op in [Le, Ge, Lt, Gt, Eq, Ne]
                .into_iter()
                .filter(|o| *o != site.op)
            {
                let mut broken = original.to_owned();
                let start = site.at.offset;
                broken.replace_range(start..start + site.op.spelling().len(), op.spelling());
                let mut script = Script::parse(&broken).unwrap();
                let mut question = match script.ask_comparison(name) {
                    Ok(q) => q,
                    Err(e)
                        if matches!(
                            e.as_str(),
                            "preview.no_failing_predicate" | "question.no_witness"
                        ) =>
                    {
                        counts[0] += 1;
                        continue;
                    }
                    Err(e) => panic!("{name} {e}"),
                };
                let mut turns = 0;
                loop {
                    turns += 1;
                    assert!(turns < counts.len());
                    let decision = script
                        .answer_comparison(&question, tournament_rule(name, question.args()))
                        .unwrap();
                    assert!(decision.requirements.contains(&decision.example));
                    for candidate in &decision.candidates {
                        let program = Script::parse(candidate).unwrap();
                        let rows = program.test_typed(name).unwrap();
                        assert!(rows.iter().all(|r| r.passed()));
                        assert_eq!(rows.len(), program.test().unwrap().len());
                    }
                    if let Some(q) = decision.next {
                        assert!(decision.candidates.len() > 1);
                        script = Script::parse(&decision.requirements).unwrap();
                        question = q;
                    } else {
                        assert_eq!(decision.candidates.len(), 1);
                        assert_eq!(
                            decision.candidates[0].split_once("return ").unwrap().1,
                            original.split_once("return ").unwrap().1
                        );
                        counts[turns] += 1;
                        break;
                    }
                }
            }
        }
    }
    // Cases without a question, with one answer, and with a follow-up.
    assert_eq!(counts, [21, 13, 1]);
}

#[test]
fn a_callers_example_can_already_answer_the_first_question() {
    let source = CUP.replace("rounds <= capacity", "rounds >= capacity");
    let f = &source[source.find("fn fits(").unwrap()..source.find("fn Team.revise!(").unwrap()];
    let isolated = Script::parse(f).unwrap();
    assert_eq!(isolated.ask_comparison("fits").unwrap().args(), [3, 1]);
    let full = Script::parse(&source).unwrap();
    let question = full.ask_comparison("fits").unwrap();
    assert_eq!(question.args(), [1, 2]);
    let result = full.answer_comparison(&question, true).unwrap();
    assert!(result.next.is_none());
    assert_eq!(result.candidates.len(), 1);
    let fixed = Script::parse(&result.candidates[0]).unwrap();
    let examples = fixed.test().unwrap();
    assert_eq!(examples.len(), 29);
    assert!(examples.iter().all(|row| row.passed()));
}

#[test]
fn single_input_keeps_spaces_comments_and_missing_final_newline() {
    let source = "fn sign(n: int) -> bool:\n    examples:\n        2 => true\n        0 => false # zero\n\n    # keep this here\n    return n < 0";
    let script = Script::parse(source).unwrap();
    let question = script.ask_comparison("sign").unwrap();
    assert!(matches!(question.args(), [n] if *n < 0));
    let answer = script.answer_comparison(&question, false).unwrap();
    let row = format!("{} => false", question.args()[0]);
    assert_eq!(answer.example, row);
    assert_eq!(
        answer.requirements,
        source.replace("# zero\n", &format!("# zero\n        {row}\n"))
    );
    assert_eq!(
        answer.candidates,
        [answer.requirements.replace("n < 0", "n > 0")]
    );
    let changed = Script::parse(&format!("{source}\n")).unwrap();
    assert_eq!(
        changed.answer_comparison(&question, true).unwrap_err(),
        "question.stale_revision"
    );
}

#[test]
fn insert_below_the_last_physical_line_of_a_multiline_example() {
    let source = CUP
        .replace("peak > other_peak", "peak < other_peak")
        .replace(
            "(179, 95, 183, 92) => false",
            "(\n\t\t\t179, 95, 183, 92\n\t\t) => false # last",
        )
        .replace('\n', "\r\n");
    let script = Script::parse(&source).unwrap();
    let q = script.ask_comparison("leads").unwrap();
    let decision = script.answer_comparison(&q, false).unwrap();
    assert_eq!(
        decision.requirements,
        source.replace(
            "# last\r\n",
            "# last\r\n\t\t(183, 92, 183, 94) => false\r\n"
        )
    );
}
