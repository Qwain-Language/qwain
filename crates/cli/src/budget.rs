//! Keep program output on stdout. A profiled run writes either a short
//! table or one machine-readable budget record to stderr.
use super::answer::quoted;
use qwain_core::script::{MemoryFailure, MemoryProfile, MemoryScope, Usage};
use std::fmt::Write;

pub(super) fn json(
    u: Usage,
    failure: Option<MemoryFailure>,
    profile: Option<&MemoryProfile>,
) -> String {
    let mut detail = failure
        .map(|f| {
            let library = f
                .standard_call
                .map(|(module, line)| {
                    format!(r#","library":{},"caller_line":{line}"#, quoted(module))
                })
                .unwrap_or_default();
            format!(
                concat!(
                    r#","memory_failure":{{"scope":{},"operation":{},"component":{},"#,
                    r#""line":{}{},"input_line":{},"requested_bytes":{},"remaining_bytes":{}}}"#
                ),
                quoted(f.scope),
                quoted(f.operation),
                quoted(f.component),
                f.line,
                library,
                f.input_line
                    .map_or_else(|| "null".into(), |n| n.to_string()),
                f.requested_bytes,
                f.remaining_bytes,
            )
        })
        .unwrap_or_default();
    if u.stream_input_bytes != 0 {
        detail.push_str(&format!(
            r#","stream_input_bytes":{}"#,
            u.stream_input_bytes
        ));
    }
    if u.channel_reads + u.channel_writes + u.verification_calls != 0 {
        detail.push_str(&format!(
            r#","channel_reads":{},"channel_writes":{},"channel_bytes":{},"verification_calls":{},"verification_bytes":{}"#,
            u.channel_reads, u.channel_writes, u.channel_bytes, u.verification_calls, u.verification_bytes
        ));
    }
    if u.dict_lookups != 0 {
        detail.push_str(&format!(
            r#","dict_lookups":{},"dict_steps":{}"#,
            u.dict_lookups, u.dict_steps
        ));
    }
    if let Some(f) = u.step_failure {
        detail.push_str(&format!(
            r#","step_failure":{{"scope":{},"operation":{},"line":{},"input_line":{},"requested_steps":{},"remaining_steps":{}}}"#,
            quoted(f.scope), quoted(f.operation), f.line,
            f.input_line.map_or_else(||"null".into(),|n|n.to_string()),
            f.requested_steps,f.remaining_steps
        ));
    }
    let profile = profile
        .map(|p| {
            format!(
                r#","profile":{{"schema":"qwain.profile.v1","main":{},"rows":{}}}"#,
                scope_json(&p.main),
                scope_json(&p.rows)
            )
        })
        .unwrap_or_default();
    format!(
        concat!(
            r#"{{"schema":"qwain.budget.v1","main_bytes":{},"row_bytes":{},"rows":{},"steps":{},"#,
            r#""shared_read_bytes":{},"list_bindings":{},"detach_bytes":{},"shared_return_bytes":{}{}{}}}"#
        ),
        u.main_bytes,
        u.row_bytes,
        u.rows,
        u.steps,
        u.shared_read_bytes,
        u.list_bindings,
        u.detach_bytes,
        u.shared_return_bytes,
        detail,
        profile
    )
}

fn scope_json(scope: &MemoryScope) -> String {
    let lines = scope
        .lines
        .iter()
        .map(|l| {
            let operations = l
                .operations()
                .map(|(op, bytes)| format!(r#""{op}":{bytes}"#))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                r#"{{"module":{},"line":{},"bytes":{},"charges":{},"operations":{{{}}}}}"#,
                l.module, l.line, l.bytes, l.charges, operations
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"lines":[{lines}],"other_lines":{},"other_bytes":{}}}"#,
        scope.other_lines, scope.other_bytes
    )
}

pub(super) fn show(u: Usage, profile: &MemoryProfile, modules: &[&str]) {
    let mut out = String::from("Memory budget spent by source line (cumulative bytes)\n");
    table(&mut out, "main", u.main_bytes, &profile.main, modules);
    if u.rows != 0 {
        let noun = if u.rows == 1 { "row" } else { "rows" };
        let name = format!("{} input {noun}", u.rows);
        table(&mut out, &name, u.row_bytes, &profile.rows, modules);
    }
    eprint!("{out}");
}

fn table(out: &mut String, name: &str, total: u64, scope: &MemoryScope, modules: &[&str]) {
    const VISIBLE: usize = 8;
    writeln!(out, "{name}  {total} bytes").unwrap();
    if total == 0 {
        return;
    }
    out.push_str("       bytes   share      charges  top operation  source\n");
    let share = |bytes| {
        let fraction = 100.0 * bytes as f64 / total as f64;
        if fraction < 0.1 {
            "<0.1%".into()
        } else {
            format!("{fraction:.1}%")
        }
    };
    let mut rest = total;
    for l in scope.lines.iter().take(VISIBLE) {
        let operation = l.operations().max_by_key(|&(_, bytes)| bytes).unwrap().0;
        let location = match modules[l.module] {
            "" => format!("line {}", l.line),
            module => format!("{module}:{}", l.line),
        };
        writeln!(
            out,
            "{:>12}  {:>6}  {:>11}  {operation:<13}  {location}",
            l.bytes,
            share(l.bytes),
            l.charges
        )
        .unwrap();
        rest -= l.bytes;
    }
    if rest != 0 {
        let count = scope.other_lines + scope.lines.len().saturating_sub(VISIBLE);
        writeln!(
            out,
            "{rest:>12}  {:>6}  remaining lines ({count})",
            share(rest)
        )
        .unwrap();
    }
}
