use super::{answer, read_source};
use qwain_core::{
    analyze, Analysis, Counterexample, Observation, Program, SearchBudget, SearchOutcome,
    SearchReport, DEFAULT_STEPS,
};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Options<'a> {
    budget: SearchBudget,
    ask: bool,
    out: Option<&'a Path>,
    proposals: Option<usize>,
}

#[derive(PartialEq)]
enum Mode {
    Files,
    Pair,
    Group,
}

pub(super) fn proposal_limit(text: &str) -> Result<usize> {
    text.parse::<usize>()
        .ok()
        .filter(|n| (2..=32).contains(n))
        .ok_or_else(|| "compare: --proposals must be between 2 and 32".into())
}

fn options(args: &[String], mode: Mode) -> Result<Options<'_>> {
    let (mut inputs, mut steps, mut ask, mut out) = (None, None, false, None);
    let mut proposals = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--limit" if inputs.is_none() => {
                inputs = Some(args.next().ok_or(super::USAGE)?.parse()?)
            }
            "--steps" if steps.is_none() => steps = Some(args.next().ok_or(super::USAGE)?.parse()?),
            "--ask" if !ask => ask = true,
            "--proposals" if mode == Mode::Group && proposals.is_none() => {
                proposals = Some(proposal_limit(args.next().ok_or(super::USAGE)?)?)
            }
            "--out" if out.is_none() && mode == Mode::Files => {
                out = Some(Path::new(args.next().ok_or(super::USAGE)?))
            }
            _ => return Err(super::USAGE.into()),
        }
    }
    if mode == Mode::Files && ask != out.is_some() {
        return Err("compare: use --ask --out NEW_DIR together".into());
    }
    if let Some(dir) = out {
        if dir.try_exists()? {
            return Err("compare.output_exists".into());
        }
    }
    let defaults = SearchBudget::default();
    Ok(Options {
        ask,
        out,
        proposals,
        budget: SearchBudget {
            inputs: inputs.unwrap_or(defaults.inputs),
            steps: steps.unwrap_or(defaults.steps),
        },
    })
}

pub(super) const HELP: &str =
    "compare expects predicates with int parameters and a -> bool return type.\n\
    For scripts with examples, try qwain distinguish A B FUNCTION --out NEW_DIR.";

fn load(file: &str) -> Result<Program> {
    match analyze(&read_source(file)?).map_err(|e| {
        if e.code == "syntax.expected_bool_return" {
            format!("{file}:{e}\n{HELP}")
        } else {
            format!("{file}:{e}")
        }
    })? {
        Analysis::Ready(program) => Ok(program),
        Analysis::Draft(goals) => {
            let at = goals[0].at;
            Err(format!("{file}:{}:{} edit.incomplete", at.line, at.column).into())
        }
    }
}

pub(super) fn files(args: &[String]) -> Result<bool> {
    let [a, b, name, options @ ..] = args else {
        return Err(super::USAGE.into());
    };
    let left = load(a)?;
    let right = load(b)?;
    snapshots(&left, &right, name, options, || {
        if read_source(a)? != left.source() || read_source(b)? != right.source() {
            return Err("edit.source_changed".into());
        }
        Ok(())
    })
}

pub(super) fn snapshots(
    left: &Program,
    right: &Program,
    name: &str,
    args: &[String],
    verify: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let opts = options(args, Mode::Files)?;
    compare(left, right, name, &opts, |case, expected| {
        let result = left.confirm(right, case, expected)?;
        verify()?;
        answer::save(opts.out.ok_or(super::USAGE)?, &result)
    })
}

pub(super) fn pending(
    left: &Program,
    right: &Program,
    name: &str,
    args: &[String],
    apply: impl FnOnce(&Counterexample, bool) -> Result<()>,
) -> Result<bool> {
    compare(left, right, name, &options(args, Mode::Pair)?, apply)
}

pub(super) fn group_options(args: &[String]) -> Result<(SearchBudget, bool, Option<usize>)> {
    let opts = options(args, Mode::Group)?;
    Ok((opts.budget, opts.ask, opts.proposals))
}

fn compare(
    left: &Program,
    right: &Program,
    name: &str,
    opts: &Options<'_>,
    apply: impl FnOnce(&Counterexample, bool) -> Result<()>,
) -> Result<bool> {
    let search = left.compare(right, name, opts.budget)?;
    let status = report(&search)?;
    let SearchOutcome::Divergence(case) = &search.outcome else {
        return Ok(status);
    };
    if !opts.ask {
        return Ok(status);
    }
    if case.from_example {
        return Err("example.duplicate".into());
    }
    for (side, program) in [("A", left), ("B", right)] {
        let rows = program.test(DEFAULT_STEPS)?;
        if let Some(row) = rows.iter().find(|row| !row.passed()) {
            return Err(format!("example.previous_failure {side} {}", super::call(row)).into());
        }
    }
    let Some(expected) = prompt()? else {
        return Ok(false);
    };
    apply(case, expected)?;
    Ok(true)
}

pub(super) fn prompt() -> Result<Option<bool>> {
    println!("Какой результат правильный? [true / false / Enter для отмены]");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().take(128).read_line(&mut line)?;
    if line.len() == 128 {
        return Err("example.invalid_answer".into());
    }
    let expected = match line.trim() {
        "" | "cancel" => {
            println!("answer.cancelled");
            return Ok(None);
        }
        "true" => true,
        "false" => false,
        _ => return Err("example.invalid_answer".into()),
    };
    Ok(Some(expected))
}

fn observation(label: &str, observed: &Observation) {
    println!("{label} -> {}", observed.value);
    for step in &observed.path {
        println!(
            "  {}:{} {}  {} -> {}",
            step.at.line, step.at.column, step.function, step.expression, step.value
        );
        if let Some(cmp) = &step.comparison {
            println!(
                "    {}:{} {} {} {} -> {}",
                cmp.at.line,
                cmp.at.column,
                cmp.left,
                cmp.operator.spelling(),
                cmp.right,
                step.value
            );
        }
    }
}

fn report(report: &SearchReport) -> Result<bool> {
    let counts = format!(
        "checked: {} inputs ({} public, {} generated)",
        report.checked,
        report.examples_checked,
        report.checked - report.examples_checked
    );
    match &report.outcome {
        SearchOutcome::Divergence(witness) => {
            let args = witness
                .args
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            let origin = if witness.from_example {
                "public"
            } else {
                "generated"
            };
            println!("behavior.divergence");
            println!("{}({})  [{origin}]", witness.function, args.join(", "));
            observation("A", &witness.a);
            observation("B", &witness.b);
            println!("{counts}");
            Ok(false)
        }
        SearchOutcome::NoDifferenceFound => {
            println!("behavior.no_difference_found\n{counts}");
            Ok(true)
        }
        SearchOutcome::InputLimit => {
            Err(format!("behavior.inconclusive limit.inputs\n{counts}").into())
        }
        SearchOutcome::StepLimit { side, at } => Err(format!(
            "behavior.inconclusive limit.steps {side:?} {}:{}\n{counts}",
            at.line, at.column
        )
        .into()),
    }
}
