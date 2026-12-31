//! Source interpreter for the executable script subset. Pure predicate editing
//! continues to use the small checked representation in the session module.
use std::collections::BTreeMap;
use std::sync::Arc;

mod behavior;
mod bindings;
mod block;
mod bytes;
pub use bytes::{ByteOp, Bytes};
mod calls;
mod channel;
pub use channel::{HostError, FRAME_BYTES, SIGNATURE_BYTES};
mod check;
mod choices;
mod contracts;
mod diagnose;
mod dictionary;
pub mod editor;
mod eval;
mod execute;
mod expr;
mod fold;
mod json;
mod list;
pub use list::Items;
mod modules;
mod parse;
mod predicate;
mod profile;
pub mod project;
mod properties;
mod question;
mod reduce;
mod stream;
mod targets;
pub mod typed;
mod types;
mod why;
pub use behavior::{
    AuditReport, AuditedFunction, BehaviorAnswer, BehaviorDecision, BehaviorQuestion, BehaviorSide,
    ContractSuggestions, ContractWitness, ExampleQuestion, Finding, Gap, GapReport, Mutation,
    MutationCaller, MutationCounts, MutationDecision, MutationImpact, MutationOutcome,
    MutationPair, MutationReport, MutationSearch, MutationWitness, ObservedCall, PairPrompt,
    PairRepair, ProjectQuestion, RejectedResult, RepairSelection, Requirement, SharedAudit,
    MAX_REPAIRS,
};
pub use choices::{Alternative, ComparisonChoices, Probe};
pub use contracts::{compare_contracts, Compatibility, ContractComparison};
pub use diagnose::{Diagnosis, PredicateCases, Preview, TracedCase};
pub use dictionary::Entries;
use expr::expr;
pub use modules::MAX_MODULE_FILES;
pub use predicate::{ComparisonSite, Observation, Predicate};
use profile::Charge;
pub use profile::{MemoryLine, MemoryProfile, MemoryScope};
pub use properties::ExampleConflict;
pub use question::{ComparisonDecision, ComparisonQuestion};
pub use targets::{ExpressionTarget, ExpressionTargets};
pub use why::{
    Explanation, RankedSite, Repair, RepairImpact, RepairMode, RepairObservation, RepairProposal,
    RepairSite, RepairTrace, RepairTrial, WhyAction, WhyComparison, WhyEdit, WhyField, WhyNode,
    WhyOperation, WhyRanking, WhyStep, WhyViews,
};

type Result<T> = std::result::Result<T, String>;
type Args = Vec<(Option<String>, Value)>;
type Fields = Vec<(String, Value)>;

// Keep the source interpreter, typed call graph and typed frames in sync.
const MAX_CALL_DEPTH: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Unit,
    Int(i64),
    Bool(bool),
    Str(String),
    Bytes(Bytes),
    List(Items),
    Tuple(Vec<Value>),
    Dict(Entries),
    Record(String, Fields),
    Variant(String, Vec<Value>),
    Range(i64, Option<i64>, bool),
}

#[derive(Clone, Debug, PartialEq)]
enum Arg {
    Pos(Expr),
    Named {
        key: String,
        value: Expr,
        /// Explicit addition to a record, distinct from an override.
        add: bool,
        /// Block fields have their own physical line.
        line: Option<usize>,
    },
    Spread(Expr),
}

impl Arg {
    fn value(&self) -> &Expr {
        match self {
            Self::Pos(e) | Self::Spread(e) | Self::Named { value: e, .. } => e,
        }
    }

