//! Slices and comparisons share Core's execution and event IDs.
use super::*;
use crate::{manifest, project};
use qwain_core::script::WhyComparison;
use std::borrow::Cow;

pub(crate) fn graph_json(report: &Explanation, focus: Option<&str>) -> Result<String> {
    let steps = report.slice(focus)?;
    Ok(encode(
        report,
        focus,
        "qwain.why.graph.v1",
        join(steps, step_json),
        "",
    ))
}

fn encode(
    report: &Explanation,
    focus: Option<&str>,
    schema: &str,
    steps: String,
    extra: &str,
) -> String {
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
    format!(
        concat!(
            r#"{{"schema":"{}","function":{},"inputs":[{}],"actual":{},"status":"{}","#,
            r#""example":{},"focus":{},"steps":[{}],"truncated":false{}{}}}"#
        ),
        schema,
        quoted(&report.function),
        join(&report.inputs, json),
        json(&report.actual),
        status(report),
        example,
        selection,
        steps,
        state,
        extra
    )
}

/// The editor needs all three indexes. Smaller CLI projections keep the
/// original IDs, so a client can request an omitted event with --focus '#N'.
pub(crate) fn views_json(report: &Explanation, focus: Option<&str>, view: &str) -> Result<String> {
    let views = report.views(focus)?;
    let ids = |items: &[usize]| format!("[{}]", join(items, usize::to_string));
    let mut extra = format!(
        r#","view":{},"recorded":{},"roots":{}"#,
        quoted(view),
        report.steps.len(),
        ids(&views.roots)
    );
    if view == "trace" {
        extra.push_str(&format!(r#","selected":{}"#, ids(&views.selected)));
        if report.is_long() {
            extra.push_str(&format!(r#","overview":{}"#, ids(&views.overview())));
        }
    }
    if view != "layers" {
        extra.push_str(&format!(r#","decisions":{}"#, ids(&views.decisions)));
    }
    if view != "summary" {
        extra.push_str(&format!(
            r#","layers":[{}]"#,
            join(&views.layers, |row| ids(row))
        ));
    }
    let mut visible = vec![view == "trace"; report.steps.len() + 1];
    if view == "summary" {
        for &id in views.roots.iter().chain(&views.decisions) {
            visible[id] = true;
        }
    } else if view == "layers" {
        for &id in views.layers.iter().flatten() {
            visible[id] = true;
        }
    }
    let steps = report
        .steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| visible[i + 1].then_some(s));
    Ok(encode(
        report,
        focus,
        "qwain.why.views.v1",
        join(steps, step_json),
        &extra,
    ))
}

pub(crate) fn comparison_json(
    report: &WhyComparison,
    focus: Option<&str>,
    view: Option<&str>,
) -> Result<String> {
    let (schema, left, right) = if let Some(view) = view {
        (
            "qwain.why.views.compare.v1",
            views_json(&report.left, focus, view)?,
            views_json(&report.right, focus, view)?,
        )
    } else {
        (
            "qwain.why.compare.v1",
            graph_json(&report.left, focus)?,
            graph_json(&report.right, focus)?,
        )
    };
    let divergence = report.decision.map_or_else(
        || "null".to_owned(),
        |(i, j)| {
            format!(
                r#"{{"left":{},"right":{}}}"#,
                step_json(&report.left.steps[i - 1]),
                step_json(&report.right.steps[j - 1])
            )
        },
    );
    Ok(format!(
        r#"{{"schema":"{schema}","changed":{},"decision":{divergence},"left":{left},"right":{right}}}"#,
        report.changed
    ))
}

fn show_header(report: &Explanation, focus: Option<&str>) {
    println!("{}  [{}]", headline(report), status(report));
    if let Some(name) = focus {
        println!("  Focus on {}", short(name));
    }
    if let Some((line, value)) = &report.expectation {
        if report.actual != *value {
            println!("  Expected {} (example line {line})", display(value));
        }
    }
}

// Keep the answer visible even when hundreds of iterations contribute
// independent guards. Full edges and all events remain available by ID.
fn overview(report: &Explanation) -> Result<()> {
    let views = report.views(None)?;
    show_header(report, None);
    println!(
        "  Summary of {} events ({} on the result path). Use --view trace for all events.",
        report.steps.len(),
        views.selected.len()
    );
    for id in views.overview() {
        render_step(&report.steps[id - 1], false);
    }
    show_state(report);
    Ok(())
}

fn show_view(report: &Explanation, focus: Option<&str>, view: &str) -> Result<()> {
    let views = report.views(focus)?;
    show_header(report, focus);
    let step = |id: &usize| &report.steps[id - 1];
    match view {
        "summary" => {
            for id in &views.selected {
                if views.decisions.binary_search(id).is_ok()
                    || views.roots.binary_search(id).is_ok()
                {
                    print_step(step(id));
                }
            }
        }
        "layers" => {
            for (index, row) in views.layers.iter().enumerate() {
                println!(
                    "  Layer {}  {}",
                    index + 1,
                    join(row, |id| {
                        let s = step(id);
                        let name = match &s.action {
                            WhyAction::Input(k)
                            | WhyAction::Bind(k)
                            | WhyAction::Assign(k)
                            | WhyAction::Update(k)
                            | WhyAction::Write(k) => k.clone(),
                            WhyAction::After(field) => format!("after.{}", field.name),
                            WhyAction::Return => "result".into(),
                            _ => label(&s.action).0.into(),
                        };
                        let v = if s.depth == 0 && s.action == WhyAction::Return {
                            display(&report.actual)
                        } else {
                            compact(&s.value)
                        };
                        format!(" #{id} {name} = {v}")
                    })
                );
            }
        }
        "trace" => {
            println!(
                "  {} events, {} on the selected path (*).",
                report.steps.len(),
                views.selected.len()
            );
            for (i, s) in report.steps.iter().enumerate() {
                print!(
                    "{}",
                    if views.selected.binary_search(&(i + 1)).is_ok() {
                        "* "
                    } else {
                        "  "
                    }
                );
                print_step(s);
            }
        }
        _ => return Err(USAGE.into()),
    }
    show_state(report);
    Ok(())
}

fn show_graph(report: &Explanation, focus: Option<&str>) -> Result<()> {
    let steps = report.slice(focus)?;
    show_header(report, focus);
    for step in steps {
        print_step(step);
    }
    show_state(report);
    Ok(())
}

fn show_state(report: &Explanation) {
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
}

fn compare(
    report: WhyComparison,
    focus: Option<&str>,
    machine: bool,
    view: Option<&str>,
) -> Result<bool> {
    if machine {
        println!("{}", comparison_json(&report, focus, view)?);
        return Ok(!report.left.failed() && !report.right.failed());
    }
    let WhyComparison {
        left,
        right,
        changed,
        decision,
    } = report;
    if let Some(view) = view {
        show_view(&left, focus, view)?;
        show_view(&right, focus, view)?;
    } else {
        println!("{}  [{}]", headline(&left), status(&left));
        println!("{}  [{}]", headline(&right), status(&right));
        if let Some(name) = focus {
            println!("  Focus on {}", short(name));
        }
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
    if view.is_none() && (focus.is_some() || left.receiver.is_some()) {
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
    Ok(!left.failed() && !right.failed())
}

fn selector(query: &str) -> (Option<&str>, Cow<'_, str>) {
    if let Some((path, line)) = query.strip_prefix('@').and_then(|s| s.rsplit_once(':')) {
        (Some(path), Cow::Owned(format!("@{line}")))
    } else {
        (None, Cow::Borrowed(query))
    }
}

pub(super) fn run(file: &str, query: &str, mut options: &[String], machine: bool) -> Result<bool> {
    let mut focus = None;
    let mut graph = false;
    let mut view = None;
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
            [flag, rest @ ..] if flag == "--graph" && !graph && view.is_none() => {
                graph = true;
                options = rest;
            }
            [flag, kind, rest @ ..]
                if flag == "--view"
                    && !graph
                    && view.is_none()
                    && matches!(kind.as_str(), "summary" | "layers" | "trace") =>
            {
                view = Some(kind.as_str());
                options = rest;
            }
            [flag, key, rest @ ..] if flag == "--focus" && focus.is_none() && !key.is_empty() => {
                focus = Some(key.as_str());
                options = rest;
            }
            [flag, path, rest @ ..]
                if matches!(flag.as_str(), "--module" | "--module-root" | "--entry") =>
            {
                modules.extend([flag.clone(), path.clone()]);
                options = rest;
            }
            _ => return Err(USAGE.into()),
        }
    }
    let (path, left) = selector(query);
    let (second, right) = other.map_or((None, None), |other| {
        let (module, value) = selector(other);
        (module, Some(value))
    });
    if path.is_some() && second.is_some() && path != second {
        return Err("why.different_modules".into());
    }
    let single;
    let snapshot;
    let program = if let Some(path) = path.or(second) {
        // The selector is a lookup inside a checked project, never a path to open.
        let root = manifest::root(file).ok_or("why.project_required")?;
        let (entry, rest) = manifest::select(&modules)?;
        if !rest.is_empty() {
            return Err(USAGE.into());
        }
        snapshot = project::parse(&manifest::Project::open(root)?.sources(entry)?)?;
        snapshot.file(path)?
    } else {
        let (program, remaining) = script::load(file, &modules)?;
        if !remaining.is_empty() {
            return Err(USAGE.into());
        }
        single = program;
        &single
    };
    let query = left.as_ref();
    if let Some(right) = right.as_deref() {
        let pair = program.why_compare_views(query, right, focus)?;
        return compare(pair, focus, machine, view);
    }
    let extended = graph || focus.is_some() || view.is_some();
    let selected = query.starts_with('@');
    let mut report = if extended || selected {
        program.why_selection(query)
    } else {
        program.why_auto(query)
    }
    .map_err(|e| format!("{file}:{e}"))?;
    if let Some(kind) = view {
        if machine {
            println!("{}", views_json(&report, focus, kind)?);
        } else {
            show_view(&report, focus, kind)?;
        }
    } else if !extended && !machine && report.is_long() && !report.truncated {
        overview(&report)?;
    } else if extended || report.receiver.is_some() {
        if machine {
            println!("{}", graph_json(&report, focus)?)
        } else {
            show_graph(&report, focus)?
        }
    } else {
        if !selected && !report.is_long() {
            // Keep the familiar short listing and its plain JSON shape.
            report.steps.retain_mut(|step| {
                step.node = None;
                !matches!(step.action, WhyAction::Input(_))
            });
        }
        if machine {
            println!("{}", report_json(&report))
        } else {
            human(&report)
        }
    }
    Ok(!report.failed())
}
