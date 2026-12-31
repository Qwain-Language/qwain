//! Dynamic provenance, only allocated for graph queries. Dependencies are
//! sparse sets of one-based event IDs. Edges always point back.
use super::*;
use std::collections::{BTreeSet, VecDeque};

type Sources = BTreeSet<usize>;

#[derive(Debug)]
pub struct WhyNode {
    pub id: usize,
    pub call: usize,
    pub data: Vec<usize>,
    pub control: Vec<usize>,
    pub(super) path: Vec<(usize, usize)>,
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Origin {
    pub sources: Sources,
    // Preserve independent producers of individual record fields across a
    // constructor, return and binding. A collection is one value.
    fields: Option<Arc<FieldOrigins>>,
}

// Keep nested fields shared. When a branch produced a record, a later
// projection inherits the branch even if it reads several fields deep.
#[derive(Clone, Debug)]
struct FieldOrigins {
    entries: Arc<BTreeMap<String, Origin>>,
    control: Sources,
}

impl Origin {
    fn sources(sources: Sources) -> Self {
        Self {
            sources,
            fields: None,
        }
    }
    fn merge(&mut self, other: Self) {
        if self.sources.is_empty() && self.fields.is_none() {
            *self = other;
        } else if !other.sources.is_empty() || other.fields.is_some() {
            self.sources.extend(other.sources);
            self.fields = None;
        }
    }
    pub fn field(&self, name: &str) -> Self {
        if let Some(fields) = &self.fields {
            if let Some(value) = fields.entries.get(name) {
                let mut field = value.clone();
                field.sources.extend(&fields.control);
                field.guard_fields(&fields.control);
                return field;
            }
        }
        Self::sources(self.sources.clone())
    }
    fn guard_fields(&mut self, control: &Sources) {
        if !control.is_empty() {
            if let Some(fields) = &mut self.fields {
                Arc::make_mut(fields).control.extend(control);
            }
        }
    }
    pub fn record(fields: BTreeMap<String, Self>) -> Self {
        let sources = fields
            .values()
            .flat_map(|f| f.sources.iter().copied())
            .collect();
        Self {
            sources,
            fields: Some(Arc::new(FieldOrigins {
                entries: Arc::new(fields),
                control: Sources::new(),
            })),
        }
    }
}

#[derive(Default)]
struct Context {
    result: Origin,
    // Only calls need the separate origins of immediate children.
    args: Option<Vec<Origin>>,
}

#[derive(Default)]
struct Frame {
    call: usize,
    path: Vec<(usize, usize)>,
    visits: BTreeMap<usize, usize>,
    control: Sources,
    stack: Vec<Context>,
    returned: Origin,
    pub writes: BTreeMap<String, Origin>,
    pub committed: BTreeMap<String, Origin>,
    pub receiver: Origin,
}

#[derive(Default)]
pub(crate) struct Graph {
    calls: usize,
    frames: Vec<Frame>,
    // Branch IDs carried by a retained value are control edges at its next use.
    retained_guards: Sources,
}

impl Graph {
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("active trace frame")
    }
    fn context(&mut self) -> &mut Context {
        self.frame()
            .stack
            .last_mut()
            .expect("expression or statement")
    }
    pub fn current(&mut self) -> Origin {
        self.context().result.clone()
    }
    pub fn replace(&mut self, value: Origin) {
        self.context().result = value;
    }
    pub fn merge(&mut self, value: Origin) {
        self.context().result.merge(value);
    }
    pub fn begin(&mut self, call: bool) {
        self.frame().stack.push(Context {
            args: call.then(Vec::new),
            ..Context::default()
        })
    }
    pub fn end(&mut self, propagate: bool) {
        let value = self.frame().stack.pop().unwrap().result;
        if propagate {
            if let Some(args) = &mut self.context().args {
                args.push(value.clone());
            }
            self.merge(value);
        }
    }

