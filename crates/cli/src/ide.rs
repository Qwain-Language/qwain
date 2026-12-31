//! Immutable stdin snapshots only. No source path, imports from
//! disk, host permissions, background execution of examples or journal.
use super::{
    answer::quoted,
    diagnose::join,
    examples::failure,
    why::graph::{comparison_json, graph_json, views_json},
    USAGE,
};
use qwain_core::{
    script::{
        editor::{field_fix, FieldFix},
        ExampleConflict, ExampleError, Script,
    },
    MAX_SOURCE,
};
use std::io::{self, Read};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fix_json(fix: &FieldFix) -> String {
    format!(
        r#","fieldFix":{{"line":{},"offset":{},"original":{},"replacement":{}}}"#,
        fix.line,
        fix.offset,
        quoted(&fix.original),
        quoted(&fix.replacement)
    )
}

pub(super) fn inspect(
    script: &Script,
    info: &[qwain_core::script::project::FunctionInfo<'_>],
    project: bool,
) -> String {
    let source = script.source();
    let mut diagnostics = std::collections::BTreeSet::new();
    let mut checked = std::collections::BTreeSet::new();
    let mut bindings = std::collections::BTreeMap::new();
    let functions = join(info, |f| {
        let decl = &f.declaration;
        let binding = |name: &str, ty: &str| format!(r#"[{},{}]"#, quoted(name), quoted(ty));
        let params = join(&decl.parameters, |(name, ty)| binding(name, ty));
        let slots = match &f.slots {
            Ok(slots) => {
                checked.insert(decl.line);
                bindings.insert(
                    decl.line,
                    slots.iter().map(|(name, _)| name.clone()).collect(),
                );
                join(slots, |(name, ty)| binding(name, ty))
            }
            Err(message) => {
                // Unsupported lowering is not evidence that a script is invalid.
                if message.split_whitespace().any(|key| {
                    matches!(
                        key,
                        "typed.expected"
                            | "typed.expected_list"
                            | "typed.comparison"
                            | "typed.uninitialized"
                            | "typed.predicate_result"
                            | "type.propagation"
                            | "type.pattern_fallback"
                            | "type.option_annotation"
                            | "operator.unsupported"
                            | "typed.missing_field"
                            | "typed.spread_field"
                            | "call.field_exists"
                            | "call.spread_override"
                            | "call.add_required"
                            | "name.unknown_field"
                    )
                }) {
                    diagnostics.insert(message);
                }
                String::new()
            }
        };
        let aggregate = if f.aggregate {
            r#","aggregate":true"#
        } else {
            ""
        };
        let links = if project {
            let calls = join(&f.calls, |(to, omitted)| {
                format!(
                    r#"{{"to":{},"omitted":[{}]}}"#,
                    quoted(to),
                    join(omitted, |p| quoted(p))
                )
            });
            let defaults = join(&f.defaults, |p| quoted(p));
            let unavailable = f
                .slots
                .as_ref()
                .err()
                .map(|s| quoted(s))
                .unwrap_or_else(|| "null".into());
            format!(
                r#","id":{},"public":{},"defaults":[{defaults}],"calls":[{calls}],"unavailable":{unavailable}"#,
                quoted(&f.id),
                f.public
            )
        } else {
            String::new()
        };
        let comparison = if decl.examples.is_empty() {
            String::new()
        } else {
            format!(
                r#","canDistinguish":{},"canFindGaps":{}"#,
                script.can_distinguish(decl.name),
                script.can_find_gaps(decl.name)
            )
        };
        format!(
            r#"{{"name":{},"line":{},"params":[{}],"result":{},"slots":[{}],"examples":[{}]{aggregate}{comparison}{links}}}"#,
            quoted(decl.name),
            decl.line,
            params,
            quoted(decl.result),
            slots,
            join(&decl.examples, usize::to_string)
        )
    });
    let symbols = join(script.editor_symbols(&bindings), |s| {
        let refs = join(s.references, |r| format!(r#"[{},"{}"]"#, r.offset, r.form));
        format!(
            r#"{{"name":{},"kind":"{}","definition":{},"owner":{},"rename":{},"refs":[{refs}]}}"#,
            quoted(&s.name),
            s.kind,
            s.definition,
            s.owner,
            s.rename
        )
    });
    let origins = join(script.record_origins(&checked), |site| {
        let fields = join(site.fields, |field| {
            let value = field.value.as_deref().map_or_else(|| "null".into(), quoted);
            format!(
                r#"{{"name":{},"kind":"{}","value":{value}}}"#,
                quoted(&field.name),
                field.kind
            )
        });
        format!(
            r#"{{"offset":{},"end":{},"target":{},"base":{},"fields":[{fields}]}}"#,
            site.offset,
            site.end,
            quoted(&site.target),
            quoted(&site.base)
        )
    });
    let fix = diagnostics
        .first()
        .filter(|_| !project)
        .and_then(|d| field_fix(source, d))
        .map_or_else(String::new, |edit| fix_json(&edit));
    format!(
        r#""functions":[{functions}],"records":[{}],"diagnostics":[{}],"origins":[{origins}],"symbols":[{symbols}],"fullyTyped":{}{fix}"#,
        join(script.record_names(), quoted),
        join(&diagnostics, |s| quoted(s)),
        checked.len() == script.local_function_names().count()
    )
}

fn fixes(script: &Script) -> Result<String> {
    let targets = script.expression_targets()?;
    let rank = targets.rank_examples(true)?;
    let mut edits = vec![];
    for site in rank.sites {
        if let (Some(id), Some(witness)) = (site.target, site.witness) {
            let item = targets
                .items()
                .iter()
                .find(|t| t.id == id)
                .ok_or("edit.unknown")?;
            edits.push(format!(
                r#"{{"line":{},"offset":{},"original":{},"replacement":{}}}"#,
                item.line,
                item.offset,
                quoted(&item.expression),
                quoted(&witness)
            ));
        }
    }
    Ok(format!(
        r#""total":{},"failures":{},"limited":{},"fixes":[{}]"#,
        rank.total,
        rank.failures,
        rank.limited,
        edits.join(",")
    ))
}

fn query_lines(mode: &str) -> usize {
    match mode {
        "answer-gap" => 3,
        "compare" => 2,
        "views" | "call" | "replace" | "gaps" => 1,
        _ => 0,
    }
}

const MAX_SELECTOR: usize = 4096;

pub(super) fn query_bytes(mode: &str) -> usize {
    query_lines(mode) * (MAX_SELECTOR + "\r\n".len())
}

pub(super) fn split_query<'a>(input: &'a str, mode: &str) -> Result<(&'a str, &'a str)> {
    let mut rest = input;
    for _ in 0..query_lines(mode) {
        let (q, tail) = rest.split_once('\n').ok_or("why.query")?;
        let text = q.strip_suffix('\r').unwrap_or(q);
        if text.len() > MAX_SELECTOR || text.is_empty() || text.contains(['\0', '\r']) {
            return Err("why.query".into());
        }
        rest = tail;
    }
    let prefix = &input[..input.len() - rest.len()];
    Ok((
        prefix
            .strip_suffix('\n')
            .unwrap_or(prefix)
            .trim_end_matches('\r'),
        rest,
    ))
}

#[test]
fn selector_limit_counts_bytes_without_the_line_ending() {
    let selector = "é".repeat(MAX_SELECTOR / 2);
    for ending in ["\n", "\r\n"] {
        let pair = format!("{selector}{ending}{selector}{ending}");
        assert!(pair.len() <= query_bytes("compare"));
        let input = format!("{pair}source");
        assert_eq!(split_query(&input, "compare").unwrap().1, "source");
        let too_long = format!("{selector}x{ending}source");
        assert!(split_query(&too_long, "views").is_err());
    }
}

fn respond(
    args: &[String],
    correction: &mut Option<FieldFix>,
    conflict: &mut Option<ExampleConflict>,
) -> Result<String> {
    if let [cmd, line] = args {
        if cmd == "narrow" {
            return super::behavior::narrow(None, line.parse()?);
        }
    }
    if let [cmd] = args {
        if matches!(cmd.as_str(), "distinguish" | "confirm") {
            return super::behavior::ide(cmd == "confirm");
        }
    }
    if let [cmd, rest @ ..] = args {
        if cmd == "repair" {
            return super::repair::ide(rest, false);
        }
    }
    let (mode, line) = match args {
        [cmd]
            if matches!(
                cmd.as_str(),
                "inspect"
                    | "call"
                    | "views"
                    | "compare"
                    | "gaps"
                    | "answer-gap"
                    | "fixes"
                    | "test"
                    | "verify"
            ) =>
        {
            (cmd.as_str(), None)
        }
        [cmd, n] if matches!(cmd.as_str(), "test" | "why") => {
            (cmd.as_str(), Some(n.parse::<usize>()?))
        }
        _ => return Err(USAGE.into()),
    };
    let mut input = String::new();
    let limit = MAX_SOURCE + query_bytes(mode);
    io::stdin()
        .take(limit as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > limit {
        return Err("limit.source".into());
    }
    let (query, source) = split_query(&input, mode)?;
    let script = Script::parse_with_conflict(source, conflict).inspect_err(|error| {
        if mode == "inspect" {
            *correction = field_fix(source, error);
        }
    })?;
    if mode == "answer-gap" {
        return super::gaps::ide_answer(
            query,
            |name, args| script.ask_example(name, args),
            conflict,
        );
    }
    execute(&script, mode, line, query)
}

pub(super) fn execute(
    script: &Script,
    mode: &str,
    line: Option<usize>,
    query: &str,
) -> Result<String> {
    let fields = match mode {
        "inspect" => inspect(script, &script.function_info(), false),
        "test" | "verify" => {
            let rows = if mode == "verify" {
                script.test_typed_all()?
            } else {
                script.test_with_context(line)?
            };
            let passed = rows.iter().filter(|r| r.passed());
            let failed = rows.iter().filter(|r| !r.passed());
            format!(
                r#""passed":[{}],"failures":[{}]"#,
                join(passed, |r| r.line.to_string()),
                join(failed, failure)
            )
        }
        "why" => return graph_json(&script.why_example(line.ok_or(USAGE)?)?, None),
        "gaps" => return Ok(super::gaps::json_report(query, &script.gaps(query)?)),
        "views" => return views_json(&script.why_selection(query)?, None, "trace"),
        "compare" => {
            let (left, right) = query.split_once('\n').ok_or("why.query")?;
            let pair = script.why_compare_selections(left.trim_end_matches('\r'), right)?;
            return comparison_json(&pair, None, Some("trace"));
        }
        "call" => return graph_json(&script.why_view(query.trim_end_matches('\r'))?, None),
        "fixes" => fixes(script)?,
        _ => unreachable!(),
    };
    Ok(format!(r#"{{"schema":"qwain.ide.v1",{fields}}}"#))
}

pub(super) fn example_context(error: &(dyn std::error::Error + 'static)) -> String {
    let Some(failure) = error.downcast_ref::<ExampleError>() else {
        return String::new();
    };
    let Some(line) = failure.example_line else {
        return String::new();
    };
    // Decimal strings preserve all 64 bits in JavaScript clients.
    let rejected = failure
        .rejected
        .map_or_else(String::new, |(clause, actual)| {
            format!(r#","clause":{clause},"actual":"{actual}""#)
        });
    format!(r#","example":{{"line":{line}{rejected}}}"#)
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    if let [cmd, rest @ ..] = args {
        if cmd == "project" {
            return super::project::ide(rest);
        }
    }
    let mut correction = None;
    let mut conflict = None;
    match respond(args, &mut correction, &mut conflict) {
        Ok(reply) => {
            println!("{reply}");
            Ok(true)
        }
        Err(e) => {
            println!(
                r#"{{"schema":"qwain.ide.v1","error":{}{}{}{}}}"#,
                quoted(&e.to_string()),
                example_context(e.as_ref()),
                super::examples::conflict(conflict.as_ref()),
                correction.as_ref().map_or_else(String::new, fix_json)
            );
            Err(e)
        }
    }
}
