//! First-run commands. The demo uses the same Core API as a two-file review.
use super::{examples::json, question::save};
use qwain_core::script::{BehaviorSide, Script};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) const USAGE: &str = r#"Getting started
  qwain install [--vscode] [--no-path]  Install for this user from the extracted kit.
  qwain demo [--out NEW_DIR]           Review one change to a checkout rule.
  qwain new DIR [--project]            Add --project to create qwain.toml.
  qwain run [FILE|DIR] [--entry NAME] [--typed] [--profile] [--budget]
  qwain host (FILE | DIR --entry NAME) [--typed] [--budget] [--refusal-line] [--channel-read] [--channel-write] [--verify-ml-dsa-65]
  qwain test [FILE|DIR] [--entry NAME] [--typed] [--json]
  qwain check FILE --json              Include conflicting example rows and their property.
  qwain check [FILE|DIR] [--entry NAME]  Check without running examples.
  qwain contracts FILE PRODUCER CONSUMER [--json]  Compare declarations without running code.
  qwain audit [FILE|DIR] [--entry NAME] [--json]  Look for violations of declared rules.
  qwain audit FILE --suggest FUNCTION [--rule CONDITION] [--expect REV --accept N --out NEW_DIR | --expect REV --reject N | --expect REV --probe N] [--json]
  qwain audit LEFT --shared RIGHT FUNCTION [--json]  Check both versions against the same contract.
  qwain audit [FILE|DIR] [--entry NAME] --mutations [--function NAME] [--json]
  qwain audit [FILE|DIR] [--entry NAME] --mutations [--function NAME] --ask-pair [N] [--expect REV --answers FIRST SECOND] [--out NEW_DIR] [--json]
  qwain audit FILE --ask FUNCTION [--expect REV --answer VALUE] [--out NEW_DIR] [--json]
  qwain gaps FILE FUNCTION [--json]    Find missing examples with one implementation.
  qwain gaps FILE FUNCTION --ask INPUT --prediction VALUE --json
  qwain gaps FILE FUNCTION --ask INPUT [--expect REV --answer VALUE] [--out NEW_DIR] [--json]
  qwain why [FILE] 'FUNCTION(ARGS)' [--module-root DIR] [--module PATH]... [--json]
  qwain why FILE '@LINE' [--view summary|layers|trace] [--json]
  qwain why DIR '@PATH:LINE' [--entry NAME] [--view summary|layers|trace] [--json]
  qwain why [DIR] 'FUNCTION(ARGS)' [--entry NAME] [--graph] [--json]
  qwain why [FILE] 'CALL' [vs 'CALL'] [--graph | --view summary|layers|trace] [--focus NAME] [--module-root DIR] [--module PATH]... [--json]
  qwain why [FILE] 'FUNCTION(ARGS)' --review NEW_DIR
  qwain why FILE --rank [--probe] [--out NEW_DIR] [--json]

Execution
  qwain deps [DIR] [--json]            Verify installed modules without running code.
  qwain deps [DIR] pin NAME VERSION SOURCE [NAME VERSION SOURCE]... [--json]
  qwain deps [DIR] restore [--json]    Restore missing files from local sources.
  qwain deps [DIR] preview NAME VERSION SOURCE [--entry NAME] [--test] [--out NEW_DIR] [--json]
  qwain deps [DIR] preview NAME VERSION SOURCE [--entry NAME] --probe 'CALLER(LO..HI)' [--ask | --expect REV | --answer TICKET] [--out NEW_DIR] [--json]
  qwain deps [DIR] preview NAME VERSION SOURCE [--entry NAME] --probe 'CALLER(LO..HI)' --plan [--json]
  qwain project [DIR] [--entry NAME] [--impact MODULE.FUNCTION [--default PARAM]] [--json]
  qwain project [DIR] [--entry NAME] --test [--session] [--json]
  qwain ide project session [--test|--delta]    Read length-prefixed snapshots from stdin.
  qwain project [DIR] --list [--json]  Show declared entries, modules and agent access.
  qwain project [DIR] --agent         Export only the sources listed in agent.read.
  qwain project [DIR] [--entry NAME] --sources   Read local editor sources, including private modules.
  qwain project FILE [--module-root DIR] [--module PATH]... [--impact MODULE.FUNCTION [--default PARAM]] [--json]
  qwain project FILE [--module-root DIR] [--module PATH]... --test [--json]
  qwain ide project [test PATH [LINE]|why PATH LINE|call PATH|views PATH|compare PATH|gaps PATH|answer-gap PATH]   Read a project from stdin.
  qwain ide inspect|test [LINE]|why LINE|call|views|compare|gaps|answer-gap|fixes   Read one editor snapshot from stdin.
  qwain ide repair LINE [--sites|--explain|--replace ID] | verify
  qwain ide distinguish | confirm   Compare two length-prefixed buffers from stdin.
  qwain ide project distinguish|confirm PATH LINE   Compare two repairs in one project snapshot.
  qwain ide narrow LINE | ide project narrow PATH LINE   Compare 2-8 repairs and replay answers from stdin.
  qwain ide project repair PATH LINE [--sites|--explain|--replace PATH:ID] | verify
  qwain run FILE [--typed] [--module-root DIR] [--module PATH]... [--profile] [--budget] [--allow-read PATH]... [--allow-save PATH] [--out NEW_DIR] [--] [ARGS...]
  qwain run FILE PATH [ARGS...]       Also grants read access to PATH. Use -- for arguments only.
  qwain check FILE [--module-root DIR] [--module PATH]...
  qwain test FILE [--typed] [--module-root DIR] [--module PATH]... [FUNCTION]
  qwain test [FILE] [--typed] --json
  qwain ir FILE FUNCTION [--module-root DIR] [--module PATH]...
  qwain fmt FILE [--comparisons FUNCTION]

