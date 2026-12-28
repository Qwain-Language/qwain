//! Physical positions within a module. Imports bind at the final name of
//! the import statement. A local name is linked only if it resolves to
//! one typed slot and an identifiable declaration in this function.
use super::super::Script;
use super::records::{arguments, tokens, SourceTokens, Token};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub struct Reference {
    pub offset: usize,
    /// Rewriting a shorthand must preserve the label on the left.
    pub form: &'static str,
}

pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub definition: usize,
    pub owner: usize,
    pub rename: bool,
    pub references: Vec<Reference>,
}

fn symbol(t: Token, owner: usize, kind: &'static str, rename: bool) -> Symbol {
    Symbol {
        name: t.text.into(),
        kind,
        definition: t.offset,
        owner,
        rename,
        references: vec![],
    }
}

fn interpolations(t: Token, mut visit: impl FnMut(&str, usize)) {
    let mut body = t.text;
    while let Some((_, rest)) = body.split_once('{') {
        if let Some(after) = rest.strip_prefix('{') {
            body = after;
            continue;
        }
        let Some((inside, after)) = rest.split_once('}') else {
            break;
        };
        let name = inside.split('.').next().unwrap_or("").trim();
        if !name.is_empty() {
            visit(
                name,
                t.offset + (name.as_ptr() as usize - t.text.as_ptr() as usize),
            );
        }
        body = after;
    }
}

// A reducer names a function even when a local has the same spelling.
// Reuse the balanced argument splitter for multiline calls and nested seeds.
fn reducers(ts: &[Token]) -> BTreeSet<usize> {
    let mut offsets = BTreeSet::new();
    for (i, head) in ts.windows(6).enumerate() {
        if head[..4]
            .iter()
            .map(|t| t.text)
            .eq(["runtime", ".", "files", "."])
            && matches!(head[4].text, "fold_lines" | "fold_bytes")
            && head[5].text == "("
        {
            if let Some(args) = arguments(&ts[i + head.len()..]) {
                if let [_, _, [step]] = args.as_slice() {
                    offsets.insert(step.offset);
                }
            }
        }
    }
    offsets
}

// Restrict declarations to the pattern. The source of a zip, the key
// of an edit and the right side of a binding all refer to existing names.
fn binding_tokens(ts: &[Token]) -> Range<usize> {
    match ts.first().map(|t| t.text) {
        Some("let" | "var") => {
            1..ts
                .iter()
                .position(|t| matches!(t.text, ":" | "="))
                .unwrap_or(1)
        }
        Some("for") => 1..ts.iter().position(|t| t.text == "in").unwrap_or(1),
        Some("edit") if ts.len() >= 4 && ts[ts.len() - 3].text == "as" => {
            ts.len() - 2..ts.len() - 1
        }
        _ => 0..0,
    }
}

