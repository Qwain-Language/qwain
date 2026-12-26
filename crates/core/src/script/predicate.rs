//! A typed, source-addressable view of an integer predicate in a script.
use super::{expr, Expr, Result, Script, Statement, Stmt};
use crate::{Logic, Operator, Site};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ComparisonSite {
    pub at: Site,
    pub op: Operator,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Zero-based index in the predicate's comparison sites.
    pub index: usize,
    pub left: i64,
    pub right: i64,
    pub result: bool,
}

#[derive(Debug)]
pub struct Predicate {
    pub parameters: Vec<String>,
    pub sites: Vec<ComparisonSite>,
    /// Physical source line of the return statement (one-based).
    pub line: usize,
    defaults: Vec<Option<i64>>,
    body: Condition,
}

#[derive(Debug)]
enum Integer {
    Literal(i64),
    Parameter(usize),
    Add(Box<Self>, Box<Self>),
    Subtract(Box<Self>, Box<Self>),
}

#[derive(Debug)]
enum Condition {
    Literal(bool),
    Not(Box<Self>),
    Join(Logic, Box<Self>, Box<Self>),
    Chain(Integer, Vec<(usize, Operator, Integer)>),
}

impl Script {
    /// Project one local, pure integer predicate without re-parsing the module.
    /// No calls or dynamic values can enter the typed tree.
    pub fn predicate(&self, name: &str) -> Result<Predicate> {
        let f = self
            .functions
            .get(name)
            .ok_or_else(|| format!("name.unknown_function {name}"))?;
        if !self.is_local(f)
            || f.aggregate
            || name.contains('.')
            || name.ends_with('!')
            || matches!(name, "Ok" | "Err" | "Some" | "None")
            || self.records.contains_key(name)
            || self.variants.contains_key(name)
            || !f.effects.is_empty()
            || !f.contracts.is_empty()
            || self.resolve_alias(&f.result) != "bool"
            || f.params.iter().any(|p| self.resolve_alias(&p.ty) != "int")
        {
            return Err("predicate.signature".into());
        }
        let [Statement {
            line,
            kind: Stmt::Return(value, changes),
        }] = f.body.as_slice()
        else {
            return Err("predicate.single_return".into());
        };
        if !changes.is_empty() {
            return Err("predicate.single_return".into());
        }
        let parameters: Vec<_> = f.params.iter().map(|p| p.name.clone()).collect();
        let defaults = f
            .params
            .iter()
            .map(|p| match &p.default {
                Some(Expr::Int(n)) => Ok(Some(*n)),
                None => Ok(None),
                _ => Err("predicate.default"),
            })
            .collect::<std::result::Result<_, _>>()?;
        let mut projection = Projection::new(&self.source, *line, &parameters)?;
        projection.token("return")?;
        let body = projection.condition(value, 0)?;
        if projection.tokens.next().is_some() {
            return Err("predicate.source_mismatch".into());
        }
        if projection.sites.is_empty() {
            return Err("predicate.no_comparisons".into());
        }
        Ok(Predicate {
            sites: projection.sites,
            parameters,
            defaults,
            line: *line,
            body,
        })
    }
}

/// Follow the checked AST in source order. The lexer only supplies positions.
/// Match every leaf and delimiter, so a partially mapped expression cannot
/// publish an edit location. No other line (or example) participates.
struct Projection<'a> {
    parameters: &'a [String],
    tokens: std::vec::IntoIter<&'a str>,
    remaining: &'a str,
    cursor: Site,
    sites: Vec<ComparisonSite>,
}

impl<'a> Projection<'a> {
    fn new(source: &'a str, line: usize, parameters: &'a [String]) -> Result<Self> {
        let offset = source
            .split_inclusive('\n')
            .take(line - 1)
            .map(str::len)
            .sum();
        // Strings are outside this projection, so '#' can only start a
        // comment in an accepted predicate. Count CRLF bytes above verbatim.
        let remaining = source[offset..]
            .split(['\n', '#'])
            .next()
            .unwrap_or_default()
            .trim_end();
        Ok(Self {
            parameters,
            tokens: expr::lex(remaining, line)?.into_iter(),
            remaining,
            cursor: Site {
                line,
                column: 1,
                offset,
            },
            sites: vec![],
        })
    }

