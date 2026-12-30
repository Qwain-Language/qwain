//! Look for counterexamples to declared rules. Only a pair of observed
//! outcomes can contradict a relation. An unexecuted call is never a vote.
use super::gaps::Slot;
use super::*;
use crate::script::{
    properties::{self, Row, Rule},
    stream, types,
};

pub(super) mod shared;
mod suggest;
pub use shared::{ContractWitness, RejectedResult, SharedAudit};
pub use suggest::ContractSuggestions;
const MAX_TARGETS: usize = 64;
const MAX_CALLS: usize = 4096;

#[derive(Debug)]
pub struct AuditReport {
    pub functions: Vec<AuditedFunction>,
    pub unannotated: usize,
}

#[derive(Debug)]
pub struct AuditedFunction {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub property_line: Option<usize>,
    pub rules: Vec<String>,
    pub contracts: usize,
    pub probes: usize,
    pub exhaustive: bool,
    pub finding: Option<Finding>,
}

#[derive(Debug)]
pub struct ObservedCall {
    pub args: Vec<Value>,
    pub actual: Value,
}

#[derive(Debug)]
pub enum Finding {
    Property {
        rule: String,
        reason: &'static str,
        first: ObservedCall,
        second: ObservedCall,
    },
    Example {
        line: usize,
        expected: Value,
        call: ObservedCall,
    },
    Contract {
        args: Vec<Value>,
        error: String,
        rejected: Option<RejectedResult>,
    },
    Incomplete {
        args: Option<Vec<Value>>,
        error: String,
    },
}

impl Finding {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Property { .. } => "audit.property",
            Self::Example { .. } => "audit.example",
            Self::Contract { .. } => "contract.failed",
            Self::Incomplete { .. } => "audit.incomplete",
        }
    }
}

impl AuditReport {
    pub fn status(&self) -> &'static str {
        if self.functions.is_empty() {
            "no_rules"
        } else if self
            .functions
            .iter()
            .any(|f| matches!(f.finding, Some(Finding::Incomplete { .. })))
        {
            "incomplete"
        } else if self.functions.iter().any(|f| f.finding.is_some()) {
            "counterexample"
        } else {
            "no_counterexample"
        }
    }
}

impl Script {
    /// Audit local declarations. No host capabilities are granted.
    pub fn audit(&self) -> Result<AuditReport> {
        with_stack(|| audit([("", self)]))
    }
}

impl Snapshot {
    /// Audit exactly the reachable declarations, including a shared module once.
    pub fn audit(&self) -> Result<AuditReport> {
        with_stack(|| audit(self.files()))
    }
}

fn audit<'a>(files: impl IntoIterator<Item = (&'a str, &'a Script)>) -> Result<AuditReport> {
    let mut report = AuditReport {
        functions: Vec::new(),
        unannotated: 0,
    };
    let mut targets = vec![];
    for (path, script) in files {
        for f in script.local_functions() {
            if f.example_where.is_none() && f.contracts.is_empty() {
                report.unannotated += 1;
                continue;
            }
            if targets.len() == MAX_TARGETS {
                return Err("audit.function_limit".into());
            }
            targets.push((path, script, f));
        }
    }
    let mut budget = Allowance::default();
    for (path, script, f) in targets {
        let rules = properties::rules(script, f)?;
        report
            .functions
            .push(audit_one(path, script, f, &rules, &mut budget));
    }
    Ok(report)
}

fn audit_one(
    path: &str,
    script: &Script,
    f: &Function,
    rules: &[Rule],
    budget: &mut Allowance,
) -> AuditedFunction {
    let mut item = AuditedFunction {
        path: path.into(),
        name: f.name.clone(),
        line: f.line,
        property_line: f
            .example_where
            .as_ref()
            .filter(|_| !rules.is_empty())
            .map(|h| h.line),
        rules: rules.iter().map(|r| r.label(f)).collect(),
        contracts: f.contracts.len(),
        probes: 0,
        exhaustive: false,
        finding: None,
    };
    item.finding = match search(script, f, rules, budget, &mut item) {
        Ok(finding) => finding,
        Err(error) => Some(Finding::Incomplete { args: None, error }),
    };
    item
}

