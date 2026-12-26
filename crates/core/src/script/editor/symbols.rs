//! Physical positions within a module. Imports bind at the final name of
//! the import statement. A local name is linked only if it resolves to
//! one typed slot and an identifiable declaration in this function.
use super::super::Script;
use super::records::{tokens, SourceTokens, Token};
use std::collections::{BTreeMap, BTreeSet};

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
            for (i, &t) in ts.iter().enumerate() {
                if !unique.contains(t.text) {
                    continue;
                }
                let param = row.no == owner
                    && ts.get(i + 1).is_some_and(|t| t.text == ":")
                    && f.params.iter().any(|p| p.name == t.text);
                let local = i == 1 && matches!(ts[0].text, "let" | "var" | "for");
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

        for row in &lines {
            if row.depth == 0 {
                owner = row.no;
            }
            let ts = &groups[&row.no];
            let at = |i| ts.get(i).map_or("", |t: &Token| t.text);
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
                if next == "(" || prev == "each" {
                    if let Some(&j) = globals.get(t.text) {
                        symbols[j].references.push(Reference {
                            offset: t.offset,
                            form: "name",
                        });
                    }
                    continue;
                }
                let colon = next == ":" && matches!(prev, "" | "+" | "," | "(");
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
        }
        symbols
    }
}