    fn token(&mut self, expected: &str) -> Result<Site> {
        let token = self.tokens.next().ok_or("predicate.multiline")?;
        if token != expected {
            return Err("predicate.source_mismatch".into());
        }
        let text = self.remaining.trim_start();
        let skipped = self.remaining.len() - text.len();
        self.cursor.column += skipped;
        self.cursor.offset += skipped;
        let at = self.cursor;
        self.remaining = text
            .strip_prefix(token)
            .ok_or("predicate.source_mismatch")?;
        self.cursor.column += token.len();
        self.cursor.offset += token.len();
        Ok(at)
    }

    fn integer(&mut self, expr: &Expr, depth: usize) -> Result<Integer> {
        if depth >= 128 {
            return Err("limit.expression_depth".into());
        }
        match expr {
            Expr::Int(n) => {
                if *n < 0 {
                    self.token("-")?;
                }
                self.token(&n.unsigned_abs().to_string())?;
                Ok(Integer::Literal(*n))
            }
            Expr::Name(name) => {
                self.token(name)?;
                let i = self
                    .parameters
                    .iter()
                    .position(|p| p == name)
                    .ok_or("predicate.parameter")?;
                Ok(Integer::Parameter(i))
            }
            Expr::Group(inner) => {
                self.token("(")?;
                let value = self.integer(inner, depth + 1)?;
                self.token(")")?;
                Ok(value)
            }
            Expr::Binary(a, op, b) if matches!(op.as_str(), "+" | "-") => {
                let left = Box::new(self.integer(a, depth + 1)?);
                self.token(op)?;
                let right = Box::new(self.integer(b, depth + 1)?);
                Ok(if op == "+" {
                    Integer::Add(left, right)
                } else {
                    Integer::Subtract(left, right)
                })
            }
            _ => Err("predicate.integer".into()),
        }
    }

    fn condition(&mut self, expr: &Expr, depth: usize) -> Result<Condition> {
        if depth >= 128 {
            return Err("limit.expression_depth".into());
        }
        match expr {
            Expr::Bool(value) => {
                self.token(if *value { "true" } else { "false" })?;
                Ok(Condition::Literal(*value))
            }
            Expr::Group(inner) => {
                self.token("(")?;
                let value = self.condition(inner, depth + 1)?;
                self.token(")")?;
                Ok(value)
            }
            Expr::Unary(op, inner) if op == "not" => {
                self.token(op)?;
                Ok(Condition::Not(Box::new(self.condition(inner, depth + 1)?)))
            }
            Expr::Binary(a, op, b) => {
                let logic = Logic::parse(op).ok_or("predicate.logic")?;
                let left = Box::new(self.condition(a, depth + 1)?);
                self.token(op)?;
                let right = Box::new(self.condition(b, depth + 1)?);
                Ok(Condition::Join(logic, left, right))
            }
            Expr::Compare(first, tail) => {
                let left = self.integer(first, depth + 1)?;
                let mut steps = Vec::with_capacity(tail.len());
                for (token, right) in tail {
                    let op = Operator::parse(token).ok_or("predicate.comparison")?;
                    let at = self.token(token)?;
                    let index = self.sites.len();
                    self.sites.push(ComparisonSite { at, op });
                    steps.push((index, op, self.integer(right, depth + 1)?));
                }
                Ok(Condition::Chain(left, steps))
            }
            _ => Err("predicate.condition".into()),
        }
    }
}

impl Predicate {
    /// Report only evaluated comparisons, preserving their source indices
    /// across skipped branches and short-circuited comparison chains.
    pub fn trace(&self, args: &[i64]) -> Result<(bool, Vec<Observation>)> {
        let missing = self.defaults.get(args.len()..).ok_or("call.arity")?;
        let mut bound = args.to_vec();
        for value in missing {
            bound.push(value.ok_or("call.arity")?);
        }
        let mut steps = vec![];
        let result = self.body.evaluate(&bound, &mut steps)?;
        Ok((result, steps))
    }
}

impl Integer {
    fn evaluate(&self, args: &[i64]) -> Result<i64> {
        match self {
            Self::Literal(n) => Ok(*n),
            Self::Parameter(i) => Ok(args[*i]),
            Self::Add(a, b) => a
                .evaluate(args)?
                .checked_add(b.evaluate(args)?)
                .ok_or_else(|| "runtime.overflow".into()),
            Self::Subtract(a, b) => a
                .evaluate(args)?
                .checked_sub(b.evaluate(args)?)
                .ok_or_else(|| "runtime.overflow".into()),
        }
    }
}

