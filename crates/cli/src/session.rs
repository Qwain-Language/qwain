use super::{answer, call, compare, read_source};
use qwain_core::{
    Checks, EditTarget, Expansion, ExpansionKind, Goal, Logic, Session, DEFAULT_STEPS, MAX_JOURNAL,
};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
mod group;
mod model;

const USAGE: &str = "qwain session FILE JOURNAL new|inspect|show|compare|history
qwain session FILE JOURNAL compare REV ID_A ID_B FUNCTION [--limit N] [--steps N] [--ask]
qwain session FILE JOURNAL compare REV --all FUNCTION [--limit N] [--steps N] [--ask [[--proposals N] --model PROGRAM ARGS...]]
qwain session FILE JOURNAL compare --with OTHER_JOURNAL FUNCTION [--limit N] [--steps N] [--ask --out NEW_DIR]
qwain session FILE JOURNAL history --jsonl [--groups|--boundaries]
qwain session FILE JOURNAL repair REV [VALUE]
qwain session FILE JOURNAL rewrite REV FUNCTION [--proposals N | EXPRESSION...]
qwain session FILE JOURNAL inspect REV CANDIDATE
qwain session FILE JOURNAL review REV
qwain session FILE JOURNAL expand REV GOAL VALUE...
qwain session FILE JOURNAL expand REV GOAL --bounds PARAMETER
qwain session FILE JOURNAL expand REV GOAL --call FUNCTION
qwain session FILE JOURNAL expand REV GOAL --and|--or
qwain session FILE JOURNAL extend REV FUNCTION and|or
qwain session FILE JOURNAL accept|discard REV CANDIDATE";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn report(result: qwain_core::Result<Checks>) {
    match result {
        Err(error) => println!("{error}"),
        Ok(Checks::Draft { remaining }) => println!("draft: {remaining} open"),
        Ok(Checks::NoExamples) => println!("example.none"),
        Ok(Checks::Tested(rows)) => {
            let passed = rows.iter().filter(|row| row.passed()).count();
            println!("{passed}/{} examples passed", rows.len());
            for row in rows.iter().filter(|row| !row.passed()) {
                println!(
                    "  {} expected {} got {}",
                    call(row),
                    row.expected,
                    row.actual
                );
            }
        }
    }
}

fn print_goals(goals: &[Goal]) {
    let mut listed = None;
    for (index, goal) in goals.iter().enumerate() {
        println!(
            "goal {}  {}:{} {} ?{} -> {} [{}]",
            index + 1,
            goal.at.line,
            goal.at.column,
            goal.function,
            goal.name,
            goal.expected,
            goal.parameters.join(", ")
        );
        let allowed: Vec<_> = goal
            .allowed()
            .iter()
            .map(|kind| match kind {
                ExpansionKind::Int => "int",
                ExpansionKind::Bool => "true, false",
                ExpansionKind::Parameter => "parameter",
                ExpansionKind::Chain => "chain (--bounds PARAMETER)",
                ExpansionKind::Call => "call (--call FUNCTION)",
                ExpansionKind::And => "--and",
                ExpansionKind::Or => "--or",
                ExpansionKind::Predicate => "predicate",
            })
            .collect();
        println!("  allowed: {}", allowed.join(", "));
        // All boolean goals in one caller share a call graph.
        if goal.expected != "bool" || listed == Some(&goal.function) {
            continue;
        }
        listed = Some(&goal.function);
        for signature in goal.callees() {
            let params: Vec<_> = signature
                .parameters
                .iter()
                .map(|name| format!("{name}: int"))
                .collect();
            println!("  fn {}({}) -> bool", signature.name, params.join(", "));
        }
    }
}

fn inspect(session: &Session) {
    print!("revision {}  ", session.revision());
    report(session.checks(DEFAULT_STEPS));
    print_goals(session.inspect());
    if let [goal] = session.inspect() {
        if !session
            .pending()
            .iter()
            .any(|c| matches!(c.target, EditTarget::Rewrite { .. }))
        {
            if let Ok(request) = session.rewrite_request(session.revision(), &goal.function) {
                answer::rewrite_summary(&request);
            }
        }
    }
    for c in session.pending() {
        match &c.target {
            EditTarget::Goal(n) => println!("candidate {}  goal {n} = {}", c.id, c.text),
            EditTarget::Body(name) => println!("candidate {}  {name} append '{}'", c.id, c.text),
            EditTarget::Rewrite { original, .. } => {
                println!("candidate {}  rewrite '{}' -> '{}'", c.id, original, c.text)
            }
        }
    }
}

