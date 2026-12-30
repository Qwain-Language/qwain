//! Explanations use the normal interpreter. Only an explicit why call
//! enables observation. A candidate is a separate, checked experiment.
use super::*;
pub(super) mod graph;
mod rank;
mod repair;
use graph::Origin;
pub use graph::{WhyComparison, WhyNode, WhyViews};
pub use rank::{RankedSite, WhyRanking};
pub use repair::{
    Repair, RepairImpact, RepairMode, RepairObservation, RepairProposal, RepairSite, RepairTrace,
    RepairTrial,
};

const STEP_LIMIT: usize = 128;
const EDIT_LIMIT: usize = 8;
// Views can follow many iterations. Limit the number of edges and the
// variable-length metadata independently of the instruction budget.
const VIEW_STEP_LIMIT: usize = 8192;
const VIEW_EDGE_LIMIT: usize = 65536;
const VIEW_TEXT_LIMIT: usize = 1024 * 1024;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Recording {
    #[default]
    Plain,
    Graph,
    Views,
    Auto,
}

impl Recording {
    fn extended(self) -> bool {
        matches!(self, Self::Views | Self::Auto)
    }
}

#[derive(Debug)]
pub struct Explanation {
    pub receiver: Option<Value>,
    pub after: Option<Value>,
    pub expected_receiver: Option<Value>,
    pub function: String,
    pub inputs: Vec<Value>,
    pub actual: Value,
    /// Line and result of an explicit matching example, when present.
    pub expectation: Option<(usize, Value)>,
    pub steps: Vec<WhyStep>,
    pub truncated: bool,
    pub suggestions: Vec<WhyEdit>,
}

