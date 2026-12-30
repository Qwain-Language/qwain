//! A rejected result is evidence only when both engines saw it in the
//! outermost frame. Matching error strings alone say nothing about values.
use super::*;
use crate::script::{eval, typed::TypedFunction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedResult {
    /// One-based position in the function's where clause.
    pub clause: usize,
    pub actual: BehaviorAnswer,
    pub expected: Option<BehaviorAnswer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractWitness {
    pub args: Vec<Value>,
    pub rejected: RejectedResult,
}

#[derive(Debug, Default)]
pub struct SharedAudit {
    pub probes: usize,
    pub exhaustive: bool,
    pub left: Option<ContractWitness>,
    pub right: Option<ContractWitness>,
    pub shared: bool,
    /// Same outer clause, inputs and value, without evidence that both
    /// rules mean the same thing. Preserve the individual failures too.
    pub matching_rejection: Option<ContractWitness>,
}

impl SharedAudit {
    pub fn status(&self) -> &'static str {
        if self.shared {
            "shared_failure"
        } else if self.left.is_some() || self.right.is_some() {
            "contract_failure"
        } else {
            "no_counterexample"
        }
    }
}

impl Allowance {
    pub(super) fn observe(
        &mut self,
        script: &Script,
        f: &Function,
        plan: &TypedFunction<'_>,
        args: &[Value],
    ) -> std::result::Result<Value, (String, Option<RejectedResult>)> {
        let a = self.source.run(script, |vm| {
            (vm.invoke_pure(script, &f.name, args.to_vec()), vm.rejected)
        });
        let b = self.typed.run(script, |vm| {
            (plan.invoke_in(args.to_vec(), None, vm), vm.rejected)
        });
        if a != b {
            let error = [&a.0, &b.0]
                .into_iter()
                .filter_map(|r| r.as_ref().err())
                .find(|e| e.split_whitespace().any(|key| key.starts_with("limit.")))
                .cloned()
                .unwrap_or_else(|| "typed.disagreement".into());
            return Err((error, None));
        }
        let (value, rejected) = a;
        value.map_err(|error| {
            let detail = rejected.map(|(index, actual)| RejectedResult {
                clause: index + 1,
                actual,
                expected: expectation(f, args, &f.contracts[index]),
            });
            (error, detail)
        })
    }
}

// Read only literal scalar arithmetic on the original arguments. Never
// replay calls, inspect body locals or invent a value for an inequality.
fn scalar(f: &Function, args: &[Value], e: &Expr) -> Option<BehaviorAnswer> {
    use BehaviorAnswer::{Bool, Int};
    match e.ungrouped() {
        Expr::Int(n) => Some(Int(*n)),
        Expr::Bool(b) => Some(Bool(*b)),
        Expr::Name(n) if n != "result" => {
            match args.get(f.params.iter().position(|p| &p.name == n)?)? {
                Value::Int(n) => Some(Int(*n)),
                Value::Bool(b) => Some(Bool(*b)),
                _ => None,
            }
        }
        Expr::Unary(op, inner) if op == "-" => match scalar(f, args, inner)? {
            Int(n) => n.checked_neg().map(Int),
            _ => None,
        },
        Expr::Binary(x, op, y) => {
            let (Int(a), Int(b)) = (scalar(f, args, x)?, scalar(f, args, y)?) else {
                return None;
            };
            match eval::numeric(a, op, b).ok()? {
                Value::Int(n) => Some(Int(n)),
                _ => None,
            }
        }
        _ => None,
    }
}

// A false "guard or result == value" fixes the value only if changing
// the result cannot also change the guard.
fn comparison<'a>(f: &Function, args: &[Value], e: &'a Expr) -> Option<(&'a str, BehaviorAnswer)> {
    let mut clause = e.ungrouped();
    while let Expr::Binary(guard, op, tail) = clause {
        if op != "or" {
            return None;
        }
        match guard.ungrouped() {
            Expr::Compare(first, rest) => {
                scalar(f, args, first)?;
                for (_, other) in rest {
                    scalar(f, args, other)?;
                }
            }
            other => {
                scalar(f, args, other)?;
            }
        }
        clause = tail.ungrouped();
    }
    let Expr::Compare(first, rest) = clause else {
        return None;
    };
    let [(op, other)] = rest.as_slice() else {
        return None;
    };
    let result = |e: &Expr| matches!(e.ungrouped(), Expr::Name(name) if name == "result");
    if result(first) {
        Some((op, scalar(f, args, other)?))
    } else if result(other) {
        Some((op, scalar(f, args, first)?))
    } else {
        None
    }
}