impl Condition {
    fn evaluate(&self, args: &[i64], steps: &mut Vec<Observation>) -> Result<bool> {
        match self {
            Self::Literal(value) => Ok(*value),
            Self::Not(inner) => Ok(!inner.evaluate(args, steps)?),
            Self::Join(Logic::And, a, b) => {
                Ok(a.evaluate(args, steps)? && b.evaluate(args, steps)?)
            }
            Self::Join(Logic::Or, a, b) => Ok(a.evaluate(args, steps)? || b.evaluate(args, steps)?),
            Self::Chain(first, tail) => {
                let mut left = first.evaluate(args)?;
                for (index, op, other) in tail {
                    let right = other.evaluate(args)?;
                    let result = op.test(left, right);
                    steps.push(Observation {
                        index: *index,
                        left,
                        right,
                        result,
                    });
                    if !result {
                        return Ok(false);
                    }
                    left = right;
                }
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Value;

    const CUP: &str = include_str!("../../../../examples/quasimodo/tournament.qwain");

    fn same_as_script(script: &Script, name: &str, args: &[i64]) -> Vec<Observation> {
        let trace = script.predicate(name).unwrap().trace(args).unwrap();
        let values = args.iter().copied().map(Value::Int).collect();
        assert_eq!(script.call(name, values).unwrap(), Value::Bool(trace.0));
        trace.1
    }

    #[test]
    fn tournament_short_circuits_each_branch_and_preserves_distinct_sites() {
        let cup = Script::parse(CUP).unwrap();
        let p = cup.predicate("leads").unwrap();
        assert_eq!(p.parameters, ["total", "peak", "other_total", "other_peak"]);
        assert_eq!(
            p.sites.iter().map(|s| s.op).collect::<Vec<_>>(),
            [Operator::Gt, Operator::Eq, Operator::Gt]
        );
        for (args, count) in [
            ([187, 94, 183, 99], 1),
            ([179, 95, 183, 92], 2),
            ([183, 92, 183, 92], 3),
            ([183, 94, 183, 92], 3),
        ] {
            assert_eq!(same_as_script(&cup, "leads", &args).len(), count);
        }
        let (_, steps) = p.trace(&[183, 94, 183, 92]).unwrap();
        assert_eq!(
            steps[2],
            Observation {
                index: 2,
                left: 94,
                right: 92,
                result: true
            }
        );
        for site in &p.sites {
            assert!(CUP[site.at.offset..].starts_with(site.op.spelling()));
            assert_eq!(site.at.line, p.line);
        }
    }

    #[test]
    fn every_single_comparison_mutation_agrees_with_the_vm() {
        let cup = Script::parse(CUP).unwrap();
        let cases = cup.test().unwrap();
        let mut checked = 0;
        for name in ["leads", "fits"] {
            for site in cup.predicate(name).unwrap().sites {
                for replacement in ["<", ">", "==", "!=", "<=", ">="] {
                    if replacement == site.op.spelling() {
                        continue;
                    }
                    let mut candidate = CUP.to_owned();
                    let start = site.at.offset;
                    candidate.replace_range(start..start + site.op.spelling().len(), replacement);
                    let script = Script::parse(&candidate).unwrap();
                    for row in cases.iter().filter(|row| row.function == name) {
                        let args: Vec<_> = row
                            .inputs
                            .iter()
                            .map(|value| {
                                let Value::Int(n) = value else {
                                    panic!("unexpected input")
                                };
                                *n
                            })
                            .collect();
                        same_as_script(&script, name, &args);
                        checked += 1;
                    }
                }
            }
        }
        // 5 alternatives per site, 4 examples of leads and 5 of fits.
        assert_eq!(checked, 5 * (3 * 4 + 4 * 5));
    }

    #[test]
    fn chained_comparisons_bind_defaults_and_use_checked_arithmetic() {
        let cup = Script::parse(CUP).unwrap();
        for (args, count) in [
            (&[0, 1][..], 1),
            (&[4, 1], 2),
            (&[2, 0], 3),
            (&[2, 2], 4),
            (&[3, 2], 4),
            (&[3, 2, 4], 4),
        ] {
            assert_eq!(same_as_script(&cup, "fits", args).len(), count);
        }
        let p = cup.predicate("fits").unwrap();
        let (_, steps) = p.trace(&[3, 2]).unwrap();
        assert_eq!(
            steps[3],
            Observation {
                index: 3,
                left: 2,
                right: 1,
                result: false
            }
        );
        assert_eq!(p.trace(&[3, 2, 4]).unwrap().1[3].right, 2);
        assert_eq!(p.trace(&[1]).unwrap_err(), "call.arity");
        assert_eq!(p.trace(&[1, 2, 3, 4]).unwrap_err(), "call.arity");
    }

    #[test]
    fn exact_byte_positions_skip_comments_and_unevaluated_operands() {
        let prefix = "# Пример: a<=b\r\nfn f(a: int, b: int) -> bool:\r\n\t# (a != b)\r\n";
        let row = "\treturn (a<=b and b <= -1) or (a != b) # <= != >\r\n";
        let source = format!("{prefix}{row}");
        let module = Script::parse(&source).unwrap();
        let p = module.predicate("f").unwrap();
        assert_eq!(p.line, 4);
        assert_eq!(p.sites.len(), 3);
        for (site, start) in p.sites.iter().zip([
            row.find("<=").unwrap(),
            row.find("<= -").unwrap(),
            row.find("!=").unwrap(),
        ]) {
            assert_eq!(
                site.at,
                Site {
                    line: 4,
                    column: start + 1,
                    offset: prefix.len() + start
                }
            );
        }
        let steps = same_as_script(&module, "f", &[3, 1]);
        assert_eq!(steps.iter().map(|s| s.index).collect::<Vec<_>>(), [0, 2]);
    }

    #[test]
    fn two_distinct_integer_extremes_and_skipped_overflow() {
        let source = "fn f(x: int) -> bool:\n\treturn not (x < -9223372036854775808) and (x >= 0 or x - 1 > 0)";
        let module = Script::parse(source).unwrap();
        for x in [i64::MIN + 1, -1, 0, i64::MAX] {
            let steps = same_as_script(&module, "f", &[x]);
            assert_eq!(steps[0].right, i64::MIN);
        }
        assert_eq!(
            module
                .predicate("f")
                .unwrap()
                .trace(&[i64::MIN])
                .unwrap_err(),
            "runtime.overflow"
        );
        assert!(module
            .call("f", vec![Value::Int(i64::MIN)])
            .unwrap_err()
            .contains("runtime.overflow"));
        let lazy = Script::parse("fn f(x: int) -> bool:\n\treturn x < 0 < (x + 1)").unwrap();
        assert_eq!(same_as_script(&lazy, "f", &[i64::MAX]).len(), 1);
    }

    #[test]
    fn fail_closed_even_when_only_a_skipped_branch_is_unsupported() {
        for (source, error) in [
            ("fn f(a: int) -> bool:\n\treturn (a > 0\n\t)", "predicate.multiline"),
            ("fn f(a: int) -> bool:\n\tlet b = a\n\treturn b > 1", "predicate.single_return"),
            ("fn f(a: int) -> bool where result:\n\treturn a > 0", "predicate.signature"),
            ("fn f(a: int, b: int = a) -> bool:\n\treturn a > b", "predicate.default"),
            ("fn f(a: int) -> bool:\n\treturn true or a * 2 > 0", "predicate.integer"),
            ("fn g(a: int) -> bool:\n\treturn a > 0\nfn f(a: int) -> bool:\n\treturn a >= 0 or g(a)", "predicate.condition"),
            ("fn f(a: int) -> bool:\n\treturn a in 0..=2", "predicate.comparison"),
            ("fn f(a: int) -> bool:\n\treturn true", "predicate.no_comparisons"),
            ("fn f(a: int in 1..=4) -> bool:\n\treturn a > 0", "predicate.signature"),
        ] {
            assert_eq!(Script::parse(source).unwrap().predicate("f").unwrap_err(), error, "{source}");
        }
        let cup = Script::parse(CUP).unwrap();
        assert_eq!(cup.predicate("count").unwrap_err(), "predicate.signature");
        assert_eq!(
            cup.predicate("other").unwrap_err(),
            "name.unknown_function other"
        );
    }

    #[test]
    fn source_tokens_must_agree_with_the_tree_even_when_operators_match() {
        let mut parsed = Script::parse("fn f(a: int) -> bool:\n\treturn a > 0").unwrap();
        parsed.source = parsed.source.replace("a > 0", "0 > a");
        assert_eq!(
            parsed.predicate("f").unwrap_err(),
            "predicate.source_mismatch"
        );
    }
}