// Fresh frames for every call, even on a failed contract. Neither a new
// function nor crossing a module boundary replenishes the project budget.
pub(super) struct Fuel {
    steps: usize,
    bytes: usize,
}
impl Default for Fuel {
    fn default() -> Self {
        Self {
            steps: stream::VM_STEPS,
            bytes: stream::VM_BYTES,
        }
    }
}
impl Fuel {
    pub(super) fn run<'a, T>(
        &mut self,
        script: &'a Script,
        invoke: impl FnOnce(&mut Vm<'a>) -> T,
    ) -> T {
        let mut vm = Vm::new(script, &[], None);
        vm.steps = self.steps;
        vm.bytes_left = self.bytes;
        let result = invoke(&mut vm);
        self.steps = vm.steps;
        self.bytes = vm.bytes_left;
        result
    }
}
#[derive(Default)]
struct Allowance {
    calls: usize,
    source: Fuel,
    typed: Fuel,
}

fn search(
    script: &Script,
    f: &Function,
    rules: &[Rule],
    budget: &mut Allowance,
    report: &mut AuditedFunction,
) -> Result<Option<Finding>> {
    if !properties::supported(script, f) {
        return Err("audit.unsupported_signature".into());
    }
    let typed = script.compile_local(&f.name)?;
    // 'examples where' is already checked for literal inputs and outputs.
    // Other examples can contain expressions. Never execute one to obtain a seed.
    let rows = if !rules.is_empty() {
        f.examples
            .iter()
            .map(|case| Row::read(script, f, case))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let (inputs, complete) = candidates(script, f, rules, &rows)?;
    let mut seen: Vec<ObservedCall> = Vec::new();
    for args in inputs {
        if budget.calls == MAX_CALLS {
            return Err("audit.call_limit".into());
        }
        report.probes += 1;
        budget.calls += 1;
        let actual = match budget.observe(script, f, &typed, &args) {
            Ok(actual) => actual,
            Err((error, rejected)) => {
                if error.split_whitespace().nth(1) == Some("contract.failed") {
                    return Ok(Some(Finding::Contract {
                        args,
                        error,
                        rejected,
                    }));
                }
                return Ok(Some(Finding::Incomplete {
                    args: Some(args),
                    error,
                }));
            }
        };
        if let Some(row) = rows
            .iter()
            .find(|row| row.args == args && row.expected != actual)
        {
            return Ok(Some(Finding::Example {
                line: row.line,
                expected: row.expected.clone(),
                call: ObservedCall { args, actual },
            }));
        }
        for rule in rules {
            for prior in &seen {
                if let Some(reason) = rule.violation(&prior.args, &prior.actual, &args, &actual) {
                    return Ok(Some(Finding::Property {
                        rule: rule.label(f),
                        reason,
                        first: ObservedCall {
                            args: prior.args.clone(),
                            actual: prior.actual.clone(),
                        },
                        second: ObservedCall { args, actual },
                    }));
                }
            }
        }
        seen.push(ObservedCall { args, actual });
    }
    report.exhaustive = complete;
    Ok(None)
}

#[derive(Clone, Copy)]
enum Domain {
    Flag,
    Int(i64, i64),
}
impl Domain {
    fn new(ty: &str) -> Result<Self> {
        match ty {
            "bool" => Ok(Self::Flag),
            "int" => Ok(Self::Int(i64::MIN, i64::MAX)),
            _ => {
                let (lo, end) = types::bounds(ty.strip_prefix("int in ").ok_or("audit.domain")?)?;
                Ok(Self::Int(lo, (end - 1) as i64))
            }
        }
    }
    fn len(self) -> Option<usize> {
        match self {
            Self::Flag => Some(2),
            Self::Int(lo, hi) => usize::try_from(i128::from(hi) - i128::from(lo) + 1).ok(),
        }
    }
    fn at(self, k: usize) -> Value {
        match self {
            Self::Flag => Value::Bool(k != 0),
            Self::Int(lo, _) => Value::Int((i128::from(lo) + k as i128) as i64),
        }
    }
    fn center(self) -> Value {
        match self {
            Self::Flag => Value::Bool(false),
            Self::Int(lo, hi) => Value::Int(0.clamp(lo, hi)),
        }
    }
}

/// Shared by property and mutation checks. A width or product that does
/// not fit in usize must never wrap into a small, apparently complete set.
pub(super) struct Product {
    base: Vec<Value>,
    domains: Vec<(Slot, Domain)>,
    pub size: Option<usize>,
}

impl Product {
    // When enumeration is too large, sweep short axes with the other
    // coordinates held at simple values. These slices never prove coverage.
    pub fn slices(&self, mut offer: impl FnMut(Vec<Value>) -> bool) {
        if self.size.is_none() {
            return;
        }
        let mut middle = self.base.clone();
        for (slot, domain) in &self.domains {
            if let Some(width @ 2..=64) = domain.len() {
                slot.set(&mut middle, &domain.at((width - 1) / 2));
            }
        }
        for anchor in [&self.base, &middle] {
            for (slot, domain) in &self.domains {
                let Some(width @ 2..=64) = domain.len() else {
                    continue;
                };
                for i in 0..width {
                    let mut args = anchor.clone();
                    slot.set(&mut args, &domain.at(i));
                    if offer(args) {
                        return;
                    }
                }
            }
        }
    }

    fn point(&self, mut k: usize) -> Vec<Value> {
        let mut args = self.base.clone();
        for (slot, domain) in &self.domains {
            // A checked product of nonempty domains fits every factor.
            let width = domain.len().expect("checked domain size");
            slot.set(&mut args, &domain.at(k % width));
            k /= width;
        }
        args
    }

    pub fn all(&self) -> Option<impl ExactSizeIterator<Item = Vec<Value>> + '_> {
        let size = self.size.filter(|&n| n <= PROBE_LIMIT)?;
        Some((0..size).map(|k| self.point(k)))
    }

    // One point per stratum of the flattened product. Bit reversal
    // spreads even a short prefix across the domain. Vary the offset
    // to avoid always fixing the low digits on power-of-two widths.
    fn spread(&self, mut offer: impl FnMut(Vec<Value>) -> bool) {
        let Some(size) = self.size else { return };
        debug_assert!(PROBE_LIMIT.is_power_of_two() && size > PROBE_LIMIT);
        let edge = |i: usize| (i as u128 * size as u128 / PROBE_LIMIT as u128) as usize;
        let mut state = 1u64;
        for i in 0..PROBE_LIMIT {
            let bin = i.reverse_bits() >> (usize::BITS - PROBE_LIMIT.ilog2());
            let start = edge(bin);
            let width = edge(bin + 1) - start;
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let offset = ((state as u128 * width as u128) >> 64) as usize;
            if offer(self.point(start + offset)) {
                break;
            }
        }
    }
}

