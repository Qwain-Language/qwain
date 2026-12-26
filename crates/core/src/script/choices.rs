//! Enumerate the finite one-comparison edit space without exposing an oracle.
//! A distinguishing input asks for an answer. It does not choose a program.
use super::{diagnose::TrialError, editor, Predicate, PredicateCases, Result, Script, Value};
use crate::Operator;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Alternative {
    pub ordinal: usize,
    pub old: Operator,
    pub new: Operator,
}

#[derive(Debug)]
pub struct Probe {
    pub args: Vec<i64>,
    /// Same order as ComparisonChoices::alternatives.
    pub answers: Vec<bool>,
}

#[derive(Debug)]
pub struct ComparisonChoices {
    pub attempted: usize,
    pub alternatives: Vec<Alternative>,
    /// Absence of a witness within our budget is not an equivalence proof.
    pub question: Option<Probe>,
}

impl Script {
    pub fn comparison_choices(&self, name: &str) -> Result<ComparisonChoices> {
        let original = self.test()?;
        let report = self.diagnose_rows(&original)?;
        let evidence = report
            .predicates
            .iter()
            .find(|p| p.function == name)
            .ok_or("preview.no_failing_predicate")?;
        let sites = &evidence.predicate.sites;
        if sites.len() > 32 {
            return Err("choices.site_limit".into());
        }
        let mut alternatives = vec![];
        let mut candidates = vec![];
        let mut attempted = 0;
        for (index, site) in sites.iter().enumerate() {
            let ordinal = index + 1;
            let old = site.op;
            for new in Operator::ALL.into_iter().filter(|op| *op != old) {
                attempted += 1;
                match self.trial(&original, evidence, ordinal, old, new) {
                    Ok((_, predicate)) => {
                        alternatives.push(Alternative { ordinal, old, new });
                        candidates.push(predicate);
                    }
                    Err(TrialError::Rejected(_)) => {}
                    Err(TrialError::Failed(e)) => return Err(e),
                }
            }
        }
        let question = distinguish(evidence, &candidates);
        if let Some(q) = &question {
            // The probe is a new input, outside the author's examples. Require
            // both interpreters to agree with the trace before publishing it.
            let args: Vec<_> = q.args.iter().copied().map(Value::Int).collect();
            for (edit, answer) in alternatives.iter().zip(&q.answers) {
                let at = sites[edit.ordinal - 1].at;
                let patch = editor::replace_operator(&self.source, at, edit.old, edit.new)?;
                let program = Script::parse(&patch.apply(&self.source)?)?;
                let expected = Value::Bool(*answer);
                if program.call(name, args.clone())? != expected
                    || program.call_typed(name, args.clone())? != expected
                {
                    return Err("choices.probe_disagreement".into());
                }
            }
        }
        Ok(ComparisonChoices {
            attempted,
            alternatives,
            question,
        })
    }
}

fn distinguish(evidence: &PredicateCases, candidates: &[Predicate]) -> Option<Probe> {
    if candidates.len() < 2 {
        return None;
    }
    // Try mirrored examples first, then unit steps and common boundaries.
    let neighbours = evidence.cases.iter().flat_map(|case| {
        let args = &case.args;
        let swaps = (0..args.len()).flat_map(move |i| {
            (i + 1..args.len()).map(move |j| {
                let mut next = args.clone();
                next.swap(i, j);
                next
            })
        });
        let steps = args.iter().enumerate().flat_map(move |(i, v)| {
            [v.checked_sub(1), v.checked_add(1), Some(0), Some(1)]
                .into_iter()
                .flatten()
                .map(move |n| {
                    let mut next = args.clone();
                    next[i] = n;
                    next
                })
        });
        swaps.chain(steps)
    });
    let mut best = None;
    let mut best_split = 0;
    for args in neighbours.take(256) {
        let Ok(answers) = candidates
            .iter()
            .map(|p| p.trace(&args).map(|t| t.0))
            .collect::<Result<Vec<_>>>()
        else {
            // Generated arithmetic may overflow even though the examples don't.
            continue;
        };
        let yes = answers.iter().filter(|b| **b).count();
        let split = yes.min(answers.len() - yes);
        if split > best_split {
            best = Some(Probe { args, answers });
            best_split = split;
            if split == candidates.len() / 2 {
                break;
            }
        }
    }
    best
}
