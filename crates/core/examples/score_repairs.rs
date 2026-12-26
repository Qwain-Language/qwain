//! Score candidate predicates without consulting the examples or model responses.
//! Usage: score_repairs FILE FUNCTION [FILE FUNCTION ...]. One JSON row per pair.
use qwain_core::script::{Script, Value};
use std::io::Read;
use std::path::Path;

#[derive(Debug)]
struct Mismatch {
    args: Vec<i64>,
    expected: bool,
    actual: bool,
}

#[derive(Debug, Default)]
struct Score {
    tested: usize,
    mismatches: usize,
    first: Option<Mismatch>,
}

impl Score {
    fn json(&self) -> String {
        let first = match &self.first {
            None => "null".into(),
            Some(m) => {
                let args = m
                    .args
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    r#"{{"args":[{args}],"expected":{},"actual":{}}}"#,
                    m.expected, m.actual
                )
            }
        };
        format!(
            r#"{{"tested":{},"mismatches":{},"first":{first}}}"#,
            self.tested, self.mismatches
        )
    }
}

fn score(script: &Script, name: &str) -> Result<Score, String> {
    let predicate = script.predicate(name)?;
    let plan = script.typed(name)?;
    let mut inputs = Vec::new();
    let mut traced = Vec::new();
    let mut result = Score::default();
    let mut check = |args: &[i64], expected: bool| -> Result<(), String> {
        let (actual, _) = predicate.trace(args).map_err(|e| format!("{args:?} {e}"))?;
        inputs.push(args.iter().copied().map(Value::Int).collect());
        traced.push(actual);
        result.tested += 1;
        if expected != actual {
            result.mismatches += 1;
            result.first.get_or_insert_with(|| Mismatch {
                args: args.to_vec(),
                expected,
                actual,
            });
        }
        Ok(())
    };
    match name {
        "leads" => {
            let teams = || (181..=185).flat_map(|sum| (91..=95).map(move |peak| (sum, peak)));
            for a in teams() {
                for b in teams() {
                    check(&[a.0, a.1, b.0, b.1], a > b)?;
                }
            }
        }
        "fits" => {
            for start in -1..=8 {
                for rounds in -1..=8 {
                    // Visit every requested position on the one-based card.
                    let fits = |capacity| {
                        rounds > 0 && (0..rounds).all(|i| (1..=capacity).contains(&(start + i)))
                    };
                    for capacity in 0..=6 {
                        check(&[start, rounds, capacity], fits(capacity))?;
                    }
                    check(&[start, rounds], fits(3))?;
                }
            }
        }
        "valid_score" => {
            for value in -2..=102 {
                check(&[value], (0..=100).contains(&value))?;
            }
        }
        _ => return Err("score.unknown_oracle".into()),
    }
    // Both execution paths must agree before the independent labels are scored.
    let executed = plan.call_predicate_batch(inputs)?;
    if executed != traced {
        return Err(format!("score.typed_disagreement {name}"));
    }
    Ok(result)
}

fn read_script(path: &Path) -> Result<Script, String> {
    let mut source = String::new();
    std::fs::File::open(path)
        .and_then(|f| {
            f.take(qwain_core::MAX_SOURCE as u64 + 1)
                .read_to_string(&mut source)
        })
        .map_err(|e| e.to_string())?;
    Script::parse(&source)
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let mut rows = Vec::new();
    let usage = "usage: score_repairs FILE FUNCTION [FILE FUNCTION ...]";
    while let Some(file) = args.next() {
        let path = Path::new(&file);
        let name = args.next().ok_or(usage)?.into_string().map_err(|_| usage)?;
        let result = read_script(path)
            .and_then(|script| score(&script, &name))
            .map_err(|e| format!("{} {name}: {e}", path.display()))?;
        rows.push(result.json());
    }
    if rows.is_empty() {
        return Err(usage.into());
    }
    // A failed batch must not leave a partial list of apparently usable scores.
    println!("{}", rows.join("\n"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");
    const BALLOT: &str = include_str!("../../../examples/ballot.qw");

    #[test]
    fn originals_cover_the_complete_grids() {
        for (source, name, n) in [
            (CUP, "leads", 625),
            (CUP, "fits", 800),
            (BALLOT, "valid_score", 105),
        ] {
            let result = score(&Script::parse(source).unwrap(), name).unwrap();
            assert_eq!(
                result.json(),
                format!(r#"{{"tested":{n},"mismatches":0,"first":null}}"#)
            );
        }
        // After the first comparison failed, >= is equivalent to == here.
        let changed = CUP.replace("total == other_total", "total >= other_total");
        let script = Script::parse(&changed).unwrap();
        assert_eq!(score(&script, "leads").unwrap().mismatches, 0);
    }

    #[test]
    fn first_counterexamples_replay_in_the_script_vm() {
        for (source, name, count, input) in [
            (
                CUP.replace("peak > other_peak", "peak != other_peak"),
                "leads",
                50,
                vec![181, 91, 181, 92],
            ),
            (
                CUP.replace("capacity: int = 3", "capacity: int = 0"),
                "fits",
                6,
                vec![1, 1],
            ),
            (
                BALLOT.replace("0 <= score <= 100", "0 < score < 100"),
                "valid_score",
                2,
                vec![0],
            ),
        ] {
            let script = Script::parse(&source).unwrap();
            let result = score(&script, name).unwrap();
            assert_eq!(result.mismatches, count);
            let first = result.first.unwrap();
            assert_eq!(first.args, input);
            let args = first.args.into_iter().map(Value::Int).collect();
            assert_ne!(first.actual, first.expected);
            assert_eq!(script.call(name, args).unwrap(), Value::Bool(first.actual));
        }
    }

    #[test]
    fn execution_failure_is_not_a_score() {
        let script =
            Script::parse("fn valid_score(x: int) -> bool:\n\treturn 9223372036854775807 + x > 0")
                .unwrap();
        assert!(score(&script, "valid_score")
            .unwrap_err()
            .contains("runtime.overflow"));
    }
}
