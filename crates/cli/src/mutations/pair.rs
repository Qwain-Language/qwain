//! Two answers form one decision. Never commit the first answer on its own.
use super::{manifest, project, quoted, read_source, select, Result, Selection};
use crate::{audit::shared, digest::sha256, question::save, script::Sources};
use qwain_core::script::{MutationDecision, PairPrompt};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

const SCHEMA: &str = "qwain.mutation-pair.v1";
const OPTIONS: &str = "mutations.pair_options Use --ask-pair [N] [--expect REV --answers FIRST SECOND] [--out NEW_DIR] [--json].";
const STALE: &str = "question.stale_revision";

impl Selection<'_> {
    fn load(&self) -> Result<(Sources, Option<String>)> {
        if let Some(root) = manifest::root(self.path) {
            let p = manifest::Project::open(root)?;
            return Ok((p.sources(self.entry)?, Some(p.config)));
        }
        if self.entry.is_some() {
            return Err("audit.manifest_required".into());
        }
        Ok((vec![("main.qw".into(), read_source(self.path)?)], None))
    }
}

fn prompt(q: &PairPrompt) -> Result<Option<[String; 2]>> {
    println!(
        "Pair {} of {} for {} at byte {}. Only {} changes.",
        q.index, q.pairs, q.edit_function, q.offset, q.varied
    );
    match q.kind {
        "choice" => {
            println!("Type original or changed for each call. Omit --ask-pair to see the structured results first.")
        }
        "str" => println!("Enter plain text, or \"\" for the empty string."),
        _ => println!("Enter two {} answers, one per line.", q.kind),
    }
    println!("Leave either answer blank to cancel both.");
    let mut answers = [String::new(), String::new()];
    let mut stdin = io::stdin().lock();
    for (answer, input) in answers.iter_mut().zip(&q.inputs) {
        println!("{}  {} => ?", q.function, input);
        io::stdout().flush()?;
        let mut line = String::new();
        stdin.by_ref().take(2054).read_line(&mut line)?;
        let line = line.strip_prefix('\u{feff}').unwrap_or(&line);
        let value = line.strip_suffix('\n').unwrap_or(line);
        let value = value.strip_suffix('\r').unwrap_or(value);
        if value.len() > 2048 {
            return Err("mutations.pair_answer".into());
        }
        if value.is_empty() || value == "cancel" {
            return Ok(None);
        }
        *answer = match (q.kind, value) {
            ("str", "\"\"") => String::new(),
            ("str", s) => s.into(),
            (_, s) => s.trim().into(),
        };
    }
    Ok(Some(answers))
}

fn fields(q: &PairPrompt, project: bool, path: &str) -> String {
    format!(
        concat!(
            r#""index":{},"pairs":{},"path":{},"function":{},"varied":{},"kind":{},"#,
            r#""inputs":[{},{}],"edit_path":{},"edit_function":{},"offset":{}"#
        ),
        q.index,
        q.pairs,
        quoted(if project { &q.path } else { path }),
        quoted(&q.function),
        quoted(&q.varied),
        quoted(q.kind),
        quoted(&q.inputs[0]),
        quoted(&q.inputs[1]),
        quoted(if project { &q.edit_path } else { path }),
        quoted(&q.edit_function),
        q.offset
    )
}

