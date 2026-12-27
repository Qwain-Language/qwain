//! Rank evidence from executable examples. Only a separate, bounded opt-in
//! pass tries any edits. Neither pass writes to the original source.
use super::*;
use std::cmp::Ordering;
use std::collections::BTreeSet;

const MAX_EXAMPLES: usize = 64;
const MAX_PROBES: usize = 24;
const PER_SITE: usize = 6;

#[derive(Debug)]
pub struct WhyRanking {
    pub total: usize,
    pub failures: usize,
    pub probes: usize,
    pub limited: bool,
    pub sites: Vec<RankedSite>,
}

#[derive(Debug)]
pub struct RankedSite {
    pub function: String,
    pub line: usize,
    pub target: Option<String>,
    pub failing: usize,
    pub passing: usize,
    pub first: usize,
    pub last: usize,
    pub tried: usize,
    /// First trial expression agreeing with all public examples in both engines.
    pub witness: Option<String>,
}

impl RankedSite {
    fn compare(&self, b: &Self) -> Ordering {
        // Descending squared Ochiai. Total failed examples cancels out.
        // Counts are bounded by MAX_EXAMPLES. Keep equal scores equal.
        b.witness
            .is_some()
            .cmp(&self.witness.is_some())
            .then_with(|| {
                (b.failing * b.failing * (self.failing + self.passing))
                    .cmp(&(self.failing * self.failing * (b.failing + b.passing)))
            })
    }
}

impl ExpressionTargets<'_> {
    /// Each example contributes at most one hit per location, even in a loop.
    pub fn rank_examples(&self, probe: bool) -> Result<WhyRanking> {
        with_stack(|| {
            let count: usize = self
                .script
                .local_functions()
                .map(|f| f.examples.len())
                .sum();
            if count > MAX_EXAMPLES {
                return Err("why.example_limit".into());
            }
            let mut rows = vec![];
            let mut counts = BTreeMap::new();
            let mut order = ProbeOrder::default();
            for f in self
                .script
                .local_functions()
                .filter(|f| !f.examples.is_empty())
            {
                for case in &f.examples {
                    let (row, trace) = self.script.trace_case(f, case, super::Recording::Graph)?;
                    let passed = row.passed();
                    let steps = evidence(&row, &trace.steps)?;
                    let mut seen = BTreeSet::new();
                    for step in steps {
                        // This file-local report has no project snapshot to replay.
                        if !step.module.is_empty() {
                            continue;
                        }
                        if probe && !passed {
                            order.observe(step);
                        }
                        let target = step.target(self);
                        if target.is_none() && step.action != WhyAction::BlockValue {
                            continue;
                        }
                        if !seen.insert(step.line) {
                            continue;
                        }
                        let site = counts.entry(step.line).or_insert_with(|| RankedSite {
                            function: step.function.clone(),
                            line: step.line,
                            target: target.map(|t| t.id.clone()),
                            failing: 0,
                            passing: 0,
                            first: 0,
                            last: 0,
                            tried: 0,
                            witness: None,
                        });
                        if passed {
                            site.passing += 1;
                        } else {
                            site.failing += 1;
                        }
                    }
                    rows.push(row);
                }
            }
            rows.sort_by_key(|r| r.line);
            let mut report = WhyRanking {
                total: rows.len(),
                failures: rows.iter().filter(|r| !r.passed()).count(),
                probes: 0,
                limited: false,
                sites: counts.into_values().filter(|s| s.failing > 0).collect(),
            };
            if probe && report.failures != 0 {
                report.check(self, &rows, &order);
            }
            report.sites.sort_by(RankedSite::compare);
            let mut start = 0;
            while start < report.sites.len() {
                let mut end = start + 1;
                while end < report.sites.len()
                    && report.sites[start].compare(&report.sites[end]).is_eq()
                {
                    end += 1;
                }
                for site in &mut report.sites[start..end] {
                    site.first = start + 1;
                    site.last = end;
                }
                start = end;
            }
            Ok(report)
        })
    }
}

// A method may return the right value but change the wrong field.
pub(super) fn evidence<'a>(row: &ExampleResult, steps: &'a [WhyStep]) -> Result<Vec<&'a WhyStep>> {
    let passed = row.passed();
    graph::backwards(steps, |step| {
        step.depth == 0
            && match &step.action {
                WhyAction::Return => passed || row.actual != row.expected,
                WhyAction::After(field) => passed || field_differs(row, &field.name),
                _ => false,
            }
    })
}

fn field_differs(row: &ExampleResult, field: &str) -> bool {
    if let (Some(Value::Record(_, actual)), Some(Value::Record(_, expected))) =
        (&row.actual_receiver, &row.expected_receiver)
    {
        return actual
            .iter()
            .zip(expected)
            .any(|((k, a), (_, b))| k == field && a != b);
    }
    false
}

