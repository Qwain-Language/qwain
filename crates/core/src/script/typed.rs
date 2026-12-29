//! Lower checked local functions and methods to typed expressions and slots.
//! The snapshot is borrowed so a plan and its runtime type checks cannot drift.
use super::bindings::{self, Bindings};
use super::check::{EachMode, GuardSites};
use super::{
    with_stack, Arg, Block, Expr, Function, Param, Pattern, Result, Script, Statement, Stmt, Value,
};
use crate::{Logic, Operator};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod display;
mod flow;
mod link;
mod program;
mod run;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Type {
    Unit,
    /// Opaque inside an aggregate. A call binds T to its list's element type.
    Parameter,
    Int,
    Bool,
    Str,
    Bytes,
    IntList,
    IntMatrix,
    /// Nominal record identifiers index the borrowed script's ordered declarations.
    Record(usize),
    RecordList(usize),
    Tuple(Vec<Type>),
    List(Box<Type>),
    Dict(Box<Type>),
    /// A statically empty value needs no guessed element type. A slot of
    /// either type cannot accept a nonempty value or an element write.
    EmptyDict,
    EmptyList,
    /// A lookup that can never find a value. Direct indexing fails,
    /// while get returns None. A write cannot supply this type.
    Never,
    Result(Box<Type>, Box<Type>),
    Option(Box<Type>),
    Enum(String),
    // Built-in conversion failures must be handled or mapped explicitly.
    BuiltinError(&'static str),
    Range,
}

#[derive(Debug)]
pub struct Slot {
    pub name: String,
    pub ty: Type,
    /// Keep range constraints and aliases at declared boundaries.
    pub declared: Option<String>,
    pub mutable: bool,
}

#[derive(Debug)]
pub struct Instruction {
    pub line: usize,
    pub kind: Action,
}

#[derive(Debug)]
pub enum Action {
    Switch(TypedExpr, Vec<Arm<Vec<Instruction>>>),
    Store(usize, TypedExpr),
    Write(usize, TypedExpr, TypedExpr),
    WriteField(usize, String, TypedExpr),
    WriteCell(usize, TypedExpr, TypedExpr, TypedExpr),
    Edit(usize, TypedExpr, usize, Vec<Instruction>, Vec<Instruction>),
    Guard(Vec<usize>, Option<usize>, TypedExpr, Recovery),
    /// Binding slots and the optional index of a list rest pattern.
    Unpack(Vec<usize>, Option<usize>, TypedExpr),
    Return(TypedExpr),
    Update(TypedExpr, Vec<(String, TypedExpr)>),
    Eval(TypedExpr),
    If(TypedExpr, Vec<Instruction>, Vec<Instruction>),
    For(Vec<usize>, Vec<TypedExpr>, Vec<Instruction>),
    While(Box<Loop>),
    Break(Option<TypedExpr>),
    Continue,
    /// Consume an aggregate's input slot once and bind each element in its own scope.
    Each(usize, usize, Vec<Instruction>),
}

#[derive(Debug)]
pub struct Loop<T = Vec<Instruction>> {
    pub pattern: Option<Test>,
    pub test: TypedExpr,
    pub limit: Option<TypedExpr>,
    pub body: Vec<Instruction>,
    /// A statement loop executes a block. A value loop evaluates an initializer.
    pub otherwise: T,
}

#[derive(Debug)]
pub struct Arm<T> {
    pub pattern: Test,
    pub guard: Option<TypedExpr>,
    pub body: T,
}

#[derive(Debug)]
pub enum Test {
    Any,
    Literal(Box<TypedExpr>),
    Bind(usize),
    Variant(String, Vec<Test>),
}

#[derive(Debug)]
pub enum Recovery {
    Propagate,
    Return(TypedExpr),
    Value(TypedExpr),
}

#[derive(Debug)]
pub struct TypedExpr {
    pub ty: Type,
    pub kind: Node,
    /// Multi-line initializers and their operands can override the enclosing
    /// instruction's source line. Only statement boundaries add a step.
    pub line: Option<usize>,
}

/// A cast converts each term after its left-to-right subtractions.
/// Grouped expressions keep their own evaluation depth.
#[derive(Debug)]
pub struct CastTerm {
    pub head: TypedExpr,
    pub subtract: Vec<TypedExpr>,
}

#[derive(Debug)]
pub enum Node {
    Select(Box<TypedExpr>, Vec<Arm<TypedExpr>>),
    Tuple(Vec<TypedExpr>),
    Text(Vec<TypedExpr>),
    Sequence(Vec<Instruction>, Box<TypedExpr>),
    Collect(Vec<usize>, Vec<TypedExpr>, Box<TypedExpr>),
    /// A branch ending in a control transfer or a statement without a value.
    Statements(Vec<Instruction>),
    While(Box<Loop<TypedExpr>>),
    ListMethod(usize, String, Vec<TypedExpr>),
    Push(usize, Box<TypedExpr>),
    Spread(String, Box<TypedExpr>, Vec<(usize, TypedExpr)>),
    Runtime(&'static str, Vec<TypedExpr>),
    FoldLines(Box<TypedExpr>, Box<TypedExpr>, String),
    FoldBytes(Box<TypedExpr>, Box<TypedExpr>, String),
    Constant(Value),
    Load(usize),
    List(Vec<TypedExpr>),
    Range(Box<TypedExpr>, Option<Box<TypedExpr>>, bool),
    /// Source order is preserved. Each argument carries its declaration index.
    Call(String, Vec<(usize, TypedExpr)>),
    Method(usize, String, Vec<(usize, TypedExpr)>),
    ValueMethod(Box<TypedExpr>, String, Vec<(usize, TypedExpr)>),
    Record(String, Vec<(usize, TypedExpr)>),
    Variant(String, Vec<(usize, TypedExpr)>),
    Wrap(bool, Box<TypedExpr>),
    Split(Box<TypedExpr>, Box<TypedExpr>),
    FromJson(String, Box<TypedExpr>),
    Bytes(super::ByteOp, Box<TypedExpr>),
    ToJson(Box<TypedExpr>),
    ParseInt(Box<TypedExpr>),
    IntSum(Vec<CastTerm>),
    Get(Box<TypedExpr>, Box<TypedExpr>),
    LocalGet(usize, Box<TypedExpr>),
    Contains(Box<TypedExpr>, Box<TypedExpr>, bool),
    DictFor(Vec<usize>, Vec<TypedExpr>, Box<TypedExpr>, Box<TypedExpr>),
    Field(Box<TypedExpr>, usize),
    ContractField(Box<TypedExpr>, String),
    Present(Box<TypedExpr>),
    Absent,
    StrSum(Vec<CastTerm>),
    Each(String, Box<TypedExpr>),
    TryEach(String, Box<TypedExpr>),
    Sort(Box<TypedExpr>),
    /// The key cannot mutate this local list during evaluation.
    LocalIndex(usize, Box<TypedExpr>),
    Index(Box<TypedExpr>, Box<TypedExpr>),
    Negate(Box<TypedExpr>),
    Not(Box<TypedExpr>),
    Add(Box<TypedExpr>, Box<TypedExpr>),
    Subtract(Box<TypedExpr>, Box<TypedExpr>),
    Multiply(Box<TypedExpr>, Box<TypedExpr>),
    Divide(Box<TypedExpr>, Box<TypedExpr>),
    Remainder(Box<TypedExpr>, Box<TypedExpr>),
    Logic(Logic, Box<TypedExpr>, Box<TypedExpr>),
    Compare(Box<TypedExpr>, Vec<(Operator, TypedExpr)>),
    Rule(String, Box<TypedExpr>, bool),
    If(Box<TypedExpr>, Box<TypedExpr>, Box<TypedExpr>),
}

/// A handle to one definition in an immutable graph. Edges are indices, so
/// recursive functions share code without forming ownership cycles.
#[derive(Clone)]
pub struct TypedFunction<'a> {
    graph: Arc<[Plan<'a>]>,
    index: usize,
}

struct Plan<'a> {
    script: &'a Script,
    name: &'a str,
    standard: Option<&'static str>,
    line: usize,
    slots: Vec<Slot>,
    defaults: Vec<Option<TypedExpr>>,
    constructors: BTreeMap<String, FieldDefaults>,
    result_slot: usize,
    first_slot: Option<usize>,
    receiver: Option<Receiver>,
    body: Vec<Instruction>,
    contracts: Vec<TypedExpr>,
    callees: BTreeMap<String, usize>,
    // Union across all direct calls, including named arguments and each.
    omitted: BTreeMap<String, BTreeSet<String>>,
    call_depth: usize,
}

#[derive(Debug, Default)]
struct FieldDefaults {
    // Field slots come first. Comprehensions may need additional local slots.
    slots: Vec<Slot>,
    values: BTreeMap<usize, TypedExpr>,
}

#[derive(Clone, Copy, Debug)]
struct Receiver {
    before: usize,
    after: usize,
    mutable: bool,
}

impl std::fmt::Debug for TypedFunction<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let plan = self.plan();
        f.debug_struct("TypedFunction")
            .field("name", &plan.name)
            .field("line", &plan.line)
            .field("slots", &plan.slots)
            .field("defaults", &plan.defaults)
            .field("result_slot", &plan.result_slot)
            .field("body", &plan.body)
            .field("contracts", &plan.contracts)
            .field("callees", &plan.callees.keys())
            .finish()
    }
}

