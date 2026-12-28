//! Differential and metamorphic tests for the two Qwain interpreters.
//! Run with cargo run --release --example audit_programs -- --cases 100000
mod cases;
mod check;

use cases::{Case, Expected, FAMILIES, MAX_CASES};
use check::{check, Failure};
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug)]
struct Options {
    seed: u64,
    cases: u64,
    start: u64,
    out: Option<PathBuf>,
    show: bool,
}

impl Options {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut opts = Self {
            seed: 14,
            cases: 1200,
            start: 0,
            out: None,
            show: false,
        };
        let mut args = args.into_iter();
        let mut seen = BTreeSet::new();
        while let Some(flag) = args.next() {
            if !seen.insert(flag.clone()) {
                return Err(format!("duplicate argument {flag}").into());
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--cases" => opts.cases = value.parse()?,
                "--start" => opts.start = value.parse()?,
                "--seed" => opts.seed = value.parse()?,
                "--out" => opts.out = Some(value.into()),
                "--case" => {
                    opts.start = value.parse()?;
                    opts.show = true;
                }
                _ => return Err(format!("unknown argument {flag}").into()),
            }
        }
        if opts.show {
            if seen.contains("--cases") || seen.contains("--start") {
                return Err("--case selects one pair".into());
            }
            opts.cases = 1;
        }
        if opts.cases == 0 || opts.start.saturating_add(opts.cases) > MAX_CASES {
            return Err(format!("select a nonempty interval in 0..{MAX_CASES}").into());
        }
        Ok(opts)
    }
}

fn save(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    let mut file = std::fs::File::create_new(dir.join(name))?;
    file.write_all(text.as_bytes())
}

fn finding(opts: &Options, index: u64, case: Case, failure: Failure) -> Result<()> {
    let signature = failure.signature();
    let reduced =
        case.shrink(|trial| check(&trial.render()).is_err_and(|e| e.signature() == signature));
    let minimal = reduced.render();
    let repeat = match check(&minimal) {
        Err(err) if err.signature() == signature => err.details,
        other => format!("not reproducible on the last attempt: {other:?}"),
    };
    let report = format!(
        "{} side {} in {}\n--seed {} --case {index}\n{}\n{case:?}\n{reduced:?}\nreduced: {}\n",
        failure.kind,
        failure.side + 1,
        case.name(),
        opts.seed,
        failure.details,
        repeat
    );
    eprintln!("{report}{}\n{}", minimal.sources[0], minimal.sources[1]);
    if let Some(output) = &opts.out {
        let dir = output.join(format!("case-{index}"));
        std::fs::create_dir(&dir)?;
        let original = case.render();
        for (prefix, pair) in [("original", original), ("reduced", minimal)] {
            if let Some(data) = pair.input {
                save(&dir, &format!("{prefix}-data"), &data)?;
            }
            for (name, src) in ["left", "right"].iter().zip(pair.sources) {
                save(&dir, &format!("{prefix}-{name}.qw"), &src)?;
            }
        }
        save(&dir, "failure.txt", &report)?;
    }
    Ok(())
}

