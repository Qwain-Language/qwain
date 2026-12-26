//! Comparison observations and source previews. Never write to a source file.
use super::{answer::quoted, read_source, USAGE};
use qwain_core::script::{
    ComparisonChoices, Diagnosis, ExpressionTargets, PredicateCases, Preview, Script,
};
use qwain_core::Operator;

pub(super) fn join<T>(
    items: impl IntoIterator<Item = T>,
    render: impl FnMut(T) -> String,
) -> String {
    items.into_iter().map(render).collect::<Vec<_>>().join(",")
}

fn evidence_json(
    p: &PredicateCases,
    source: &str,
    targets: Option<&ExpressionTargets<'_>>,
) -> String {
    let ir = &p.predicate;
    let statement = source.lines().nth(ir.line - 1).unwrap().trim();
    let sites = join(ir.sites.iter().enumerate(), |(i, s)| {
        format!(
            r#"{{"ordinal":{},"op":"{}","column":{}}}"#,
            i + 1,
            s.op.spelling(),
            s.at.column
        )
    });
    let cases = join(&p.cases, |case| {
        let steps = join(&case.steps, |step| {
            format!(
                r#"{{"ordinal":{},"left":{},"op":"{}","right":{},"result":{}}}"#,
                step.index + 1,
                step.left,
                ir.sites[step.index].op.spelling(),
                step.right,
                step.result
            )
        });
        format!(
            r#"{{"line":{},"args":[{}],"expected":{},"actual":{},"steps":[{}]}}"#,
            case.line,
            join(&case.args, i64::to_string),
            case.expected,
            case.actual,
            steps
        )
    });
    let target = targets
        .and_then(|m| m.root_at(&p.function, ir.line))
        .map_or_else(String::new, |t| format!(r#","target":{}"#, quoted(&t.id)));
    format!(
        r#"{{"function":{},"parameters":[{}],"line":{},"statement":{},"sites":[{}],"examples":[{}]{target}}}"#,
        quoted(&p.function),
        join(&ir.parameters, |v| quoted(v)),
        ir.line,
        quoted(statement),
        sites,
        cases
    )
}

fn diagnosis_json(
    report: &Diagnosis,
    source: &str,
    targets: Option<&ExpressionTargets<'_>>,
) -> String {
    let unsupported = join(&report.unsupported, |(function, line, reason)| {
        format!(
            r#"{{"function":{},"line":{},"reason":{}}}"#,
            quoted(function),
            line,
            quoted(reason)
        )
    });
    format!(
        r#"{{"schema":"qwain.diagnose.v1","passed":{},"total":{},"predicates":[{}],"unsupported":[{}]}}"#,
        report.passed,
        report.total,
        join(&report.predicates, |p| evidence_json(p, source, targets)),
        unsupported
    )
}

fn display(file: &str, report: &Diagnosis) {
    for p in &report.predicates {
        for case in p.cases.iter().filter(|case| case.expected != case.actual) {
            println!(
                "{file}:{} example.mismatch {}({}) expected {} got {}",
                case.line,
                p.function,
                join(&case.args, i64::to_string),
                case.expected,
                case.actual
            );
            for step in &case.steps {
                let site = p.predicate.sites[step.index];
                println!(
                    "  {}:{} #{}  {} {} {} => {}",
                    site.at.line,
                    site.at.column,
                    step.index + 1,
                    step.left,
                    site.op.spelling(),
                    step.right,
                    step.result
                );
            }
        }
    }
    for (name, line, reason) in &report.unsupported {
        println!("{file}:{line} example.mismatch {name} ({reason})");
    }
    println!("{}/{} examples passed", report.passed, report.total);
}

fn choices_json(choices: &ComparisonChoices) -> String {
    let actions = join(&choices.alternatives, |a| {
        format!(
            r#"{{"ordinal":{},"old":"{}","new":"{}"}}"#,
            a.ordinal,
            a.old.spelling(),
            a.new.spelling()
        )
    });
    let question = choices.question.as_ref().map_or_else(
        || "null".into(),
        |q| {
            format!(
                r#"{{"args":[{}],"answers":[{}]}}"#,
                join(&q.args, i64::to_string),
                join(&q.answers, bool::to_string)
            )
        },
    );
    format!(
        r#"{{"schema":"qwain.choices.v1","attempted":{},"choices":[{}],"question":{}}}"#,
        choices.attempted, actions, question
    )
}

fn preview_json(p: &Preview) -> String {
    let e = &p.edit;
    format!(
        concat!(
            r#"{{"schema":"qwain.preview.v1","total":{},"fixed":[{}],"#,
            r#""edit":{{"range":{{"start":{{"line":{},"character":{}}},"#,
            r#""end":{{"line":{},"character":{}}}}},"newText":{}}},"source":{}}}"#
        ),
        p.total,
        join(&p.fixed, usize::to_string),
        e.start.line,
        e.start.character,
        e.end.line,
        e.end.character,
        quoted(&e.new_text),
        quoted(&p.source)
    )
}

pub(super) fn run(
    cmd: &str,
    file: &str,
    args: &[String],
) -> Result<bool, Box<dyn std::error::Error>> {
    let source = read_source(file)?;
    let script = Script::parse(&source).map_err(|e| format!("{file}:{e}"))?;
    let (args, json) = match args {
        [rest @ .., flag] if flag == "--json" => (rest, true),
        _ => (args, false),
    };
    match (cmd, args) {
        ("diagnose", []) | ("diagnose", [_])
            if args.is_empty() || (json && args[0] == "--targets") =>
        {
            let report = script.diagnose().map_err(|e| format!("{file}:{e}"))?;
            if json {
                let targets = (!args.is_empty())
                    .then(|| script.expression_targets())
                    .transpose()?;
                println!("{}", diagnosis_json(&report, &source, targets.as_ref()));
            } else {
                display(file, &report);
            }
            Ok(report.passed == report.total)
        }
        ("choices", [name]) => {
            let choices = script
                .comparison_choices(name)
                .map_err(|e| format!("{file}:{e}"))?;
            if json {
                println!("{}", choices_json(&choices));
            } else {
                println!(
                    "{} of {} edits pass",
                    choices.alternatives.len(),
                    choices.attempted
                );
                for (i, a) in choices.alternatives.iter().enumerate() {
                    println!(
                        "  {}. #{}, {} -> {}",
                        i + 1,
                        a.ordinal,
                        a.old.spelling(),
                        a.new.spelling()
                    );
                }
                if let Some(q) = choices.question {
                    println!(
                        "{}({}) => ?  [{}]",
                        name,
                        join(&q.args, i64::to_string),
                        join(&q.answers, bool::to_string)
                    );
                }
            }
            Ok(true)
        }
        ("preview", [name, ordinal, old, new]) => {
            let p = script
                .preview_comparison(
                    name,
                    ordinal.parse().map_err(|_| "preview.ordinal")?,
                    Operator::parse(old).ok_or("preview.operator")?,
                    Operator::parse(new).ok_or("preview.operator")?,
                )
                .map_err(|e| format!("{file}:{e}"))?;
            if json {
                println!("{}", preview_json(&p));
            } else {
                print!("{}", p.source);
            }
            Ok(true)
        }
        ("fmt", [flag, name]) if flag == "--comparisons" && !json => {
            print!("{}", script.format_comparisons(name)?);
            Ok(true)
        }
        _ => Err(USAGE.into()),
    }
}
