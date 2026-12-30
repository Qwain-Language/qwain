//! Distinguish two implementations which already pass the same examples.
//! Ask for one scalar, without exposing either candidate's vote.
use super::{
    project::Snapshot, with_stack, Block, ExampleResult, Expr, Function, Param, RepairMode, Result,
    Script, Stmt, Value, Vm,
};

use super::question::{scalar_literal as literal, MAX_PROBE_PAIRS as PROBE_LIMIT};

const WIDTH_LIMIT: usize = 32;

/// Only literals can become the missing value in a confirmed example.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum BehaviorAnswer {
    Int(i64),
    Bool(bool),
}

impl From<i64> for BehaviorAnswer {
    fn from(n: i64) -> Self {
        Self::Int(n)
    }
}

impl From<bool> for BehaviorAnswer {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl std::fmt::Display for BehaviorAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int(n) => n.fmt(f),
            Self::Bool(b) => b.fmt(f),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Input {
    args: Vec<Value>,
    receiver: Option<Value>,
}

pub struct BehaviorQuestion {
    snapshots: [String; 2],
    function: String,
    input: Input,
    field: Option<String>,
    example: String,
    votes: [BehaviorAnswer; 2],
}

// Formatting the question for a client must not leak votes or source text.
impl std::fmt::Debug for BehaviorQuestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BehaviorQuestion")
            .field("function", &self.function)
            .field("field", &self.field)
            .field("example", &self.example)
            .finish_non_exhaustive()
    }
}