Edits and examples
  qwain repair FILE LINE [--sites] [--out NEW_DIR] [--json]
  qwain repair DIR [--entry NAME] PATH:LINE [--sites] [--out NEW_DIR] [--json]
  qwain repair FILE|DIR [--entry NAME] [PATH:]LINE --replace [PATH:]ID EXPR --snapshot REVIEW [--out NEW_DIR] [--json]
  qwain repair FILE|DIR [--entry NAME] [PATH:]LINE --explain [--expect REV --replace [PATH:]ID EXPR ...] [--json]
  qwain targets FILE [--out NEW_DIR] [--json]
  qwain replace FILE ID EXPRESSION --snapshot SNAPSHOT_DIR --out NEW_DIR [--json]
  qwain distinguish LEFT RIGHT FUNCTION --out NEW_DIR [--json]
  qwain confirm LEFT RIGHT QUESTION_DIR INT|true|false --out NEW_DIR [--json]
  qwain diagnose FILE [--json]
  qwain diagnose FILE --targets --json
  qwain choices FILE FUNCTION [--json]
  qwain ask FILE FUNCTION --out NEW_DIR [--json]
  qwain answer FILE QUESTION_DIR true|false --out NEW_DIR [--json]
  qwain preview FILE FUNCTION ORDINAL OLD NEW [--json]
  qwain impact FILE FUNCTION ORDINAL OP
  qwain compare A B FUNCTION [--limit N] [--steps N] [--ask --out NEW_DIR]
  qwain session FILE JOURNAL ACTION [ARGS]

  qwain help [COMMAND]                 Show help for a command.
  qwain --version                      Print the CLI version."#;

