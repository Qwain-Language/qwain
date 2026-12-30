//! Snapshot-local, typed expression edits. Locations come from the body AST
//! and are checked against physical source before any edit is offered.
use super::{
    block, expr, parse,
    typed::{Action, Instruction, Node, Type, TypedExpr},
    with_stack, Block, Expr, Function, Line, Pattern, Result, Script, Stmt,
};
use std::sync::Arc;

#[derive(Debug)]
pub struct ExpressionTarget {
    pub id: String,
    pub function: String,
    pub line: usize,
    /// Zero-based UTF-8 byte offset (the line is one-based).
    pub offset: usize,
    pub expression: String,
    pub expected: Type,
    pub variables: Vec<String>,
    pub examples: Arc<[usize]>,
    address: Address,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Address {
    statement: usize,
    field: Option<usize>,
    index: bool,
}

/// The owner retains the original source. Public target metadata is never
/// accepted back from the caller as input to a patch.
pub struct ExpressionTargets<'a> {
    pub(super) script: &'a Script,
    items: Vec<ExpressionTarget>,
    unsupported: Vec<(String, String)>,
}

struct Positions {
    lines: Vec<Line>,
    starts: Vec<usize>,
}

// Repeating every visible name and every example line at every editable
// expression can grow quadratically in a small source file.
#[derive(Default)]
struct Map {
    items: Vec<ExpressionTarget>,
    metadata_bytes: usize,
}

impl Positions {
    fn new(source: &str) -> Result<Self> {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Ok(Self {
            lines: parse::lines(source)?,
            starts,
        })
    }
}

impl Script {
    pub fn expression_targets(&self) -> Result<ExpressionTargets<'_>> {
        with_stack(|| {
            let positions = Positions::new(&self.source)?;
            let mut map = Map::default();
            let mut unsupported = Vec::new();
            let mut functions: Vec<_> = self.local_functions().collect();
            functions.sort_by_key(|f| f.line);
            for f in functions {
                match self.compile_local(&f.name) {
                    Ok(plan) => collect(self, &positions, f, plan.instructions(), &mut map)?,
                    Err(message) => unsupported.push((f.name.clone(), message)),
                }
            }
            Ok(ExpressionTargets {
                script: self,
                items: map.items,
                unsupported,
            })
        })
    }
}

pub(super) fn validate_replacement(text: &str) -> Result<()> {
    if text.is_empty() || text.len() > 4096 || text.contains(['\n', '\r', '\0']) {
        return Err("edit.invalid_expression".into());
    }
    Ok(())
}

impl ExpressionTargets<'_> {
    pub(super) fn roots(&self) -> impl Iterator<Item = &ExpressionTarget> {
        self.items.iter().filter(|item| !item.address.index)
    }

    /// Resolve a statement root, never its independently editable index.
    pub fn root_at(&self, function: &str, line: usize) -> Option<&ExpressionTarget> {
        self.items
            .iter()
            .find(|t| !t.address.index && t.function == function && t.line == line)
    }

    pub(super) fn index_of(&self, root: &ExpressionTarget) -> Option<&ExpressionTarget> {
        let address = Address {
            index: true,
            ..root.address
        };
        self.items
            .iter()
            .find(|t| t.function == root.function && t.address == address)
    }

    pub fn items(&self) -> &[ExpressionTarget] {
        &self.items
    }

    /// Functions that failed typed lowering have no writable expressions.
    pub fn unsupported(&self) -> &[(String, String)] {
        &self.unsupported
    }

    /// Make a candidate, leaving the snapshot untouched. A complete type check
    /// is required, but the caller decides how to execute examples and tests.
    pub fn replace(&self, id: &str, text: &str) -> Result<String> {
        Ok(self.replace_checked(id, text)?.source)
    }

    /// Keep the checked script for callers that will run its examples.
    pub(super) fn replace_checked(&self, id: &str, text: &str) -> Result<Script> {
        self.replace_with(id, text, Script::parse, |script| Ok(script))
    }

    /// Reparse in the caller's context, then check the edited module's body
    /// and type before returning the candidate to either caller.
    pub(super) fn replace_with<T: Send>(
        &self,
        id: &str,
        text: &str,
        reparse: impl FnOnce(&str) -> Result<T> + Send,
        module: impl FnOnce(&T) -> Result<&Script> + Send,
    ) -> Result<T> {
        let site = self
            .items
            .iter()
            .find(|t| t.id == id)
            .ok_or("edit.unknown_target")?;
        validate_replacement(text)?;
        with_stack(|| {
            let replacement = expr(text, site.line)?;
            let mut intended = self.script.functions[&site.function].body.clone();
            let target = locate(&mut intended, site.address).ok_or("edit.location")?;
            if *target == replacement {
                return Err("edit.unchanged".into());
            }
            *target = replacement;
            let mut source = self.script.source.clone();
            source.replace_range(site.offset..site.offset + site.expression.len(), text);
            let candidate = reparse(&source)?;
            let revised = module(&candidate)?;
            let f = revised.functions.get(&site.function).ok_or("edit.shape")?;
            // This also rejects a legal expression that would change how the
            // surrounding statement is parsed (e.g. split off an else clause).
            if f.body != intended {
                return Err("edit.shape".into());
            }
            let plan = revised.compile_local(&site.function)?;
            let mut next = Map::default();
            collect(
                revised,
                &Positions::new(&source)?,
                f,
                plan.instructions(),
                &mut next,
            )?;
            let updated = next
                .items
                .iter()
                .find(|t| t.address == site.address)
                .ok_or("edit.location")?;
            if updated.expected != site.expected {
                return Err("edit.type_changed".into());
            }
            Ok(candidate)
        })
    }
}

