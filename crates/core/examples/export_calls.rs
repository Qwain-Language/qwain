//! Write one row per local function, including functions unreachable from main.
//! Graph traversal and reporting live in examples/impact/*.qw.
use qwain_core::{
    script::{Script, MAX_MODULE_FILES},
    MAX_SOURCE,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

fn rows(root: &Script) -> Result<String, String> {
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    let mut functions = BTreeMap::new();
    while let Some(program) = pending.pop() {
        let module = program.module_name();
        if !seen.insert(module) {
            continue;
        }
        pending.extend(program.imported_modules());
        for symbol in program.local_function_names() {
            let label = if module == root.module_name() {
                symbol.to_owned()
            } else {
                format!("{module}.{symbol}")
            };
            functions.insert((module, symbol), (label, program));
        }
    }

    let mut labels = BTreeSet::new();
    let mut output = String::new();
    for (&(_, name), (label, program)) in &functions {
        if !labels.insert(label) {
            return Err(format!("ambiguous label: {label}"));
        }
        let plan = if name == "main" {
            program.typed_entry()
        } else {
            program.typed(name)
        }
        .map_err(|why| format!("{label}: {why}"))?;
        output.push_str(label);
        for called in plan.callees() {
            // Built-in and standard definitions have no local source row.
            if let Some((target, _)) = functions.get(&(called.module_name(), called.name())) {
                output.push('|');
                output.push_str(target);
            }
        }
        output.push('\n');
    }
    Ok(output)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [input, output, modules @ ..] = args.as_slice() else {
        return Err("usage: export_calls SOURCE NEW_FILE [MODULE ...]".into());
    };
    if modules.len() >= MAX_MODULE_FILES {
        return Err("limit.modules".into());
    }
    let entry = Path::new(input).canonicalize()?;
    let root = entry.parent().ok_or("missing source path")?;
    let mut files = vec![];
    for path in std::iter::once(input).chain(modules) {
        let path = Path::new(path).canonicalize()?;
        if !path.is_file() {
            return Err("expected a source file".into());
        }
        let name = path.strip_prefix(root)?.to_str().ok_or("invalid path")?;
        let mut source = String::new();
        File::open(&path)?
            .take(MAX_SOURCE as u64 + 1)
            .read_to_string(&mut source)?;
        files.push((name.replace(std::path::MAIN_SEPARATOR, "/"), source));
    }
    let sources: Vec<_> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let program = if modules.is_empty() {
        Script::parse(sources[0].1)?
    } else {
        Script::parse_project(sources[0].0, &sources)?
    };
    let graph = rows(&program)?;
    File::create_new(output)?.write_all(graph.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_come_from_the_ir_including_each_and_unreachable_functions() {
        let source = r#"import std.text.join
fn note() -> str:
	return "unused()"
fn label(x: int) -> str:
	return "{x}"
fn tags(xs: List[int]) -> str:
	let tags = each label in xs
	return join(tags, note()) + note()
fn unused() -> int:
	return 42"#;
        assert_eq!(
            rows(&Script::parse(source).unwrap()).unwrap(),
            "label\nnote\ntags|label|note\nunused\n"
        );
    }

    #[test]
    fn a_failed_plan_never_appears_as_an_unused_leaf() {
        let source = "fn ok() -> int:\n\treturn 1\nfn looped() -> int:\n\treturn looped()";
        assert_eq!(
            rows(&Script::parse(source).unwrap()).unwrap(),
            "looped|looped\nok\n"
        );
        let scalar = format!("{source} + false");
        assert_eq!(
            Script::parse(&scalar).err().unwrap(),
            "4 type.arithmetic int + bool"
        );
        let invalid = source.replace(
            "return looped()",
            "let invalid = 1 == Some(1)\n\treturn looped()",
        );
        assert!(rows(&Script::parse(&invalid).unwrap())
            .unwrap_err()
            .contains("typed.expected Int got Option(Int)"));
    }

    #[test]
    fn a_private_helper_belongs_to_the_defining_module() {
        let files = [
            ("app.qw", "import lib.price\nfn cost() -> int:\n\treturn price()\nfn fee() -> int:\n\treturn 4"),
            ("lib.qw", "pub fn price() -> int:\n\treturn fee()\nfn fee() -> int:\n\treturn 2"),
        ];
        let program = Script::parse_project("app.qw", &files).unwrap();
        assert_eq!(
            rows(&program).unwrap(),
            "cost|lib.price\nfee\nlib.fee\nlib.price|lib.fee\n"
        );
    }

    #[test]
    fn analyzer_traces_its_own_cross_module_calls() {
        let files = [
            ("main.qw", include_str!("../../../examples/impact/main.qw")),
            (
                "graph.qw",
                include_str!("../../../examples/impact/graph.qw"),
            ),
        ];
        let program = Script::parse_project("main.qw", &files).unwrap();
        let graph = rows(&program).unwrap();
        let args = ["self.txt".into(), "graph.routes".into(), "inspect".into()];
        let reader = |path: &str| {
            assert_eq!(path, "self.txt");
            Ok(graph.clone())
        };
        let expected = concat!(
            "graph.routes calls: -\n",
            "Review: inspect -> graph.routes\n",
            "Review: main -> inspect -> graph.routes\n",
            "Unreachable from inspect: main, names, render\n",
        );
        assert_eq!(program.run(&args, reader).unwrap(), expected);
        assert_eq!(program.run_typed(&args, reader).unwrap(), expected);
        let cases = program.test_typed_all().unwrap();
        assert!(!cases.is_empty() && cases.iter().all(|case| case.passed()));
    }
}