impl BehaviorQuestion {
    pub fn function(&self) -> &str {
        &self.function
    }
    pub fn args(&self) -> &[Value] {
        &self.input.args
    }
    pub fn receiver(&self) -> Option<&Value> {
        self.input.receiver.as_ref()
    }
    /// None means that the unknown is the return value.
    pub fn field(&self) -> Option<&str> {
        self.field.as_deref()
    }
    /// Complete example with one hole, including any agreed state changes.
    pub fn example(&self) -> &str {
        &self.example
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BehaviorSide {
    Left,
    Right,
}

#[derive(Debug)]
pub struct BehaviorDecision {
    /// Left source with the answer inserted, even when both versions fail.
    pub requirements: String,
    pub example: String,
    pub candidate: Option<(BehaviorSide, String)>,
}

struct Observation {
    result: Value,
    receiver: Option<Value>,
}

/// Keep both dependency graphs with the question. The caller's source can
/// be identical on both sides even when an imported function behaves differently.
pub struct ProjectQuestion {
    sides: [Snapshot; 2],
    path: String,
    question: BehaviorQuestion,
    total: usize,
}

mod audit;
pub use audit::{
    AuditReport, AuditedFunction, ContractSuggestions, ContractWitness, Finding, ObservedCall,
    RejectedResult, SharedAudit,
};
mod gaps;
mod mutations;
pub use mutations::{
    Mutation, MutationCaller, MutationCounts, MutationDecision, MutationImpact, MutationOutcome,
    MutationPair, MutationReport, MutationSearch, MutationWitness, PairPrompt, PairRepair,
};
mod requirement;
mod selection;
pub use gaps::{Gap, GapReport};
pub use requirement::{ExampleQuestion, Requirement};
pub use selection::{RepairSelection, MAX_REPAIRS};

impl Snapshot {
    fn check_caller(
        &self,
        path: &str,
        source: &str,
        expected: usize,
    ) -> Result<Vec<ExampleResult>> {
        let revised = self.with_source(path, source)?;
        let mut caller = Vec::new();
        let mut total = 0;
        for (file, script) in revised.files() {
            let rows = script.test_typed_all().map_err(|e| format!("{file}:{e}"))?;
            total += rows.len();
            if file == path {
                caller = rows;
            } else if rows.iter().any(|r| !r.passed()) {
                return Err("question.survivors_changed".into());
            }
        }
        if total != expected {
            return Err("question.survivors_changed".into());
        }
        Ok(caller)
    }

    /// Replay two single-expression repairs against one failing example.
    /// Only the module containing that example can receive the new requirement.
    pub fn compare_repairs(
        &self,
        path: &str,
        line: usize,
        function: &str,
        proposals: [RepairMode<'_>; 2],
    ) -> Result<ProjectQuestion> {
        let mut guards = Vec::new();
        let mut checked = |mode| {
            let RepairMode::Check {
                path: file,
                target,
                replacement,
            } = mode
            else {
                return Err("repair.proposal_required".to_owned());
            };
            let report = self.repair(path, line, mode)?;
            let revised = self.replace_expression(file, target, replacement)?;
            // A caller can have no branches at all. Look at the edited
            // function's parsed guards, even when it lives several imports away.
            let site = report
                .sites
                .iter()
                .find(|s| s.replacement.is_some())
                .ok_or("repair.outside_slice")?;
            let edited = revised
                .file(file)?
                .functions
                .get(&site.function)
                .ok_or("question.function")?;
            with_stack(|| {
                guard_literals(&edited.body, &mut guards);
                Ok(())
            })?;
            Ok((revised, report.total))
        };
        let (left, total) = checked(proposals[0])?;
        let (right, _) = checked(proposals[1])?;
        let question = left
            .file(path)?
            .distinguish_with(right.file(path)?, function, guards)?;
        Ok(ProjectQuestion {
            sides: [left, right],
            path: path.into(),
            question,
            total,
        })
    }
}

impl ProjectQuestion {
    pub fn question(&self) -> &BehaviorQuestion {
        &self.question
    }

    /// The returned sources are the caller only. The side identifies the
    /// already checked expression to apply, possibly in a different module.
    pub fn confirm(&self, answer: impl Into<BehaviorAnswer>) -> Result<(BehaviorDecision, usize)> {
        let [left, right] = &self.sides;
        let path = self.path.as_str();
        let check = |side, source: &str| {
            let base = match side {
                BehaviorSide::Left => left,
                BehaviorSide::Right => right,
            };
            base.check_caller(path, source, self.total + 1)
        };
        let decision = left.file(path)?.confirm_with(
            right.file(path)?,
            &self.question,
            answer.into(),
            check,
        )?;
        Ok((decision, self.total + 1))
    }
}

impl Script {
    /// Is this declaration eligible for a search? A search may still find no difference.
    pub fn can_distinguish(&self, name: &str) -> bool {
        self.behavior_function(name).is_ok()
    }

    /// Search near examples, including pairs in the opposite argument order.
    pub fn distinguish(&self, other: &Self, name: &str) -> Result<BehaviorQuestion> {
        self.distinguish_with(other, name, Vec::new())
    }

    fn example_properties(&self) -> impl Iterator<Item = (&str, &Expr)> {
        self.local_functions()
            .filter_map(|f| Some((f.name.as_str(), &f.example_where.as_ref()?.expr)))
    }

    fn distinguish_with(
        &self,
        other: &Self,
        name: &str,
        mut guards: Vec<i64>,
    ) -> Result<BehaviorQuestion> {
        let f = self.behavior_function(name)?;
        let g = other.behavior_function(name)?;
        let signature = |s: &Script, f: &Function| {
            let params = |ps: &[Param]| {
                ps.iter()
                    .map(|p| {
                        (
                            p.name.clone(),
                            s.resolve_alias(&p.ty).to_owned(),
                            p.default.is_some(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            (
                params(&f.params),
                s.resolve_alias(&f.result).to_owned(),
                name.split_once('.')
                    .map(|(owner, _)| params(&s.records[owner])),
            )
        };
        if signature(self, f) != signature(other, g) {
            return Err("behavior.signature".into());
        }
        if self.example_properties().ne(other.example_properties()) {
            return Err("behavior.examples_changed".into());
        }
        let rows = self.test()?;
        let right = other.test()?;
        if rows.len() != right.len()
            || rows
                .iter()
                .zip(&right)
                .any(|(a, b)| !same_requirement(a, b))
        {
            return Err("behavior.examples_changed".into());
        }
        if rows.iter().chain(&right).any(|r| !r.passed()) {
            return Err("behavior.failing_example".into());
        }
        let seeds: Vec<_> = rows
            .into_iter()
            .filter(|r| r.function == name)
            .map(|r| Input {
                args: r.inputs,
                receiver: r.receiver,
            })
            .collect();
        with_stack(|| {
            let mut left = Budget::new(self);
            let mut right = Budget::new(other);
            let mut ambiguous = false;
            let mut seen = Vec::new();
            // All probes share the same limit and VM budgets.
            guard_literals(&f.body, &mut guards);
            guard_literals(&g.body, &mut guards);
            for input in probe_inputs(self, f, &seeds, &guards) {
                if seen.len() == PROBE_LIMIT {
                    break;
                }
                if seeds.contains(&input) || seen.contains(&input) {
                    continue;
                }
                seen.push(input.clone());
                let Some(a) = left.run(name, &input)? else {
                    continue;
                };
                let Some(b) = right.run(name, &input)? else {
                    continue;
                };
                if a.result == b.result && a.receiver == b.receiver {
                    continue;
                }
                if let Some((field, votes)) = single_difference(&a, &b) {
                    let example = input.render(&a, field.as_deref());
                    return Ok(BehaviorQuestion {
                        snapshots: [self.source.clone(), other.source.clone()],
                        function: name.into(),
                        input,
                        field,
                        example,
                        votes,
                    });
                }
                ambiguous = true;
            }
            Err(if ambiguous {
                "behavior.ambiguous"
            } else {
                "behavior.no_witness"
            }
            .into())
        })
    }

    /// Rebuild both sources with the confirmed requirement. Never assume
    /// either choice was correct, even if both previously passed their tests.
    pub fn confirm(
        &self,
        other: &Self,
        question: &BehaviorQuestion,
        answer: impl Into<BehaviorAnswer>,
    ) -> Result<BehaviorDecision> {
        self.confirm_with(other, question, answer.into(), |_, source| {
            Script::parse(source)?.test()
        })
    }

    fn confirm_with(
        &self,
        other: &Self,
        question: &BehaviorQuestion,
        answer: BehaviorAnswer,
        check: impl Fn(BehaviorSide, &str) -> Result<Vec<ExampleResult>>,
    ) -> Result<BehaviorDecision> {
        if self.source != question.snapshots[0] || other.source != question.snapshots[1] {
            return Err("question.stale_revision".into());
        }
        let name = question.function();
        self.ensure_answer(name, question.field(), answer)?;
        let example = question.example.replace('?', &answer.to_string());
        let requirements = self.insert_example(name, &example)?;
        let alternative = other.insert_example(name, &example)?;
        let mut candidate = None;
        for ((side, source), vote) in [
            (BehaviorSide::Left, &requirements),
            (BehaviorSide::Right, &alternative),
        ]
        .into_iter()
        .zip(question.votes)
        {
            let rows = check(side, source)?;
            let added = rows
                .iter()
                .rfind(|row| row.function == name)
                .ok_or("behavior.missing_example")?;
            if rows.iter().filter(|row| row.function == name).count()
                != self.functions[name].examples.len() + 1
                || added.inputs != question.input.args
                || added.receiver != question.input.receiver
                || added.passed() != (answer == vote)
                || rows.iter().any(|r| !r.passed() && r.line != added.line)
            {
                return Err("question.survivors_changed".into());
            }
            if added.passed() {
                candidate = Some((side, source.clone()));
            }
        }
        Ok(BehaviorDecision {
            requirements,
            example,
            candidate,
        })
    }

    fn ensure_answer(&self, name: &str, field: Option<&str>, answer: BehaviorAnswer) -> Result<()> {
        let ty = match field {
            None => &self.functions[name].result,
            Some(field) => {
                let owner = name.split_once('.').ok_or("behavior.field")?.0;
                &self.records[owner]
                    .iter()
                    .find(|p| p.name == field)
                    .ok_or("behavior.field")?
                    .ty
            }
        };
        let value = match answer {
            BehaviorAnswer::Int(n) => Value::Int(n),
            BehaviorAnswer::Bool(b) => Value::Bool(b),
        };
        self.ensure(ty, &value)
    }

    // A single passing candidate has no opponent. Suggest one missing
    // example at two known thresholds, without calling the edited code
    // or assuming that swapping parameters preserves its result.
    pub(super) fn missing_swap<'a>(
        &self,
        name: &str,
        rows: impl Iterator<Item = &'a ExampleResult>,
    ) -> Option<String> {
        let f = self.behavior_function(name).ok()?;
        if name.contains('.')
            || f.params.len() != 2
            || f.params.iter().any(|p| self.resolve_alias(&p.ty) != "int")
        {
            return None;
        }
        let mut guards = Vec::new();
        guard_literals(&f.body, &mut guards);
        let pairs: Vec<_> = rows
            .filter(|r| r.function == name)
            .filter_map(|r| int_pair(&r.inputs))
            .collect();
        for &(a, b) in &pairs {
            if at_boundaries(a, b, &guards) && !pairs.contains(&(b, a)) {
                return Some(format!("({b}, {a}) => ?"));
            }
        }
        None
    }

    fn behavior_function(&self, name: &str) -> Result<&Function> {
        let f = self.functions.get(name).ok_or("question.function")?;
        if !self.is_local(f) || f.aggregate || name == "main" || !f.effects.is_empty() {
            return Err("behavior.unsupported".into());
        }
        if f.examples.is_empty() {
            return Err("example.none".into());
        }
        let fields = if let Some((owner, _)) = name.split_once('.') {
            self.records
                .get(owner)
                .ok_or("behavior.receiver")?
                .as_slice()
        } else {
            &[]
        };
        let scalar = |ty: &str| matches!(ty, "int" | "bool") || ty.starts_with("int in ");
        let result = self.resolve_alias(&f.result);
        if !scalar(result)
            || f.params
                .iter()
                .chain(fields)
                .any(|p| !scalar(self.resolve_alias(&p.ty)))
        {
            return Err("behavior.unsupported_type".into());
        }
        if f.params.len() + fields.len() > WIDTH_LIMIT {
            return Err("behavior.width".into());
        }
        Ok(f)
    }
}

fn same_requirement(a: &ExampleResult, b: &ExampleResult) -> bool {
    a.function == b.function
        && a.inputs == b.inputs
        && a.receiver == b.receiver
        && a.expected == b.expected
        && a.expected_receiver == b.expected_receiver
}

// A failure may leave a partially evaluated frame. Reuse just the remaining
// step and memory allowance, across all probes on one side of the search.
struct Budget<'a> {
    script: &'a Script,
    steps: usize,
    bytes: usize,
}

impl<'a> Budget<'a> {
    fn new(script: &'a Script) -> Self {
        let vm = Vm::new(script, &[], None);
        Self {
            script,
            steps: vm.steps,
            bytes: vm.bytes_left,
        }
    }

    fn run(&mut self, name: &str, input: &Input) -> Result<Option<Observation>> {
        let mut vm = Vm::new(self.script, &[], None);
        vm.steps = self.steps;
        vm.bytes_left = self.bytes;
        let mut receiver = input.receiver.clone();
        let result = vm.call(
            name,
            input.args.iter().cloned().map(|v| (None, v)).collect(),
            receiver.as_mut(),
        );
        self.steps = vm.steps;
        self.bytes = vm.bytes_left;
        match result {
            Ok(result) => Ok(Some(Observation { result, receiver })),
            Err(e) if e.starts_with("limit.") => Err(e),
            // Outside the declared range, failed contract, division by zero, etc.
            Err(_) => Ok(None),
        }
    }
}

fn single_difference(
    a: &Observation,
    b: &Observation,
) -> Option<(Option<String>, [BehaviorAnswer; 2])> {
    let mut diff = None;
    let mut update = |name: Option<&str>, x: &Value, y: &Value| {
        if x != y {
            let votes = match (x, y) {
                (Value::Int(a), Value::Int(b)) => {
                    [BehaviorAnswer::Int(*a), BehaviorAnswer::Int(*b)]
                }
                (Value::Bool(a), Value::Bool(b)) => {
                    [BehaviorAnswer::Bool(*a), BehaviorAnswer::Bool(*b)]
                }
                _ => return None,
            };
            if diff.is_some() {
                return None;
            }
            diff = Some((name.map(str::to_owned), votes));
        }
        Some(())
    };
    update(None, &a.result, &b.result)?;
    if let (Some(Value::Record(_, left)), Some(Value::Record(_, right))) =
        (&a.receiver, &b.receiver)
    {
        for ((name, x), (_, y)) in left.iter().zip(right) {
            update(Some(name), x, y)?;
        }
    }
    diff
}

// Read the parsed condition, not numbers from comments, test answers or the
// alternate branch's result. Signed constants are already i64 in the AST.
fn guard_literals(block: &Block, out: &mut Vec<i64>) {
    fn collect(e: &Expr, out: &mut Vec<i64>) {
        if out.len() >= WIDTH_LIMIT {
            return;
        }
        match e {
            Expr::Int(n) if !out.contains(n) => out.push(*n),
            Expr::Group(e) | Expr::Unary(_, e) => collect(e, out),
            Expr::Binary(a, _, b) => {
                collect(a, out);
                collect(b, out);
            }
            Expr::Compare(a, rest) => {
                collect(a, out);
                for (_, e) in rest {
                    collect(e, out);
                }
            }
            Expr::Range(a, b, _) => {
                collect(a, out);
                if let Some(b) = b {
                    collect(b, out);
                }
            }
            _ => {}
        }
    }
    // A boolean expression is already a decision, even without an "if".
    // Keep literal return values and arithmetic-only assignments out of the list.
    fn decision(value: &Expr, out: &mut Vec<i64>) {
        match value.ungrouped() {
            Expr::If(test, yes, no) => {
                collect(test, out);
                decision(yes, out);
                decision(no, out);
            }
            Expr::Compare(..) => collect(value, out),
            Expr::Unary(op, inner) if op == "not" => decision(inner, out),
            Expr::Binary(x, op, y) if op == "and" || op == "or" => {
                decision(x, out);
                decision(y, out);
            }
            _ => {}
        }
    }
    for statement in block {
        match &statement.kind {
            Stmt::If(test, yes, no) => {
                collect(test, out);
                guard_literals(yes, out);
                guard_literals(no, out);
            }
            Stmt::While(spec) => {
                collect(&spec.test, out);
                guard_literals(&spec.body, out);
                guard_literals(&spec.otherwise, out);
            }
            Stmt::For(_, _, body) | Stmt::BindBlock(_, _, body) | Stmt::Each(body) => {
                guard_literals(body, out)
            }
            Stmt::Let { value, .. } | Stmt::Assign(_, value) | Stmt::Return(value, _) => {
                decision(value, out)
            }
            Stmt::Match(_, arms) => {
                for (_, guard, body) in arms {
                    if let Some(condition) = guard {
                        collect(&condition.expr, out);
                    }
                    guard_literals(body, out);
                }
            }
            _ => {}
        }
    }
}

fn int_pair(args: &[Value]) -> Option<(i64, i64)> {
    match args {
        [Value::Int(a), Value::Int(b)] if a != b => Some((*a, *b)),
        _ => None,
    }
}

fn at_boundaries(a: i64, b: i64, guards: &[i64]) -> bool {
    guards.contains(&a) && guards.contains(&b)
}

// Prioritize a reversed pair at two guard literals. Try other reversals
// after local neighbors. Never exchange arguments with receiver fields.
// Budget::run checks each parameter's range and any contracts on both sides.
fn probe_inputs<'a>(
    script: &'a Script,
    f: &'a Function,
    seeds: &'a [Input],
    guards: &'a [i64],
) -> impl Iterator<Item = Input> + 'a {
    let swaps = move |boundary: bool| {
        seeds.iter().filter_map(move |seed| {
            let (a, b) = int_pair(&seed.args)?;
            if at_boundaries(a, b, guards) != boundary {
                return None;
            }
            let mut next = seed.clone();
            next.args.swap(0, 1);
            Some(next)
        })
    };
    swaps(true)
        .chain(seeds.iter().flat_map(|seed| seed.neighbors(None)))
        .chain(swaps(false))
        .chain(
            guards
                .iter()
                .flat_map(move |&n| seeds.iter().flat_map(move |seed| seed.neighbors(Some(n)))),
        )
        .take(PROBE_LIMIT)
        // A neighbor outside the declared range cannot be a witness. Don't
        // let it displace the last legal point of a small finite domain.
        .filter(move |input| {
            f.params
                .iter()
                .zip(&input.args)
                .all(|(param, value)| script.ensure(&param.ty, value).is_ok())
        })
        .chain(interior(script, f))
}

// Changing just one coordinate of an example can miss an entire decision
// boundary. Spend the remaining probes on joint inputs, without broadening
// the search to unbounded integers or inventing a method receiver.
fn interior(script: &Script, f: &Function) -> impl Iterator<Item = Input> {
    let ranges = f
        .params
        .iter()
        .map(|p| {
            let text = script.resolve_alias(&p.ty).strip_prefix("int in ")?;
            if text.ends_with("..") {
                return None;
            }
            let (lo, end) = super::types::bounds(text).ok()?;
            Some((lo, end - i128::from(lo)))
        })
        .collect::<Option<Vec<_>>>();
    let ranges = ranges.unwrap_or_default();
    let size = ranges
        .iter()
        .fold(1i128, |n, (_, width)| n.saturating_mul(*width));
    let small = size <= PROBE_LIMIT as i128;
    let count = if f.name.contains('.') || ranges.is_empty() || (!small && ranges.len() > 2) {
        0
    } else {
        size.min(PROBE_LIMIT as i128) as usize
    };
    (0..count).map(move |index| {
        let mut cell = index as i128;
        let args = ranges
            .iter()
            .enumerate()
            .map(|(axis, &(lo, width))| {
                let offset = if small {
                    let position = cell % width;
                    cell /= width;
                    position
                } else {
                    // Halton points in bases 2 and 3. Integer arithmetic also works
                    // for a range spanning both ends of i64.
                    let base = 2 + axis as i128;
                    let (mut n, mut numerator, mut denominator) = (cell + 1, 0, 1);
                    while n > 0 {
                        numerator = numerator * base + n % base;
                        denominator *= base;
                        n /= base;
                    }
                    width * numerator / denominator
                };
                Value::Int((i128::from(lo) + offset) as i64)
            })
            .collect();
        Input {
            args,
            receiver: None,
        }
    })
}

impl Input {
    fn neighbors(&self, boundary: Option<i64>) -> Vec<Self> {
        let fields = match &self.receiver {
            Some(Value::Record(_, fields)) => fields.as_slice(),
            _ => &[],
        };
        let mut inputs = vec![];
        for (i, v) in self
            .args
            .iter()
            .chain(fields.iter().map(|(_, v)| v))
            .enumerate()
        {
            let mut push = |value| {
                if *v == value {
                    return;
                }
                let mut next = self.clone();
                if let Some(arg) = next.args.get_mut(i) {
                    *arg = value;
                } else if let Some(Value::Record(_, fields)) = &mut next.receiver {
                    fields[i - self.args.len()].1 = value;
                }
                inputs.push(next);
            };
            if let Some(n) = boundary {
                if matches!(v, Value::Int(_)) {
                    push(Value::Int(n));
                }
                continue;
            }
            match v {
                Value::Bool(b) => push(Value::Bool(!b)),
                Value::Int(n) => {
                    for value in [Some(1), Some(0), n.checked_sub(1), n.checked_add(1)]
                        .into_iter()
                        .flatten()
                    {
                        push(Value::Int(value));
                    }
                }
                _ => unreachable!("checked scalar signature"),
            }
        }
        inputs
    }

    fn render(&self, outcome: &Observation, field: Option<&str>) -> String {
        let args = match self.args.as_slice() {
            [one] => literal(one),
            many => format!(
                "({})",
                many.iter().map(literal).collect::<Vec<_>>().join(", ")
            ),
        };
        let mut text = String::new();
        if let (Some(Value::Record(owner, before)), Some(Value::Record(_, after))) =
            (&self.receiver, &outcome.receiver)
        {
            let fields = before
                .iter()
                .map(|(k, v)| format!("{k}: {}", literal(v)))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("{owner}({fields}):\n\t"));
            let expected = if field.is_none() {
                "?".into()
            } else {
                literal(&outcome.result)
            };
            text.push_str(&format!("{args} => {expected}"));
            for ((k, v), (_, updated)) in before.iter().zip(after) {
                if field == Some(k) {
                    text.push_str(&format!("\n\t\t{k}: ?"));
                } else if v != updated {
                    text.push_str(&format!("\n\t\t{k}: {}", literal(updated)));
                }
            }
        } else {
            text.push_str(&format!("{args} => ?"));
        }
        text
    }
}