fn locate(body: &mut Block, address: Address) -> Option<&mut Expr> {
    for row in body {
        if row.line == address.statement {
            let root = match (&mut row.kind, address.field) {
                (
                    Stmt::If(e, ..)
                    | Stmt::Return(e, _)
                    | Stmt::Assign(_, e)
                    | Stmt::Let { value: e, .. },
                    None,
                ) => e,
                (Stmt::Return(_, fields), Some(i)) => &mut fields.get_mut(i)?.1.expr,
                _ => return None,
            };
            if address.index {
                let Expr::Index(_, key) = root else {
                    return None;
                };
                return Some(key);
            }
            return Some(root);
        }
        let nested = match &mut row.kind {
            Stmt::If(_, a, b) | Stmt::Edit(_, _, a, b) => {
                locate(a, address).or_else(|| locate(b, address))
            }
            Stmt::For(_, _, inner) => locate(inner, address),
            _ => None,
        };
        if nested.is_some() {
            return nested;
        }
    }
    None
}

struct Collector<'a> {
    script: &'a Script,
    positions: &'a Positions,
    function: &'a Function,
    examples: Arc<[usize]>,
    map: &'a mut Map,
}

fn collect(
    script: &Script,
    positions: &Positions,
    function: &Function,
    plan: &[Instruction],
    map: &mut Map,
) -> Result<()> {
    let mut variables: Vec<_> = function.params.iter().map(|p| p.name.clone()).collect();
    if function.name.contains('.') {
        variables.push("self".into());
    }
    let examples = function.examples.iter().map(|case| case.line).collect();
    Collector {
        script,
        positions,
        function,
        examples,
        map,
    }
    .walk(&function.body, plan, variables)
}

