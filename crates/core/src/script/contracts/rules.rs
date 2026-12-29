//! Named sets of records. Execution uses the same predicate tree as proof.
//! Keep integer cuts and tag usage so a rule can refine an existing partition.
use super::*;

#[derive(Debug, PartialEq)]
pub(in crate::script) struct Rule {
    pub(in crate::script) target: String,
    checks: Vec<(usize, Predicate)>,
    partitions: Vec<(bool, BTreeSet<i128>)>,
    size: usize,
}

impl Rule {
    pub(in crate::script) fn declare(target: String) -> Self {
        Self {
            target,
            checks: Vec::new(),
            partitions: Vec::new(),
            size: 0,
        }
    }

    pub(in crate::script) fn compile(
        &mut self,
        s: &Script,
        name: &str,
        body: &[Line],
    ) -> Result<()> {
        let mut axes = Axis::domain(s, &self.target)
            .map_err(|why| format!("{} rule.domain {name} ({why})", body[0].no))?;
        for line in body {
            let parse = |text| expr(text, line.no);
            let e = if let Some((when, then)) = block::cut(&line.text, "=>") {
                Expr::Binary(
                    Box::new(Expr::Unary("not".into(), Box::new(parse(when)?))),
                    "or".into(),
                    Box::new(parse(then)?),
                )
            } else {
                parse(&line.text)?
            };
            let test = Predicate::clause(&mut axes, &e, &mut self.size)
                .map_err(|why| format!("{} rule.unsupported {name} ({why})", line.no))?;
            self.checks.push((line.no, test));
        }
        self.partitions = axes.into_iter().map(Axis::partition).collect();
        Ok(())
    }

    pub(super) fn include(&self, axes: &mut [Axis], size: &mut usize) -> Proof<Predicate> {
        *size += self.size;
        if *size > 512 {
            return Err(LIMIT);
        }
        for (axis, partition) in axes.iter_mut().zip(&self.partitions) {
            axis.merge(partition);
        }
        Ok(Predicate::All(
            self.checks.iter().map(|(_, p)| p.clone()).collect(),
        ))
    }

    pub(in crate::script) fn failure(&self, value: &Value) -> Result<Option<usize>> {
        let Value::Record(name, fields) = value else {
            return Err(format!("type.expected {}", self.target));
        };
        if *name != self.target || fields.len() != self.partitions.len() {
            return Err(format!("type.expected {}", self.target));
        }
        let row: Vec<_> = fields.iter().map(|(_, v)| v).collect();
        for (line, predicate) in &self.checks {
            if !predicate.test(&row)? {
                return Ok(Some(*line));
            }
        }
        Ok(None)
    }
}

impl Script {
    pub(in crate::script) fn refinement<'a>(&'a self, ty: &'a str) -> Option<(&'a str, &'a Rule)> {
        if self.rules.is_empty() {
            return None;
        }
        let (target, name) = self.resolve_alias(ty).split_once(" in ")?;
        let rule = self.rules.get(name)?;
        (target == rule.target).then_some((name, rule))
    }

    pub(in crate::script) fn base_type<'a>(&'a self, ty: &'a str) -> &'a str {
        self.refinement(ty)
            .map_or_else(|| self.resolve_alias(ty), |(_, rule)| &rule.target)
    }

    pub(in crate::script) fn rule_test<'a>(
        &self,
        e: &'a Expr,
    ) -> Option<(&'a str, &'a Expr, bool)> {
        if self.rules.is_empty() {
            return None;
        }
        let (name, value, negate) = match e {
            Expr::Call(callee, args) => {
                let (Expr::Name(n), [Arg::Pos(v)]) = (callee.ungrouped(), args.as_slice()) else {
                    return None;
                };
                (n, v, false)
            }
            Expr::Compare(v, tail) => {
                let [(op, Expr::Name(n))] = tail.as_slice() else {
                    return None;
                };
                if !matches!(op.as_str(), "in" | "not in") {
                    return None;
                }
                (n, v.as_ref(), op == "not in")
            }
            _ => return None,
        };
        self.rules
            .contains_key(name)
            .then_some((name, value, negate))
    }

    // Only a standalone test of a parameter is an entry condition. Never
    // pull a conjunct out of an arbitrary expression or a result condition.
    pub(in crate::script) fn entry_rule(&self, f: &Function, e: &Expr) -> bool {
        self.rule_test(e.ungrouped()).is_some_and(|(_, arg, _)| {
            matches!(arg.ungrouped(), Expr::Name(n) if n != "result" && f.params.iter().any(|p| p.name == *n))
        })
    }

    pub(in crate::script) fn rule_matches(&self, name: &str, value: &Value) -> Result<bool> {
        let rule = &self.rules[name];
        self.ensure(&rule.target, value)?;
        Ok(rule.failure(value)?.is_none())
    }
}