fn persist(file: &mut File, data: &[u8]) -> Result<()> {
    file.write_all(data)?;
    file.sync_data()?;
    Ok(())
}

fn restore(file: &mut File, source: &str) -> Result<Session> {
    let mut data = String::new();
    file.take(MAX_JOURNAL as u64 + 1)
        .read_to_string(&mut data)?;
    Ok(Session::restore(source, &data)?)
}

fn verify_journal(file: &mut File, session: &Session) -> Result<()> {
    let mut current = Vec::new();
    file.take(MAX_JOURNAL as u64 + 1)
        .read_to_end(&mut current)?;
    if current != session.journal().as_bytes() {
        return Err("edit.stale_revision".into());
    }
    Ok(())
}

struct Storage<'a> {
    path: &'a str,
    journal: &'a str,
    source: &'a str,
}

impl Storage<'_> {
    // Never wait for a human or model while holding the journal lock. Pending
    // edits can change without advancing the head, so check the entire snapshot.
    fn commit(
        &self,
        session: &mut Session,
        apply: impl FnOnce(&mut Session) -> qwain_core::Result<()>,
    ) -> Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.journal)?;
        file.lock()?;
        verify_journal(&mut file, session)?;
        let offset = session.journal().len();
        apply(session)?;
        if read_source(self.path)? != self.source {
            return Err("edit.source_changed".into());
        }
        persist(&mut file, &session.journal().as_bytes()[offset..])
    }
}

fn compare_versions(
    session: &mut Session,
    path: &str,
    journal: &str,
    source: &str,
    options: &[String],
) -> Result<bool> {
    let storage = Storage {
        path,
        journal,
        source,
    };
    match options {
        [base, flag, function, rest @ ..] if flag == "--all" => {
            group::run(session, base.parse()?, function, rest, &storage)
        }
        [flag, second, function, rest @ ..] if flag == "--with" => {
            let mut file = File::open(second)?;
            file.lock_shared()?;
            let other = restore(&mut file, source)?;
            drop(file);
            println!(
                "A revision {}  B revision {}",
                session.revision(),
                other.revision()
            );
            compare::snapshots(session.program()?, other.program()?, function, rest, || {
                for (file, snapshot) in [(journal, &*session), (second.as_str(), &other)] {
                    let mut file = File::open(file)?;
                    file.lock_shared()?;
                    verify_journal(&mut file, snapshot)?;
                }
                if read_source(path)? != source {
                    return Err("edit.source_changed".into());
                }
                Ok(())
            })
        }
        [base, a, b, function, rest @ ..] => {
            let (base, a, b) = (base.parse()?, a.parse()?, b.parse()?);
            let left = session.candidate_program(base, a)?;
            let right = session.candidate_program(base, b)?;
            println!("revision {base}  A candidate {a}  B candidate {b}");
            compare::pending(&left, &right, function, rest, |case, expected| {
                storage.commit(session, |session| {
                    session.answer(base, a, b, case, expected).map(|_| ())
                })?;
                let entry = session.answers().last().unwrap();
                answer::report(&entry.result);
                answer::summary(entry);
                inspect(session);
                Ok(())
            })
        }
        _ => Err(USAGE.into()),
    }
}