    fn located(&self, message: String) -> String {
        match self {
            Self::Named { line: Some(n), .. }
                if !message.starts_with(|c: char| c.is_ascii_digit()) =>
            {
                format!("{n} {message}")
            }
            _ => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Group(Box<Expr>),
    Int(i64),
    Bool(bool),
    Str(String),
    Name(String),
    List(Vec<Expr>),
    Tuple(Vec<Expr>),
    Dict,
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Arg>),
    Unary(String, Box<Expr>),
    Binary(Box<Expr>, String, Box<Expr>),
    Compare(Box<Expr>, Vec<(String, Expr)>),
    Range(Box<Expr>, Option<Box<Expr>>, bool),
    Cast(Box<Expr>, String),
    Each(String, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    DictFor(Vec<String>, Vec<Expr>, Box<Expr>, Box<Expr>),
}

impl Expr {
    fn ungrouped(&self) -> &Self {
        let mut expr = self;
        while let Self::Group(inner) = expr {
            expr = inner;
        }
        expr
    }

    fn is_runtime_args(&self) -> bool {
        matches!(self, Self::Field(base, field) if field == "args"
            && matches!(&**base, Self::Name(root) if root == "runtime"))
    }
}

#[derive(Clone, Debug)]
struct Line {
    no: usize,
    depth: usize,
    text: String,
}
#[derive(Clone, Debug, PartialEq)]
enum Pattern {
    Bind(String),
    Rest(String),
    Wild,
    Literal(Expr),
    Variant(String, Vec<Pattern>),
}
#[derive(Clone, Debug, PartialEq)]
enum Fallback {
    Return(Option<Expr>),
    Value(Expr),
}
type Block = Vec<Statement>;
#[derive(Clone, Debug, PartialEq)]
struct Statement {
    line: usize,
    kind: Stmt,
}
/// An operand on its own source line, such as a match guard or an updated
/// field. It belongs to its parent statement and costs no extra step.
#[derive(Clone, Debug, PartialEq)]
struct LocatedExpr {
    line: usize,
    expr: Expr,
}
#[derive(Clone, Debug, PartialEq)]
struct While {
    pattern: Option<Pattern>,
    test: Expr,
    limit: Option<Expr>,
    body: Block,
    otherwise: Block,
}

#[derive(Clone, Debug, PartialEq)]
enum Stmt {
    Let {
        mutable: bool,
        names: Vec<Pattern>,
        ty: Option<String>,
        value: Expr,
        fallback: Option<Fallback>,
    },
    BindBlock(String, String, Block),
    Assign(Expr, Expr),
    Return(Expr, Vec<(String, LocatedExpr)>),
    If(Expr, Block, Block),
    For(Vec<String>, Vec<Expr>, Block),
    While(Box<While>),
    Break(Option<Expr>),
    Continue,
    Match(Expr, Vec<(Pattern, Option<LocatedExpr>, Block)>),
    Edit(Expr, String, Block, Block),
    Expr(Expr),
    Fields(Vec<Arg>),
    Each(Block),
}

#[derive(Default)]
struct Env {
    origins: BTreeMap<String, why::graph::Origin>,
    vars: BTreeMap<String, Value>,
    mutable: std::collections::BTreeSet<String>,
    types: BTreeMap<String, String>,
    // A branch that only assigns to outer variables needs no undo records.
    scopes: Vec<Option<LocalScope>>,
    aggregate: Option<(String, Items)>,
    bound_guards: Option<Arc<check::GuardSites>>,
}

// A single fresh name needs no tree or saved value. Keep the scope
// stack small even for deeply nested blocks without declarations.
#[derive(Default)]
struct LocalScope {
    fresh: Option<String>,
    others: BTreeMap<String, Option<Binding>>,
}

struct Binding(Value, bool, Option<String>, Option<why::graph::Origin>);

pub use stream::{FileHost, MemoryFailure, StepFailure, Usage};

/// Select the evaluator before starting main. Neither mode retries a
/// failed program, since the host may already have observed its effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Source,
    Typed,
}

enum PendingSave {
    Text(String),
    Binary(Bytes),
}

// Optional source-VM hook for calls made by an example's implementation.
// Parameters have already been bound in the defining module.
trait CallObserver {
    fn observe(&mut self, module: &str, function: &Function, env: &Env);
}

struct Vm<'a> {
    program: &'a Script,
    steps: usize,
    bytes_left: usize,
    depth: usize,
    eval_depth: usize,
    line: usize,
    standard_call: Option<(&'static str, usize)>,
    args: &'a [String],
    output: String,
    pending_save: Option<(String, PendingSave)>,
    host: Option<&'a mut dyn FileHost>,
    streams: stream::Budget,
    usage: Usage,
    memory_failure: Option<MemoryFailure>,
    profile: Option<Box<profile::Collector<'a>>>,
    in_main: bool,
    main_return_line: Option<usize>,
    trace: Option<Box<why::Recorder>>,
    dependencies: Option<project::Dependencies>,
    call_observer: Option<&'a mut dyn CallObserver>,
    // Diagnostic only. A failed postcondition must still abort execution.
    rejected: Option<(usize, BehaviorAnswer)>,
    // Per-run specialization, keyed by module, declaration and record.
    guards: BTreeMap<(&'a str, usize, usize), Arc<check::GuardSites>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Param {
    name: String,
    ty: String,
    default: Option<Expr>,
}

#[derive(Debug)]
struct Function {
    line: usize,
    name: String,
    params: Vec<Param>,
    result: String,
    effects: Vec<String>,
    contracts: Vec<Expr>,
    // Keep only the written condition for diagnostics, excluding parameter defaults.
    contract_text: Option<String>,
    example_where: Option<Box<LocatedExpr>>,
    examples: Vec<Example>,
    body: Block,
    aggregate: bool,
    generic_item: bool,
    constraint: Option<String>,
    empty_none: bool,
    standard: Option<&'static str>,
    exported: bool,
}

impl Function {
    fn body_result(&self) -> &str {
        if self.empty_none {
            &self.result["Option[".len()..self.result.len() - 1]
        } else {
            &self.result
        }
    }
}

#[derive(Debug, PartialEq)]
struct Example {
    line: usize,
    receiver: Option<Expr>,
    args: Expr,
    expected: Expr,
    changes: Vec<(String, LocatedExpr)>,
}

/// One parsed module with the definitions needed by its imports.
#[derive(Debug, Default)]
pub struct Script {
    source: String,
    module: String,
    imports: BTreeMap<String, Arc<Script>>,
    functions: BTreeMap<String, Arc<Function>>,
    field_contracts: BTreeMap<String, Vec<Param>>,
    rules: BTreeMap<String, contracts::Rule>,
    implements: BTreeMap<String, Vec<String>>,
    aliases: BTreeMap<String, String>,
    records: BTreeMap<String, Vec<Param>>,
    exported_records: std::collections::BTreeSet<String>,
    variants: BTreeMap<String, (String, Vec<Param>)>,
    // Guarded each sites whose aggregate returns T and binds T to a Result.
    // A site belongs to this module, including when called via an import.
    generic_result_sites: std::collections::BTreeSet<usize>,
    generic_guards: BTreeMap<usize, check::GuardSites>,
    // Keyed by the declaration in this module, never by the local's spelling.
    inferred: bindings::Inferences,
    // Checked once per module, shared by every row and both interpreters.
    json: json::Schemas,
}

// Usually every example shares one plan. A generic declaration has no
// caller to supply T, so its examples may need different method signatures.
struct ExamplePlan<'a> {
    name: &'a str,
    shared: Option<typed::TypedFunction<'a>>,
}

/// A runtime error may point to a declaration or a helper. Keep the
/// triggering example separately, in the module selected by the caller.
#[derive(Debug)]
pub struct ExampleError {
    pub message: String,
    pub example_line: Option<usize>,
    /// One-based condition and the rejected integer or Boolean. Only the
    /// outer call's postconditions can supply this evidence.
    pub rejected: Option<(usize, BehaviorAnswer)>,
}

impl std::fmt::Display for ExampleError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for ExampleError {}

/// Script examples compare both the return value and the entire receiver.
#[derive(Debug)]
pub struct ExampleResult {
    pub function: String,
    pub line: usize,
    /// Arguments as written, before optional parameters receive their defaults.
    pub inputs: Vec<Value>,
    pub receiver: Option<Value>,
    pub expected: Value,
    pub actual: Value,
    pub expected_receiver: Option<Value>,
    pub actual_receiver: Option<Value>,
}

impl ExampleResult {
    pub fn passed(&self) -> bool {
        self.expected == self.actual && self.expected_receiver == self.actual_receiver
    }
}

fn with_stack<T: Send>(f: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn_scoped(scope, f)
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "script.worker_failed".to_string())?
    })
}