    fn args(&mut self, params: &[Param], args: &Args, receiver: bool) -> BTreeMap<String, Origin> {
        let context = self.context();
        let fallback = Origin::sources(context.result.sources.clone());
        let children = context
            .args
            .as_ref()
            .filter(|a| a.len() == args.len() + usize::from(receiver));
        let mut origins = BTreeMap::new();
        for (i, (key, _)) in args.iter().enumerate() {
            if let Some(k) = key.as_ref().or_else(|| params.get(i).map(|p| &p.name)) {
                let origin = children
                    .map(|a| &a[i + usize::from(receiver)])
                    .unwrap_or(&fallback);
                origins.insert(k.clone(), origin.clone());
            }
        }
        origins
    }
    // The evaluator expands one spread argument to zero or more named
    // arguments. Keep the origins in the same order, omitting replaced fields.
    pub fn spread(&mut self, args: &Args) {
        if let Some(children) = &mut self.context().args {
            if let Some(base) = children.pop() {
                children.extend(
                    args.iter()
                        .filter_map(|(k, _)| k.as_deref().map(|k| base.field(k))),
                );
            }
        }
    }
    pub fn record_args(&mut self, params: &[Param], args: &Args, env: &mut Env) -> bool {
        if self.frames.is_empty() || self.context().args.is_none() {
            return false;
        }
        env.origins = self.args(params, args, false);
        true
    }
    pub fn enter(&mut self, f: &Function, line: usize, args: &Args, receiver: bool, env: &mut Env) {
        self.calls += 1;
        let mut frame = Frame {
            call: self.calls,
            stack: vec![Context::default()],
            ..Frame::default()
        };
        if !self.frames.is_empty() {
            let parent = self.frame();
            let visit = parent.visits.entry(line).or_default();
            *visit += 1;
            frame.path = parent.path.clone();
            frame.path.push((line, *visit));
            frame.control = parent.control.clone();
            env.origins = self.args(&f.params, args, receiver);
            if receiver {
                frame.receiver = self
                    .context()
                    .args
                    .as_ref()
                    .and_then(|a| a.first())
                    .cloned()
                    .unwrap_or_default();
                env.origins.insert("self".into(), frame.receiver.clone());
            }
        }
        self.frames.push(frame);
    }
    pub fn leave(&mut self) {
        let f = self.frames.pop().unwrap();
        if self.frames.is_empty() {
            return;
        }
        if self.context().args.is_some() {
            self.replace(f.returned);
            if !f.committed.is_empty() {
                self.context().args = Some(vec![Origin::record(f.committed)]);
            }
        } else {
            self.merge(f.returned);
        }
    }
    pub fn mutation(&mut self) -> Origin {
        self.context()
            .args
            .as_ref()
            .and_then(|args| args.first())
            .cloned()
            .unwrap_or_default()
    }
    pub fn node(&mut self, id: usize, value: &Value) -> WhyNode {
        let source = self.current();
        let mut data = Vec::new();
        let mut guards = Sources::new();
        for parent in source.sources {
            if self.retained_guards.contains(&parent) {
                guards.insert(parent);
            } else {
                data.push(parent);
            }
        }
        let f = self.frame();
        let node = WhyNode {
            id,
            call: f.call,
            data,
            control: f.control.union(&guards).copied().collect(),
            path: f.path.clone(),
        };
        let mut output = Origin::sources(Sources::from([id]));
        if matches!(value, Value::Record(..)) {
            output.fields = source.fields;
            output.guard_fields(&f.control);
        }
        self.replace(output);
        node
    }
    pub fn returned(&mut self) {
        let value = self.current();
        self.frame().returned = value;
    }
    // Only direct assignments would definitely run on entry to this arm.
    // Track the existing binding, so a later write discards the guard and
    // a read of an unrelated local never inherits it.
    pub fn guard_skipped_writes(&mut self, skipped: &Block, env: &mut Env) {
        if skipped.is_empty() || env.mutable.is_empty() {
            return;
        }
        let guard = self.current().sources;
        let mut shadowed = BTreeSet::new();
        for row in skipped {
            match &row.kind {
                Stmt::Let { names, .. } => {
                    for pattern in names {
                        if let Pattern::Bind(name) | Pattern::Rest(name) = pattern {
                            shadowed.insert(name);
                        }
                    }
                }
                Stmt::BindBlock(name, ..) => {
                    shadowed.insert(name);
                }
                Stmt::Assign(Expr::Name(name), _) if !shadowed.contains(name) => {
                    if let Some(origin) = env.origins.get_mut(name) {
                        origin.sources.extend(&guard);
                        origin.guard_fields(&guard);
                        self.retained_guards.extend(&guard);
                    }
                }
                Stmt::Return(..) | Stmt::Break(_) | Stmt::Continue => break,
                _ => {}
            }
        }
    }
    pub fn push_control(&mut self) -> Sources {
        let guard = self.current().sources;
        self.add_control(guard)
    }
    pub fn take_decision(&mut self) -> Sources {
        std::mem::take(&mut self.context().result).sources
    }
    pub fn include_decision(&mut self, guard: Sources) {
        let value = &mut self.context().result;
        value.guard_fields(&guard);
        value.sources.extend(guard);
    }
    pub fn add_control(&mut self, guard: Sources) -> Sources {
        let f = self.frame();
        let prev = f.control.clone();
        f.control.extend(guard);
        prev
    }
    pub fn restore_control(&mut self, control: Sources) {
        self.frame().control = control
    }
    pub fn remember_write(&mut self, field: &str) {
        let value = self.current();
        self.frame().writes.insert(field.into(), value);
    }
    pub fn field_source(&mut self, field: &str) -> bool {
        let f = self.frame();
        let written = f.writes.get(field);
        let mut value = Origin::sources(f.receiver.field(field).sources);
        value
            .sources
            .extend(&written.unwrap_or(&f.returned).sources);
        let explicit = written.is_some();
        self.replace(value);
        explicit
    }
    pub fn committed(&mut self, field: &str) {
        let value = self.current();
        self.frame().committed.insert(field.into(), value);
    }
    pub fn receiver(&mut self, origin: Origin) {
        self.frame().receiver = origin;
    }
}