impl<'a> TypedFunction<'a> {
    fn plan(&self) -> &Plan<'a> {
        &self.graph[self.index]
    }

    pub(in crate::script) fn node_index(&self) -> usize {
        self.index
    }

    pub(in crate::script) fn local_generics(&self) -> impl Iterator<Item = Self> + '_ {
        self.graph
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                std::ptr::eq(p.script, self.plan().script)
                    && p.script.functions[p.name].generic_item
            })
            .map(|(index, _)| Self {
                graph: Arc::clone(&self.graph),
                index,
            })
    }

    pub fn module_name(&self) -> &'a str {
        self.plan().script.module_name()
    }

    pub fn name(&self) -> &'a str {
        self.plan().name
    }

    pub fn slots(&self) -> &[Slot] {
        &self.plan().slots
    }

    pub fn result_slot(&self) -> usize {
        self.plan().result_slot
    }

    pub fn instructions(&self) -> &[Instruction] {
        &self.plan().body
    }

    pub fn contracts(&self) -> &[TypedExpr] {
        &self.plan().contracts
    }

    pub(super) fn omitted(&self, name: &str) -> &BTreeSet<String> {
        &self.plan().omitted[name]
    }

    /// Direct calls in name order. A recursive edge can refer to this function.
    pub fn callees(&self) -> impl Iterator<Item = Self> + '_ {
        self.plan().callees.values().map(|&index| Self {
            graph: Arc::clone(&self.graph),
            index,
        })
    }
}

// Use the same lexical inference for an aggregate returning T on both paths.
// Only inspect this definition. Never link its callees or execute the source.
pub(super) fn check_body(
    script: &Script,
    f: &Function,
    guards: &mut GuardSites,
    record: Option<usize>,
) -> Result<()> {
    let plan = Lower::function(script, f, Some(guards), record.map(Type::Record));
    // Field contracts require a complete proof. For other functions the
    // source interpreter also accepts bodies outside the typed subset.
    if f.constraint.is_some() {
        plan.map_err(|e| located(f.line, e))?;
    }
    Ok(())
}

impl Script {
    // Analyze the input expression without running an example. A generic
    // method dependency may exist only in an inline example.
    pub(super) fn example_specializations<'a>(
        &'a self,
        f: &'a Function,
    ) -> Result<Vec<TypedFunction<'a>>> {
        if !f.generic_item
            || f.examples.is_empty()
            || !self.functions.keys().any(|key| key.ends_with(".to_json"))
        {
            return Ok(vec![]);
        }
        with_stack(|| {
            let mut records = BTreeSet::new();
            for case in &f.examples {
                let arg = match case.args.ungrouped() {
                    Expr::Tuple(args) => args.first().ok_or("example.arity")?,
                    other => other,
                };
                let mut lower = Lower::new(self, f, None, None)?;
                let input = lower.expr(arg).map_err(|e| located(case.line, e))?;
                let ty = if f.aggregate {
                    input.ty.element()?
                } else {
                    input.ty
                };
                if let Type::Record(id) = ty {
                    let name = self.records.keys().nth(id).ok_or("typed.unknown_record")?;
                    if self.custom_to_json(name) {
                        records.insert(name);
                    }
                }
            }
            records
                .into_iter()
                .map(|name| link::compile_bound(self, &f.name, Some(name)))
                .collect()
        })
    }

    /// Lower the selected function or method and all of its reachable callees.
    /// Unrelated declarations may use the rest of the script language.
    pub fn typed(&self, name: &str) -> Result<TypedFunction<'_>> {
        with_stack(|| self.compile_local(name))
    }

    /// Call only inside with_stack, including when compiling a batch.
    pub(super) fn compile_local(&self, name: &str) -> Result<TypedFunction<'_>> {
        self.local_function(name)?;
        link::compile(self, name)
    }

    pub fn typed_entry(&self) -> Result<TypedFunction<'_>> {
        with_stack(|| link::compile(self, "main"))
    }

    pub(super) fn local_function(&self, name: &str) -> Result<&Function> {
        let function = self
            .functions
            .get(name)
            .ok_or_else(|| format!("name.unknown_function {name}"))?;
        if (function.aggregate && (function.params[0].default.is_some() || name.contains('.')))
            || !function.effects.is_empty()
            || matches!(name, "main" | "split")
            || (name.ends_with('!') && !name.contains('.'))
            || matches!(name, "Ok" | "Err" | "Some" | "None")
            || self.records.contains_key(name)
            || self.variants.contains_key(name)
        {
            return Err(format!("{} typed.signature {name}", function.line));
        }
        Ok(function)
    }
}

// An aggregate accepts a list at the call site. Only its `each`
// block binds the item parameter. The synthetic slot cannot shadow source names.
const AGGREGATE_INPUT: &str = "$items";

impl Function {
    pub(super) fn typed_params(&self) -> std::borrow::Cow<'_, [Param]> {
        if self.aggregate {
            std::borrow::Cow::Owned(vec![Param {
                name: AGGREGATE_INPUT.into(),
                ty: format!("List[{}]", self.params[0].ty),
                default: None,
            }])
        } else {
            std::borrow::Cow::Borrowed(&self.params)
        }
    }
}

fn located(line: usize, error: String) -> String {
    if error.starts_with(|c: char| c.is_ascii_digit()) {
        error
    } else {
        format!("{line} {error}")
    }
}

impl Type {
    // Ranges affect runtime membership, not the set of available operations.
    pub(super) fn declared(script: &Script, name: &str) -> Result<Self> {
        Self::with_item(script, name, None)
    }

    fn with_item(script: &Script, name: &str, item: Option<&Type>) -> Result<Self> {
        // Repeated occurrences of T or tuple aliases can multiply the expanded
        // type at every nesting level. Bound one expansion by the source limit.
        let mut remaining = crate::MAX_SOURCE;
        Self::expand(script, name, item, &mut remaining)
    }

    pub(super) fn charge_shape(&self, remaining: &mut usize) -> Result<()> {
        self.charge_at(0, remaining)
    }