impl Script {
    pub fn parse(source: &str) -> Result<Self> {
        Self::parse_with_conflict(source, &mut None)
    }

    /// Keep both source locations for tools without parsing a diagnostic string.
    pub fn parse_with_conflict(
        source: &str,
        conflict: &mut Option<ExampleConflict>,
    ) -> Result<Self> {
        *conflict = None;
        if source.len() > crate::MAX_SOURCE {
            return Err("limit.source".into());
        }
        with_stack(|| {
            parse::module_with_conflict(source, "", &mut modules::Project::default(), conflict)
        })
    }

    fn is_local(&self, f: &Function) -> bool {
        f.standard.is_none() && !self.imports.contains_key(&f.name)
    }

    fn local_functions(&self) -> impl Iterator<Item = &Function> {
        self.functions
            .values()
            .map(Arc::as_ref)
            .filter(|f| self.is_local(f))
    }

    /// Local declarations in name order, excluding imports.
    pub fn local_function_names(&self) -> impl Iterator<Item = &str> {
        self.local_functions().map(|f| f.name.as_str())
    }

    pub fn function_count(&self) -> usize {
        self.local_function_names().count()
    }

    /// Run all local examples, with no external resources. Imported examples
    /// are checked when testing the corresponding module separately.
    pub fn test(&self) -> Result<Vec<ExampleResult>> {
        self.test_with_context(None).map_err(|e| e.message)
    }