fn decision_json(header: &str, name: &str, d: &MutationDecision, exported: bool) -> String {
    let rows = [0, 1].map(|i| {
        format!(
            concat!(
                r#"{{"line":{},"example":{},"original":{},"changed":{},"#,
                r#""original_pass":{},"changed_pass":{}}}"#
            ),
            d.lines[i],
            quoted(&d.examples[i]),
            quoted(&d.original[i]),
            quoted(&d.changed[i]),
            d.original_pass[i],
            d.changed_pass[i]
        )
    });
    let proposal = match &d.repair {
        Ok(Some(p)) => format!(
            r#"{{"status":"verified","line":{},"target":{},"original":{},"replacement":{}}}"#,
            p.line,
            quoted(&p.target),
            quoted(&p.original),
            quoted(&p.replacement)
        ),
        Ok(None) if contract_veto(d) => r#"{"status":"not_attempted"}"#.into(),
        Ok(None) if d.candidate.is_none() => r#"{"status":"not_found"}"#.into(),
        Ok(None) => "null".into(),
        Err(e) => format!(r#"{{"status":"incomplete","error":{}}}"#, quoted(e)),
    };
    let contracts = d.contracts.as_ref().map_or_else(String::new, |r| {
        format!(r#","contracts":{}"#, shared::report_json(r, name))
    });
    let verdict = d.verdict();
    let candidate = if exported && d.candidate.is_some() {
        r#""candidate.qw""#
    } else {
        "null"
    };
    let shared = d
        .shared_call
        .as_deref()
        .map_or_else(|| "null".into(), quoted);
    format!(
        "{{{header},\"status\":\"{verdict}\",\"total\":{},\"shared_call\":{shared},\"rows\":[{},{}],\"exported\":{exported},\"candidate\":{candidate},\"proposal\":{proposal}{contracts}}}\n",
        d.total, rows[0], rows[1]
    )
}

fn contract_veto(d: &MutationDecision) -> bool {
    d.candidate.is_none() && (d.original_pass == [true; 2] || d.changed_pass == [true; 2])
}

fn show(q: &PairPrompt, d: &MutationDecision, out: Option<&Path>) {
    for i in 0..2 {
        let winner = match (d.original_pass[i], d.changed_pass[i]) {
            (true, false) => "original",
            (false, true) => "changed",
            _ => "neither",
        };
        println!("  {}  [{winner}]", d.examples[i]);
        println!("    Original {}   Changed {}", d.original[i], d.changed[i]);
    }
    if let Some(report) = &d.contracts {
        shared::show(report, &q.function, ["Original", "Changed"]);
    }
    match d.verdict() {
        "original" => println!("Only the original passes all {} examples.", d.total),
        "changed" => println!("Only the change passes all {} examples.", d.total),
        _ if contract_veto(d) => {
            println!("Neither version passes both the examples and the contract checks.");
        }
        _ => {
            println!("Neither version meets both requirements.");
            if let Some(call) = &d.shared_call {
                println!(
                    "  Both calls reached {call}. Check how {} enters {}.",
                    q.varied, q.function
                );
            }
            match &d.repair {
                Ok(Some(p)) => {
                    println!(
                        "  Try {} on line {} of the requirements copy",
                        p.target, p.line
                    );
                    println!("    {}  ->  {}", p.original, p.replacement);
                    println!(
                        "  This proposal passes all {} examples. Review it before applying.",
                        d.total
                    );
                }
                Ok(None) => println!("No third expression verified in this search."),
                Err(e) => println!("Third expression search incomplete  {e}"),
            }
        }
    }
    if let Some(dir) = out {
        println!(
            "Saved requirements.qw and decision.json in {}",
            dir.display()
        );
        if d.verdict() == "changed" && q.path != q.edit_path {
            println!(
                "  Use requirements.qw for {} and candidate.qw for {}.",
                q.path, q.edit_path
            );
        } else if d.candidate.is_some() {
            println!("  candidate.qw contains the surviving version.");
        }
        if matches!(d.repair, Ok(Some(_))) {
            println!("  proposal.qw contains the separate proposal.");
        }
    }
}

fn process(left: &[String], right: &[String], json: bool) -> Result<bool> {
    let selection = select(left)?;
    let (index, rest) = match right {
        [s, tail @ ..] if !s.starts_with('-') => (s.parse::<usize>().map_err(|_| OPTIONS)?, tail),
        _ => (1, right),
    };
    let (opts, out) = match rest {
        [flags @ .., opt, dir]
            if matches!(flags.len(), 0 | 5)
                && opt == "--out"
                && !dir.is_empty()
                && !dir.starts_with('-') =>
        {
            (flags, Some(Path::new(dir)))
        }
        _ => (rest, None),
    };
    let supplied = match opts {
        [] if !json || out.is_none() => None,
        [guard, rev, flag, a, b] if guard == "--expect" && flag == "--answers" => {
            Some((rev, [a, b]))
        }
        _ => return Err(OPTIONS.into()),
    };
    let state = selection.load()?;
    // Check the source half before running examples. The second half also
    // binds the exact order of the questions even if the search changes.
    let stamp = sha256(
        format!(
            "{SCHEMA} {}\n{}\n{:?}\n{:?}\n{index}\n{}\n{}",
            env!("CARGO_PKG_VERSION"),
            quoted(selection.path),
            selection.entry,
            selection.name,
            state.1.as_deref().map_or_else(|| "null".into(), quoted),
            manifest::source_json(&state.0)
        )
        .as_bytes(),
    );
    if supplied.is_some_and(|(rev, _)| rev.split_once('.').map(|s| s.0) != Some(stamp.as_str())) {
        return Err(STALE.into());
    }
    let snapshot = project::parse(&state.0)?;
    let pair = snapshot.mutation_pair(selection.name, index)?;
    let q = pair.prompt();
    let meta = fields(q, state.1.is_some(), selection.path);
    let binding = format!("{meta}\n{:?}", pair.revision_material());
    let revision = format!("{stamp}.{}", sha256(binding.as_bytes()));
    let header = format!(r#""schema":"{SCHEMA}","revision":"{revision}",{meta}"#);
    let current = || -> Result<()> {
        if selection.load().map_err(|_| STALE)? != state {
            return Err(STALE.into());
        }
        Ok(())
    };
    let interactive;
    let answers = match supplied {
        Some((rev, [a, b])) if *rev == revision => [a.as_str(), b.as_str()],
        Some(_) => return Err(STALE.into()),
        None if json => {
            current()?;
            println!(r#"{{{header},"status":"question"}}"#);
            return Ok(true);
        }
        None => {
            let Some(values) = prompt(q)? else {
                println!("Cancelled. No files written.");
                return Ok(true);
            };
            current()?;
            interactive = values;
            [interactive[0].as_str(), interactive[1].as_str()]
        }
    };
    let d = pair.answer(answers)?;
    let record = decision_json(&header, &q.function, &d, out.is_some());
    current()?;
    if let Some(dir) = out {
        let mut files = vec![("requirements.qw".into(), d.requirements.as_str())];
        if let Some(candidate) = &d.candidate {
            files.push(("candidate.qw".into(), candidate.as_str()));
        }
        if let Ok(Some(p)) = &d.repair {
            files.push(("proposal.qw".into(), p.source.as_str()));
        }
        files.push(("decision.json".into(), &record));
        save(dir, files)?;
    }
    if json {
        print!("{record}");
    } else {
        show(q, &d, out);
    }
    Ok(d.candidate.is_some())
}

pub(super) fn run(left: &[String], right: &[String], json: bool) -> Result<bool> {
    process(left, right, json).inspect_err(|e| {
        if !json && e.to_string() == "mutations.no_pair" {
            eprintln!("No edit produced two verified examples. Try --mutations to see individual results.");
        }
        if json {
            println!(
                r#"{{"schema":"{SCHEMA}","status":"error","error":{}}}"#,
                quoted(&e.to_string())
            );
        }
    })
}