    fn charge_at(&self, depth: usize, remaining: &mut usize) -> Result<()> {
        // Chained locals can grow a type beyond the depth of any one
        // expression. Apply the same depth bound as explicit types.
        if depth > 40 {
            return Err("limit.type_depth".into());
        }
        *remaining = remaining.checked_sub(1).ok_or("limit.type_size")?;
        match self {
            Self::List(t) | Self::Dict(t) | Self::Option(t) => t.charge_at(depth + 1, remaining)?,
            Self::Result(ok, err) => {
                ok.charge_at(depth + 1, remaining)?;
                err.charge_at(depth + 1, remaining)?;
            }
            Self::Tuple(fields) => {
                for field in fields {
                    field.charge_at(depth + 1, remaining)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn expand(
        script: &Script,
        name: &str,
        item: Option<&Type>,
        remaining: &mut usize,
    ) -> Result<Self> {
        let ty = script.base_type(name);
        if ty == "T" {
            let item = item.ok_or("typed.unsupported_type T")?;
            item.charge_shape(remaining)?;
            return Ok(item.clone());
        }
        *remaining = remaining.checked_sub(1).ok_or("limit.type_size")?;
        match ty {
            "Unit" => Ok(Self::Unit),
            "int" => Ok(Self::Int),
            "bool" => Ok(Self::Bool),
            "str" | "IoError" => Ok(Self::Str),
            "Bytes" => Ok(Self::Bytes),
            _ if ty.starts_with("int in ") => Ok(Self::Int),
            _ => {
                if let Some((kind, parts)) = super::types::components(ty) {
                    let mut part = |t| Self::expand(script, t, item, remaining).map(Box::new);
                    return match (kind, parts.as_slice()) {
                        ("Tuple", fields) => Ok(Self::Tuple(
                            fields
                                .iter()
                                .map(|t| Self::expand(script, t, item, remaining))
                                .collect::<Result<_>>()?,
                        )),
                        ("List", [t]) => Self::expand(script, t, item, remaining)?.list(),
                        ("Dict", ["str", t]) => Ok(Self::Dict(part(t)?)),
                        ("Option", [t]) => Ok(Self::Option(part(t)?)),
                        ("Result", [a, b]) => Ok(Self::Result(part(a)?, part(b)?)),
                        _ => Err(format!("typed.unsupported_type {name}")),
                    };
                }
                if script.variants.values().any(|(owner, _)| owner == ty) {
                    return Ok(Self::Enum(ty.into()));
                }
                script
                    .records
                    .keys()
                    .position(|key| key == ty)
                    .map(Self::Record)
                    .ok_or_else(|| format!("typed.unsupported_type {name}"))
            }
        }
    }

    // A lone constructor supplies exactly one payload. Never is internal:
    // that side cannot occur in this value. A sibling or an annotation
    // can fill it, but cannot change a payload that is already present.
    pub(super) fn wrapped(tag: &str, item: Self) -> Self {
        let item = Box::new(item);
        match tag {
            "Some" => Self::Option(item),
            "Ok" => Self::Result(item, Box::new(Self::Never)),
            "Err" => Self::Result(Box::new(Self::Never), item),
            _ => unreachable!("checked constructor"),
        }
    }

    pub(super) fn payload(&self) -> Option<&Self> {
        match self {
            Self::Result(ok, _) | Self::Option(ok) => Some(ok),
            _ => None,
        }
    }

    pub(super) fn collection(&self) -> bool {
        matches!(
            self,
            Self::IntList
                | Self::IntMatrix
                | Self::RecordList(_)
                | Self::List(_)
                | Self::Dict(_)
                | Self::Tuple(_)
                | Self::EmptyList
                | Self::EmptyDict
        )
    }

    pub(super) fn contains_wrapper(&self) -> bool {
        match self {
            Self::Option(_) | Self::Result(..) => true,
            Self::List(t) | Self::Dict(t) => t.contains_wrapper(),
            Self::Tuple(fields) => fields.iter().any(Self::contains_wrapper),
            _ => false,
        }
    }

    pub(super) fn missing_option(&self) -> bool {
        match self {
            Self::Option(t) if **t == Self::Never => true,
            Self::Option(t) | Self::List(t) | Self::Dict(t) => t.missing_option(),
            Self::Result(ok, err) => ok.missing_option() || err.missing_option(),
            Self::Tuple(fields) => fields.iter().any(Self::missing_option),
            _ => false,
        }
    }

    pub(super) fn check_propagation(&self, destination: &Type) -> Result<()> {
        match (self, destination) {
            (Self::Result(_, a), Self::Result(_, b)) if a.fits(b) => Ok(()),
            (Self::Option(_), Self::Option(_)) => Ok(()),
            _ => Err("type.propagation".into()),
        }
    }

    pub(super) fn vacant(shape: &bindings::Vacant) -> Result<Self> {
        use bindings::Vacant;
        Ok(match shape {
            Vacant::List => Self::EmptyList,
            Vacant::Dict => Self::EmptyDict,
            Vacant::Rows(item) => Self::vacant(item)?.list()?,
            Vacant::Table(item) => Self::Dict(Box::new(Self::vacant(item)?)),
            Vacant::Tuple(fields) => {
                Self::Tuple(fields.iter().map(Self::vacant).collect::<Result<_>>()?)
            }
        })
    }

    // Widen only a proven empty leaf. An element already present in
    // a list, tuple or dictionary must retain its original type.
    pub(super) fn fits(&self, expected: &Self) -> bool {
        match (self, expected) {
            (Self::Never, _) => true,
            (Self::Option(a), Self::Option(b)) => a.fits(b),
            (Self::Result(a, e), Self::Result(b, f)) => a.fits(b) && e.fits(f),
            (Self::EmptyList, ty) => matches!(ty, Self::EmptyList) || ty.element().is_ok(),
            (Self::EmptyDict, Self::Dict(_)) => true,
            (Self::Dict(a), Self::Dict(b)) | (Self::List(a), Self::List(b)) => a.fits(b),
            (Self::List(a), b) => b.element().is_ok_and(|item| a.fits(&item)),
            (Self::Tuple(a), Self::Tuple(b)) if a.len() == b.len() => {
                a.iter().zip(b).all(|(item, ty)| item.fits(ty))
            }
            _ => self == expected,
        }
    }

    pub(super) fn has_empty(&self) -> bool {
        match self {
            Self::EmptyList | Self::EmptyDict | Self::Never => true,
            Self::List(item) | Self::Dict(item) | Self::Option(item) => item.has_empty(),
            Self::Result(ok, err) => ok.has_empty() || err.has_empty(),
            Self::Tuple(fields) => fields.iter().any(Self::has_empty),
            _ => false,
        }
    }

    pub(super) fn comparison(&self, op: &str, other: &Self) -> Result<Self> {
        self.common(other)
            .ok_or_else(|| format!("type.comparison {self} {op} {other}"))
    }

    // Two rows can fill different holes, e.g. ({}, [1]) and (prices, []).
    // Never use an empty field to widen a populated neighbour.
    pub(super) fn common(&self, other: &Self) -> Option<Self> {
        if self.fits(other) {
            return Some(other.clone());
        }
        if other.fits(self) {
            return Some(self.clone());
        }
        match (self, other) {
            (Self::Tuple(a), Self::Tuple(b)) if a.len() == b.len() => Some(Self::Tuple(
                a.iter()
                    .zip(b)
                    .map(|(x, y)| x.common(y))
                    .collect::<Option<_>>()?,
            )),
            (Self::Option(a), Self::Option(b)) => Some(Self::Option(Box::new(a.common(b)?))),
            (Self::Result(a, e), Self::Result(b, f)) => {
                Some(Self::Result(Box::new(a.common(b)?), Box::new(e.common(f)?)))
            }
            (Self::List(a), Self::List(b)) => a.common(b)?.list().ok(),
            (Self::Dict(a), Self::Dict(b)) => Some(Self::Dict(Box::new(a.common(b)?))),
            _ => None,
        }
    }

    pub(super) fn list(self) -> Result<Self> {
        match self {
            Type::Int => Ok(Type::IntList),
            Type::IntList => Ok(Type::IntMatrix),
            Type::Record(id) => Ok(Type::RecordList(id)),
            _ => Ok(Type::List(Box::new(self))),
        }
    }

    // Unconstrained [] historically selects int for a read (including
    // a zero-trip loop). Never use that default to authorize a write.
    fn read_element(&self) -> Result<Self> {
        if *self == Self::EmptyList {
            Ok(Self::Int)
        } else {
            self.element()
        }
    }

    pub(super) fn element(&self) -> Result<Self> {
        match self {
            Type::IntList => Ok(Type::Int),
            Type::IntMatrix => Ok(Type::IntList),
            Type::RecordList(id) => Ok(Type::Record(*id)),
            Type::List(t) => Ok(*t.clone()),
            _ => Err(format!("typed.expected_list {self}")),
        }
    }
}

impl TypedExpr {
    fn is_initializer(&self) -> bool {
        self.line.is_some() || matches!(self.kind, Node::Sequence(..) | Node::Statements(..))
    }

    fn expect(mut self, ty: Type) -> Result<Self> {
        let empty_list = matches!(&self.kind, Node::List(items) if items.is_empty());
        if !(self.ty.fits(&ty) || empty_list && ty.element().is_ok()) {
            return Err(format!("typed.expected {ty:?} got {:?}", self.ty));
        }
        self.ty = ty;
        Ok(self)
    }

    fn conditional(test: Self, yes: Self, no: Self) -> Result<Self> {
        let ty = if matches!(&yes.kind, Node::List(items) if items.is_empty()) {
            no.ty.clone()
        } else {
            yes.ty.common(&no.ty).unwrap_or_else(|| yes.ty.clone())
        };
        Ok(Self {
            ty: ty.clone(),
            line: None,
            kind: Node::If(
                Box::new(test.expect(Type::Bool)?),
                Box::new(yes.expect(ty.clone())?),
                Box::new(no.expect(ty)?),
            ),
        })
    }
}

/// Lexical names only exist during lowering. Each declaration gets one slot,
/// even if an inner block shadows a variable or a variable is never read.
struct Lower<'a> {
    standard: Option<&'static str>,
    script: &'a Script,
    generic_guards: Option<&'a mut GuardSites>,
    aggregate_item: Option<String>,
    type_parameter: Option<Type>,
    constraint: Option<&'a str>,
    break_type: Option<Type>,
    result: Type,
    receiver: Option<Receiver>,
    slots: Vec<Slot>,
    scopes: Vec<BTreeMap<String, usize>>,
    dependencies: BTreeMap<String, BTreeSet<String>>,
    targets: BTreeSet<link::Target>,
    pending_fields: BTreeSet<(String, usize)>,
}

impl<'a> Lower<'a> {
    fn dependency(&mut self, name: &str, params: &[Param], supplied: impl Iterator<Item = usize>) {
        self.targets.insert(link::Target::new(name, None));
        let omitted = self.dependencies.entry(name.to_owned()).or_default();
        if params.iter().any(|p| p.default.is_some()) {
            let given: BTreeSet<_> = supplied.collect();
            for (i, p) in params.iter().enumerate() {
                if p.default.is_some() && !given.contains(&i) {
                    omitted.insert(p.name.clone());
                }
            }
        }
    }

    fn new(
        script: &'a Script,
        f: &'a Function,
        generic_guards: Option<&'a mut GuardSites>,
        binding: Option<Type>,
    ) -> Result<Self> {
        let type_parameter = f.generic_item.then(|| binding.unwrap_or(Type::Parameter));
        Ok(Self {
            script,
            standard: f.standard,
            generic_guards,
            aggregate_item: f.aggregate.then(|| f.params[0].name.clone()),
            result: Type::with_item(script, &f.result, type_parameter.as_ref())?,
            type_parameter,
            constraint: f.constraint.as_deref(),
            break_type: None,
            receiver: None,
            slots: Vec::new(),
            scopes: vec![BTreeMap::new()],
            dependencies: BTreeMap::new(),
            targets: BTreeSet::new(),
            pending_fields: BTreeSet::new(),
        })
    }

    fn function(
        script: &'a Script,
        f: &'a Function,
        generic_guards: Option<&'a mut GuardSites>,
        binding: Option<Type>,
    ) -> Result<(Plan<'a>, BTreeSet<link::Target>)> {
        let mut lower = Self::new(script, f, generic_guards, binding)?;
        // Callers pass arguments by declaration index. Reserve that prefix
        // and the result before lowering defaults, since a comprehension
        // inside a default can allocate its own temporary slots.
        let params = f.typed_params();
        for p in params.iter() {
            let ty = lower.annotation(&p.ty)?;
            lower.reserve_slot(&p.name, ty, Some(&p.ty), false);
        }
        let result_slot =
            lower.reserve_slot("result", lower.result.clone(), Some(&f.result), false);
        let mut defaults = Vec::with_capacity(params.len());
        for (index, p) in params.iter().enumerate() {
            // Only earlier parameters are visible to a default expression.
            let default = if let Some(expr) = &p.default {
                let ty = lower.slots[index].ty.clone();
                Some(lower.expr_as(expr, &ty)?)
            } else {
                None
            };
            defaults.push(default);
            lower.expose_slot(index)?;
        }

        // The result and receiver are in scope for contracts.
        lower.scopes.push(BTreeMap::new());
        lower.expose_slot(result_slot)?;
        if let Some((owner, _)) = f.name.split_once('.') {
            let ty = Type::declared(script, owner)?;
            if !matches!(ty, Type::Record(_)) {
                return Err("typed.receiver".into());
            }
            let before = lower.bind("self", ty.clone(), Some(owner), false)?;
            let after = lower.bind("after", ty, Some(owner), false)?;
            lower
                .scopes
                .last_mut()
                .unwrap()
                .insert("before".into(), before);
            lower.receiver = Some(Receiver {
                before,
                after,
                mutable: f.name.ends_with('!'),
            });
        }
        let contracts = f
            .contracts
            .iter()
            .map(|e| lower.expr(e)?.expect(Type::Bool))
            .collect::<Result<_>>()?;
        lower.scopes.pop();
        if let Some(receiver) = lower.receiver {
            lower.scopes[0].insert("self".into(), receiver.before);
        }

        let first_slot = if f.aggregate {
            let item = lower.annotation(&f.params[0].ty)?;
            let ty = if f.empty_none {
                lower.result = lower.annotation(f.body_result())?;
                item
            } else {
                Type::Option(Box::new(item))
            };
            Some(lower.bind("first", ty, None, false)?)
        } else {
            None
        };
        let body = lower.block(&f.body)?;
        let slots = std::mem::take(&mut lower.slots);
        let constructors = lower.field_defaults()?;
        let plan = Plan {
            script,
            name: &f.name,
            standard: f.standard,
            line: f.line,
            slots,
            constructors,
            defaults,
            result_slot,
            first_slot,
            receiver: lower.receiver,
            body,
            contracts,
            callees: BTreeMap::new(),
            omitted: lower.dependencies,
            call_depth: 0,
        };
        Ok((plan, lower.targets))
    }

    fn annotation(&self, name: &str) -> Result<Type> {
        Type::with_item(self.script, name, self.type_parameter.as_ref())
    }

    fn bind(
        &mut self,
        name: &str,
        ty: Type,
        declared: Option<&str>,
        mutable: bool,
    ) -> Result<usize> {
        let index = self.reserve_slot(name, ty, declared, mutable);
        self.expose_slot(index)?;
        Ok(index)
    }

    fn reserve_slot(
        &mut self,
        name: &str,
        ty: Type,
        declared: Option<&str>,
        mutable: bool,
    ) -> usize {
        let index = self.slots.len();
        self.slots.push(Slot {
            name: name.into(),
            ty,
            declared: declared.map(str::to_owned),
            mutable,
        });
        index
    }

    fn expose_slot(&mut self, index: usize) -> Result<()> {
        let name = &self.slots[index].name;
        let scope = self.scopes.last_mut().expect("function scope");
        if name != "_" && scope.insert(name.clone(), index).is_some() {
            return Err(format!("name.duplicate_variable {name}"));
        }
        Ok(())
    }

    fn resolve(&self, name: &str) -> Result<usize> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
            .ok_or_else(|| format!("name.unknown_variable {name}"))
    }

    fn nested(&mut self, body: &Block) -> Result<Vec<Instruction>> {
        self.scopes.push(BTreeMap::new());
        let result = self.block(body);
        self.scopes.pop();
        result
    }

    // During guard discovery an independent untyped local (e.g. let x = {})
    // must not prevent inference at later sites. A reference to the skipped
    // name must fail to resolve, never silently select an outer declaration.
    fn independent_local(&self, stmt: &Stmt) -> bool {
        let Stmt::Let {
            names,
            fallback: None,
            ty: None,
            ..
        } = stmt
        else {
            return false;
        };
        match names.as_slice() {
            [Pattern::Wild] => true,
            [Pattern::Bind(n)] => !self.script.variants.contains_key(n) && self.resolve(n).is_err(),
            _ => false,
        }
    }

    fn block(&mut self, body: &[Statement]) -> Result<Vec<Instruction>> {
        let mut code = Vec::with_capacity(body.len());
        for row in body {
            // Always lower both branches and even unreachable statements.
            // Return coverage and static type errors are separate concerns.
            let depth = self.scopes.len();
            let kind = match self.statement(row) {
                Ok(instruction) => instruction,
                Err(error) => {
                    // Executable plans and field contracts remain strict.
                    if self.generic_guards.is_some() && self.constraint.is_none() {
                        self.scopes.truncate(depth);
                        if self.independent_local(&row.kind) {
                            continue;
                        }
                    }
                    return Err(located(row.line, error));
                }
            };
            if let (Some(guards), Action::Guard(_, _, init, _)) = (&mut self.generic_guards, &kind)
            {
                if let Some(mode) = guards.get_mut(&row.line) {
                    *mode = if matches!(init.kind, Node::TryEach(..)) {
                        EachMode::Propagate
                    } else {
                        EachMode::Values
                    };
                }
            }
            code.push(Instruction {
                line: row.line,
                kind,
            });
        }
        Ok(code)
    }

    fn record_field(&self, ty: &Type, name: &str) -> Result<(usize, Type)> {
        let Type::Record(id) = ty else {
            return Err("typed.field".into());
        };
        let fields = self
            .script
            .records
            .values()
            .nth(*id)
            .ok_or("typed.unknown_record")?;
        let (index, field) = fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name == name)
            .ok_or_else(|| format!("name.unknown_field {name}"))?;
        Ok((index, Type::declared(self.script, &field.ty)?))
    }

    fn statement(&mut self, row: &Statement) -> Result<Action> {
        let action = match &row.kind {
            Stmt::Let {
                mutable,
                names,
                ty,
                value,
                fallback: None,
            } => {
                let bindings =
                    self.script
                        .bindings((self.standard, row.line), names, ty.as_deref());
                if bindings.unpacks() {
                    let init = self.binding_input(bindings, value)?;
                    let slots = self.pattern_slots(bindings, &init.ty, *mutable)?;
                    return Ok(Action::Unpack(slots, bindings.rest, init));
                }
                let declared = bindings.constraint(0);
                let init = if let Some(t) = declared {
                    self.expr_as(value, &self.annotation(t)?)?
                } else if let Some(shape) = bindings.vacant(0) {
                    self.expr_as(value, &Type::vacant(shape)?)?
                } else if bindings.encoded() {
                    let item = self.encoded_item_type()?;
                    self.expr_as(value, &Type::Dict(Box::new(item)))?
                } else {
                    self.expr_or_vacant(value)?
                };
                let name = binding(names.first().ok_or("typed.binding")?)?;
                let slot = self.bind(name, init.ty.clone(), declared, *mutable)?;
                Action::Store(slot, init)
            }
            Stmt::BindBlock(name, declared, body) => {
                let ty = self.annotation(declared)?;
                let init = match body.as_slice() {
                    [Statement {
                        kind: Stmt::Fields(fields),
                        line,
                    }] => {
                        let (ty, kind) = self
                            .call(self.script.base_type(declared), fields, None)
                            .map_err(|e| located(*line, e))?;
                        TypedExpr {
                            ty,
                            kind,
                            line: Some(*line),
                        }
                    }
                    _ => self.initializer(body, ty.clone(), false)?,
                };
                let slot = self.bind(name, ty, Some(declared), false)?;
                Action::Store(slot, init)
            }
            Stmt::Assign(Expr::Name(name), value) => {
                let slot = self.resolve(name)?;
                if !self.slots[slot].mutable {
                    return Err(format!("edit.immutable {name}"));
                }
                Action::Store(slot, self.expr_as(value, &self.slots[slot].ty.clone())?)
            }
            Stmt::Let {
                mutable,
                names,
                ty,
                value,
                fallback: Some(fallback),
            } => {
                let bindings =
                    self.script
                        .bindings((self.standard, row.line), names, ty.as_deref());
                self.guard(row.line, *mutable, bindings, value, fallback)?
            }
            Stmt::Return(value, changes) => self.returning(value, changes)?,
            Stmt::Expr(e) => Action::Eval(self.expr(e)?),
            Stmt::Assign(Expr::Index(base, key), value) => self.write(base, key, value)?,
            Stmt::Assign(Expr::Field(base, name), value) => {
                let slot = self.variable(base, true)?;
                let (_, ty) = self.record_field(&self.slots[slot].ty, name)?;
                Action::WriteField(slot, name.clone(), self.expr_as(value, &ty)?)
            }
            Stmt::Edit(Expr::Index(base, key), name, body, missing) => {
                let slot = self.variable(base, true)?;
                let (index, item) = match &self.slots[slot].ty {
                    Type::Dict(item) => (Type::Str, *item.clone()),
                    list => (Type::Int, list.element()?),
                };
                let key = self.expr_as(key, &index)?;
                self.scopes.push(BTreeMap::new());
                let local = self.bind(name, item, None, true)?;
                let body = self.block(body)?;
                self.scopes.pop();
                let missing = self.nested(missing)?;
                Action::Edit(slot, key, local, body, missing)
            }
            Stmt::Match(subject, arms) => {
                let subject = self.expr(subject)?;
                let cases = self.cases(&subject.ty, arms, |this, body| this.block(body))?;
                Action::Switch(subject, cases)
            }
            Stmt::If(test, yes, no) => {
                let test = self.expr(test)?.expect(Type::Bool)?;
                Action::If(test, self.nested(yes)?, self.nested(no)?)
            }
            Stmt::While(spec) => Action::While(self.while_loop(spec, None, Self::nested)?),
            Stmt::Break(None) => Action::Break(None),
            Stmt::Break(Some(e)) => {
                let ty = self.break_type.clone().ok_or("loop.break_value")?;
                Action::Break(Some(self.expr_as(e, &ty)?))
            }
            Stmt::Continue => Action::Continue,
            Stmt::For(names, sources, body) => self.for_loop(names, sources, body)?,
            Stmt::Each(body) => {
                let item = self.aggregate_item.clone().ok_or("typed.aggregate")?;
                let input = self.resolve(AGGREGATE_INPUT)?;
                let ty = self.slots[input].ty.element()?;
                self.scopes.push(BTreeMap::new());
                let slot = self.bind(&item, ty, None, false)?;
                let body = self.block(body)?;
                self.scopes.pop();
                Action::Each(input, slot, body)
            }
            _ => return Err("typed.statement".into()),
        };
        Ok(action)
    }

    fn while_loop<T>(
        &mut self,
        spec: &super::While,
        break_type: Option<Type>,
        otherwise: impl FnOnce(&mut Self, &Block) -> Result<T>,
    ) -> Result<Box<Loop<T>>> {
        let limit = spec
            .limit
            .as_ref()
            .map(|e| self.expr_as(e, &Type::Int))
            .transpose()?;
        let test = self.expr(&spec.test)?;
        self.scopes.push(BTreeMap::new());
        let pattern = spec
            .pattern
            .as_ref()
            .map(|p| self.pattern(&test.ty, p))
            .transpose()?;
        if pattern.is_none() && test.ty != Type::Bool {
            return Err("type.expected_bool".into());
        }
        let outer = std::mem::replace(&mut self.break_type, break_type);
        let body = self.block(&spec.body)?;
        self.break_type = outer;
        self.scopes.pop();
        Ok(Box::new(Loop {
            pattern,
            test,
            limit,
            body,
            otherwise: otherwise(self, &spec.otherwise)?,
        }))
    }

    fn for_loop(&mut self, names: &[String], sources: &[Expr], body: &Block) -> Result<Action> {
        let (slots, sources) = self.iteration(names, sources)?;
        let body = self.block(body)?;
        self.scopes.pop();
        Ok(Action::For(slots, sources, body))
    }

    fn initializer(&mut self, body: &Block, ty: Type, collecting: bool) -> Result<TypedExpr> {
        let statements = match body.last().map(|row| &row.kind) {
            Some(Stmt::Return(..) | Stmt::Continue | Stmt::Break(_)) => true,
            None
            | Some(
                Stmt::Assign(..)
                | Stmt::Let { .. }
                | Stmt::BindBlock(..)
                | Stmt::Edit(..)
                | Stmt::Each(..),
            ) => collecting || ty == Type::Unit,
            _ => false,
        };
        if statements {
            return Ok(TypedExpr {
                ty,
                kind: Node::Statements(self.nested(body)?),
                line: None,
            });
        }
        let (row, prefix) = body.split_last().ok_or("typed.initializer")?;
        let code = if prefix.is_empty() {
            None
        } else {
            self.scopes.push(BTreeMap::new());
            Some(self.block(prefix)?)
        };
        let mut expr = self
            .init_value(&row.kind, ty, collecting)
            .map_err(|error| located(row.line, error))?;
        expr.line = Some(row.line);
        if let Some(code) = code {
            self.scopes.pop();
            Ok(TypedExpr {
                ty: expr.ty.clone(),
                kind: Node::Sequence(code, Box::new(expr)),
                line: None,
            })
        } else {
            Ok(expr)
        }
    }

    fn init_value(&mut self, stmt: &Stmt, ty: Type, collecting: bool) -> Result<TypedExpr> {
        match stmt {
            Stmt::Expr(e) => self.expr_as(e, &ty),
            Stmt::While(spec) => {
                let loop_plan = self.while_loop(spec, Some(ty.clone()), |this, body| {
                    this.initializer(body, ty.clone(), collecting)
                })?;
                Ok(TypedExpr {
                    ty,
                    kind: Node::While(loop_plan),
                    line: None,
                })
            }
            Stmt::For(names, sources, body) => {
                let (slots, sources) = self.iteration(names, sources)?;
                let item = ty.element()?;
                let value = self.initializer(body, item, true)?;
                self.scopes.pop();
                Ok(TypedExpr {
                    ty,
                    kind: Node::Collect(slots, sources, Box::new(value)),
                    line: None,
                })
            }
            Stmt::If(_, _, no) if no.is_empty() && !collecting && ty != Type::Unit => Err(format!(
                "typed.initializer (add an else branch that yields {ty} or exits)"
            )),
            Stmt::If(test, yes, no) => TypedExpr::conditional(
                self.expr(test)?,
                self.initializer(yes, ty.clone(), collecting)?,
                self.initializer(no, ty, collecting)?,
            ),
            Stmt::Match(subject, arms) => {
                let subject = self.expr(subject)?;
                let cases = self.cases(&subject.ty, arms, |this, b| {
                    this.initializer(b, ty.clone(), collecting)
                })?;
                Ok(TypedExpr {
                    ty,
                    line: None,
                    kind: Node::Select(Box::new(subject), cases),
                })
            }
            _ => Err("typed.initializer".into()),
        }
    }

    fn checked(&mut self, expr: &Expr, ty: Type) -> Result<Box<TypedExpr>> {
        self.expr_as(expr, &ty).map(Box::new)
    }

    fn expr(&mut self, e: &Expr) -> Result<TypedExpr> {
        self.expr_with(e, None)
    }

    fn absent(&self, e: &Expr) -> bool {
        matches!(e.ungrouped(), Expr::Name(n) if n == "None" && self.resolve(n).is_err()
            && !self.script.variants.contains_key(n))
    }

    // No operand supplies context yet. Keep empty leaves open until
    // both sides of a comparison or conditional have been checked.
    fn expr_or_vacant(&mut self, e: &Expr) -> Result<TypedExpr> {
        match bindings::Vacant::literal(e) {
            Some(shape) => self.expr_as(e, &Type::vacant(&shape)?),
            None => self.expr(e),
        }
    }

    // Give each field only its own context. A literal [] in a tuple
    // can still become List[str] after unpacking or in a later row.
    fn tuple(&mut self, fields: &[Expr], context: &[Type]) -> Result<TypedExpr> {
        let mut values = Vec::with_capacity(fields.len());
        for (i, field) in fields.iter().enumerate() {
            let value = match context.get(i) {
                Some(ty) if !ty.has_empty() => self.expr_as(field, ty)?,
                _ => match bindings::Vacant::literal(field) {
                    Some(shape) => self.expr_as(field, &Type::vacant(&shape)?)?,
                    None => self.expr(field)?,
                },
            };
            values.push(value);
        }
        Ok(TypedExpr {
            ty: Type::Tuple(values.iter().map(|v| v.ty.clone()).collect()),
            kind: Node::Tuple(values),
            line: None,
        })
    }

    fn expr_with(&mut self, e: &Expr, expected: Option<&Type>) -> Result<TypedExpr> {
        use Type::{Bool, Int, Str};
        if let Some((name, arg, negate)) = self.script.rule_test(e) {
            let target = Type::declared(self.script, &self.script.rules[name].target)?;
            let input = self.checked(arg, target)?;
            return Ok(TypedExpr {
                ty: Bool,
                kind: Node::Rule(name.into(), input, negate),
                line: None,
            });
        }
        let (ty, kind) = match e {
            Expr::Group(inner) => return self.expr(inner),
            Expr::Int(n) => (Int, Node::Constant(Value::Int(*n))),
            Expr::Tuple(items) if items.is_empty() => (Type::Unit, Node::Constant(Value::Unit)),
            Expr::Bool(b) => (Bool, Node::Constant(Value::Bool(*b))),
            Expr::Tuple(items) => return self.tuple(items, &[]),
            Expr::Field(..) if e.is_runtime_args() => {
                (Str.list()?, Node::Runtime("runtime.args", vec![]))
            }
            Expr::Str(s) if s.contains(['{', '}']) => (Str, self.template(s)?),
            Expr::Str(s) => (Str, Node::Constant(Value::Str(s.clone()))),
            Expr::Name(n) if self.script.variants.contains_key(n) && self.resolve(n).is_err() => {
                self.call(n, &[], None)?
            }
            Expr::Cast(raw, t) => self.cast(raw, t)?,
            Expr::DictFor(names, sources, key, value) => {
                let (slots, sources) = self.iteration(names, sources)?;
                let key = Box::new(self.dictionary_key(key)?);
                let value = self.expr(value)?;
                self.scopes.pop();
                (
                    Type::Dict(Box::new(value.ty.clone())),
                    Node::DictFor(slots, sources, key, Box::new(value)),
                )
            }
            Expr::Name(_) if self.absent(e) => (Type::Option(Box::new(Type::Never)), Node::Absent),
            Expr::Name(n) => {
                let slot = self.resolve(n)?;
                (self.slots[slot].ty.clone(), Node::Load(slot))
            }
            Expr::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                // Infer from a populated sibling first. Lowering may look
                // ahead but runtime evaluation stays in source order.
                if !items.is_empty() {
                    if let Some(shape) = bindings::Vacant::literal(e) {
                        return self.expr_as(e, &Type::vacant(&shape)?);
                    }
                }
                let mut item_ty = Int;
                if !items.is_empty() {
                    let i = items
                        .iter()
                        .position(|x| !self.absent(x) && bindings::Vacant::literal(x).is_none())
                        .or_else(|| items.iter().position(|x| !self.absent(x)))
                        .unwrap_or(0);
                    let first = self.expr(&items[i])?;
                    item_ty = first.ty.clone();
                    for item in &items[..i] {
                        values.push(self.expr_as(item, &item_ty)?);
                    }
                    values.push(first);
                    for item in &items[i + 1..] {
                        if matches!(item_ty, Type::Tuple(_))
                            || item_ty.has_empty() && !self.absent(item)
                        {
                            let next = match (&item_ty, item.ungrouped()) {
                                (Type::Tuple(types), Expr::Tuple(fields))
                                    if fields.len() == types.len() =>
                                {
                                    self.tuple(fields, types)?
                                }
                                (_, Expr::Dict) => self.expr_as(item, &item_ty)?,
                                _ if item_ty.has_empty() => self.expr(item)?,
                                _ => self.expr_as(item, &item_ty)?,
                            };
                            if next.ty != item_ty {
                                item_ty = item_ty.common(&next.ty).ok_or_else(|| {
                                    format!("typed.expected {item_ty:?} got {:?}", next.ty)
                                })?;
                            }
                            values.push(next);
                        } else {
                            values.push(self.expr_as(item, &item_ty)?);
                        }
                    }
                    for item in &mut values {
                        if item.ty != item_ty {
                            item.ty = item_ty.clone();
                        }
                    }
                }
                (item_ty.list()?, Node::List(values))
            }
            Expr::Range(start, end, inclusive) => {
                let end = end.as_deref().map(|e| self.checked(e, Int)).transpose()?;
                (
                    Type::Range,
                    Node::Range(self.checked(start, Int)?, end, *inclusive),
                )
            }
            Expr::Field(base, name) => {
                let base = self.expr(base)?;
                if base.ty == Type::Parameter {
                    let key = self.constraint.ok_or("typed.field")?;
                    let field = self.script.field_contracts[key]
                        .iter()
                        .find(|f| f.name == *name)
                        .ok_or_else(|| format!("contract.unknown_field {key}.{name}"))?;
                    return Ok(TypedExpr {
                        ty: Type::declared(self.script, &field.ty)?,
                        kind: Node::ContractField(Box::new(base), name.clone()),
                        line: None,
                    });
                }
                let (index, ty) = self.record_field(&base.ty, name)?;
                (ty, Node::Field(Box::new(base), index))
            }
            Expr::Each(name, source) => self.each(name, source, expected)?,
            Expr::Call(callee, args) => match (callee.as_ref(), args.as_slice()) {
                (Expr::Name(name), [Arg::Pos(value)])
                    if matches!(name.as_str(), "Some" | "Ok" | "Err") =>
                {
                    let inner = self.expr_or_vacant(value)?;
                    let ty = Type::wrapped(name, inner.ty.clone());
                    let inner = Box::new(inner);
                    let node = if name == "Some" {
                        Node::Present(inner)
                    } else {
                        Node::Wrap(name == "Ok", inner)
                    };
                    (ty, node)
                }
                (Expr::Name(name), [Arg::Pos(raw), Arg::Pos(sep)]) if name == "split" => {
                    let ty =
                        Type::Result(Box::new(Str.list()?), Box::new(Type::BuiltinError("split")));
                    (
                        ty,
                        Node::Split(self.checked(raw, Str)?, self.checked(sep, Str)?),
                    )
                }
                (Expr::Name(name), args) => self.call(name, args, expected)?,
                (Expr::Field(base, method), args) if matches!(&**base,Expr::Field(root,service) if matches!(&**root,Expr::Name(n) if n=="runtime") && service!="args") => {
                    self.runtime(base, method, args)?
                }
                (Expr::Field(base, method), [Arg::Pos(key)]) if method == "get" => {
                    let base = self.expr_or_vacant(base)?;
                    let (index, ty) = self.read_index(&base.ty, key)?;
                    // A missing item has no payload to constrain the fallback.
                    // Keep the index expression so errors and charges still occur.
                    let ty = if base.ty == Type::EmptyList && index.ty == Type::Int {
                        Type::Never
                    } else {
                        ty
                    };
                    let call = match base.kind {
                        Node::Load(slot)
                            if matches!(base.ty, Type::Dict(_) | Type::EmptyDict)
                                && super::eval::stable_argument(key) =>
                        {
                            Node::LocalGet(slot, Box::new(index))
                        }
                        _ => Node::Get(Box::new(base), Box::new(index)),
                    };
                    (Type::Option(Box::new(ty)), call)
                }
                (Expr::Field(base, method), []) if method == "to_json" => self.json_output(base)?,
                (Expr::Field(list, method), []) if method == "sort" => {
                    let source = self.expr(list)?;
                    if !matches!(source.ty, Type::Record(_)) {
                        if !matches!(source.ty.read_element()?, Int | Str) {
                            return Err("type.sort".into());
                        }
                        (source.ty.clone(), Node::Sort(Box::new(source)))
                    } else {
                        self.method(list, method, args)?
                    }
                }
                (Expr::Field(base, method), args) => {
                    if let Some(op) =
                        super::ByteOp::constructor(base, method, |n| self.resolve(n).is_ok())
                    {
                        let [Arg::Pos(input)] = args else {
                            return Err("call.arity".into());
                        };
                        let ty = Type::declared(self.script, op.input())?;
                        (
                            Type::declared(self.script, op.output())?,
                            Node::Bytes(op, self.checked(input, ty)?),
                        )
                    } else if let Some(name) =
                        base.json_receiver(method, |n| self.resolve(n).is_ok())
                    {
                        let [Arg::Pos(raw)] = args else {
                            return Err("call.arity".into());
                        };
                        let output = Type::declared(self.script, name)?;
                        (
                            Type::Result(Box::new(output), Box::new(Str)),
                            Node::FromJson(name.into(), self.checked(raw, Str)?),
                        )
                    } else {
                        self.method(base, method, args)?
                    }
                }
                _ => return Err("typed.call".into()),
            },
            Expr::Index(list, index) => {
                let list = self.expr(list)?;
                let (key, ty) = self.read_index(&list.ty, index)?;
                let node = match list.kind {
                    Node::Load(slot)
                        if !matches!(list.ty, Type::Tuple(_))
                            && matches!(key.ty, Type::Int | Type::Range | Type::Str)
                            && super::eval::stable_argument(index) =>
                    {
                        Node::LocalIndex(slot, Box::new(key))
                    }
                    _ => Node::Index(Box::new(list), Box::new(key)),
                };
                (ty, node)
            }
            Expr::Unary(op, inner) if op == "-" => (Int, Node::Negate(self.checked(inner, Int)?)),
            Expr::Unary(op, inner) if op == "not" => (Bool, Node::Not(self.checked(inner, Bool)?)),
            Expr::Binary(left, op, right) => {
                let left = self.expr(left)?;
                let b = if left.ty == Type::Never {
                    Box::new(self.expr(right)?)
                } else {
                    self.checked(right, left.ty.clone())?
                };
                let ty = b.ty.clone();
                let a = Box::new(left.expect(ty.clone())?);
                let kind = match (op.as_str(), &ty) {
                    ("+", Int | Str) => Node::Add(a, b),
                    ("-", Int) => Node::Subtract(a, b),
                    ("*", Int) => Node::Multiply(a, b),
                    ("/", Int) => return Err(super::check::INTEGER_DIVISION.into()),
                    ("//", Int) => Node::Divide(a, b),
                    ("%", Int) => Node::Remainder(a, b),
                    ("and", Bool) => Node::Logic(Logic::And, a, b),
                    ("or", Bool) => Node::Logic(Logic::Or, a, b),
                    _ => return Err(format!("typed.operator {op} {ty:?}")),
                };
                (ty, kind)
            }
            Expr::Compare(first, tail)
                if tail.len() == 1 && matches!(tail[0].0.as_str(), "in" | "not in") =>
            {
                let right = self.expr_or_vacant(&tail[0].1)?;
                let key = match &right.ty {
                    Type::EmptyList => Box::new(self.expr_or_vacant(first)?),
                    Type::Dict(_) | Type::EmptyDict => Box::new(self.dictionary_key(first)?),
                    Type::Range | Type::Bytes => self.checked(first, Int)?,
                    t => {
                        let item = t.read_element()?;
                        if item.has_empty() {
                            let key = self.expr_or_vacant(first)?;
                            item.common(&key.ty)
                                .ok_or_else(|| format!("type.expected {item}"))?;
                            Box::new(key)
                        } else {
                            self.checked(first, item)?
                        }
                    }
                };
                (
                    Bool,
                    Node::Contains(key, Box::new(right), tail[0].0 == "not in"),
                )
            }
            Expr::Compare(first, tail) => {
                let left = self.expr_or_vacant(first)?;
                let mut common = left.ty.clone();
                let mut rest = Vec::with_capacity(tail.len());
                for (symbol, rhs) in tail {
                    let op = Operator::parse(symbol).ok_or("typed.comparison")?;
                    let right = if common.has_empty() {
                        let other = self.expr_or_vacant(rhs)?;
                        common = common.comparison(symbol, &other.ty)?;
                        other
                    } else {
                        self.expr_as(rhs, &common)?
                    };
                    if !matches!(common, Int | Str) && !matches!(op, Operator::Eq | Operator::Ne) {
                        return Err("typed.comparison".into());
                    }
                    rest.push((op, right));
                }
                (Bool, Node::Compare(Box::new(left), rest))
            }
            Expr::If(test, yes, no) => {
                let test = self.expr(test)?;
                let yes = self.expr_or_vacant(yes)?;
                let no = self.expr_or_vacant(no)?;
                return TypedExpr::conditional(test, yes, no);
            }
            Expr::Dict => return Err("typed.dict_annotation".into()),
            Expr::Unary(..) => return Err("typed.expression".into()),
        };
        Ok(TypedExpr {
            ty,
            kind,
            line: None,
        })
    }
}

