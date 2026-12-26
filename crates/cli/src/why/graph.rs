//! Slices and comparisons share Core's execution and event IDs.
use super::*;
use qwain_core::script::WhyComparison;

pub(crate) fn graph_json(report: &Explanation, focus: Option<&str>) -> Result<String> {
    let steps = report.slice(focus)?;
    let selection = focus.map_or_else(|| "null".to_owned(), quoted);
    let example = report.expectation.as_ref().map_or_else(
        || "null".to_owned(),
        |(line, value)| format!(r#"{{"line":{line},"expected":{}}}"#, json(value)),
    );
    let state = if let Some(receiver) = &report.receiver {
        format!(
            r#","before":{}{}{}"#,
            json(receiver),
            preview("after", &report.after),
            preview("expected_after", &report.expected_receiver)
        )
    } else {
        String::new()
    };
    Ok(format!(
        concat!(
            r#"{{"schema":"qwain.why.graph.v1","function":{},"inputs":[{}],"actual":{},"status":"{}","#,
            r#""example":{},"focus":{},"steps":[{}],"truncated":false{}}}"#
        ),
        quoted(&report.function),
        join(&report.inputs, json),
        json(&report.actual),
        status(report),
        example,
        selection,
        join(steps, step_json),
        state
    ))
}

fn show_graph(report: &Explanation, focus: Option<&str>) -> Result<()> {
    let steps = report.slice(focus)?;
    println!("{}  [{}]", headline(report), status(report));
    if let Some(name) = focus {
        println!("  Focus on {}", short(name));
    }
    if let Some((line, value)) = &report.expectation {
        if report.actual != *value {
            println!("  Expected {} (example line {line})", display(value));
        }
    }
    for step in steps {
        print_step(step);
    }
    if let (Some(Value::Record(_, after)), Some(Value::Record(_, expected))) =
        (&report.after, &report.expected_receiver)
    {
        for ((key, actual), (_, want)) in after.iter().zip(expected) {
            if actual != want {
                println!(
                    "  after.{key} expected {}, got {}",
                    display(want),
                    display(actual)
                );
            }
        }
    }
    Ok(())
}

fn compare(report: WhyComparison, focus: Option<&str>, machine: bool) -> Result<bool> {
    let WhyComparison {
        left,
        right,
        changed,
        decision,
    } = report;
    if machine {
        let divergence = decision.map_or_else(
            || "null".to_owned(),
            |(i, j)| {
                format!(
                    r#"{{"left":{},"right":{}}}"#,
                    step_json(&left.steps[i - 1]),
                    step_json(&right.steps[j - 1])
                )
            },
        );
        println!(
            r#"{{"schema":"qwain.why.compare.v1","changed":{changed},"decision":{divergence},"left":{},"right":{}}}"#,
            graph_json(&left, focus)?,
            graph_json(&right, focus)?
        );
    } else {
        println!("{}  [{}]", headline(&left), status(&left));
        println!("{}  [{}]", headline(&right), status(&right));
        if let Some(name) = focus {
            println!("  Focus on {}", short(name));
        }
        if let Some((a, b)) = decision {
            println!("First differing decision on the selected paths");
            print!("  L ");
            print_step(&left.steps[a - 1]);
            print!("  R ");
            print_step(&right.steps[b - 1]);
        } else if changed {
            println!("Different values. No differing decision found on the selected paths.");
        } else {
            println!("Same selected outcome.");
        }
        if focus.is_some() || left.receiver.is_some() {
            for (side, r) in [("L", &left), ("R", &right)] {
                let steps = r.slice(focus)?;
                for step in steps.iter().rev().filter(|s| {
                    focus.is_some() || (s.depth == 0 && matches!(s.action, WhyAction::After(_)))
                }) {
                    print!("  {side} ");
                    print_step(step);
                    if focus.is_some() {
                        break;
                    }
                }
            }
        }
    }
    Ok(!left.failed() && !right.failed())
}

pub(super) fn run(file: &str, query: &str, mut options: &[String], machine: bool) -> Result<bool> {
    let mut focus = None;
    let mut graph = false;
    let mut modules = vec![];
    let mut other = None;
    if let [word, call, rest @ ..] = options {
        if word == "vs" {
            other = Some(call);
            options = rest;
        }
    }
    while !options.is_empty() {
        match options {
            [flag, rest @ ..] if flag == "--graph" && !graph => {
                graph = true;
                options = rest;
            }
            [flag, key, rest @ ..] if flag == "--focus" && focus.is_none() && !key.is_empty() => {
                focus = Some(key.as_str());
                options = rest;
            }
            [flag, path, rest @ ..] if flag == "--module" || flag == "--entry" => {
                modules.extend([flag.clone(), path.clone()]);
                options = rest;
            }
            _ => return Err(USAGE.into()),
        }
    }
    let (program, remaining) = script::load(file, &modules)?;
    if !remaining.is_empty() {
        return Err(USAGE.into());
    }
    if let Some(right) = other {
        return compare(program.why_compare(query, right, focus)?, focus, machine);
    }
    let extended = graph || focus.is_some();
    let report = if extended {
        program.why_graph(query)
    } else {
        program.why(query)
    }
    .map_err(|e| format!("{file}:{e}"))?;
    if extended || report.receiver.is_some() {
        if machine {
            println!("{}", graph_json(&report, focus)?)
        } else {
            show_graph(&report, focus)?
        }
    } else if machine {
        println!("{}", report_json(&report))
    } else {
        human(&report)
    }
    Ok(!report.failed())
}