fn run(mut opts: Options) -> Result<()> {
    if let Some(path) = &opts.out {
        std::fs::create_dir(path)?;
    }
    let mut seen = BTreeSet::new();
    let mut counts = [0usize; FAMILIES.len()];
    let mut failures = 0;
    let (mut rejected, mut runtime_errors, mut outputs) = (0, 0, 0);
    for index in opts.start..opts.start + opts.cases {
        let case = Case::new(opts.seed, index);
        let pair = case.render();
        match &pair.expected {
            Expected::Output(_) => outputs += 1,
            Expected::Rejected(_) => rejected += 1,
            Expected::Error(_) => runtime_errors += 1,
        }
        if opts.show {
            if let Some(data) = &pair.input {
                println!("data = {data:?}");
            }
            println!("expected {:?}", pair.expected);
            print!(
                "{}\n{}\n{}\n",
                case.name(),
                pair.sources[0],
                pair.sources[1]
            );
        }
        if let Err(failure) = check(&pair) {
            failures += 1;
            if seen.insert((case.name(), failure.signature())) {
                if opts.out.is_none() {
                    let path = std::env::temp_dir().join(format!(
                        "qwain-audit-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)?
                            .as_nanos()
                    ));
                    std::fs::create_dir(&path)?;
                    eprintln!("saving counterexamples in {}", path.display());
                    opts.out = Some(path);
                }
                finding(&opts, index, case, failure)?;
            }
        }
        counts[index as usize % FAMILIES.len()] += 1;
        if (index - opts.start + 1).is_multiple_of(10000) {
            eprintln!("checked {}, failed {failures}", index - opts.start + 1);
        }
    }
    let mut report = format!(
        "seed={} start={} pairs={} failures={failures}\noutputs={outputs} runtime_errors={runtime_errors} rejected={rejected}\n",
        opts.seed, opts.start, opts.cases
    );
    for (name, count) in FAMILIES.iter().zip(counts) {
        report.push_str(&format!("{name} {count}\n"));
    }
    if let Some(path) = &opts.out {
        save(path, "summary.txt", &report)?;
    }
    print!("{report}");
    if failures > 0 {
        return Err("generated checks failed".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = Options::parse(std::env::args().skip(1)).and_then(run) {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn parse(args: &str) -> Result<Options> {
        Options::parse(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_do_not_silently_run_an_empty_or_different_sample() {
        for args in [
            "--cases 0",
            "--case 1000003",
            "--start 1000002 --cases 2",
            "--seed 1 --seed 2",
            "--case 4 --cases 2",
            "--unknown 4",
            "--out",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
        let one = parse("--case 81 --seed 9").unwrap();
        assert_eq!((one.start, one.cases, one.seed), (81, 1, 9));
    }

    #[test]
    fn fixed_seed_replays_every_family_in_both_engines() {
        for index in 0..4 * FAMILIES.len() as u64 {
            let pair = Case::new(14, index).render();
            assert_ne!(pair.sources[0], pair.sources[1]);
            assert_eq!(pair.sources, Case::new(14, index).render().sources);
            check(&pair).unwrap();
        }
    }

    #[test]
    fn release_sample_contains_distinct_pairs() {
        let mut seen = HashSet::new();
        for index in 0..100_000 {
            let pair = Case::new(14, index).render();
            assert!(seen.insert(pair.sources), "duplicate at {index}");
        }
    }

    #[test]
    fn independent_checks_detect_agreement_on_a_bad_answer_and_missing_effects() {
        let mut pair = Case::new(14, 0).render();
        pair.expected = Expected::Output("wrong".to_owned());
        assert_eq!(check(&pair).unwrap_err().kind, "reference.result");
        let mut save = Case::new(14, 9).render();
        save.events.clear();
        assert_eq!(check(&save).unwrap_err().kind, "host.events");
        let mut why = Case::new(14, 10).render();
        why.why.as_mut().unwrap().1 += 1;
        assert_eq!(check(&why).unwrap_err().kind, "why.result");
        let mut mixed = Case::new(14, 3).render();
        mixed.sources[1] = pair.sources[0].clone();
        assert_eq!(
            check(&mixed).unwrap_err().signature(),
            (1, "check.accepted")
        );
    }

    #[test]
    fn reduction_keeps_the_failure_on_the_same_side() {
        let original = Case::new(14, 1);
        let injected = |case: &Case| {
            let mut pair = case.render();
            pair.sources[1] = pair.sources[1].replace("{text}{part}", "{text}x{part}");
            check(&pair).is_err_and(|e| e.signature() == (1, "reference.result"))
        };
        assert!(injected(&original));
        let smaller = original.shrink(injected);
        assert!(injected(&smaller));
        assert!(smaller.render().sources[0].len() < original.render().sources[0].len());
        assert_eq!(smaller.shrink(injected), smaller);
    }

    #[test]
    fn existing_output_is_never_reused() {
        let path = std::env::temp_dir();
        let mut opts = parse("--case 1").unwrap();
        opts.out = Some(path);
        assert_eq!(
            run(opts)
                .unwrap_err()
                .downcast_ref::<io::Error>()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