impl Script {
    pub fn editor_symbols(&self, slots: &BTreeMap<usize, Vec<String>>) -> Vec<Symbol> {
        let Ok(SourceTokens { lines, groups }) = tokens(&self.source) else {
            return vec![];
        };
        let headers: BTreeMap<_, _> = self.local_functions().map(|f| (f.line, f)).collect();
        let mut symbols = Vec::<Symbol>::new();
        let mut globals = BTreeMap::new();
        let mut locals = BTreeMap::new();
        let mut owner = 0;
        let mut unique = BTreeSet::new();
        let mut declarations = BTreeSet::new();

        for row in &lines {
            let ts = &groups[&row.no];
            if row.depth == 0 {
                owner = row.no;
                unique.clear();
                let mut duplicates = BTreeSet::new();
                for name in slots.get(&owner).into_iter().flatten() {
                    if !unique.insert(name.as_str()) {
                        duplicates.insert(name.as_str());
                    }
                }
                unique.retain(|n| {
                    !duplicates.contains(n)
                        && !matches!(*n, "_" | "self" | "before" | "after" | "result" | "runtime")
                });
                if ts.first().is_some_and(|t| t.text == "import") {
                    if let Some(&t) = ts.last().filter(|t| self.imports.contains_key(t.text)) {
                        let kind = if self.records.contains_key(t.text) {
                            "type"
                        } else {
                            "function"
                        };
                        globals.insert(t.text, symbols.len());
                        declarations.insert(t.offset);
                        symbols.push(symbol(t, owner, kind, false));
                    }
                    continue;
                }
                let first = usize::from(ts.first().is_some_and(|t| t.text == "pub"));
                let (Some(k), Some(name)) = (ts.get(first), ts.get(first + 1)) else {
                    continue;
                };
                let kind = match k.text {
                    "fn" | "agg" if headers.get(&owner).is_some_and(|f| f.name == name.text) => {
                        "function"
                    }
                    "type" => "type",
                    _ => continue,
                };
                globals.insert(name.text, symbols.len());
                declarations.insert(name.offset);
                symbols.push(symbol(
                    *name,
                    owner,
                    kind,
                    kind == "function" && first == 0 && name.text != "main",
                ));
            }
            let Some(f) = headers.get(&owner) else {
                continue;
            };
            let bindings = binding_tokens(ts);
            for (i, &t) in ts.iter().enumerate() {
                if !unique.contains(t.text) {
                    continue;
                }
                let param = row.no == owner
                    && ts.get(i + 1).is_some_and(|t| t.text == ":")
                    && f.params.iter().any(|p| p.name == t.text);
                let local = bindings.contains(&i);
                if !(param || local) || locals.contains_key(&(owner, t.text)) {
                    continue;
                }
                declarations.insert(t.offset);
                locals.insert((owner, t.text), symbols.len());
                symbols.push(symbol(
                    t,
                    owner,
                    if param { "parameter" } else { "local" },
                    !param || (!f.exported && !f.name.contains('.')),
                ));
            }
        }

        // A schema name can be shadowed in one branch and become visible
        // again in its sibling. Keep only the bindings on this lexical path.
        let mut scopes = Vec::<BTreeSet<&str>>::new();
        for row in &lines {
            if row.depth == 0 {
                owner = row.no;
                scopes.clear();
            }
            scopes.resize_with(row.depth + 1, BTreeSet::new);
            let ts = &groups[&row.no];
            let at = |i| ts.get(i).map_or("", |t: &Token| t.text);
            let reducers = reducers(ts);
            let properties = headers
                .get(&owner)
                .and_then(|f| f.example_where.as_ref())
                .is_some_and(|header| header.line == row.no);
            for (i, &t) in ts.iter().enumerate() {
                if declarations.contains(&t.offset) {
                    continue;
                }
                if t.text.starts_with(['"', '\'']) {
                    interpolations(t, |name, offset| {
                        if let Some(&j) = locals.get(&(owner, name)) {
                            symbols[j].references.push(Reference {
                                offset,
                                form: "name",
                            });
                        }
                    });
                    continue;
                }
                let prev = at(i.wrapping_sub(1));
                let prev2 = at(i.wrapping_sub(2));
                let next = at(i + 1);
                let short = matches!(prev, "+" | ".")
                    && matches!(prev2, "" | "," | "(")
                    && matches!(next, "" | "," | ")");
                if prev == "." && !short {
                    continue;
                }
                // A schema reference can follow return, an argument
                // separator or a nested expression. A new binding is
                // still out of scope in its own initializer.
                if next == "." && at(i + 2) == "from_json" && at(i + 3) == "(" {
                    let bound = scopes.iter().any(|scope| scope.contains(t.text));
                    if !bound {
                        if let Some(&j) = globals.get(t.text) {
                            if symbols[j].kind == "type" {
                                symbols[j].references.push(Reference {
                                    offset: t.offset,
                                    form: "name",
                                });
                                continue;
                            }
                        }
                    }
                }
                // Property operators are not references to user functions.
                if properties && next == "(" {
                    continue;
                }
                if next == "(" || prev == "each" || reducers.contains(&t.offset) {
                    if let Some(&j) = globals.get(t.text) {
                        symbols[j].references.push(Reference {
                            offset: t.offset,
                            form: "name",
                        });
                    }
                    continue;
                }
                let colon = next == ":" && i + 2 < ts.len() && matches!(prev, "" | "+" | "," | "(");
                let form = if short {
                    if prev == "+" {
                        "add"
                    } else {
                        "dot"
                    }
                } else if colon && matches!(at(i + 2), "," | ")") {
                    "colon"
                } else if colon {
                    continue;
                } else {
                    "name"
                };
                if let Some(&j) = locals.get(&(owner, t.text)) {
                    if t.offset > symbols[j].definition {
                        symbols[j].references.push(Reference {
                            offset: t.offset,
                            form,
                        });
                    }
                } else if let Some(&j) = globals.get(t.text) {
                    if symbols[j].kind == "type" && matches!(prev, ":" | "->" | "=" | "[" | ",") {
                        symbols[j].references.push(Reference {
                            offset: t.offset,
                            form: "name",
                        });
                    }
                }
            }
            if let Some(f) = headers.get(&row.no) {
                if f.aggregate {
                    scopes[0].insert("first");
                } else {
                    scopes[0].extend(f.params.iter().map(|p| p.name.as_str()));
                }
            }
            let depth = row.depth + usize::from(matches!(at(0), "for" | "edit"));
            scopes.resize_with(depth + 1, BTreeSet::new);
            scopes[depth].extend(binding_tokens(ts).map(|k| ts[k].text));
        }
        symbols
    }
}