    /// Run exactly one inline example in this snapshot, including its receiver.
    pub fn test_example(&self, line: usize) -> Result<ExampleResult> {
        self.test_with_context(Some(line))
            .map_err(|e| e.message)?
            .pop()
            .ok_or_else(|| format!("{line} example.unknown"))
    }

    /// Like test or test_example, retaining the location of an interrupted
    /// example without running it again or exposing its inputs.
    pub fn test_with_context(
        &self,
        line: Option<usize>,
    ) -> std::result::Result<Vec<ExampleResult>, ExampleError> {
        self.test_selected(None, line)
    }

    /// Execute the selected function or method's examples through both paths.
    /// A disagreement between interpreters is distinct from a wrong example.
    pub fn test_typed(&self, name: &str) -> Result<Vec<ExampleResult>> {
        let plan = with_stack(|| self.example_plan(name))?;
        self.test_selected(Some(&plan), None).map_err(|e| e.message)
    }

    /// Check every local example with both engines. An unsupported function
    /// with examples fails the run, even if its examples pass in Script.
    pub fn test_typed_all(&self) -> Result<Vec<ExampleResult>> {
        with_stack(|| {
            let mut rows = Vec::new();
            self.visit_typed_examples(|row| {
                rows.push(row);
                Ok(())
            })?;
            rows.sort_by_key(|r| r.line);
            Ok(rows)
        })
    }

    fn example_plan(&self, name: &str) -> Result<ExamplePlan<'_>> {
        let f = self.local_function(name)?;
        let by_input = f.generic_item
            && !f.examples.is_empty()
            && self.functions.keys().any(|key| key.ends_with(".to_json"));
        let shared = if by_input {
            None
        } else {
            Some(self.compile_local(name)?)
        };
        Ok(ExamplePlan {
            name: &f.name,
            shared,
        })
    }

    // Called on a stack worker. Run each interpreter with a fresh VM and
    // budget for each example.
    fn visit_typed_examples(
        &self,
        mut visit: impl FnMut(ExampleResult) -> Result<()>,
    ) -> Result<()> {
        for f in self.local_functions().filter(|f| !f.examples.is_empty()) {
            let plan = self.example_plan(&f.name)?;
            for case in &f.examples {
                let (row, _) = self.check_case(f, case, Some(&plan), false)?;
                visit(row)?;
            }
        }
        Ok(())
    }

    fn test_selected(
        &self,
        plan: Option<&ExamplePlan<'_>>,
        line: Option<usize>,
    ) -> std::result::Result<Vec<ExampleResult>, ExampleError> {
        let mut example_line = None;
        let mut rejected = None;
        with_stack(|| {
            let mut rows = vec![];
            for f in self.local_functions() {
                if plan.is_some_and(|p| p.name != f.name) {
                    continue;
                }
                for case in &f.examples {
                    if line.is_some_and(|n| n != case.line) {
                        continue;
                    }
                    let mut vm = Vm::new(self, &[], None);
                    let (row, _) =
                        self.check_case_in(f, case, plan, &mut vm)
                            .inspect_err(|_| {
                                example_line = Some(case.line);
                                rejected = vm.rejected.map(|(i, value)| (i + 1, value));
                            })?;
                    rows.push(row);
                }
            }
            if let Some(n) = line.filter(|_| rows.is_empty()) {
                return Err(format!("{n} example.unknown"));
            }
            rows.sort_by_key(|r| r.line);
            Ok(rows)
        })
        .map_err(|message| ExampleError {
            message,
            example_line,
            rejected,
        })
    }

    fn check_case(
        &self,
        f: &Function,
        case: &Example,
        plan: Option<&ExamplePlan<'_>>,
        track: bool,
    ) -> Result<(ExampleResult, Option<project::Dependencies>)> {
        let mut vm = Vm::new(self, &[], None);
        vm.dependencies = track.then(project::Dependencies::default);
        self.check_case_in(f, case, plan, &mut vm)
    }

    fn check_case_in(
        &self,
        f: &Function,
        case: &Example,
        plan: Option<&ExamplePlan<'_>>,
        vm: &mut Vm<'_>,
    ) -> Result<(ExampleResult, Option<project::Dependencies>)> {
        vm.line = case.line;
        let row = vm
            .example(f, case)
            .map_err(|e| format!("{} {} {e}", vm.location(self), f.name))?;
        if let Some(plan) = plan {
            let mut receiver = row.receiver.clone();
            let bound;
            let active = if let Some(shared) = &plan.shared {
                shared
            } else {
                bound = self.compile_input(&f.name, &row.inputs)?;
                // A per-example plan needs its own full static dependency
                // closure, including branches skipped by the interpreter.
                if vm
                    .dependencies
                    .as_mut()
                    .is_some_and(|deps| !deps.plan(&bound))
                {
                    vm.dependencies = None;
                }
                &bound
            };
            let typed = active.invoke_bound(row.inputs.clone(), receiver.as_mut())?;
            if typed != row.actual || receiver != row.actual_receiver {
                return Err(format!("{} typed.disagreement {}", case.line, f.name));
            }
        }
        Ok((row, vm.dependencies.take()))
    }

    /// Invoke a function without granting filesystem or console access.
    pub fn call(&self, name: &str, args: Vec<Value>) -> Result<Value> {
        self.with_caller(name, |call| call(args))
    }

    /// Run a series of independent calls on one stack worker. The callback
    /// runs on that worker. Its borrowed function cannot escape the scope.
    /// Each invocation starts with fresh limits, locals and no host access.
    pub fn with_caller<T: Send>(
        &self,
        name: &str,
        work: impl FnOnce(&dyn Fn(Vec<Value>) -> Result<Value>) -> Result<T> + Send,
    ) -> Result<T> {
        with_stack(|| {
            work(&|args| {
                let mut vm = Vm::new(self, &[], None);
                vm.invoke_pure(self, name, args)
            })
        })
    }

    /// The caller decides which reads are allowed. Output is returned to the
    /// caller, never written by the interpreter.
    pub fn run(
        &self,
        args: &[String],
        reader: impl FnMut(&str) -> Result<String> + Send,
    ) -> Result<String> {
        self.run_with_host(args, reader)
    }

    pub fn run_with_host(&self, args: &[String], host: impl FileHost + Send) -> Result<String> {
        self.run_main(Engine::Source, args, host)
    }
}

