//! Interactive refinement of a session, one confirmed input per revision.
use super::{answer, compare, model, Result, Storage};
use qwain_core::{BoundaryOutcome, EditTarget, Expansion, GroupAnswer, QuestionOutcome, Session};

fn ids(values: impl Iterator<Item = usize>) -> String {
    values
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn summary(entry: &GroupAnswer) {
    println!(
        "{} -> {}  group {}  {}  excluded [{}]",
        entry.base,
        entry.revision,
        entry.function,
        entry.example(),
        ids(entry.excluded())
    );
    let remaining = entry
        .trials
        .iter()
        .filter(|(_, t)| t.actual == entry.expected)
        .count();
    println!("kept {remaining}/{} eligible", entry.trials.len());
    for (old, new) in &entry.rebased {
        println!("  candidate {old} -> {new}");
    }
}

/// Only ask for a new generation when no solution survived validation.
/// A saved group is ready to compare again without a new model call.
fn generate(
    session: &mut Session,
    base: usize,
    function: &str,
    command: Option<&[String]>,
    proposals: Option<usize>,
    storage: &Storage<'_>,
) -> Result<bool> {
    match session.rewrite_request(base, function) {
        Ok(request) => {
            answer::rewrite_summary(&request);
            let Some(command) = command else {
                return Ok(false);
            };
            let json = answer::rewrite_json(&request, proposals);
            if let Some(limit) = proposals {
                let expressions = model::invoke_batch(command, json, limit)?;
                storage.commit(session, |s| {
                    s.propose_rewrites(base, function, &expressions).map(|_| ())
                })?;
                // Keep the alternatives out of the prompt until the author answers.
                println!("rewrite.proposed  candidates {}", expressions.len());
            } else {
                let expression = model::invoke(command, json)?;
                storage.commit(session, |s| {
                    s.propose_rewrite(base, function, &expression).map(|_| ())
                })?;
                let candidate = session.pending().last().unwrap();
                println!(
                    "rewrite.proposed  candidate {} = {}",
                    candidate.id, candidate.text
                );
            }
        }
        Err(e) if e.code == "rewrite.not_required" => {
            let request = match session.repair_request(base) {
                Ok(r) if r.failure.boundary.function == function => r,
                Err(e) if e.code != "repair.not_required" => return Err(e.into()),
                _ => return Err("question.no_candidates".into()),
            };
            println!("repair.required  revision {base}  (repair {base})");
            let Some(command) = command else {
                return Ok(false);
            };
            let value =
                model::invoke(command, answer::repair_json(&request))?.parse::<Expansion>()?;
            storage.commit(session, |s| s.propose_repair(base, value).map(|_| ()))?;
            let candidate = session.pending().last().unwrap();
            println!(
                "repair.proposed  candidate {} = {}",
                candidate.id, candidate.text
            );
        }
        Err(e) => return Err(e.into()),
    }
    Ok(true)
}

pub(super) fn run(
    session: &mut Session,
    mut base: usize,
    function: &str,
    args: &[String],
    storage: &Storage<'_>,
) -> Result<bool> {
    let (options, adapter) = match args.iter().position(|arg| arg == "--model") {
        Some(i) => (&args[..i], Some(&args[i + 1..])),
        None => (args, None),
    };
    let (budget, ask, proposals) = compare::group_options(options)?;
    if proposals.is_some() && adapter.is_none() {
        return Err("compare: --proposals requires --ask and --model".into());
    }
    if adapter.is_some_and(|cmd| !ask || cmd.is_empty()) {
        return Err(super::USAGE.into());
    }
    loop {
        let report = session.question(base, function, budget)?;
        println!(
            "revision {base}  eligible {}  checked {} new inputs",
            report.eligible.len(),
            report.checked
        );
        if !report.drafts.is_empty() {
            println!("skipped drafts {:?}", report.drafts);
        }
        if !report.failed.is_empty() {
            println!("skipped failing {:?}", report.failed);
        }
        match report.outcome {
            QuestionOutcome::TooFew => {
                let Some(&id) = report.eligible.first() else {
                    if !generate(session, base, function, adapter, proposals, storage)? {
                        return Ok(false);
                    }
                    continue;
                };
                let scan = session.boundary(base, function, budget)?;
                println!(
                    "boundary.scan  checked {} new inputs  covered {}",
                    scan.checked, scan.covered
                );
                match scan.outcome {
                    BoundaryOutcome::Ask(question) => {
                        let b = question.boundary();
                        let arguments = b
                            .args
                            .iter()
                            .map(i64::to_string)
                            .collect::<Vec<_>>()
                            .join(", ");
                        println!("boundary.question  {function}({arguments})");
                        if !ask {
                            println!(
                                "  candidate {id} -> {}  neighbor {:?} -> {}",
                                b.actual, b.neighbor, !b.actual
                            );
                            return Ok(false);
                        }
                        let Some(expected) = compare::prompt()? else {
                            return Ok(false);
                        };
                        storage.commit(session, |s| {
                            s.answer_boundary(&question, expected).map(|_| ())
                        })?;
                        answer::boundary_summary(session.boundary_answers().last().unwrap());
                        base = session.revision();
                        continue;
                    }
                    BoundaryOutcome::InputLimit => {
                        return Err("boundary.inconclusive limit.inputs".into())
                    }
                    BoundaryOutcome::StepLimit { at } => {
                        return Err(format!(
                            "boundary.inconclusive limit.steps candidate {id} {}:{}",
                            at.line, at.column
                        )
                        .into());
                    }
                    BoundaryOutcome::Covered => println!("boundary.covered"),
                    BoundaryOutcome::NoTransitionFound => println!("boundary.no_transition_found"),
                }
                let candidate = session.pending().iter().find(|c| c.id == id).unwrap();
                println!(
                    "question.single  candidate {id} = {}  (accept {base} {id})",
                    candidate.text
                );
                return Ok(true);
            }
            QuestionOutcome::NoDifferenceFound => {
                println!(
                    "behavior.no_difference_found  candidates {:?}",
                    report.eligible
                );
                // There is no question to answer. Make both spellings available
                // for review rather than silently choosing one of them.
                for candidate in session.pending() {
                    if matches!(candidate.target, EditTarget::Rewrite { .. })
                        && report.eligible.contains(&candidate.id)
                    {
                        println!("  candidate {} = {}", candidate.id, candidate.text);
                    }
                }
                return Ok(true);
            }
            QuestionOutcome::InputLimit => return Err("behavior.inconclusive limit.inputs".into()),
            QuestionOutcome::StepLimit { candidate, at } => {
                return Err(format!(
                    "behavior.inconclusive limit.steps candidate {candidate} {}:{}",
                    at.line, at.column
                )
                .into());
            }
            QuestionOutcome::Split(question) => {
                let args = question
                    .args()
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let kind = if question.balanced() {
                    "balanced"
                } else {
                    "best_found"
                };
                println!("question.{kind}  {function}({args})");
                if !ask {
                    for value in [false, true] {
                        let count = question.candidates(value).count();
                        println!(
                            "  {value}  {count} candidates [{}]",
                            ids(question.candidates(value))
                        );
                    }
                    return Ok(false);
                }
                // Avoid suggesting an answer by showing which side is larger.
                let Some(expected) = compare::prompt()? else {
                    return Ok(false);
                };
                storage.commit(session, |s| {
                    s.answer_question(&question, expected).map(|_| ())
                })?;
                let entry = session.group_answers().last().unwrap();
                println!(
                    "example.added {function}  {}  kept {}/{}",
                    entry.example(),
                    question.candidates(expected).count(),
                    report.eligible.len()
                );
                base = session.revision();
            }
        }
    }
}