fn history(session: &Session) {
    enum Step<'a> {
        Accept(&'a qwain_core::Decision),
        Discard(&'a qwain_core::Decision),
        Pair(&'a qwain_core::Answer),
        Group(&'a qwain_core::GroupAnswer),
        Boundary(&'a qwain_core::BoundaryAnswer),
    }

    println!("revision {}", session.revision());
    let mut steps = session
        .history()
        .iter()
        .map(|d| (d.candidate.id, Step::Accept(d)))
        .chain(
            session
                .discarded_rewrites()
                .iter()
                .map(|d| (d.candidate.base, Step::Discard(d))),
        )
        .chain(
            session
                .answers()
                .iter()
                .map(|a| (a.revision, Step::Pair(a))),
        )
        .chain(
            session
                .group_answers()
                .iter()
                .map(|g| (g.revision, Step::Group(g))),
        )
        .chain(
            session
                .boundary_answers()
                .iter()
                .map(|b| (b.revision, Step::Boundary(b))),
        )
        .collect::<Vec<_>>();
    // Discards don't create a revision. Keep their order after the step
    // that created the head, even when a lower ID was accepted afterwards.
    steps.sort_by_key(|(revision, step)| (*revision, matches!(step, Step::Discard(_))));
    for (_, step) in steps {
        match step {
            Step::Pair(a) => answer::summary(a),
            Step::Group(g) => group::summary(g),
            Step::Boundary(b) => answer::boundary_summary(b),
            Step::Discard(d) => {
                let c = &d.candidate;
                if let EditTarget::Rewrite { original, .. } = &c.target {
                    println!(
                        "revision {}  discarded candidate {}  {} rewrite '{}' -> '{}'",
                        c.base, c.id, d.target.function, original, c.text
                    );
                }
            }
            Step::Accept(d) => {
                let c = &d.candidate;
                let goal = &d.target;
                print!(
                    "{} -> {}  {}:{} {} ",
                    c.base, c.id, c.at.line, c.at.column, goal.function
                );
                match c.target {
                    EditTarget::Goal(_) => println!("?{} = {}", goal.name, c.text),
                    EditTarget::Body(_) => println!("append '{}'", c.text),
                    EditTarget::Rewrite { ref original, .. } => {
                        println!("rewrite '{original}' -> '{}'", c.text)
                    }
                }
            }
        }
    }
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let [path, journal, action, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let write = match (action.as_str(), options.len()) {
        ("new", 0) => {
            let session = Session::new(&read_source(path)?)?;
            let mut file = File::create_new(journal)?;
            file.lock()?;
            persist(&mut file, session.journal().as_bytes())?;
            drop(file);
            inspect(&session);
            return Ok(true);
        }
        ("history", 1) if options[0] == "--jsonl" => false,
        ("history", 2)
            if options[0] == "--jsonl"
                && matches!(options[1].as_str(), "--groups" | "--boundaries") =>
        {
            false
        }
        ("repair", 1) => false,
        ("repair", 2) => true,
        ("rewrite", 2) => false,
        ("rewrite", 4) if options[2] == "--proposals" => false,
        ("rewrite", 3..) if !options[2].starts_with("--") => true,
        ("inspect" | "show" | "history", 0) | ("compare", _) | ("review", 1) | ("inspect", 2) => {
            false
        }
        ("expand", 3..) | ("extend", 3) | ("accept" | "discard", 2) => true,
        _ => return Err(USAGE.into()),
    };

    // Serialize the entire read/validate/append cycle across CLI processes.
    let mut file = OpenOptions::new().read(true).write(write).open(journal)?;
    if write {
        file.lock()?;
    } else {
        file.lock_shared()?;
    }
    let source = read_source(path)?;
    let mut session = restore(&mut file, &source)?;
    let offset = session.journal().len();
    let mut created = Vec::new();
    if write {
        let base = options[0].parse()?;
        match action.as_str() {
            "expand" => {
                let target = options[1].parse()?;
                let values = &options[2..];
                match values {
                    [flag, name] if flag == "--bounds" => {
                        created.push(session.expand(base, target, Expansion::bounds(name))?)
                    }
                    [flag, name] if flag == "--call" => {
                        created.push(session.expand(base, target, Expansion::call(name))?)
                    }
                    [flag] if flag == "--and" => {
                        created.push(session.expand(base, target, Expansion::Logic(Logic::And))?)
                    }
                    [flag] if flag == "--or" => {
                        created.push(session.expand(base, target, Expansion::Logic(Logic::Or))?)
                    }
                    _ if values[0].starts_with("--") => return Err(USAGE.into()),
                    _ => {
                        for value in values {
                            created.push(session.expand(
                                base,
                                target,
                                value.parse::<Expansion>()?,
                            )?);
                        }
                    }
                }
            }
            "repair" => {
                created.push(session.propose_repair(base, options[1].parse::<Expansion>()?)?)
            }
            "rewrite" if options.len() == 3 => {
                created.push(session.propose_rewrite(base, &options[1], &options[2])?)
            }
            "rewrite" => created = session.propose_rewrites(base, &options[1], &options[2..])?,
            "extend" => {
                let op = Logic::parse(&options[2]).ok_or(USAGE)?;
                created.push(session.extend(base, &options[1], op)?);
            }
            "accept" => session.accept(base, options[1].parse()?)?,
            "discard" => session.discard(base, options[1].parse()?)?,
            _ => unreachable!(),
        }
        if read_source(path)? != source {
            return Err("edit.source_changed".into());
        }
        persist(&mut file, &session.journal().as_bytes()[offset..])?;
    }
    drop(file);
    for id in created {
        println!("created candidate {id}");
    }
    match action.as_str() {
        "show" => print!("{}", session.source()),
        "inspect" if !options.is_empty() => {
            let base = options[0].parse()?;
            let id = options[1].parse()?;
            let goals = session.inspect_candidate(base, id)?;
            println!("revision {base}  candidate {id}  {} open", goals.len());
            print_goals(&goals);
        }
        "repair" if !write => {
            let request = session.repair_request(options[0].parse()?)?;
            println!("{}", answer::repair_json(&request));
        }
        "rewrite" if !write => {
            let proposals = options
                .get(3)
                .map(|s| compare::proposal_limit(s))
                .transpose()?;
            let request = session.rewrite_request(options[0].parse()?, &options[1])?;
            println!("{}", answer::rewrite_json(&request, proposals));
        }
        "history" if options.len() == 2 && options[1] == "--boundaries" => {
            for entry in session.boundary_answers() {
                println!("{}", answer::boundary_json(entry));
            }
        }
        "history" if options.len() == 2 => {
            for entry in session.group_answers() {
                println!("{}", answer::group_json(entry));
            }
        }
        "history" if !options.is_empty() => {
            for entry in session.answers() {
                println!("{}", answer::json(&entry.result, Some(entry)));
            }
        }
        "history" => history(&session),
        "compare" if !options.is_empty() => {
            return compare_versions(&mut session, path, journal, &source, options)
        }
        "compare" | "review" => {
            if action == "review" {
                let revision = options[0].parse()?;
                if let Some(entry) = session
                    .answers()
                    .iter()
                    .find(|entry| entry.revision == revision)
                {
                    answer::summary(entry);
                    answer::report(&entry.result);
                    session = session.before_answer(revision)?;
                } else if let Some(entry) = session
                    .group_answers()
                    .iter()
                    .find(|entry| entry.revision == revision)
                {
                    group::summary(entry);
                    session = session.before_answer(revision)?;
                } else if let Some(entry) = session
                    .boundary_answers()
                    .iter()
                    .find(|entry| entry.revision == revision)
                {
                    answer::boundary_summary(entry);
                    session = session.before_answer(revision)?;
                } else if session
                    .discarded_rewrites()
                    .iter()
                    .any(|d| d.candidate.id == revision)
                {
                    session = session.before_discard(revision)?;
                    println!("discarded candidate {revision}");
                } else {
                    session = session.before_accept(revision)?;
                    println!("accepted candidate {revision}");
                }
            }
            println!(
                "revision {}  pending {}",
                session.revision(),
                session.pending().len()
            );
            for (candidate, result) in session.compare(DEFAULT_STEPS) {
                match candidate.target {
                    EditTarget::Rewrite { original, .. } => {
                        print!(
                            "candidate {}  rewrite '{original}' -> '{}'  ",
                            candidate.id, candidate.text
                        );
                    }
                    EditTarget::Goal(n) => print!(
                        "candidate {}  goal {n} ?{} = {}  ",
                        candidate.id,
                        session.inspect()[n - 1].name,
                        candidate.text
                    ),
                    EditTarget::Body(name) => {
                        print!(
                            "candidate {}  {name} append '{}'  ",
                            candidate.id, candidate.text
                        )
                    }
                }
                report(result);
            }
        }
        _ => inspect(&session),
    }
    Ok(true)
}