pub(super) fn help(command: Option<&str>) -> Result<bool> {
    if let Some(name) = command {
        let mut found = false;
        for line in USAGE.lines().filter(|line| {
            line.starts_with("  qwain ") && line.split_whitespace().nth(1) == Some(name)
        }) {
            println!("{}", line.trim());
            found = true;
        }
        if !found {
            return Err(format!("Unknown command {name:?}. Try qwain --help.").into());
        }
        if name == "compare" {
            println!("{}", super::compare::HELP);
        }
        if name == "contracts" {
            println!("Compare a local function's output with a single input. Bodies are ignored.\nExit 0 for Guaranteed, 1 for Impossible, Conditional or Unknown, 2 for errors.");
        }
        if matches!(name, "check" | "test" | "run" | "why" | "ir" | "project") {
            println!("\nModule names start at the entry file's directory. Use --module-root DIR to change that base.\n\
                List every source explicitly. For example, qwain check sim/total.qw --module-root . --module sim/price.qw");
        }
        if name == "run" {
            println!(
                "\nUse -- before program arguments to pass them without granting file access.\n\
                 --allow-read PATH grants one input. Repeat for each file.\n\
                 --allow-save PATH publishes one file after main succeeds. To update an existing file,\n\
                 grant --allow-read for that path and call read_text or read_bytes first.\n\
                 --out NEW_DIR permits create and create_bytes. The filesystem must support hard links.\n\
                 --profile shows the lines that spent the most memory budget on stderr.\n\
                 --budget writes JSON counters to stderr. Add --profile to include per-line costs.\n\
                 Byte charges accumulate during execution. Measure peak RAM separately.\n\
                 --typed runs the typed interpreter alone. Use test --typed to compare both interpreters."
            );
        }
        if name == "host" {
            println!(
                "Use only with a trusted parent on private binary pipes. See docs/host.md.\n\
                The parent supplies the public key, verifier, context, channel and deadline.\n\
                Select a project role with --entry NAME or --entry default before any flags.\n\
                Add --refusal-line to report the failing return in main on stderr.\n\
                File and console effects are unavailable. No network connection is opened."
            );
        }
        if name == "audit" {
            println!("\nUse trusted code only. Check examples where and function contracts in both interpreters.\n\
                Use int, bool or flat records as inputs, up to 32 scalar fields in total. Return int or bool.\n\
                A project includes only the selected entry and reachable imports.\n\
                --ask asks about a property violation. --out saves a confirmed example to a new directory.\n\
                Up to 256 calls per function, 4096 per audit. Only small domains can be exhaustive.\n\
                Exit 0 means no counterexample found, 1 means a violation, 2 means incomplete or no rules.\n\
                Try qwain audit examples/shop/properties.qw\n\n\
                --suggest proposes a first contract from literal examples without running the function.\n\
                --rule checks a proposal against expected answers. Only --probe runs the implementation.\n\
                Try qwain audit examples/tabs.qw --suggest restore\n\n\
                --shared checks matching function signatures and where clauses in two files.\n\
                Both interpreters must agree on each rejected result. Check up to 256 inputs.\n\
                Exit 0 means no violation found, 1 means either version failed, 2 means incomplete or invalid.\n\n\
                --mutations changes one expression at a time in memory and reruns the reachable examples.\n\
                This includes helpers called by examples. --function limits the edits only.\n\
                If a helper changes, look for a second example showing the effect on its caller.\n\
                Review the expected result before adding an example.\n\
                For small domains Qwain compares up to 256 inputs with both interpreters.\n\
                Exit 0 means detected or equivalent, 1 means uncovered, 2 means unknown, incomplete or no changes.\n\
                Try qwain audit examples/shop/rental.qw --mutations\n\n\
                --ask-pair asks about two inputs for one edit. N starts at 1 among verified pairs.\n\
                Answer both, or leave either blank to cancel. --json returns the questions and revision.\n\
                Pass --expect REV --answers FIRST SECOND to replay them. --out requires a new directory.\n\
                Qwain also checks the observed function's where clause before naming a winner.\n\
                Exit 0 means one version passes, 1 means neither, 2 means no pair or an error.\n\
                A separate proposal can pass the examples while the verdict stays neither.\n\
                Try qwain audit examples/shop/trays.qw --mutations --function tray_setup --ask-pair");
        }
        if name == "gaps" {
            println!(
                "\nRun only trusted code. Choose a pure function with 1 to 64 passing examples.\n\
                 Use int, bool or flat records of those types as inputs, with no parameter defaults.\n\
                 Return int or bool. For a record input, try --ask \"Bill(6)\".\n\
                 The search tries at most 256 new inputs. An empty list cannot prove coverage.\n\
                 Use --ask \"(3, 7)\" to answer one input. Enter a number, true or false. A blank line cancels.\n\
                 With --json, read the question first. Repeat --ask with --expect REV --answer VALUE.\n\
                 A --prediction can screen a question in JSON mode. It never writes files.\n\
                 Use --out NEW_DIR with an answer to save requirements.qw even if the new row fails."
            );
        }
        if name == "deps" {
            println!(
                "\nDeclare the files under [dependencies] in qwain.toml. SOURCE is a directory inside the project.\n\
                 Pin all packages once to create qwain.lock, then restore. Existing files are never replaced.\n\
                 Preview traces callers without running code. Trust both versions before using --test or --probe.\n\
                 --test runs examples in both interpreters. --probe also compares up to 256 integer inputs.\n\
                 Example: qwain deps preview postage 0.3.0 packages/capped --probe 'checkout(0..121)'\n\
                 Use a pure caller in the entry or qualify it by module, e.g. offer.quote(0..=120).\n\
                 A terminal asks for a value. --ask also prompts on a pipe. --json never prompts.\n\
                 --plan reads the files without running code. --expect REV checks that plan before running.\n\
                 Replay with --answer TICKET and one UTF-8 line on stdin. Type strings without quotes.\n\
                 --out creates a separate project. With --probe only a matching answer can export a copy."
            );
        }
        if name == "repair" {
            println!(
                "\nChoose a failing example by its one-based source line. Use --sites to skip the search.\n\
                 Each proposed edit must pass all reachable examples in both interpreters.\n\
                 --out creates a private review with the source snapshot. It never updates your files.\n\
                 Example: qwain repair examples/shop/boundary.qw 4 --out review"
            );
        }
    } else {
        println!("Qwain {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
    }
    Ok(true)
}

pub(super) fn entry() -> Result<&'static str> {
    if super::manifest::present() {
        return Ok(super::manifest::NAME);
    }
    match (
        Path::new("main.qw").is_file(),
        Path::new("main.qwain").is_file(),
    ) {
        (true, false) => Ok("main.qw"),
        (false, true) => Ok("main.qwain"),
        (true, true) => Err("Found both main.qw and main.qwain. Specify the file to use.".into()),
        (false, false) => {
            Err("No main.qw or main.qwain here. Pass a file or try qwain new hello.".into())
        }
    }
}