impl Collector<'_> {
    fn walk(
        &mut self,
        body: &Block,
        plan: &[Instruction],
        mut variables: Vec<String>,
    ) -> Result<()> {
        if body.len() != plan.len() {
            return Err("edit.location".into());
        }
        for (row, instruction) in body.iter().zip(plan) {
            if row.line != instruction.line {
                return Err("edit.location".into());
            }
            let i = self
                .positions
                .lines
                .binary_search_by_key(&row.line, |l| l.no)
                .map_err(|_| "edit.location")?;
            let text = &self.positions.lines[i].text;
            let address = Address {
                statement: row.line,
                field: None,
                index: false,
            };
            match (&row.kind, &instruction.kind) {
                (Stmt::If(test, yes, no), Action::If(value, a, b)) => {
                    if let Some(raw) = text.strip_prefix("if ").and_then(|s| s.strip_suffix(':')) {
                        self.root(i, raw.trim(), test, value, address, &variables)?;
                    }
                    self.walk(yes, a, variables.clone())?;
                    self.walk(no, b, variables.clone())?;
                }
                (Stmt::Return(root, fields), Action::Return(value) | Action::Update(value, _)) => {
                    if let Some(raw) = text.strip_prefix("return ") {
                        self.root(i, raw.trim(), root, value, address, &variables)?;
                    }
                    if let Action::Update(_, changes) = &instruction.kind {
                        for (j, ((name, root), (key, value))) in
                            fields.iter().zip(changes).enumerate()
                        {
                            let line =
                                self.positions.lines.get(i + 1 + j).ok_or("edit.location")?;
                            let (label, raw) =
                                block::cut(&line.text, ":").ok_or("edit.location")?;
                            if name != key || label != name || line.no != root.line {
                                return Err("edit.location".into());
                            }
                            self.root(
                                i + 1 + j,
                                raw,
                                &root.expr,
                                value,
                                Address {
                                    field: Some(j),
                                    ..address
                                },
                                &variables,
                            )?;
                        }
                    }
                }
                (
                    Stmt::Let {
                        value: root, names, ..
                    },
                    Action::Store(_, value)
                    | Action::Guard(_, _, value, _)
                    | Action::Unpack(_, _, value),
                ) => {
                    if let Some((_, rhs)) = block::assignment(text) {
                        let raw = block::cut(rhs, " else ").map_or(rhs, |(s, _)| s);
                        self.root(i, raw, root, value, address, &variables)?;
                    }
                    for p in names {
                        if let Pattern::Bind(n) | Pattern::Rest(n) = p {
                            variables.push(n.clone())
                        }
                    }
                }
                (Stmt::BindBlock(name, ..), _) => variables.push(name.clone()),
                (
                    Stmt::Assign(_, root),
                    Action::Store(_, value)
                    | Action::Write(_, _, value)
                    | Action::WriteField(_, _, value),
                ) => {
                    if let Some((_, rhs)) = block::assignment(text) {
                        self.root(i, rhs, root, value, address, &variables)?;
                    }
                }
                (Stmt::For(names, _, inner), Action::For(_, _, steps)) => {
                    let mut nested = variables.clone();
                    nested.extend(names.iter().cloned());
                    self.walk(inner, steps, nested)?;
                }
                (Stmt::Edit(_, name, yes, no), Action::Edit(_, _, _, a, b)) => {
                    let mut nested = variables.clone();
                    nested.push(name.clone());
                    self.walk(yes, a, nested)?;
                    self.walk(no, b, variables.clone())?;
                }
                _ => (),
            }
        }
        Ok(())
    }

    fn root(
        &mut self,
        i: usize,
        raw: &str,
        root: &Expr,
        value: &TypedExpr,
        address: Address,
        variables: &[String],
    ) -> Result<()> {
        let line = &self.positions.lines[i];
        let start = self.positions.starts[line.no - 1];
        let physical = self.script.source[start..]
            .split('\n')
            .next()
            .unwrap()
            .trim_start_matches([' ', '\t']);
        // A joined logical line has no single contiguous source span.
        if !physical.starts_with(&line.text) {
            return Ok(());
        }
        let offset = physical.as_ptr() as usize - self.script.source.as_ptr() as usize
            + (raw.as_ptr() as usize - line.text.as_ptr() as usize);
        let mut emit = |expression: &str,
                        offset: usize,
                        ast: &Expr,
                        typed: &TypedExpr,
                        index: bool|
         -> Result<()> {
            if self.script.source.get(offset..offset + expression.len()) != Some(expression)
                || &expr(expression, line.no)? != ast
            {
                return Err("edit.location".into());
            }
            self.map.metadata_bytes += self.examples.len() * 8
                + variables
                    .iter()
                    .map(|name| name.len() + std::mem::size_of::<String>())
                    .sum::<usize>();
            if self.map.metadata_bytes > 8 * 1024 * 1024 {
                return Err("edit.metadata_limit".into());
            }
            let mut vars = variables.to_vec();
            vars.sort();
            vars.dedup();
            vars.retain(|name| name != "_");
            self.map.items.push(ExpressionTarget {
                id: format!("e{}", self.map.items.len() + 1),
                function: self.function.name.clone(),
                line: line.no,
                offset,
                expression: expression.into(),
                expected: typed.ty.clone(),
                variables: vars,
                examples: self.examples.clone(),
                address: Address { index, ..address },
            });
            Ok(())
        };
        emit(raw, offset, root, value, false)?;
        if let (Expr::Index(_, key), Node::Index(_, key_ir) | Node::LocalIndex(_, key_ir)) =
            (root, &value.kind)
        {
            // Recover only the final bracket pair, without confusing a bracket
            // inside a string, a nested list or an earlier chained index.
            let mut depth = 0usize;
            for token in expr::lex(raw, line.no)?.into_iter().rev() {
                if token == "]" {
                    depth += 1;
                }
                if token == "[" {
                    depth = depth.checked_sub(1).ok_or("edit.location")?;
                    if depth == 0 {
                        let pos = token.as_ptr() as usize - raw.as_ptr() as usize;
                        let inner = raw[pos + 1..raw.len() - 1].trim();
                        let inner_offset = inner.as_ptr() as usize - raw.as_ptr() as usize;
                        emit(inner, offset + inner_offset, key, key_ir, true)?;
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}