pub(super) fn product(script: &Script, f: &Function) -> Result<Product> {
    // Enumerate scalar coordinates, but always invoke the function on
    // complete values. Swapping two records moves all their fields together.
    let mut domains = vec![];
    let mut base = vec![];
    for (index, param) in f.params.iter().enumerate() {
        let ty = script.resolve_alias(&param.ty);
        if let Some(fields) = script.records.get(ty) {
            let mut entries = Vec::with_capacity(fields.len());
            for (i, p) in fields.iter().enumerate() {
                let d = Domain::new(script.resolve_alias(&p.ty))?;
                domains.push((
                    Slot {
                        index,
                        field: Some(i),
                    },
                    d,
                ));
                entries.push((p.name.clone(), d.center()));
            }
            base.push(Value::Record(ty.into(), entries));
        } else {
            let d = Domain::new(ty)?;
            domains.push((Slot { index, field: None }, d));
            base.push(d.center());
        }
    }
    let size = domains
        .iter()
        .try_fold(1usize, |n, (_, d)| n.checked_mul(d.len()?));
    Ok(Product {
        base,
        domains,
        size,
    })
}

fn candidates(
    script: &Script,
    f: &Function,
    rules: &[Rule],
    rows: &[Row],
) -> Result<(Vec<Vec<Value>>, bool)> {
    let space = product(script, f)?;
    let mut out = vec![];
    let add = |out: &mut Vec<Vec<Value>>, args: Vec<Value>| {
        if out.len() < PROBE_LIMIT
            && !out.contains(&args)
            && f.params
                .iter()
                .zip(&args)
                .all(|(param, arg)| script.ensure(&param.ty, arg).is_ok())
        {
            out.push(args);
        }
    };
    for row in rows {
        add(&mut out, row.args.clone());
    }
    if let Some(inputs) = space.all() {
        let size = inputs.len();
        for args in inputs {
            add(&mut out, args);
        }
        if out.len() != size {
            return Err("audit.domain".into());
        }
        return Ok((out, true));
    }
    let mut seeds = out.clone();
    // Sweep short axes on larger finite contracts too. A single step
    // around the lower bound can miss the first asymmetric partition.
    if !f.contracts.is_empty() && rules.is_empty() {
        space.slices(|args| {
            add(&mut out, args);
            out.len() >= PROBE_LIMIT / 2
        });
    }
    let Product { base, domains, .. } = &space;
    let boundary = gaps::boundary_inputs(script, f);
    seeds.push(base.clone());
    // A numeric boundary may only matter with a flag enabled.
    for (slot, domain) in domains {
        if matches!(domain, Domain::Flag) {
            let mut other = base.clone();
            slot.set(&mut other, &Value::Bool(true));
            if !seeds.contains(&other) {
                seeds.push(other);
            }
        }
    }
    // Try both sides of each known boundary, holding other arguments fixed.
    // Pair each new input with its own swap, including unseen inputs.
    let mut propose = |args: Vec<Value>| {
        add(&mut out, args.clone());
        for rule in rules {
            if let Rule::Symmetric(i, j) = *rule {
                let mut other = args.clone();
                other.swap(i, j);
                add(&mut out, other);
            }
        }
        out.len() == PROBE_LIMIT
    };
    for seed in &seeds {
        if propose(seed.clone()) {
            return Ok((out, false));
        }
        for args in boundary(seed) {
            if propose(args) {
                return Ok((out, false));
            }
        }
    }
    for seed in &seeds {
        for (slot, _) in domains {
            let value = slot.get(seed);
            let mut change = |v| {
                let mut args = seed.clone();
                slot.set(&mut args, &v);
                propose(args)
            };
            match value {
                Value::Bool(v) => {
                    if change(Value::Bool(!v)) {
                        return Ok((out, false));
                    }
                }
                Value::Int(n) => {
                    for x in [
                        n.checked_sub(1),
                        n.checked_add(1),
                        Some(0),
                        Some(1),
                        Some(-1),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if change(Value::Int(x)) {
                            return Ok((out, false));
                        }
                    }
                }
                _ => unreachable!("scalar inputs"),
            }
        }
    }
    // Sample interior values before the extrema. A checked overflow at
    // either extreme ends this function's search with an incomplete result.
    for x in [2, -2, 7, -7, 16, -16, 64, -64, 256, -256] {
        for (slot, domain) in domains {
            if let Domain::Int(lo, hi) = *domain {
                let mut args = base.clone();
                slot.set(&mut args, &Value::Int(x.clamp(lo, hi)));
                if propose(args) {
                    return Ok((out, false));
                }
            }
        }
    }
    for (slot, domain) in domains {
        if let Domain::Int(lo, hi) = *domain {
            let mid = (i128::from(lo) + i128::from(hi)).div_euclid(2) as i64;
            for x in [mid, lo, hi] {
                let mut args = base.clone();
                slot.set(&mut args, &Value::Int(x));
                if propose(args) {
                    return Ok((out, false));
                }
            }
        }
    }
    // Keep previous seeds and boundary coverage ahead of the extra work.
    if !f.contracts.is_empty() {
        space.spread(propose);
    }
    Ok((out, false))
}
