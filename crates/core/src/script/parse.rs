//! Physical lines become indentation-sensitive statements after joining open
//! brackets. Keep the first physical line for each diagnostic.
use super::*;
use block::split;

pub(super) fn lines(source: &str) -> Result<Vec<Line>> {
    lines_with(source, |_, _, _| {})
}

/// Expose the exact physical code slices behind each logical statement.
/// Editors must ignore the same comments and continuations as the parser.
pub(super) fn lines_with<'s>(
    source: &'s str,
    mut piece: impl FnMut(usize, usize, &'s str),
) -> Result<Vec<Line>> {
    let mut out = vec![];
    let mut stack = Vec::new();
    let mut current = Line {
        no: 0,
        depth: 0,
        text: String::new(),
    };
    let mut tabs = None;
    for (index, raw) in source.lines().enumerate() {
        let no = index + 1;
        let mut quote = None;
        let mut escape = false;
        let mut end = raw.len();
        let start = stack.is_empty();
        for (i, c) in raw.char_indices() {
            if let Some(q) = quote {
                if escape {
                    escape = false;
                } else if c == '\\' {
                    escape = true;
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '#' => {
                    end = i;
                    break;
                }
                '"' | '\'' => quote = Some(c),
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                ')' | ']' | '}' if stack.pop() != Some(c) => {
                    return Err(format!("{no} syntax.bracket"))
                }
                _ => {}
            }
            if stack.len() > 48 {
                return Err(format!("{no} limit.nesting"));
            }
        }
        if quote.is_some() {
            return Err(format!("{no} syntax.string"));
        }
        let raw = raw[..end].trim_end();
        if raw.is_empty() {
            continue;
        }
        let text = raw.trim_start_matches([' ', '\t']);
        if start {
            let prefix = &raw[..raw.len() - text.len()];
            let tab = prefix.starts_with('\t');
            let unit = if tab { "\t" } else { "    " };
            let depth = prefix.len() / unit.len();
            if depth > 32
                || prefix != unit.repeat(depth)
                || (!prefix.is_empty() && *tabs.get_or_insert(tab) != tab)
            {
                return Err(format!("{no} syntax.indent"));
            }
            current = Line {
                no,
                depth,
                text: text.to_owned(),
            };
        } else {
            current.text.push(' ');
            current.text.push_str(text);
        }
        piece(current.no, no, text);
        if stack.is_empty() {
            out.push(Line {
                no: current.no,
                depth: current.depth,
                text: std::mem::take(&mut current.text),
            });
        }
    }
    if !stack.is_empty() {
        return Err(format!("{} syntax.bracket", current.no));
    }
    Ok(out)
}

fn name(s: &str) -> Result<String> {
    if crate::syntax::is_name(s) {
        Ok(s.to_owned())
    } else {
        Err(format!("syntax.name {s}"))
    }
}

fn params<'a>(parts: impl Iterator<Item = &'a str>, line: usize) -> Result<Vec<Param>> {
    let mut params: Vec<Param> = vec![];
    for part in parts {
        let (key, rest) = part.split_once(':').ok_or("syntax.parameter")?;
        let key = name(key.trim())?;
        if params.iter().any(|p| p.name == key) {
            return Err(format!("name.duplicate_parameter {key}"));
        }
        let (ty, default) = if let Some((ty, value)) = block::assignment(rest) {
            (ty, Some(expr(value, line)?))
        } else {
            (rest, None)
        };
        if ty.trim().is_empty() {
            return Err("syntax.type".into());
        }
        params.push(Param {
            name: key,
            ty: ty.trim().into(),
            default,
        });
    }
    Ok(params)
}

fn tuple_items(s: &str) -> Result<Vec<&str>> {
    let inner = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .ok_or("syntax.tuple")?;
    let mut parts = split(inner, ",");
    if parts.last() == Some(&"") {
        parts.pop();
    }
    Ok(parts)
}

