//! Draft a first postcondition from written requirements only. Never take
//! a vote from the implementation, an example expression or a helper.
use super::*;
use crate::script::{expr, Env};

const MAX_SUGGESTIONS: usize = 8;
const MAX_RULE: usize = 512;

#[derive(Debug)]
pub struct ContractSuggestions {
    pub line: usize,
    pub examples: usize,
    pub rules: Vec<String>,
}

impl Script {
    pub fn suggest_contracts(&self, name: &str, rule: Option<&str>) -> Result<ContractSuggestions> {
        with_stack(|| {
            let (f, rows) = requirements(self, name)?;
            let rules = if let Some(text) = rule {
                preview(self, f, &rows, text)?;
                vec![text.to_owned()]
            } else {
                infer(self, f, &rows)
            };
            Ok(ContractSuggestions {
                line: f.line,
                examples: rows.len(),
                rules,
            })
        })
    }

    /// The caller decides which proposal to accept and where to save it.
    pub fn preview_contract(&self, name: &str, rule: &str) -> Result<String> {
        with_stack(|| {
            let (f, rows) = requirements(self, name)?;
            Ok(preview(self, f, &rows, rule)?.source)
        })
    }

    /// Probe only the proposed postcondition. Other declarations, ordinary
    /// examples and existing relational checks do not supply a verdict.
    pub fn probe_contract(&self, name: &str, rule: &str) -> Result<AuditedFunction> {
        with_stack(|| {
            let (f, rows) = requirements(self, name)?;
            let revised = preview(self, f, &rows, rule)?;
            let target = revised.local_function(name)?;
            Ok(audit_one(
                "",
                &revised,
                target,
                &[],
                &mut Allowance::default(),
            ))
        })
    }
}

fn requirements<'a>(s: &'a Script, name: &str) -> Result<(&'a Function, Vec<Row>)> {
    let f = s.local_function(name)?;
    if !s.is_local(f)
        || !properties::supported(s, f)
        || f.params
            .iter()
            .any(|p| p.name == "result" || !properties::scalar(s, &p.ty))
    {
        return Err("suggest.signature".into());
    }
    if !f.contracts.is_empty() {
        return Err("suggest.existing_contract".into());
    }
    if !(1..=properties::MAX_ROWS).contains(&f.examples.len()) {
        return Err("suggest.examples_required".into());
    }
    header_end(s, f)?;
    let mut rows: Vec<Row> = Vec::new();
    for case in &f.examples {
        let row = Row::read(s, f, case)?;
        if let Some(other) = rows.iter().find(|r| r.args == row.args) {
            if other.expected != row.expected {
                return Err(format!("{} suggest.conflict L{}", row.line, other.line));
            }
        } else {
            rows.push(row);
        }
    }
    Ok((f, rows))
}

// Only an ordinary one-line signature. Preserve indentation, a trailing
// comment, CRLF and every byte outside the insertion point.
fn header_end(s: &Script, f: &Function) -> Result<usize> {
    let mut lines = s.source.split_inclusive('\n');
    let offset: usize = lines.by_ref().take(f.line - 1).map(str::len).sum();
    let line = lines.next().ok_or("suggest.header")?;
    let code = line.split('#').next().unwrap_or("").trim_end();
    Ok(offset
        + code
            .strip_suffix(':')
            .ok_or("suggest.header")?
            .trim_end()
            .len())
}