impl WhyRanking {
    fn check(
        &mut self,
        map: &ExpressionTargets<'_>,
        baseline: &[ExampleResult],
        order: &ProbeOrder,
    ) {
        let probes: Vec<_> = self
            .sites
            .iter()
            .enumerate()
            .filter_map(|(i, site)| {
                let target = map.root_at(&site.function, site.line)?;
                site.target
                    .as_ref()
                    .map(|_| (i, order.alternatives("", &target.expression, target.line)))
            })
            .collect();
        (self.probes, self.limited) = search(probes, |i, change| {
            let site = &mut self.sites[i];
            site.tried += 1;
            site.witness = map
                .replace_checked(site.target.as_deref().unwrap(), change)
                .and_then(|candidate| candidate.test_typed_all())
                .is_ok_and(|new| {
                    same_examples(baseline, &new) && new.iter().all(ExampleResult::passed)
                })
                .then(|| change.to_owned());
            site.witness.is_some()
        });
    }
}

// Each site gets one trial per round until its first success. Never spend the
// last partial round on just the first lines of a file or the first module.
pub(super) fn search(
    mut probes: Vec<(usize, Vec<String>)>,
    mut check: impl FnMut(usize, &str) -> bool,
) -> (usize, bool) {
    let mut tried = 0;
    for round in 0..=PER_SITE {
        probes.retain(|(_, variants)| round < variants.len());
        if probes.is_empty() {
            break;
        }
        if tried + probes.len() > MAX_PROBES || round == PER_SITE {
            return (tried, true);
        }
        tried += probes.len();
        probes.retain(|(index, variants)| !check(*index, &variants[round]));
    }
    (tried, false)
}

#[derive(Default)]
struct Pairs {
    equal: bool,
    different: bool,
}

impl Pairs {
    // Alternative zero toggles equality. Alternative one reverses direction.
    // Defer an edit only if it preserves every recorded comparison.
    fn deferred(&self) -> Option<usize> {
        match (self.equal, self.different) {
            (true, false) => Some(1),
            (false, true) => Some(0),
            _ => None,
        }
    }
}

/// Keep two flags per ordering operator on the paths to failed results.
/// Only trial order changes. Every proposed edit still needs a full check.
#[derive(Default)]
pub(super) struct ProbeOrder {
    lines: BTreeMap<(String, usize), BTreeMap<String, Pairs>>,
}

impl ProbeOrder {
    pub(super) fn observe(&mut self, step: &WhyStep) {
        let Some(WhyOperation {
            operator,
            left: Some(Value::Int(left)),
            right: Some(Value::Int(right)),
        }) = &step.operation
        else {
            return;
        };
        if matches!(operator.as_str(), "<" | "<=" | ">" | ">=") {
            let seen = self
                .lines
                .entry((step.module.clone(), step.line))
                .or_default()
                .entry(operator.clone())
                .or_default();
            seen.equal |= left == right;
            seen.different |= left != right;
        }
    }

    pub(super) fn alternatives(&self, module: &str, source: &str, line: usize) -> Vec<String> {
        let pairs = self.lines.get(&(module.to_owned(), line));
        let mut out = vec![];
        let mut later = vec![];
        let Ok(tokens) = expr::lex(source, line) else {
            return out;
        };
        for &token in &tokens {
            let changes: &[&str] = match token {
                ">" => &[">=", "<"],
                ">=" => &[">", "<="],
                "<" => &["<=", ">"],
                "<=" => &["<", ">="],
                "==" => &["!="],
                "!=" => &["=="],
                "+" => &["-", "*"],
                "-" => &["+", "*"],
                "*" => &["+", "//"],
                "//" => &["*", "%"],
                "%" => &["//"],
                ".." => &["..="],
                "..=" => &[".."],
                "and" => &["or"],
                "or" => &["and"],
                _ => &[],
            };
            let offset = token.as_ptr() as usize - source.as_ptr() as usize;
            let number = token.parse::<u64>().ok();
            let numbers = number
                .into_iter()
                .flat_map(|n| [n.checked_sub(1), n.checked_add(1)])
                .flatten();
            // An operator that occurs twice has no unique event binding.
            let deferred = pairs
                .and_then(|m| m.get(token))
                .and_then(Pairs::deferred)
                .filter(|_| tokens.iter().filter(|&&t| t == token).count() == 1);
            for (index, change) in changes
                .iter()
                .map(|s| s.to_string())
                .chain(numbers.map(|n| n.to_string()))
                .enumerate()
            {
                let mut variant = source.to_owned();
                variant.replace_range(offset..offset + token.len(), &change);
                if deferred == Some(index) {
                    later.push(variant);
                    continue;
                }
                out.push(variant);
                if out.len() > PER_SITE {
                    return out;
                }
            }
        }
        out.extend(later.into_iter().take(PER_SITE + 1 - out.len()));
        out
    }
}
