//! Deterministic probes, generated lazily. Neither example labels nor test
//! outcomes are used to choose arguments.
use crate::analysis::{Int, Term};
use crate::Program;
use std::collections::{BTreeMap, BTreeSet, HashSet};

fn collect_inputs(program: &Program, root: usize, values: &mut BTreeSet<i64>, used: &mut [bool]) {
    let mut todo = vec![root];
    let mut seen = vec![false; program.functions.len()];
    while let Some(id) = todo.pop() {
        if std::mem::replace(&mut seen[id], true) {
            continue;
        }
        let mut add = |operand: &Int| match operand {
            Int::Literal(value) => {
                values.insert(*value);
            }
            // Parameters in callees have their own numbering. Their actual
            // arguments are already visited at the call site.
            Int::Parameter(slot) if id == root => used[*slot] = true,
            Int::Parameter(_) => {}
        };
        for located in &program.functions[id].terms {
            match &located.term {
                Term::Constant(_) => {}
                Term::Call { callee, args } => {
                    todo.push(*callee);
                    args.iter().for_each(&mut add);
                }
                Term::Chain(first, rest) => {
                    add(first);
                    for cmp in rest {
                        add(&cmp.right);
                    }
                }
            }
        }
    }
}

/// Digits instead of a product length: even a 16-parameter search never needs
/// to represent the size of its input space.
fn product(values: Vec<i64>, arity: usize) -> impl Iterator<Item = Vec<i64>> {
    let mut digits = vec![0; arity];
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let row = digits.iter().map(|&i| values[i]).collect();
        done = true;
        for digit in digits.iter_mut().rev() {
            *digit += 1;
            if *digit < values.len() {
                done = false;
                break;
            }
            *digit = 0;
        }
        Some(row)
    })
}

// Comparisons like 10 < a < b < c < 20 need more than the two boundary
// neighbours. Keep up to arity distinct representatives per open interval.
// The exclusive upper sentinel and the full i64 range both fit in i128.
fn intervals(edges: &BTreeSet<i64>, arity: usize) -> Vec<Vec<i64>> {
    let mut lower = i128::from(i64::MIN);
    let mut groups = Vec::new();
    for upper in edges
        .iter()
        .copied()
        .map(i128::from)
        .chain([i128::from(i64::MAX) + 1])
    {
        let count = (upper - lower).min(arity as i128);
        if count > 0 {
            let start = 0_i128.clamp(lower, upper - count);
            groups.push((start..start + count).map(|x| x as i64).collect());
        }
        lower = upper + 1;
    }
    groups
}

/// The flag distinguishes a pre-existing public input from a generated one.
pub(crate) fn probes(entries: &[(&Program, usize)]) -> impl Iterator<Item = (Vec<i64>, bool)> {
    let (first, root) = entries[0];
    let mut used = vec![false; first.functions[root].arity];
    let mut edges = BTreeSet::new();
    let mut examples = BTreeSet::new();
    for &(program, id) in entries {
        examples.extend(
            program.functions[id]
                .examples
                .iter()
                .map(|e| e.args.clone()),
        );
        collect_inputs(program, id, &mut edges, &mut used);
    }
    // Keep unused positions fixed in generated calls. Even a single unused
    // trailing parameter would otherwise multiply the cost of the product.
    let slots: Vec<_> = (0..used.len()).filter(|&i| used[i]).collect();
    let arity = slots.len();

    // Keep other arguments at a common non-boundary value while moving one.
    // Ties prefer the smaller value regardless of file or declaration order.
    let mut counts = BTreeMap::<i64, usize>::new();
    for &value in examples.iter().flatten() {
        if !edges.contains(&value) {
            *counts.entry(value).or_default() += 1;
        }
    }
    let anchor = counts
        .into_iter()
        .rev()
        .max_by_key(|&(_, count)| count)
        .map_or(0, |(value, _)| value);
    let mut points = Vec::new();
    let mut added = HashSet::new();
    let mut push = |v| {
        if added.insert(v) {
            points.push(v);
        }
    };
    for &edge in &edges {
        push(edge);
        if let Some(prev) = edge.checked_sub(1) {
            push(prev);
        }
        if let Some(next) = edge.checked_add(1) {
            push(next);
        }
    }
    for value in [anchor, 0, 1, -1, i64::MIN, i64::MAX] {
        push(value);
    }

    let boundaries = points.clone().into_iter();
    let groups = intervals(&edges, arity);
    for &value in groups.iter().flatten() {
        if added.insert(value) {
            points.push(value);
        }
    }
    let singles = boundaries.clone().flat_map(move |value| {
        (0..arity).map(move |slot| {
            let mut row = vec![anchor; arity];
            row[slot] = value;
            row
        })
    });
    let equal = boundaries.map(move |v| vec![v; arity]);
    let ordered = groups
        .into_iter()
        .filter(move |g| g.len() == arity)
        .flat_map(|g| [g.iter().rev().copied().collect(), g]);
    let generated = std::iter::once(vec![anchor; arity])
        .chain(singles)
        .chain(equal)
        .chain(ordered)
        .chain(product(points, arity))
        .map(move |row| {
            if row.len() == used.len() {
                return row;
            }
            let mut args = vec![anchor; used.len()];
            for (&slot, value) in slots.iter().zip(row) {
                args[slot] = value;
            }
            args
        });
    let mut seen = HashSet::new();
    examples
        .into_iter()
        .map(|args| (args, true))
        .chain(generated.map(|args| (args, false)))
        .filter(move |(args, _)| seen.insert(args.clone()))
}
