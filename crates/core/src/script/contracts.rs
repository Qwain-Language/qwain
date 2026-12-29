//! Compare the values admitted by two declarations. This proves nothing
//! about which values a particular implementation will actually return.
use super::*;
use std::collections::BTreeSet;

mod predicate;
use predicate::{Axis, Predicate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Guaranteed,
    Impossible,
    Conditional,
    Unknown,
}

#[derive(Debug)]
pub struct ContractComparison {
    pub status: Compatibility,
    pub producer_line: usize,
    pub consumer_line: usize,
    pub output: String,
    pub input: String,
    /// Example values in the producer's declared domain, as Qwain literals.
    pub accepted: Option<String>,
    pub rejected: Option<String>,
    pub reason: Option<&'static str>,
}

/// Inspect a standalone source, including drafts with unimplemented bodies.
/// Only the declarations are checked. No draft can be executed through this API.
pub fn compare_contracts(source: &str, from: &str, to: &str) -> Result<ContractComparison> {
    if source.len() > crate::MAX_SOURCE {
        return Err("limit.source".into());
    }
    with_stack(|| parse::compare(source, from, to))
}

pub(super) fn local<'a>(script: &'a Script, name: &str) -> Option<&'a Function> {
    let f = script.functions.get(name)?;
    (script.is_local(f)
        && !matches!(name, "main" | "split" | "Some" | "None" | "Ok" | "Err")
        && !name.contains('.')
        && !f.aggregate
        && !f.generic_item)
        .then_some(f)
}

pub(super) fn report(script: &Script, from: &str, to: &str) -> Result<ContractComparison> {
    let get =
        |name: &str| local(script, name).ok_or_else(|| format!("contract.local_function {name}"));
    let (a, b) = (get(from)?, get(to)?);
    if b.params.len() != 1 {
        return Err(format!("{} contract.single_input {to}", b.line));
    }
    Ok(compare(script, a, b, &mut 0))
}

#[derive(Default)]
pub(super) struct Checks {
    seen: BTreeSet<(usize, usize)>,
    work: usize,
}

impl Checks {
    pub(super) fn verify(&mut self, script: &Script, a: &Function, b: &Function) -> Result<()> {
        let [input] = b.params.as_slice() else {
            return Ok(());
        };
        if (b.contracts.is_empty() && !script.resolve_alias(&input.ty).starts_with("int in "))
            || !self.seen.insert((a.line, b.line))
        {
            return Ok(());
        }
        let result = compare(script, a, b, &mut self.work);
        // Never silently stop checking later pairs because of an earlier one.
        if self.work > MODULE_WORK {
            return Err("limit.contract_analysis".into());
        }
        if result.status == Compatibility::Impossible {
            return Err(format!(
                "contract.incompatible {} (L{}) returns {} but {} (L{}) requires {}",
                a.name, a.line, result.output, b.name, b.line, result.input
            ));
        }
        Ok(())
    }
}

fn compare(script: &Script, a: &Function, b: &Function, work: &mut usize) -> ContractComparison {
    let (accepted, rejected, reason) = match solve(script, a, b, work) {
        Ok((None, None)) => (None, None, Some("empty producer domain")),
        Ok((yes, no)) => (yes, no, None),
        Err(reason) => (None, None, Some(reason)),
    };
    let status = match (accepted.is_some(), rejected.is_some()) {
        (true, false) => Compatibility::Guaranteed,
        (false, true) => Compatibility::Impossible,
        (true, true) => Compatibility::Conditional,
        (false, false) => Compatibility::Unknown,
    };
    let p = &b.params[0];
    let describe = |f: &Function, mut ty: String| {
        if let Some(clause) = &f.contract_text {
            ty.push_str(" where ");
            ty.push_str(clause);
        }
        ty
    };
    ContractComparison {
        status,
        producer_line: a.line,
        consumer_line: b.line,
        output: describe(a, a.result.clone()),
        input: describe(b, format!("{}: {}", p.name, p.ty)),
        accepted,
        rejected,
        reason,
    }
}

type Proof<T> = std::result::Result<T, &'static str>;
const LIMIT: &str = "contract analysis limit";
const MODULE_WORK: usize = 4_000_000;
const UNSUPPORTED: &str = "unsupported predicate";
type Witnesses = (Option<String>, Option<String>);

fn solve(s: &Script, a: &Function, b: &Function, work: &mut usize) -> Proof<Witnesses> {
    let input = &b.params[0];
    if input.name == "result" {
        return Err("result shadows the input");
    }
    let from = s.resolve_alias(&a.result);
    let to = s.resolve_alias(&input.ty);
    let integer = |ty: &str| ty == "int" || ty.starts_with("int in ");
    if from != to && !(integer(from) && integer(to)) {
        return Err("different declared types");
    }
    let fields = s.records.get(from);
    let mut axes = match fields {
        Some(fields) if fields.len() > 16 => return Err(LIMIT),
        Some(fields) => fields
            .iter()
            .map(|p| Axis::new(s, &p.name, &p.ty))
            .collect::<Proof<Vec<_>>>()?,
        None => vec![Axis::new(s, "", from)?],
    };
    let mut size = axes.len() + 1;
    let output = Predicate::compile(&mut axes, a, "result", &mut size)?;
    let required = Predicate::compile(&mut axes, b, &input.name, &mut size)?;
    let bounds = to
        .strip_prefix("int in ")
        .map(types::bounds)
        .transpose()
        .map_err(|_| UNSUPPORTED)?;
    if let Some((lo, hi)) = bounds {
        axes[0].cut(lo.into());
        axes[0].cut(hi);
    }
    let choices = axes.into_iter().map(Axis::values).collect::<Vec<_>>();
    let mut count = 1;
    for values in &choices {
        count *= values.len();
        if count > 4096 {
            return Err(LIMIT);
        }
    }
    *work += count * size;
    if *work > MODULE_WORK {
        return Err(LIMIT);
    }
    let mut yes = None;
    let mut no = None;
    let mut row = Vec::with_capacity(choices.len());
    for mut index in 0..count {
        row.clear();
        for values in &choices {
            row.push(&values[index % values.len()]);
            index /= values.len();
        }
        if !output.test(&row)? {
            continue;
        }
        let fits = bounds.is_none_or(
            |(lo, hi)| matches!(row[0], Value::Int(n) if *n >= lo && i128::from(*n) < hi),
        );
        let slot = if fits && required.test(&row)? {
            &mut yes
        } else {
            &mut no
        };
        slot.get_or_insert_with(|| {
            let values = row
                .iter()
                .map(|v| match v {
                    Value::Variant(tag, _) => tag.clone(),
                    _ => question::scalar_literal(v),
                })
                .collect::<Vec<_>>()
                .join(", ");
            if fields.is_some() {
                format!("{from}({values})")
            } else {
                values
            }
        });
        if yes.is_some() && no.is_some() {
            break;
        }
    }
    Ok((yes, no))
}
