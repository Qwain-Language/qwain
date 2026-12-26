//! Dynamic provenance, only allocated for graph queries. A bit is an event
//! within one bounded execution. IDs are one-based, edges always point back.
use super::*;

const _: () = assert!(STEP_LIMIT <= u128::BITS as usize);

fn ids(mut mask: u128) -> Vec<usize> {
    let mut out = vec![];
    while mask != 0 {
        out.push(mask.trailing_zeros() as usize + 1);
        mask &= mask - 1;
    }
    out
}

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
    pub bits: u128,
    // Preserve independent producers of individual record fields across a
    // constructor, return and binding. A collection is one value.
    fields: Option<Arc<BTreeMap<String, u128>>>,
}

impl Origin {
    fn bits(bits: u128) -> Self {
        Self { bits, fields: None }
    }
    fn merge(&mut self, other: Self) {
        if self.bits == 0 && self.fields.is_none() {
            *self = other;
        } else if other.bits != 0 || other.fields.is_some() {
            self.bits |= other.bits;
            self.fields = None;
        }
    }
    pub fn field(&self, name: &str) -> Self {
        Self::bits(
            self.fields
                .as_ref()
                .and_then(|v| v.get(name))
                .copied()
                .unwrap_or(self.bits),
        )
    }
    pub fn record(fields: BTreeMap<String, u128>) -> Self {
        let bits = fields.values().fold(0, |all, v| all | v);
        Self {
            bits,
            fields: Some(Arc::new(fields)),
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
    control: u128,
    stack: Vec<Context>,
    returned: Origin,
    pub writes: BTreeMap<String, Origin>,
    pub committed: BTreeMap<String, u128>,
    pub receiver: Origin,
}

#[derive(Default)]
pub(crate) struct Graph {
    calls: usize,
    frames: Vec<Frame>,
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
        let fallback = Origin::bits(context.result.bits);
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
    pub fn construct(&mut self, params: &[Param], args: &Args) {
        if self.frames.is_empty() || self.context().args.is_none() || params.len() != args.len() {
            return;
        }
        let fields = self
            .args(params, args, false)
            .into_iter()
            .map(|(k, origin)| (k, origin.bits))
            .collect();
        self.replace(Origin::record(fields));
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
            frame.control = parent.control;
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
        let f = self.frame();
        let node = WhyNode {
            id,
            call: f.call,
            data: ids(source.bits),
            control: ids(f.control),
            path: f.path.clone(),
        };
        let mut output = Origin::bits(1_u128 << (id - 1));
        if matches!(value, Value::Record(..)) {
            output.fields = source.fields.map(|fields| {
                if f.control == 0 {
                    fields
                } else {
                    Arc::new(
                        fields
                            .iter()
                            .map(|(k, v)| (k.clone(), v | f.control))
                            .collect(),
                    )
                }
            });
        }
        self.replace(output);
        node
    }
    pub fn returned(&mut self) {
        let value = self.current();
        self.frame().returned = value;
    }
    pub fn push_control(&mut self) -> u128 {
        let guard = self.current().bits;
        self.add_control(guard)
    }
    pub fn add_control(&mut self, guard: u128) -> u128 {
        let f = self.frame();
        let prev = f.control;
        f.control |= guard;
        prev
    }
    pub fn restore_control(&mut self, control: u128) {
        self.frame().control = control
    }
    pub fn remember_write(&mut self, field: &str) {
        let value = self.current();
        self.frame().writes.insert(field.into(), value);
    }
    pub fn field_source(&mut self, field: &str) -> bool {
        let f = self.frame();
        let written = f.writes.get(field);
        let mut value = f.receiver.field(field);
        value.bits |= written.unwrap_or(&f.returned).bits;
        let explicit = written.is_some();
        self.replace(value);
        explicit
    }
    pub fn committed(&mut self, field: &str) {
        let bits = self.current().bits;
        self.frame().committed.insert(field.into(), bits);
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
                WhyAction::Input(k) | WhyAction::Bind(k) | WhyAction::Assign(k) => k,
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
        WhyAction::Branch | WhyAction::Select => {
            let Some(Value::Bool(v)) = step.value else {
                return None;
            };
            Some((
                if step.action == WhyAction::Branch {
                    "branch"
                } else {
                    "select"
                },
                usize::from(v),
            ))
        }
        WhyAction::Match(i) => Some(("match", i)),
        _ => None,
    }
}

fn same_site(a: &WhyStep, b: &WhyStep) -> bool {
    a.module == b.module
        && a.function == b.function
        && a.line == b.line
        && a.node
            .as_ref()
            .zip(b.node.as_ref())
            .is_some_and(|(x, y)| x.path == y.path)
        && decision(a).map(|d| d.0) == decision(b).map(|d| d.0)
}

impl Script {
    pub fn why_compare(
        &self,
        left: &str,
        right: &str,
        focus: Option<&str>,
    ) -> Result<WhyComparison> {
        let left = self.why_graph(left)?;
        let right = self.why_graph(right)?;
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
            for (i, s) in left.steps.iter().enumerate() {
                let Some((_, outcome)) = decision(s) else {
                    continue;
                };
                let occurrence = left.steps[..i].iter().filter(|t| same_site(s, t)).count();
                let Some(t) = right
                    .steps
                    .iter()
                    .filter(|t| same_site(s, t))
                    .nth(occurrence)
                else {
                    continue;
                };
                let relevant =
                    a.iter().any(|v| std::ptr::eq(*v, s)) || b.iter().any(|v| std::ptr::eq(*v, t));
                if relevant && decision(t).is_some_and(|(_, other)| other != outcome) {
                    first = Some((s.node.as_ref().unwrap().id, t.node.as_ref().unwrap().id));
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