impl Vm<'_> {
    fn note_return(&mut self, line: usize) {
        if self.in_main && self.depth == 1 {
            self.main_return_line = Some(line);
        }
    }

    // Both interpreters keep stdout and the save private until the final
    // return, including the contract check and the last budget charge.
    fn finish_run(mut self, root: &Script, result: Result<Value>) -> Result<String> {
        self.report_usage();
        let value = result.map_err(|e| format!("{} {e}", self.location(root)))?;
        // Only a completed Err from main has a refusal site. In particular
        // a failed contract, resource limit or transport trap is not one.
        if matches!(&value, Value::Variant(tag, _) if tag == "Err") {
            if let (Some(host), Some(line)) = (&mut self.host, self.main_return_line) {
                host.report_refusal(line);
            }
        }
        let output = finish_main(value, self.output)?;
        if let Some((path, payload)) = self.pending_save {
            let host = self.host.ok_or("effect.save_denied")?;
            match payload {
                PendingSave::Text(text) => host.save(&path, &text),
                PendingSave::Binary(bytes) => host.save_bytes(&path, bytes.as_slice()),
            }
            .map_err(|e| format!("main.error {}", e.escape_debug()))?;
        }
        Ok(output)
    }
}

fn finish_main(result: Value, output: String) -> Result<String> {
    match result {
        Value::Unit => Ok(output),
        Value::Variant(tag, fields) if tag == "Ok" && fields == [Value::Unit] => Ok(output),
        Value::Variant(tag, fields) if tag == "Err" => match fields.as_slice() {
            [Value::Str(reason)] => Err(format!("main.error {}", reason.escape_debug())),
            _ => Err(format!("main.error {fields:?}")),
        },
        _ => Err("type.main_result".into()),
    }
}

fn option_value(item: Option<Value>) -> Value {
    match item {
        Some(v) => Value::Variant("Some".into(), vec![v]),
        None => Value::Variant("None".into(), vec![]),
    }
}

fn aggregate_first(items: &Items, empty_none: bool) -> Option<Value> {
    let first = items.first().cloned();
    if empty_none {
        first
    } else {
        Some(option_value(first))
    }
}