impl Vm<'_> {
    pub(crate) fn graph(&mut self) -> Option<&mut Graph> {
        self.trace
            .as_deref_mut()
            .filter(|t| !t.truncated)?
            .graph
            .as_mut()
    }
    pub(crate) fn remember(&mut self, env: &mut Env, name: &str) {
        if let Some(g) = self.graph() {
            if name != "_" {
                env.origins.insert(name.into(), g.current());
            }
        }
    }
    pub(crate) fn trace_update(&mut self, env: &mut Env, name: &str) {
        if self.graph().is_some() {
            self.observe(|| WhyAction::Update(name.into()), &env.vars[name], None);
            self.remember(env, name);
        }
    }

    // A field write replaces only that field's producer. In particular a
    // literal has no input edges and must not inherit the previous value.
    pub(crate) fn trace_field(&mut self, env: &mut Env, name: &str, field: &str, rhs: Origin) {
        let Some(g) = self.graph() else { return };
        let Value::Record(_, fields) = &env.vars[name] else {
            return;
        };
        let Some((_, value)) = fields.iter().find(|(k, _)| k == field) else {
            return;
        };
        g.replace(rhs);
        self.observe(|| WhyAction::Assign(format!("{name}.{field}")), value, None);
        let Some(g) = self.graph() else { return };
        let changed = g.current();
        let before = env.origins.get(name).cloned().unwrap_or_default();
        let record = Origin::record(
            fields
                .iter()
                .map(|(k, _)| {
                    let source = if k == field {
                        changed.clone()
                    } else {
                        before.field(k)
                    };
                    (k.clone(), source)
                })
                .collect(),
        );
        g.replace(record.clone());
        self.observe(|| WhyAction::Update(name.into()), &env.vars[name], None);
        if let Some(g) = self.graph() {
            // The write's control dependencies belong to the changed field.
            let mut updated = g.current();
            updated.fields = record.fields;
            env.origins.insert(name.into(), updated);
        }
    }
    pub(crate) fn returned(&mut self) {
        if let Some(g) = self.graph() {
            g.returned();
        }
    }
}
/// Two calls evaluated against the same immutable Script. Event numbers
/// only have meaning within their own side of this comparison.
#[derive(Debug)]
pub struct WhyComparison {
    pub left: Explanation,
    pub right: Explanation,
    pub changed: bool,
    pub decision: Option<(usize, usize)>,
}

/// All IDs refer to one Explanation, including events outside its result slice.
#[derive(Debug)]
pub struct WhyViews {
    pub selected: Vec<usize>,
    pub roots: Vec<usize>,
    pub decisions: Vec<usize>,
    /// Named values at the same dependency depth share a row.
    pub layers: Vec<Vec<usize>>,
}