fn binding(pattern: &Pattern) -> Result<&str> {
    match pattern {
        Pattern::Bind(n) => Ok(n),
        Pattern::Wild => Ok("_"),
        _ => Err("typed.binding".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reject(source: &str, reason: &str) {
        let script = Script::parse(source).unwrap();
        let err = script.typed("f").unwrap_err();
        assert!(
            err.contains(reason),
            "{source}\nexpected {reason}, got {err}"
        );
    }

    #[test]
    fn rejects_inconsistent_types_even_on_unvisited_paths() {
        assert_eq!(
            Script::parse("fn f() -> bool:\n\treturn false and [0] < [1]").unwrap_err(),
            "2 type.comparison"
        );
        assert_eq!(
            Script::parse("fn f() -> int:\n\tvar n = 0\n\tif false:\n\t\tn = 'x'\n\treturn n")
                .unwrap_err(),
            "4 type.assignment n expected int got str (line 2)"
        );
        for (src, reason) in [
            (
                "fn f(a: List[int]) -> int:\n\tif false:\n\t\treturn a['x']\n\treturn 2",
                "3 type.list_index expected int or range got str",
            ),
            (
                "fn f() -> int:\n\treturn 1\n\tlet a = [1, [false][0]]",
                "3 type.expected int",
            ),
            (
                "fn f(x: List[int] = [1, [true][0]]) -> int:\n\treturn x[0]",
                "1 type.expected int",
            ),
            (
                "fn f(a: List[int]) -> int:\n\treturn a.sort()",
                "2 type.expected int",
            ),
        ] {
            assert_eq!(Script::parse(src).unwrap_err(), reason);
        }
    }

    #[test]
    fn rejects_partial_returns_and_inconsistent_arms() {
        assert_eq!(
            Script::parse("fn f(n: int) -> int:\n\tif n > 0:\n\t\treturn n").unwrap_err(),
            "1 return.missing f",
        );
        assert_eq!(Script::parse("fn f(n: int) -> str:\n\tlet y: str\n\t\tmatch n:\n\t\t\t0 => 2\n\t\t\telse => 'x'\n\treturn y").unwrap_err(), "4 type.expected str");
        assert_eq!(
            Script::parse(
                "fn f(n: int) -> str:\n\tlet y: str\n\t\tmatch n:\n\t\t\t0 => 'x'\n\treturn y"
            )
            .unwrap_err(),
            "3 match.else",
        );
        assert_eq!(
            Script::parse(
                "fn f() -> int:\n\tlet y: int\n\t\ttrue => 1\n\t\telse => 'x'\n\treturn y"
            )
            .unwrap_err(),
            "4 type.expected int",
        );
        let s =
            Script::parse("fn f(n: int) -> int:\n\tif n > 0:\n\t\treturn 1\n\telse:\n\t\treturn 0")
                .unwrap();
        assert!(matches!(
            s.typed("f").unwrap().instructions()[0].kind,
            Action::If(..)
        ));
    }

    #[test]
    fn locals_get_distinct_slots_and_keep_their_declared_types() {
        let s = Script::parse(
            "type Score = int in 0..=100\nfn f(x: Score) -> int where result >= 0:\n\tvar n = x\n\tif x == 0:\n\t\tlet n: Score = x\n\t\treturn n\n\tn = n + 1\n\treturn n",
        ).unwrap();
        let ir = s.typed("f").unwrap();
        assert_eq!(ir.result_slot(), 1);
        assert_eq!(ir.slots().len(), 4);
        assert_eq!(ir.slots()[0].declared.as_deref(), Some("Score"));
        assert_eq!(ir.slots()[2].ty, Type::Int);
        assert!(ir.slots()[2].mutable);
        assert!(!ir.slots()[3].mutable);
        assert_eq!(ir.slots()[3].declared.as_deref(), Some("Score"));
        let Action::If(_, yes, _) = &ir.instructions()[1].kind else {
            panic!()
        };
        assert!(matches!(
            yes[1].kind,
            Action::Return(TypedExpr {
                kind: Node::Load(3),
                ..
            })
        ));
        assert!(matches!(ir.instructions()[2].kind, Action::Store(2, _)));
        assert!(matches!(
            ir.instructions()[3].kind,
            Action::Return(TypedExpr {
                kind: Node::Load(2),
                ..
            })
        ));
        assert_eq!(ir.contracts().len(), 1);
    }

    #[test]
    fn unsupported_code_never_claims_an_ir_or_a_builtin() {
        reject(
            "fn f(xs: Dict[int, str]) -> int:\n\treturn 0",
            "typed.unsupported_type",
        );
        assert_eq!(
            Script::parse("fn f(x: int) -> int:\n\treturn f(x) + [false]").unwrap_err(),
            "2 type.arithmetic +",
        );
        let script = Script::parse("fn count(xs: List[int]) -> int:\n\treturn 999\nfn f(xs: List[int]) -> int:\n\treturn count(xs)").unwrap();
        let plan = script.typed("f").unwrap();
        assert_eq!(plan.callees().next().unwrap().name(), "count");
        assert_eq!(
            plan.call(vec![Value::List(vec![].into())]).unwrap(),
            Value::Int(999)
        );
        let s = Script::parse("import std.stats.count\nfn main() -> Unit:\n\treturn ()").unwrap();
        assert_eq!(
            s.typed("count")
                .unwrap()
                .call(vec![Value::List(vec![].into())])
                .unwrap(),
            Value::Int(0)
        );
        for name in ["main", "absent"] {
            assert!(s.typed(name).is_err());
        }
    }
}