const HELLO: &str = r#"fn greeting(name: str) -> str:
	examples:
		"Qwain" => "Hello, Qwain!"

	return "Hello, {name}!"

fn main() -> Result[Unit, IoError] uses [console.write]:
	let message = greeting("Qwain")
	return runtime.out.write("{message}\n")
"#;

fn write_new(dir: &str, files: Vec<(String, &str)>) -> Result<()> {
    let path = Path::new(dir);
    let names: Vec<_> = files.iter().map(|(name, _)| path.join(name)).collect();
    save(path, files).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            format!("Directory {dir:?} already exists. Choose a new directory.")
        } else {
            format!("Cannot create {dir:?}: {error}")
        }
    })?;
    for name in names {
        println!("Created {}", name.display());
    }
    Ok(())
}

pub(super) fn new_project(args: &[String]) -> Result<bool> {
    let dir = match args {
        [dir, rest @ ..]
            if !dir.is_empty()
                && !dir.starts_with('-')
                && (rest.is_empty() || rest == ["--project"]) =>
        {
            dir
        }
        _ => return Err("Usage: qwain new DIR [--project]".into()),
    };
    let mut files = vec![("main.qw".into(), HELLO)];
    if args.len() == 2 {
        files.push((
            super::manifest::NAME.into(),
            "[project]\nentry = \"main.qw\"\nmodules = []\n\n[agent]\nread = []\n",
        ));
    }
    write_new(dir, files)?;
    println!("In the new directory, try qwain run and qwain test.");
    Ok(true)
}

fn read_fee() -> Result<Option<i64>> {
    let mut input = io::stdin().lock();
    loop {
        print!("Shipping fee in whole dollars (q to quit): ");
        io::stdout().flush()?;
        let mut line = String::new();
        let n = input.by_ref().take(64).read_line(&mut line)?;
        // Windows PowerShell can prepend a UTF-8 BOM to piped input.
        let line = line.trim_start_matches('\u{feff}').trim();
        if n == 0 || line == "q" {
            println!("Review cancelled.");
            return Ok(None);
        }
        if n == 64 {
            return Err("The amount is too long.".into());
        }
        if let Ok(fee @ 0..) = line.parse::<i64>() {
            return Ok(Some(fee));
        }
        println!("Enter a nonnegative whole number. For free shipping, enter 0.");
    }
}

pub(super) fn demo(args: &[String]) -> Result<bool> {
    let out = match args {
        [] => None,
        [flag, dir] if flag == "--out" && !dir.is_empty() && !dir.starts_with('-') => Some(dir),
        _ => return Err("Usage: qwain demo [--out NEW_DIR]".into()),
    };
    const ORIGINAL: &str = include_str!("../../../examples/shop/cart.qw");
    let cart = Script::parse(ORIGINAL)?;
    let targets = cart.expression_targets()?;
    let site = targets
        .items()
        .iter()
        .find(|t| t.expression == "total >= 50")
        .ok_or("Missing checkout condition in the demo.")?;
    let replacement = "total > 50";
    let edit = Script::parse(&targets.replace(&site.id, replacement)?)?;
    let question = cart.distinguish(&edit, &site.function)?;

    println!("Who pays for shipping?\n\n{ORIGINAL}");
    println!(
        "Proposed change to {}\n- {}\n+ {replacement}",
        site.id, site.expression
    );
    println!("\nBoth versions pass the examples. How much should shipping cost on this order?");
    println!(
        "{}({}) => ?",
        question.function(),
        json(&question.args()[0])
    );
    let Some(fee) = read_fee()? else {
        return Ok(true);
    };
    let decision = cart.confirm(&edit, &question, fee)?;
    println!("\nNew example: {}", decision.example);
    let (name, source) = match &decision.candidate {
        Some((side, source)) => {
            println!(
                "{}",
                match side {
                    BehaviorSide::Left => "The original rule matches your answer.",
                    BehaviorSide::Right => "The proposed rule matches your answer.",
                }
            );
            ("candidate.qw", source)
        }
        None => {
            println!("Neither rule matches your answer. The fee needs a new rule.");
            ("requirements.qw", &decision.requirements)
        }
    };
    let rows = Script::parse(source)?.test_typed_all()?;
    let passed = rows.iter().filter(|row| row.passed()).count();
    println!("{passed}/{} examples passed", rows.len());
    if let Some(dir) = out {
        write_new(dir, vec![(name.into(), source)])?;
    } else {
        println!("To keep the next review, run qwain demo --out review.");
    }
    Ok(decision.candidate.is_some())
}