impl WhyViews {
    /// A short route into a long recording. Include the outputs, the last
    /// events on their dependency paths, and the most recent decision even
    /// when it happened earlier. Omitted events keep their original IDs.
    pub fn overview(&self) -> Vec<usize> {
        let mut ids = self.roots.clone();
        ids.extend(
            self.selected
                .iter()
                .rev()
                .filter(|id| self.roots.binary_search(id).is_err())
                .take(5)
                .copied(),
        );
        ids.extend(self.decisions.last());
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

impl Explanation {
    fn focus_step(&self, focus: &str) -> Result<&WhyStep> {
        if self.truncated {
            return Err("why.incomplete_trace".into());
        }
        if let Some(id) = focus.strip_prefix('#') {
            return id
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| self.steps.get(i))
                .ok_or_else(|| "why.unknown_event".into());
        }
        let matches = |step: &&WhyStep| {
            let name = match &step.action {
                WhyAction::Return => return focus == "result" && step.depth == 0,
                WhyAction::After(field) => {
                    return focus.strip_prefix("after.") == Some(&field.name) && step.depth == 0
                }
                WhyAction::Input(k)
                | WhyAction::Bind(k)
                | WhyAction::Assign(k)
                | WhyAction::Update(k) => k,
                _ => return false,
            };
            (step.depth == 0 && name == focus)
                || focus.strip_suffix(name).and_then(|s| s.strip_suffix('.'))
                    == Some(&step.function)
        };
        self.steps
            .iter()
            .rev()
            .find(matches)
            .ok_or_else(|| format!("why.unknown_focus {focus}"))
    }

    /// The backwards slice retains original execution order and event IDs.
    /// No post-hoc matching of numeric or string values is involved.
    pub fn slice(&self, focus: Option<&str>) -> Result<Vec<&WhyStep>> {
        let root = self.focus_step(focus.unwrap_or("result"))?;
        backwards(&self.steps, |step| {
            std::ptr::eq(step, root)
                || (focus.is_none()
                    && step.depth == 0
                    && matches!(step.action, WhyAction::After(_)))
        })
    }

    /// Project the original recording without evaluating any expressions again.
    pub fn views(&self, focus: Option<&str>) -> Result<WhyViews> {
        let slice = self.slice(focus)?;
        for (i, step) in self.steps.iter().enumerate() {
            let node = step.node.as_ref().ok_or("why.graph_required")?;
            if node.id != i + 1
                || node
                    .data
                    .iter()
                    .chain(&node.control)
                    .any(|&parent| parent == 0 || parent >= node.id)
            {
                return Err("why.invalid_graph".into());
            }
        }
        let root = self.focus_step(focus.unwrap_or("result"))?;
        let mut selected = vec![];
        let mut roots = vec![];
        let mut levels = vec![0; self.steps.len() + 1];
        let mut layers: Vec<Vec<usize>> = vec![];
        for step in &slice {
            let node = step.node.as_ref().ok_or("why.graph_required")?;
            let id = node.id;
            let is_root = std::ptr::eq(*step, root)
                || (focus.is_none()
                    && step.depth == 0
                    && matches!(step.action, WhyAction::After(_)));
            if is_root {
                roots.push(id);
            }
            selected.push(id);
            let level = node
                .data
                .iter()
                .chain(&node.control)
                .map(|&i| levels[i])
                .max()
                .unwrap_or(0);
            // Unnamed arithmetic and calls carry dependencies through to the
            // next named value. Never merge repeated writes to the same name.
            if is_root
                || matches!(
                    step.action,
                    WhyAction::Input(_)
                        | WhyAction::Bind(_)
                        | WhyAction::Assign(_)
                        | WhyAction::Update(_)
                        | WhyAction::Write(_)
                )
            {
                if level == layers.len() {
                    layers.push(vec![]);
                }
                layers[level].push(id);
                levels[id] = level + 1;
            } else {
                levels[id] = level;
            }
        }
        // Walk each incoming path up to its nearest decision. Independent
        // contributions (e.g. delivery and discount) may have different guards.
        let mut pending = roots
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let mut decisions = vec![];
        for step in slice.iter().rev() {
            let node = step.node.as_ref().ok_or("why.graph_required")?;
            if !pending.remove(&node.id) {
                continue;
            }
            if decision(step).is_some() || matches!(step.action, WhyAction::SkipRight(_)) {
                decisions.push(node.id);
            } else {
                pending.extend(node.control.iter().chain(&node.data).copied());
            }
        }
        decisions.reverse();
        Ok(WhyViews {
            selected,
            roots,
            decisions,
            layers,
        })
    }
    fn focus_value(&self, focus: &str) -> Result<&Value> {
        if focus == "result" {
            return Ok(&self.actual);
        }
        self.focus_step(focus)?
            .value
            .as_ref()
            .ok_or_else(|| "why.focus_value_omitted".into())
    }
}

pub(super) fn backwards(
    steps: &[WhyStep],
    root: impl Fn(&WhyStep) -> bool,
) -> Result<Vec<&WhyStep>> {
    let mut keep = std::collections::BTreeSet::new();
    let mut out = vec![];
    for step in steps.iter().rev() {
        let node = step.node.as_ref().ok_or("why.graph_required")?;
        if keep.contains(&node.id) || root(step) {
            out.push(step);
            keep.extend(node.data.iter().chain(&node.control).copied());
        }
    }
    out.reverse();
    Ok(out)
}

fn decision(step: &WhyStep) -> Option<(&'static str, usize)> {
    match step.action {
        WhyAction::Branch | WhyAction::Select | WhyAction::Edit(_) => {
            let Some(Value::Bool(v)) = step.value else {
                return None;
            };
            Some((
                match step.action {
                    WhyAction::Branch => "branch",
                    WhyAction::Edit(_) => "edit",
                    _ => "select",
                },
                usize::from(v),
            ))
        }
        WhyAction::Match(i) => Some(("match", i)),
        _ => None,
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct DecisionSite<'a> {
    module: &'a str,
    function: &'a str,
    line: usize,
    path: &'a [(usize, usize)],
    kind: &'static str,
}

fn decision_site(step: &WhyStep) -> Option<(DecisionSite<'_>, usize)> {
    let (kind, outcome) = decision(step)?;
    Some((
        DecisionSite {
            module: &step.module,
            function: &step.function,
            line: step.line,
            path: &step.node.as_ref()?.path,
            kind,
        },
        outcome,
    ))
}

impl Script {
    pub fn why_compare(
        &self,
        left: &str,
        right: &str,
        focus: Option<&str>,
    ) -> Result<WhyComparison> {
        Self::compare_traces(self.why_graph(left)?, self.why_graph(right)?, focus)
    }

    pub fn why_compare_views(
        &self,
        left: &str,
        right: &str,
        focus: Option<&str>,
    ) -> Result<WhyComparison> {
        Self::compare_traces(self.why_selection(left)?, self.why_selection(right)?, focus)
    }

    /// Editor selectors can identify an exact example, even when two examples
    /// have equal inputs and different expectations.
    pub fn why_selection(&self, query: &str) -> Result<Explanation> {
        if let Some(line) = query.strip_prefix('@') {
            self.why_example(line.parse().map_err(|_| "example.unknown")?)
        } else {
            self.why_view(query)
        }
    }

    pub fn why_compare_selections(&self, left: &str, right: &str) -> Result<WhyComparison> {
        self.why_compare_views(left, right, None)
    }

    fn compare_traces(
        left: Explanation,
        right: Explanation,
        focus: Option<&str>,
    ) -> Result<WhyComparison> {
        if left.function != right.function {
            return Err("why.different_functions".into());
        }
        let a = left.slice(focus)?;
        let b = right.slice(focus)?;
        let changed = if let Some(name) = focus {
            if name.starts_with('#') {
                return Err("why.local_event_id".into());
            }
            left.focus_value(name)? != right.focus_value(name)?
        } else {
            left.actual != right.actual || left.after != right.after
        };
        let mut first = None;
        if changed {
            // Align occurrences at a dynamic call site before discarding
            // unrelated decisions. Raw offsets drift when a loop runs longer.
            let selected = |steps: &[&WhyStep]| {
                steps
                    .iter()
                    .filter_map(|s| s.node.as_ref().map(|n| n.id))
                    .collect::<BTreeSet<_>>()
            };
            let (a, b) = (selected(&a), selected(&b));
            let mut sites = BTreeMap::<_, VecDeque<_>>::new();
            for step in &right.steps {
                if let Some((site, outcome)) = decision_site(step) {
                    sites
                        .entry(site)
                        .or_default()
                        .push_back((step.node.as_ref().unwrap().id, outcome));
                }
            }
            for step in &left.steps {
                let Some((site, outcome)) = decision_site(step) else {
                    continue;
                };
                let Some((other_id, other)) = sites.get_mut(&site).and_then(VecDeque::pop_front)
                else {
                    continue;
                };
                let id = step.node.as_ref().unwrap().id;
                if outcome != other && (a.contains(&id) || b.contains(&other_id)) {
                    first = Some((id, other_id));
                    break;
                }
            }
        }
        Ok(WhyComparison {
            left,
            right,
            changed,
            decision: first,
        })
    }
}