fn expectation(f: &Function, args: &[Value], clause: &Expr) -> Option<BehaviorAnswer> {
    let (op, expected) = comparison(f, args, clause)?;
    (op == "==").then_some(expected)
}

// Allow decimal fields and other fixed radices. A nonzero positive
// divisor keeps these projections total, including at i64::MIN.
fn result_part(e: &Expr) -> bool {
    match e.ungrouped() {
        Expr::Name(n) => n == "result",
        Expr::Binary(x, op, d) if matches!(op.as_str(), "//" | "%") => {
            matches!(d.ungrouped(), Expr::Int(n) if *n > 0) && result_part(x)
        }
        _ => false,
    }
}

// A named predicate can be used as evidence when both closed implementations
// match. Refuse changed, imported or transitively dependent predicates. The
// compiled call graph includes the branches skipped on this particular input.
fn same_predicate(
    modules: [&Script; 2],
    plans: &[TypedFunction<'_>; 2],
    caller: &Function,
    clause: &Expr,
) -> bool {
    let Expr::Call(callee, args) = clause.ungrouped() else {
        return false;
    };
    let Expr::Name(name) = callee.as_ref() else {
        return false;
    };
    let [left, right] = modules;
    let (Some(a), Some(b)) = (left.functions.get(name), right.functions.get(name)) else {
        return false;
    };
    if !left.is_local(a)
        || !right.is_local(b)
        || a.result != "bool"
        || b.result != "bool"
        || a.params.len() != args.len()
        || a.params != b.params
        || a.generic_item
        || b.generic_item
        || a.aggregate
        || b.aggregate
        || a.contracts != b.contracts
        || a.body != b.body
        || left.aliases != right.aliases
        || left.records != right.records
        || left.variants != right.variants
        || left.rules != right.rules
    {
        return false;
    }
    let mut takes_result = false;
    for arg in args {
        let crate::script::Arg::Pos(e) = arg else {
            return false;
        };
        if result_part(e) {
            takes_result = true;
        } else if !matches!(e.ungrouped(), Expr::Name(n) if caller.params.iter().any(|p| p.name == *n))
        {
            return false;
        }
    }
    takes_result
        && plans.iter().all(|plan| {
            plan.callees().any(|p| {
                p.name() == name
                    && p.module_name() == plan.module_name()
                    && p.callees().next().is_none()
            })
        })
}

impl Script {
    /// Compare result contracts over the same inputs, including inputs on
    /// which the functions agree. Examples do not serve as an oracle here.
    pub fn audit_shared(&self, other: &Script, name: &str) -> Result<SharedAudit> {
        with_stack(|| compare(self, other, name))
    }
}

pub(in crate::script::behavior) fn compare(
    left: &Script,
    right: &Script,
    name: &str,
) -> Result<SharedAudit> {
    let f = left.local_function(name)?;
    let g = right.local_function(name)?;
    if f.contracts.is_empty() || g.contracts.is_empty() {
        return Err("audit.no_contract".into());
    }
    if !properties::supported(left, f) || !properties::supported(right, g) {
        return Err("audit.unsupported_signature".into());
    }
    let same_type = |a: &str, b: &str| {
        let (a, b) = (left.resolve_alias(a), right.resolve_alias(b));
        a == b
            && match (left.records.get(a), right.records.get(b)) {
                (None, None) => true,
                (Some(x), Some(y)) => {
                    x.len() == y.len()
                        && x.iter().zip(y).all(|(p, q)| {
                            p.name == q.name
                                && left.resolve_alias(&p.ty) == right.resolve_alias(&q.ty)
                        })
                }
                _ => false,
            }
    };
    if f.params.len() != g.params.len()
        || !same_type(&f.result, &g.result)
        || !f
            .params
            .iter()
            .zip(&g.params)
            .all(|(a, b)| a.name == b.name && same_type(&a.ty, &b.ty))
    {
        return Err("audit.signature_mismatch".into());
    }
    if f.contracts != g.contracts {
        return Err("audit.contract_mismatch".into());
    }
    let plans = [left.compile_local(name)?, right.compile_local(name)?];
    let (mut inputs, complete) = candidates(left, f, &[], &[])?;
    // A branch added only on the right can expose a previously unseen
    // boundary. Interleave both searches under one cap on distinct inputs.
    if !complete {
        let (other, _) = candidates(right, g, &[], &[])?;
        let mut merged = Vec::new();
        for args in (0..inputs.len().max(other.len()))
            .flat_map(|i| [inputs.get(i), other.get(i)])
            .flatten()
        {
            if !merged.contains(args) {
                merged.push(args.clone());
                if merged.len() == PROBE_LIMIT {
                    break;
                }
            }
        }
        inputs = merged;
    }
    let mut budget = Allowance::default();
    let mut report = SharedAudit::default();
    let size = inputs.len();
    let mut predicates = std::collections::BTreeMap::new();
    for args in inputs {
        report.probes += 1;
        let mut check = |s: &Script, function: &Function, plan: &TypedFunction<'_>| match budget
            .observe(s, function, plan, &args)
        {
            Ok(_) => Ok(None),
            Err((_, Some(rejected))) => Ok(Some(ContractWitness {
                args: args.clone(),
                rejected,
            })),
            Err((e, None)) => Err(format!("audit.incomplete {e}")),
        };
        let a = check(left, f, &plans[0])?;
        let b = check(right, g, &plans[1])?;
        if let (Some(x), Some(y)) = (&a, &b) {
            // Different results can fail the same rule. A helper used by a
            // rule can also differ between files.
            let clause = &f.contracts[x.rejected.clause - 1];
            if x == y
                && (comparison(f, &args, clause).is_some()
                    || *predicates
                        .entry(x.rejected.clause)
                        .or_insert_with(|| same_predicate([left, right], &plans, f, clause)))
            {
                report.shared = true;
                report.matching_rejection = None;
                report.exhaustive = complete && report.probes == size;
                report.left = a;
                report.right = b;
                return Ok(report);
            }
            if x == y && report.matching_rejection.is_none() {
                report.matching_rejection = Some(x.clone());
            }
        }
        if report.left.is_none() {
            report.left = a;
        }
        if report.right.is_none() {
            report.right = b;
        }
    }
    report.exhaustive = complete;
    Ok(report)
}

// A replacement can change which boundaries the sampler visits. Always
// replay the known failures, even if a new search would not select them.
pub(in crate::script::behavior) fn accepts_repair(
    script: &Script,
    name: &str,
    prior: &SharedAudit,
) -> Result<bool> {
    let f = script.local_function(name)?;
    let plan = script.compile_local(name)?;
    let (mut inputs, _) = candidates(script, f, &[], &[])?;
    for witness in [&prior.left, &prior.right, &prior.matching_rejection]
        .into_iter()
        .flatten()
    {
        inputs.retain(|args| args != &witness.args);
        inputs.insert(0, witness.args.clone());
    }
    let mut budget = Allowance::default();
    for args in inputs.into_iter().take(PROBE_LIMIT) {
        match budget.observe(script, f, &plan, &args) {
            Ok(_) => {}
            Err((_, Some(_))) => return Ok(false),
            Err((e, None)) => return Err(format!("audit.incomplete {e}")),
        }
    }
    Ok(true)
}