#[derive(Debug)]
pub struct WhyEdit {
    pub target: String,
    pub line: usize,
    pub replacement: String,
    pub examples: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhyField {
    pub name: String,
    pub before: Option<Value>,
    pub written: bool,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhyAction {
    BlockValue,
    Input(String),
    Write(String),
    After(WhyField),
    Compute,
    Branch,
    /// An edit enters its body only when the requested item exists.
    Edit(String),
    Select,
    Match(usize),
    Return,
    Bind(String),
    Assign(String),
    /// The named value after a collection or record update.
    Update(String),
    SkipRight(String),
}

impl WhyAction {
    fn name_bytes(&self) -> usize {
        match self {
            Self::Input(k)
            | Self::Bind(k)
            | Self::Assign(k)
            | Self::Update(k)
            | Self::Edit(k)
            | Self::Write(k)
            | Self::SkipRight(k) => k.len(),
            Self::After(field) => field.name.len(),
            _ => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WhyOperation {
    pub left: Option<Value>,
    pub operator: String,
    pub right: Option<Value>,
}

#[derive(Debug)]
pub struct WhyStep {
    pub node: Option<WhyNode>,
    pub module: String,
    pub function: String,
    pub depth: usize,
    pub line: usize,
    pub action: WhyAction,
    /// Intermediate composite and long values are deliberately omitted.
    pub value: Option<Value>,
    pub operation: Option<WhyOperation>,
    /// (snapshot-local ID, expression) for an editable statement root.
    pub site: Option<(String, String)>,
}

// The interpreter can run millions of operations. Bound trace storage
// independently of its execution budget and do not copy the environment.
#[derive(Default)]
pub(super) struct Recorder {
    mode: Recording,
    edges: usize,
    text_bytes: usize,
    graph: Option<graph::Graph>,
    frames: Vec<(String, bool)>,
    steps: Vec<WhyStep>,
    truncated: bool,
}

impl Recorder {
    pub(super) fn enter(&mut self, f: &Function) {
        self.frames.push((f.name.clone(), f.standard.is_some()));
    }

    pub(super) fn leave(&mut self) {
        self.frames.pop();
    }
}

fn preview(value: &Value) -> Option<Value> {
    match value {
        Value::Unit | Value::Int(_) | Value::Bool(_) => Some(value.clone()),
        Value::Str(s) if s.len() <= 128 => Some(value.clone()),
        _ => None,
    }
}

impl Vm<'_> {
    pub(super) fn trace_input(&mut self, name: &str, value: &Value, env: &mut Env) {
        if let Some(g) = self.graph() {
            g.replace(env.origins.get(name).cloned().unwrap_or_default());
        }
        self.observe(|| WhyAction::Input(name.into()), value, None);
        self.remember(env, name);
        if let Some(g) = self.graph() {
            g.replace(Origin::default());
        }
    }

    pub(super) fn trace_receiver(&mut self, env: &mut Env) {
        if let Some(Value::Record(_, fields)) = env.vars.get("self") {
            let mut origins = BTreeMap::new();
            for (field, v) in fields {
                if let Some(g) = self.graph() {
                    g.replace(Origin::default());
                } else {
                    break;
                }
                self.observe(|| WhyAction::Input(format!("before.{field}")), v, None);
                if let Some(g) = self.graph() {
                    origins.insert(field.clone(), g.current());
                }
            }
            let receiver = Origin::record(origins);
            env.origins.insert("self".into(), receiver.clone());
            if let Some(g) = self.graph() {
                g.receiver(receiver);
            }
        }
        if let Some(g) = self.graph() {
            g.replace(Origin::default());
        }
    }

    // Called only after both the tentative state and the contract passed.
    pub(super) fn trace_commit(&mut self, before: &Value, after: &Value) {
        let (Value::Record(_, old), Value::Record(_, new)) = (before, after) else {
            return;
        };
        for ((key, v), (_, updated)) in old.iter().zip(new) {
            let Some(g) = self.graph() else { break };
            let written = g.field_source(key);
            self.observe(
                || {
                    WhyAction::After(WhyField {
                        name: key.clone(),
                        before: preview(v),
                        written,
                        changed: v != updated,
                    })
                },
                updated,
                None,
            );
            if let Some(g) = self.graph() {
                g.committed(key);
            }
        }
    }

    pub(super) fn observe(
        &mut self,
        action: impl FnOnce() -> WhyAction,
        value: &Value,
        operation: Option<(&Value, &str, &Value)>,
    ) {
        let Some(trace) = self.trace.as_mut() else {
            return;
        };
        let Some((function, standard)) = trace.frames.last() else {
            return;
        };
        let views = trace.mode.extended();
        let limit = if views { VIEW_STEP_LIMIT } else { STEP_LIMIT };
        if trace.truncated || trace.steps.len() >= limit {
            trace.truncated = true;
            return;
        }
        let module = if *standard {
            "std"
        } else {
            self.program.module_name()
        };
        let action = action();
        let node = trace
            .graph
            .as_mut()
            .map(|g| g.node(trace.steps.len() + 1, value));
        if views {
            if let Some(n) = &node {
                trace.edges += n.control.len() + n.data.len();
            }
            trace.text_bytes += module.len() + function.len() + action.name_bytes();
            if trace.edges > VIEW_EDGE_LIMIT || trace.text_bytes > VIEW_TEXT_LIMIT {
                trace.truncated = true;
                return;
            }
        }
        trace.steps.push(WhyStep {
            node,
            function: function.clone(),
            module: module.to_owned(),
            line: self.line,
            depth: self.depth - 1,
            action,
            value: preview(value),
            site: None,
            operation: operation.map(|(left, op, right)| WhyOperation {
                left: preview(left),
                operator: op.into(),
                right: preview(right),
            }),
        })
    }

    // Only fold the very last operation when the entire root is that
    // operation. A nested call, predicate chain or skipped operand is distinct.
    pub(super) fn observe_root(
        &mut self,
        action: impl FnOnce() -> WhyAction,
        e: &Expr,
        value: &Value,
    ) {
        let Some(trace) = self.trace.as_mut() else {
            return;
        };
        let direct = matches!(e, Expr::Compare(_, rest) if rest.len() == 1)
            || matches!(e, Expr::Binary(_, op, _) if op != "and" && op != "or");
        if direct && !trace.truncated {
            if let Some(step) = trace.steps.last_mut() {
                if step.depth + 1 == self.depth
                    && step.line == self.line
                    && step.action == WhyAction::Compute
                    && step.value.as_ref() == Some(value)
                {
                    // The original Compute event paid for its function and
                    // module only. Folding it into a binding adds the name.
                    let replacement = action();
                    if trace.mode.extended() {
                        trace.text_bytes += replacement.name_bytes();
                        if trace.text_bytes > VIEW_TEXT_LIMIT {
                            trace.truncated = true;
                            return;
                        }
                    }
                    step.action = replacement;
                    return;
                }
            }
        }
        self.observe(action, value, None);
    }
}

fn literal(e: &Expr) -> bool {
    match e {
        Expr::Int(_) | Expr::Bool(_) => true,
        Expr::Str(s) => super::eval::template(s, 1, |part| match part {
            super::eval::Fragment::Text(_) => Ok(()),
            _ => Err("why.literal_argument".into()),
        })
        .is_ok(),
        Expr::List(items) | Expr::Tuple(items) => items.iter().all(literal),
        Expr::Group(e) => literal(e),
        Expr::Unary(op, e) => op == "-" && matches!(**e, Expr::Int(_)),
        _ => false,
    }
}

impl Script {
    fn trace_case(
        &self,
        f: &Function,
        case: &Example,
        mode: Recording,
    ) -> Result<(ExampleResult, Box<Recorder>)> {
        if f.aggregate || !f.effects.is_empty() || f.name == "main" {
            return Err(format!("why.pure_function {}", f.name));
        }
        let mut vm = Vm::new(self, &[], None);
        vm.line = case.line;
        vm.trace = Some(Box::new(Recorder {
            mode,
            graph: Some(graph::Graph::default()),
            ..Recorder::default()
        }));
        let row = vm
            .example(f, case)
            .map_err(|e| format!("{} {} {e}", case.line, f.name))?;
        let trace = vm.trace.take().ok_or("why.graph_required")?;
        if trace.truncated {
            return Err("why.incomplete_trace".into());
        }
        Ok((row, trace))
    }

    fn trace_line(&self, line: usize) -> Result<(ExampleResult, Box<Recorder>)> {
        let (f, case) = self
            .local_functions()
            .find_map(|f| f.examples.iter().find(|e| e.line == line).map(|e| (f, e)))
            .ok_or_else(|| format!("{line} example.unknown"))?;
        with_stack(|| self.trace_case(f, case, Recording::Views))
    }

    /// Observe the selected oracle directly. Two examples may share inputs.
    pub fn why_example(&self, line: usize) -> Result<Explanation> {
        let (row, trace) = self.trace_line(line)?;
        let mut report = Explanation {
            function: row.function,
            inputs: row.inputs,
            receiver: row.receiver,
            expected_receiver: row.expected_receiver,
            actual: row.actual,
            after: row.actual_receiver,
            expectation: Some((row.line, row.expected)),
            steps: trace.steps,
            truncated: trace.truncated,
            suggestions: vec![],
        };
        if self.module_name().is_empty() {
            if let Ok(targets) = self.expression_targets() {
                report.locate(&targets, Recording::Views)?;
            }
        }
        Ok(report)
    }

    /// Explain one pure local call. No host capabilities and no source writes.
    pub fn why(&self, query: &str) -> Result<Explanation> {
        self.explain(query, Recording::Plain)
    }

    /// Record dynamic dependencies without searching for fixes.
    pub fn why_graph(&self, query: &str) -> Result<Explanation> {
        self.explain(query, Recording::Graph)
    }

    /// An extended recording for Summary, Layers and Trace. Legacy graph and
    /// repair queries keep their original, smaller budget.
    pub fn why_view(&self, query: &str) -> Result<Explanation> {
        self.explain(query, Recording::Views)
    }

    /// Record dependencies from the first event, even when a short answer
    /// will suffice. Never replay a call to get a longer trace. Only small
    /// failed calls qualify for the same checked edits as plain Why.
    pub fn why_auto(&self, query: &str) -> Result<Explanation> {
        self.explain(query, Recording::Auto)
    }

    fn explain(&self, query: &str, mode: Recording) -> Result<Explanation> {
        if query.len() > 4096 || query.contains(['\n', '\r', '\0']) {
            return Err("why.query".into());
        }
        let mut report = with_stack(|| self.observe_call(query, mode))?;
        if self.module_name().is_empty() {
            if let Ok(targets) = self.expression_targets() {
                report.locate(&targets, mode)?;
                if matches!(mode, Recording::Plain | Recording::Auto)
                    && report.receiver.is_none()
                    && !report.is_long()
                {
                    report.check_edits(self, &targets);
                }
            }
        }
        if mode == Recording::Auto && report.truncated {
            // Keep the outcome, never a partial explanation or a guessed edit.
            report.steps.clear();
        }
        Ok(report)
    }

    fn observe_call(&self, query: &str, mode: Recording) -> Result<Explanation> {
        let Expr::Call(callee, args) = expr(query, 1)? else {
            return Err("why.call".into());
        };
        let mut parser = Vm::new(self, &[], None);
        let (name, receiver) = match *callee {
            Expr::Name(name) => (name, None),
            Expr::Field(base, method) if method.ends_with('!') => {
                let Expr::Call(ctor, fields) = base.as_ref() else {
                    return Err("why.literal_receiver".into());
                };
                let Expr::Name(ty) = ctor.as_ref() else {
                    return Err("why.literal_receiver".into());
                };
                if !self.records.contains_key(ty)
                    || !fields
                        .iter()
                        .all(|arg| matches!(arg,Arg::Named { value: e, add: false, .. }|Arg::Pos(e) if literal(e)))
                {
                    return Err("why.literal_receiver".into());
                }
                (
                    format!("{ty}.{method}"),
                    Some(parser.eval(&base, &mut Env::default())?),
                )
            }
            _ => return Err("why.call".into()),
        };
        let f = self
            .functions
            .get(&name)
            .ok_or_else(|| format!("name.unknown_function {name}"))?;
        if !self.is_local(f) || name == "main" || f.aggregate || !f.effects.is_empty() {
            return Err("why.pure_function".into());
        }
        let mut inputs = Vec::new();
        for arg in args {
            match arg {
                Arg::Pos(e) if literal(&e) => inputs.push(parser.eval(&e, &mut Env::default())?),
                _ => return Err("why.literal_argument".into()),
            }
        }
        let mut expectation = None;
        let mut expected_receiver = None;
        for ex in &f.examples {
            if ex.receiver.is_some() != receiver.is_some() || !literal(&ex.args) {
                continue;
            }
            let mut env = Env::default();
            parser.line = ex.line;
            if parser.example_inputs(ex, &mut env)? != inputs {
                continue;
            }
            if ex
                .receiver
                .as_ref()
                .map(|e| parser.eval(e, &mut env))
                .transpose()?
                != receiver
            {
                continue;
            }
            let expected = parser.eval(&ex.expected, &mut env)?;
            let mut state = receiver.clone();
            if let Some(before) = state.as_mut() {
                let updates = parser.eval_fields(&ex.changes, &mut env)?;
                parser.patch_fields(before, updates)?;
            }
            match &expectation {
                Some((line, value)) if *value != expected || state != expected_receiver => {
                    return Err(format!("why.conflicting_examples {line} {}", ex.line))
                }
                None => {
                    expectation = Some((ex.line, expected));
                    expected_receiver = state;
                }
                _ => (),
            }
        }
        let mut vm = Vm::new(self, &[], None);
        vm.trace = Some(Box::new(Recorder {
            mode,
            graph: (mode != Recording::Plain || receiver.is_some()).then(graph::Graph::default),
            ..Recorder::default()
        }));
        let mut after = receiver.clone();
        let args = inputs.iter().cloned().map(|value| (None, value)).collect();
        let actual = vm
            .call(&name, args, after.as_mut())
            .map_err(|e| format!("{} {name} {e}", vm.location(self)))?;
        let trace = *vm.trace.take().unwrap();
        Ok(Explanation {
            receiver,
            after,
            expected_receiver,
            function: name,
            inputs,
            actual,
            expectation,
            steps: trace.steps,
            truncated: trace.truncated,
            suggestions: vec![],
        })
    }
}

impl Explanation {
    /// The recording crossed the short report's event threshold.
    pub fn is_long(&self) -> bool {
        self.steps.len() > STEP_LIMIT
    }

    pub fn failed(&self) -> bool {
        self.expectation
            .as_ref()
            .is_some_and(|(_, v)| v != &self.actual || self.expected_receiver != self.after)
    }

    fn locate(&mut self, targets: &ExpressionTargets<'_>, mode: Recording) -> Result<()> {
        let mut bytes = 0;
        for step in &mut self.steps {
            if let Some(t) = step.target(targets) {
                bytes += t.id.len() + t.expression.len();
                if mode.extended() && bytes > VIEW_TEXT_LIMIT {
                    if mode == Recording::Auto {
                        self.truncated = true;
                        break;
                    }
                    return Err("why.incomplete_trace".into());
                }
                step.site = Some((t.id.clone(), t.expression.clone()));
            }
        }
        Ok(())
    }

    fn check_edits(&mut self, script: &Script, targets: &ExpressionTargets<'_>) {
        if self.truncated || !self.failed() {
            return;
        }
        let mut tried = std::collections::BTreeSet::new();
        let mut baseline = None;
        for step in &self.steps {
            if tried.len() >= EDIT_LIMIT {
                break;
            }
            let Some((id, replacement)) = step.boundary_edit() else {
                continue;
            };
            if !tried.insert(id) {
                continue;
            }
            let Ok(candidate) = targets.replace_checked(id, &replacement) else {
                continue;
            };
            let Ok(rows) = candidate.test_typed_all() else {
                continue;
            };
            if rows.is_empty() || !rows.iter().all(ExampleResult::passed) {
                continue;
            }
            // A helper used to compute an example input or oracle must not
            // make a candidate pass by changing the question itself.
            let Ok(original) = baseline.get_or_insert_with(|| script.test()) else {
                return;
            };
            if !same_examples(original, &rows) {
                continue;
            }
            self.suggestions.push(WhyEdit {
                target: id.to_owned(),
                line: step.line,
                replacement,
                examples: rows.len(),
            });
        }
    }
}

fn same_examples(before: &[ExampleResult], after: &[ExampleResult]) -> bool {
    before.len() == after.len() && before.iter().zip(after).all(|(a, b)| same_example(a, b))
}

fn same_example(a: &ExampleResult, b: &ExampleResult) -> bool {
    a.function == b.function
        && a.line == b.line
        && a.inputs == b.inputs
        && a.receiver == b.receiver
        && a.expected == b.expected
        && a.expected_receiver == b.expected_receiver
}

impl WhyStep {
    fn statement_root(&self) -> bool {
        matches!(
            self.action,
            WhyAction::Branch
                | WhyAction::Return
                | WhyAction::Write(_)
                | WhyAction::Bind(_)
                | WhyAction::Assign(_)
        )
    }

    fn target<'t>(&self, targets: &'t ExpressionTargets<'_>) -> Option<&'t ExpressionTarget> {
        if self.module == targets.script.module_name() && self.statement_root() {
            targets.root_at(&self.function, self.line)
        } else {
            None
        }
    }

    fn boundary_edit(&self) -> Option<(&str, String)> {
        let (id, expression) = self.site.as_ref()?;
        let WhyOperation {
            left: Some(Value::Int(a)),
            right: Some(Value::Int(b)),
            operator,
        } = self.operation.as_ref()?
        else {
            return None;
        };
        if a != b {
            return None;
        }
        let change = match operator.as_str() {
            ">" => ">=",
            ">=" => ">",
            "<" => "<=",
            "<=" => "<",
            _ => return None,
        };
        // Lexer slices point into this exact expression. Quoted comparisons
        // and ambiguous repeated operators must not become edit locations.
        let mut tokens = expr::lex(expression, self.line)
            .ok()?
            .into_iter()
            .filter(|s| *s == operator);
        let token = tokens.next()?;
        if tokens.next().is_some() {
            return None;
        }
        let start = token.as_ptr() as usize - expression.as_ptr() as usize;
        let mut replacement = expression.clone();
        replacement.replace_range(start..start + token.len(), change);
        Some((id, replacement))
    }
}