fn infer(s: &Script, f: &Function, rows: &[Row]) -> Vec<String> {
    let mut out = vec![];
    if rows.len() < 3 || rows.iter().all(|r| r.expected == rows[0].expected) {
        return out;
    }
    // Require two distinct supporting calls and a contrasting output.
    for (i, p) in f.params.iter().enumerate() {
        for flag in [true, false] {
            let mut matching = rows.iter().filter(|r| r.args[i] == Value::Bool(flag));
            let (Some(first), Some(next)) = (matching.next(), matching.next()) else {
                continue;
            };
            if next.expected == first.expected && matching.all(|r| r.expected == first.expected) {
                let guard = if flag { "not " } else { "" };
                out.push(format!(
                    "{guard}{} or result == {}",
                    p.name,
                    literal(&first.expected)
                ));
            }
        }
    }
    for (i, p) in f.params.iter().enumerate() {
        if rows.iter().all(|r| r.args[i] == rows[0].args[i]) {
            continue;
        }
        if rows.iter().all(|r| r.args[i] == r.expected) {
            out.push(format!("result == {}", p.name));
            continue;
        }
        let differences: Option<Vec<i128>> = rows
            .iter()
            .map(|r| match (&r.expected, &r.args[i]) {
                (Value::Int(y), Value::Int(x)) => Some(*y as i128 - *x as i128),
                _ => None,
            })
            .collect();
        let Some(d) = differences else { continue };
        // Require an observed tight bound instead of extrapolating
        // arbitrary constants from a small sample.
        let op = match (d.iter().min(), d.iter().max()) {
            (_, Some(0)) => "<=",
            (_, Some(-1)) => "<",
            (Some(0), _) => ">=",
            (Some(1), _) => ">",
            _ => {
                if let Some(k) = unit_price(s.resolve_alias(&p.ty), rows, i) {
                    out.push(format!("result <= {k} * {}", p.name));
                }
                continue;
            }
        };
        out.push(format!("result {op} {}", p.name));
    }
    if rows.iter().any(|r| r.expected == Value::Int(0))
        && rows
            .iter()
            .all(|r| matches!(r.expected,Value::Int(n) if n>=0))
    {
        out.push("result >= 0".into());
    }
    out.retain(|rule| rule.len() <= MAX_RULE);
    out.truncate(MAX_SUGGESTIONS);
    out
}

// A fixed price per unit can bound a discounted total. Require a tight
// example and safe arithmetic on the whole domain.
fn unit_price(ty: &str, rows: &[Row], i: usize) -> Option<i64> {
    let Domain::Int(lo, hi) = Domain::new(ty).ok()? else {
        return None;
    };
    if lo < 0 {
        return None;
    }
    (2..=10).find(|&k| {
        if hi.checked_mul(k).is_none() {
            return false;
        }
        let mut tight = false;
        for row in rows {
            let (Value::Int(x), Value::Int(y)) = (&row.args[i], &row.expected) else {
                return false;
            };
            if *y < 0 || *y > k * x {
                return false;
            }
            tight |= *x > 0 && *y == k * x;
        }
        tight
    })
}

// Allow only scalar arithmetic, comparisons and Boolean connectives.
// In particular an agent cannot supply a function call or an extra clause.
fn inspect(e: &Expr, f: &Function, reads_result: &mut bool) -> bool {
    let mut child = |e| inspect(e, f, reads_result);
    match e.ungrouped() {
        Expr::Name(n) if n == "result" => {
            *reads_result = true;
            true
        }
        Expr::Name(n) => f.params.iter().any(|p| &p.name == n),
        Expr::Int(_) | Expr::Bool(_) => true,
        Expr::Unary(op, x) => matches!(op.as_str(), "-" | "not") && child(x),
        Expr::Binary(x, op, y) => {
            matches!(op.as_str(), "+" | "-" | "*" | "//" | "%" | "and" | "or")
                && child(x)
                && child(y)
        }
        Expr::Compare(x, items) => {
            child(x)
                && items.iter().all(|(op, y)| {
                    matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") && child(y)
                })
        }
        _ => false,
    }
}

fn preview(s: &Script, f: &Function, rows: &[Row], rule: &str) -> Result<Script> {
    if rule.len() > MAX_RULE
        || rule.is_empty()
        || rule.trim() != rule
        || rule.contains('#')
        || rule.chars().any(char::is_control)
    {
        return Err("suggest.rule".into());
    }
    let test = expr(rule, f.line)?;
    let mut result = false;
    if !inspect(&test, f, &mut result) || !result {
        return Err("suggest.rule".into());
    }
    let mut source = s.source.clone();
    source.insert_str(header_end(s, f)?, &format!(" where {rule}"));
    let revised = Script::parse(&source)?;
    let checked = revised.local_function(&f.name)?;
    if checked.contracts.len() != 1 || checked.contracts[0].ungrouped() != test.ungrouped() {
        return Err("suggest.rule".into());
    }
    // Check the expected literal, even if the body would return a different
    // answer or trap. Share one evaluation budget across all rows.
    let mut vm = Vm::new(s, &[], None);
    for row in rows {
        let mut env = Env::default();
        for (p, value) in f.params.iter().zip(&row.args) {
            env.vars.insert(p.name.clone(), value.clone());
        }
        env.vars.insert("result".into(), row.expected.clone());
        if vm.eval_at(row.line, &test, &mut env)? != Value::Bool(true) {
            return Err(format!("{} suggest.conflict", row.line));
        }
    }
    Ok(revised)
}