fn take_nested<'a>(rows: &mut &'a [Line]) -> &'a [Line] {
    let n = 1 + rows[1..]
        .iter()
        .take_while(|r| r.depth > rows[0].depth)
        .count();
    let (here, next) = rows.split_at(n);
    *rows = next;
    here
}

fn examples(mut rows: &[Line], receiver: Option<&Expr>) -> Result<Vec<Example>> {
    let mut out = vec![];
    while !rows.is_empty() {
        let group = take_nested(&mut rows);
        let head = &group[0];
        let line = head.no;
        if head.depth != 2 + usize::from(receiver.is_some()) {
            return Err(format!("{line} syntax.example_indent"));
        }
        if let Some(text) = head.text.strip_suffix(':') {
            if receiver.is_some() || group.len() == 1 {
                return Err(format!("{line} syntax.receiver"));
            }
            let initial = expr(text.trim(), line)?;
            out.extend(examples(&group[1..], Some(&initial))?);
        } else {
            let parts = split(&head.text, "=>");
            let [input, expected] = parts.as_slice() else {
                return Err(format!("{line} syntax.example"));
            };
            let changes = if group.len() > 1 {
                if receiver.is_none() {
                    return Err(format!("{line} example.no_receiver"));
                }
                block::fields(&group[1..])?
            } else {
                vec![]
            };
            out.push(Example {
                line,
                receiver: receiver.cloned(),
                args: expr(input, line)?,
                expected: expr(expected, line)?,
                changes,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Program,
    Signatures,
}

fn function(
    header: &str,
    line: usize,
    body: &[Line],
    standard: Option<&'static str>,
    mode: Mode,
) -> Result<Function> {
    let (sig, aggregate) = if let Some(sig) = header.strip_prefix("agg ") {
        (sig, true)
    } else {
        (
            header.strip_prefix("fn ").ok_or("syntax.declaration")?,
            false,
        )
    };
    let sig = sig.strip_suffix(':').ok_or("syntax.colon")?;
    let (left, result) = block::cut(sig, "->").ok_or("syntax.result_type")?;
    let pos = left.find('(').ok_or("syntax.parameters")?;
    let fname = left[..pos].trim();
    let (fname, generic, constraint) = if let Some((base, param)) = fname.split_once('[') {
        let param = param.strip_suffix(']').ok_or("syntax.generic")?;
        let bound = match param {
            "T" if aggregate => None,
            _ => Some(name(param.strip_prefix("T @").ok_or("syntax.generic")?)?),
        };
        (base, true, bound)
    } else {
        (fname, false, None)
    };
    let (owner, simple) = fname
        .split_once('.')
        .map_or((None, fname), |(o, n)| (Some(o), n));
    if let Some(o) = owner {
        name(o)?;
    }
    name(simple.strip_suffix('!').unwrap_or(simple))?;
    let params = params(tuple_items(left[pos..].trim())?.into_iter(), line)?;
    if generic
        && (owner.is_some()
            || fname.ends_with('!')
            || params.is_empty()
            || params.iter().any(|p| p.ty != "T" || p.default.is_some()))
    {
        return Err("syntax.generic".into());
    }
    let (ret, effects) = if let Some((ret, uses)) = result.split_once(" uses ") {
        let actions = uses
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or("syntax.uses")?;
        let mut effects = vec![];
        for effect in split(actions, ",") {
            if !matches!(
                effect,
                "files.read"
                    | "files.create"
                    | "files.save"
                    | "console.write"
                    | "crypto.verify"
                    | "channel.read"
                    | "channel.write"
            ) {
                return Err(format!("effect.unknown {effect}"));
            }
            effects.push(effect.into());
        }
        (ret, effects)
    } else {
        (result, vec![])
    };
    let (ret, contracts, contract_text) = if let Some((ret, condition)) = ret.split_once(" where ")
    {
        let condition = condition.trim();
        // In (a or b) and (c or d), the first and last brackets do not
        // enclose a list. Find the matching close, ignoring quoted text.
        let enclosed = condition
            .strip_prefix('(')
            .and_then(|inner| block::cut(inner, ")"))
            .is_some_and(|(_, tail)| tail.is_empty());
        let checks = if enclosed {
            tuple_items(condition)?
        } else {
            vec![condition]
        };
        if checks.is_empty() {
            return Err("syntax.where".into());
        }
        (
            ret,
            checks
                .into_iter()
                .map(|s| expr(s, line))
                .collect::<Result<Vec<_>>>()?,
            Some(condition.to_owned()),
        )
    } else {
        (ret, vec![], None)
    };
    let (ret, empty_none) = match ret.trim().strip_suffix(" else None") {
        Some(ty) if aggregate => (format!("Option[{}]", ty.trim()), true),
        Some(_) => return Err("agg.outside".into()),
        None => (ret.trim().to_owned(), false),
    };
    let mut f = Function {
        line,
        name: fname.into(),
        generic_item: generic,
        constraint,
        empty_none,
        params,
        result: ret,
        effects,
        contracts,
        contract_text,
        example_where: None,
        examples: vec![],
        body: vec![],
        aggregate,
        standard,
        exported: false,
    };
    if mode == Mode::Program {
        function_body(&mut f, body)?;
    }
    Ok(f)
}

fn function_body(f: &mut Function, mut body: &[Line]) -> Result<()> {
    if body.first().is_none_or(|r| r.depth != 1) {
        return Err("syntax.body".into());
    }
    let header = &body[0];
    if let Some(text) = header.text.strip_prefix("examples where ") {
        let condition = text.strip_suffix(':').ok_or("syntax.colon")?;
        f.example_where = Some(Box::new(LocatedExpr {
            line: header.no,
            expr: expr(condition, header.no)?,
        }));
    }
    if header.text == "examples:" || f.example_where.is_some() {
        let example_lines = take_nested(&mut body);
        f.examples = examples(&example_lines[1..], None)?;
        if f.examples.is_empty() {
            return Err("example.empty".into());
        }
    }
    if body.first().is_none_or(|r| r.depth != 1) {
        return Err("syntax.body".into());
    }
    f.body = block::block(body)?;
    Ok(())
}

// Calls and field defaults use the unqualified constructor name. Option and
// Result have dedicated syntax, so their tags are absent from Script::variants.
fn variant_owner<'a>(script: &'a Script, tag: &str) -> Option<&'a str> {
    match tag {
        "Some" | "None" => Some("Option"),
        "Ok" | "Err" => Some("Result"),
        _ => script.variants.get(tag).map(|(owner, _)| owner.as_str()),
    }
}

fn duplicate_constructor(name: &str, owner: &str) -> String {
    format!("name.duplicate_constructor {name} (record {name}, variant {owner}.{name})")
}

fn type_declared(script: &Script, name: &str) -> bool {
    script.records.contains_key(name)
        || script.aliases.contains_key(name)
        || script.variants.values().any(|(owner, _)| owner == name)
}

// Check both declaration orders after linking imports. A call to a constructor
// would otherwise hide the function, even when the host invokes main by name.
fn check_function_names(script: &Script) -> Result<()> {
    // Both interpreters resolve aliases before substituting the aggregate
    // item. A type named T must not capture the parameter of agg name[T].
    let concrete_t = type_declared(script, "T");
    for f in script.functions.values() {
        let name = &f.name;
        if concrete_t && f.generic_item {
            let location = if script.is_local(f) {
                format!("{} ", f.line)
            } else {
                String::new()
            };
            return Err(format!(
                "{location}name.duplicate_type T (aggregate {name}[T])"
            ));
        }
        let constructor = if script.records.contains_key(name) {
            format!("record {name}")
        } else if let Some(owner) = variant_owner(script, name) {
            format!("variant {owner}.{name}")
        } else {
            continue;
        };
        // A standard function carries a line in the library, not the import.
        if !script.is_local(f) {
            return Err(format!("import.conflict {name}"));
        }
        let kind = if f.aggregate { "aggregate" } else { "function" };
        return Err(format!(
            "{} name.duplicate_constructor {name} ({constructor}, {kind} {name})",
            f.line
        ));
    }
    Ok(())
}

// Imported constructors can fill in a literal in the caller's scope. An
// expression that resolves a name must stay in the module that declared it.
fn portable_default(value: &Expr) -> bool {
    match value.ungrouped() {
        Expr::Bool(_) | Expr::Int(_) => true,
        Expr::Unary(op, inner) if op == "-" => matches!(inner.ungrouped(), Expr::Int(_)),
        Expr::Str(text) => !text.contains(['{', '}']),
        _ => false,
    }
}

fn declare(
    script: &mut Script,
    header: &str,
    line: usize,
    body: &[Line],
    library: bool,
    public: bool,
) -> Result<()> {
    let (ty, alias) = if let Some((n, rhs)) = header.split_once('=') {
        (name(n.trim())?, Some(rhs.trim()))
    } else {
        (name(header.strip_suffix(':').ok_or("syntax.type")?)?, None)
    };
    if script.imports.contains_key(&ty) || script.field_contracts.contains_key(&ty) {
        return Err(format!("import.conflict {ty}"));
    }
    if ty == "Bytes" || type_declared(script, &ty) {
        return Err(format!("name.duplicate_type {ty}"));
    }
    if let Some(alias) = alias {
        if library {
            return Err("module.unsupported_type".into());
        }
        if !body.is_empty() || alias.is_empty() {
            return Err("syntax.alias".into());
        }
        script.aliases.insert(ty, alias.into());
    } else {
        if body.is_empty() || body.iter().any(|r| r.depth != 1) {
            return Err("syntax.type_body".into());
        }
        if split(&body[0].text, ":").len() == 2 {
            let members = params(body.iter().map(|r| r.text.as_str()), line)?;
            // Library records already have a stricter module.conflict check.
            if !library {
                if let Some(owner) = variant_owner(script, &ty) {
                    return Err(duplicate_constructor(&ty, owner));
                }
            }
            if public && library {
                if let Some(field) = members.iter().find(|field| {
                    field
                        .default
                        .as_ref()
                        .is_some_and(|expr| !portable_default(expr))
                }) {
                    return Err(format!("module.record_default {ty}.{} (use a bool, integer or plain string literal, or pass the field explicitly without a default)",field.name));
                }
                script.exported_records.insert(ty.clone());
            }
            script.records.insert(ty, members);
        } else {
            if library {
                return Err("module.unsupported_type".into());
            }
            for row in body {
                let (tag, fields) = if let Some(i) = row.text.find('(') {
                    (
                        name(row.text[..i].trim())?,
                        params(tuple_items(&row.text[i..])?.into_iter(), row.no)?,
                    )
                } else {
                    (name(&row.text)?, vec![])
                };
                if script.imports.contains_key(&tag) {
                    return Err(format!("{} import.conflict {tag}", row.no));
                }
                if script.records.contains_key(&tag) {
                    return Err(format!("{} {}", row.no, duplicate_constructor(&tag, &ty)));
                }
                if let Some(owner) = variant_owner(script, &tag) {
                    return Err(format!(
                        "{} name.duplicate_variant {tag} ({owner}.{tag}, {ty}.{tag})",
                        row.no
                    ));
                }
                script.variants.insert(tag, (ty.clone(), fields));
            }
        }
    }
    Ok(())
}

pub(super) fn module(
    source: &str,
    module: &str,
    project: &mut modules::Project<'_>,
) -> Result<Script> {
    module_with_conflict(source, module, project, &mut None)
}

pub(super) fn module_with_conflict(
    source: &str,
    module: &str,
    project: &mut modules::Project<'_>,
    conflict: &mut Option<ExampleConflict>,
) -> Result<Script> {
    let script = declarations(source, module, project, Mode::Program)?;
    properties::check(&script, conflict)?;
    Ok(script)
}

// A draft may have no implementations yet. Never return an executable
// Script from the signature-only path.
pub(super) fn compare(source: &str, from: &str, to: &str) -> Result<ContractComparison> {
    let script = declarations(
        source,
        "",
        &mut modules::Project::default(),
        Mode::Signatures,
    )?;
    contracts::report(&script, from, to)
}

fn declarations(
    source: &str,
    module: &str,
    project: &mut modules::Project<'_>,
    mode: Mode,
) -> Result<Script> {
    let mut script = Script {
        source: source.to_owned(),
        module: module.to_owned(),
        ..Script::default()
    };
    let library = project.library();
    for (ty, tag) in [
        ("ConvertError", "InvalidInteger"),
        ("ConvertError", "TooLong"),
        ("ConvertError", "OutOfRange"),
        ("TextError", "EmptySeparator"),
    ] {
        script
            .variants
            .insert(tag.to_string(), (ty.to_string(), vec![]));
    }
    let input = lines(source)?;
    let mut rows = input.as_slice();
    let mut pending_rules = Vec::new();
    while !rows.is_empty() {
        let group = take_nested(&mut rows);
        let row = &group[0];
        if row.depth != 0 {
            return Err(format!("{} syntax.indent", row.no));
        }
        let header = row.text.strip_prefix("pub ").unwrap_or(&row.text);
        if let Some(header_text) = header.strip_prefix("rules ") {
            if library || header != row.text {
                return Err(format!("{} module.unsupported_rules", row.no));
            }
            let Some((key, target)) = header_text
                .strip_suffix(':')
                .and_then(|s| s.split_once(" for "))
            else {
                return Err(format!("{} syntax.rules", row.no));
            };
            let (key, target) = (name(key.trim())?, name(target.trim())?);
            let body = &group[1..];
            if body.is_empty() || body.iter().any(|r| r.depth != 1) {
                return Err(format!("{} syntax.rules", row.no));
            }
            if body.len() > 64 {
                return Err(format!("{} limit.rules", row.no));
            }
            if script
                .rules
                .insert(key.clone(), contracts::Rule::declare(target))
                .is_some()
            {
                return Err(format!("{} name.duplicate_rules {key}", row.no));
            }
            pending_rules.push((key, row.no, body));
            continue;
        }
        if let Some(c) = header.strip_prefix("contract ") {
            if library || header != row.text {
                return Err(format!("{} module.unsupported_contract", row.no));
            }
            let key = name(c.strip_suffix(':').ok_or("syntax.contract")?)?;
            let body = &group[1..];
            if body.is_empty() || body.iter().any(|r| r.depth != 1) {
                return Err(format!("{} syntax.contract", row.no));
            }
            let fields = params(body.iter().map(|r| r.text.as_str()), row.no)?;
            if fields.iter().any(|p| p.default.is_some()) {
                return Err(format!("{} contract.field_default", row.no));
            }
            if key == "Bytes"
                || script.records.contains_key(&key)
                || script.aliases.contains_key(&key)
                || script.variants.values().any(|(ty, _)| ty == &key)
                || script.field_contracts.insert(key.clone(), fields).is_some()
            {
                return Err(format!("{} name.duplicate_type {key}", row.no));
            }
            continue;
        }
        if let Some(t) = header.strip_prefix("type ") {
            let plain;
            let t = if let Some((ty, contracts)) = t.split_once(" @") {
                if library {
                    return Err(format!("{} module.unsupported_contract", row.no));
                }
                let keys = contracts
                    .strip_suffix(':')
                    .ok_or("syntax.type")?
                    .split(" @")
                    .map(name)
                    .collect::<Result<Vec<_>>>()?;
                script.implements.insert(name(ty)?, keys);
                plain = format!("{ty}:");
                &plain
            } else {
                t
            };
            declare(
                &mut script,
                t,
                row.no,
                &group[1..],
                library,
                header != row.text,
            )
            .map_err(|e| {
                if e.starts_with(|c: char| c.is_ascii_digit()) {
                    e
                } else {
                    format!("{} {e}", row.no)
                }
            })?;
            continue;
        }
        let f = if let Some(path) = header.strip_prefix("import ") {
            if group.len() != 1 || header != row.text {
                return Err(format!("{} syntax.import", row.no));
            }
            if path.starts_with("std.") {
                Arc::new(standard(path, row.no)?)
            } else {
                let Some(f) = project
                    .import(&mut script, path)
                    .map_err(|e| format!("{} {e}", row.no))?
                else {
                    continue;
                };
                f
            }
        } else {
            let mut f = function(header, row.no, &group[1..], None, mode)
                .map_err(|e| format!("{} {e}", row.no))?;
            if library
                && (f.name.contains('.')
                    || f.name.ends_with('!')
                    || matches!(
                        f.name.as_str(),
                        "main" | "split" | "Some" | "None" | "Ok" | "Err"
                    ))
            {
                return Err(format!("{} module.unsupported_function {}", row.no, f.name));
            }
            f.exported = header != row.text;
            Arc::new(f)
        };
        let key = f.name.clone();
        if script.functions.insert(key.clone(), f).is_some() {
            return Err(format!("{} name.duplicate_function {key}", row.no));
        }
    }
    if script.functions.is_empty() && script.records.is_empty() {
        return Err("syntax.empty".into());
    }
    script.validate_imports()?;
    script.validate_types()?;
    for (key, line, body) in pending_rules {
        let mut rule = script.rules.remove(&key).unwrap();
        if type_declared(&script, &key)
            || script.variants.contains_key(&key)
            || script.functions.contains_key(&key)
            || script.field_contracts.contains_key(&key)
            || matches!(
                key.as_str(),
                "Ok" | "Err"
                    | "Some"
                    | "None"
                    | "split"
                    | "Bytes"
                    | "Unit"
                    | "int"
                    | "str"
                    | "bool"
                    | "T"
                    | "IoError"
                    | "true"
                    | "false"
            )
        {
            return Err(format!("{line} name.duplicate_rules {key}"));
        }
        if !script.records.contains_key(&rule.target) {
            return Err(format!("{line} rule.record {}", rule.target));
        }
        rule.compile(&script, &key, body)?;
        script.rules.insert(key, rule);
    }
    if library {
        script.validate_exports()?;
    }
    check_function_names(&script)?;
    check::check(&mut script, mode)?;
    Ok(script)
}

// Compile the actual standard definitions. No per-program native substitutes.
fn standard(path: &str, line: usize) -> Result<Function> {
    const STATS: (&str, &str) = ("std.stats", include_str!("../../../../std/stats.qw"));
    const TEXT: (&str, &str) = ("std.text", include_str!("../../../../std/text.qw"));
    let ((module, source), signature) = match path {
        "std.stats.count" => (STATS, "pub agg count["),
        "std.stats.minimum" => (STATS, "pub agg minimum("),
        "std.stats.maximum" => (STATS, "pub agg maximum("),
        "std.stats.sum" => (STATS, "pub agg sum("),
        "std.stats.product" => (STATS, "pub agg product("),
        "std.stats.any" => (STATS, "pub agg any("),
        "std.stats.all" => (STATS, "pub agg all("),
        "std.text.join" => (TEXT, "pub fn join("),
        _ => return Err(format!("{line} import.unknown {path}")),
    };
    let imported = lines(source)?;
    let pos = imported
        .iter()
        .position(|l| l.depth == 0 && l.text.starts_with(signature))
        .ok_or("import.missing")?;
    let group = take_nested(&mut &imported[pos..]);
    function(
        &group[0].text[4..],
        group[0].no,
        &group[1..],
        Some(module),
        Mode::Program,
    )
}
