use crate::syntax::{Declaration, Example, Line};
use crate::{Program, Result, Site};
use std::sync::Arc;

#[derive(Debug)]
pub enum Analysis {
    Draft(Vec<Goal>),
    Ready(Program),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    pub at: Site,
    pub name: String,
    pub function: String,
    pub expected: &'static str,
    pub parameters: Vec<String>,
    /// Existing connective of this return expression, if any.
    pub logic: Option<Logic>,
    scope: Option<Arc<CallScope>>,
}

/// In the predicate profile every parameter is int and every result is bool.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Signature {
    pub name: String,
    pub parameters: Vec<String>,
}

#[derive(Debug, Eq, PartialEq)]
struct CallScope {
    signatures: Arc<[Signature]>,
    recursive: Vec<bool>,
}

impl Goal {
    /// Includes forward declarations, excludes any call that would close a cycle.
    pub fn callees(&self) -> impl Iterator<Item = &Signature> {
        self.scope
            .iter()
            .flat_map(|scope| scope.signatures.iter().zip(&scope.recursive))
            .filter_map(|(sig, blocked)| (!blocked).then_some(sig))
    }

    pub(crate) fn resolve(&self, name: &str) -> Result<&Signature> {
        let scope = self
            .scope
            .as_ref()
            .ok_or(self.at.error("edit.type_mismatch"))?;
        let (id, sig) = scope
            .signatures
            .iter()
            .enumerate()
            .find(|(_, sig)| sig.name == name)
            .ok_or(self.at.error("name.unknown_function"))?;
        if scope.recursive[id] {
            return Err(self.at.error("call.recursion"));
        }
        Ok(sig)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Logic {
    And,
    Or,
}

impl Logic {
    pub fn parse(token: &str) -> Option<Self> {
        [Self::And, Self::Or]
            .into_iter()
            .find(|op| op.spelling() == token)
    }

    pub fn spelling(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
        }
    }

    pub(crate) fn read(line: &mut Line<'_>) -> Option<Self> {
        [Self::And, Self::Or]
            .into_iter()
            .find(|op| line.eat(op.spelling()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Le,
    Ge,
    Lt,
    Gt,
    Eq,
    Ne,
}

impl Operator {
    // Match longer spellings before their prefixes.
    pub(crate) const ALL: [Self; 6] = [Self::Le, Self::Ge, Self::Lt, Self::Gt, Self::Eq, Self::Ne];

    pub fn spelling(self) -> &'static str {
        match self {
            Self::Le => "<=",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Gt => ">",
            Self::Eq => "==",
            Self::Ne => "!=",
        }
    }

    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.spelling() == token)
    }

    pub(crate) fn read(line: &mut Line<'_>) -> Option<Self> {
        Self::ALL.into_iter().find(|op| line.eat(op.spelling()))
    }

    pub(crate) fn test(self, a: i64, b: i64) -> bool {
        match self {
            Self::Le => a <= b,
            Self::Ge => a >= b,
            Self::Lt => a < b,
            Self::Gt => a > b,
            Self::Eq => a == b,
            Self::Ne => a != b,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Int {
    Literal(i64),
    Parameter(usize),
}

#[derive(Debug)]
pub(crate) struct Comparison {
    pub op: Operator,
    pub right: Int,
    pub at: Site,
}

#[derive(Debug)]
pub(crate) enum Term {
    Constant(bool),
    Call { callee: usize, args: Vec<Int> },
    Chain(Int, Vec<Comparison>),
}

#[derive(Debug)]
pub(crate) struct LocatedTerm {
    pub at: Site,
    pub end: usize,
    pub term: Term,
}

#[derive(Debug)]
pub(crate) struct Function {
    pub name: String,
    pub arity: usize,
    pub examples: Vec<Example>,
    pub terms: Vec<LocatedTerm>,
    pub conjunction: bool,
    pub calls: Vec<(usize, Site)>,
}

struct Checker<'a, 'src> {
    declarations: &'a [Declaration<'src>],
    current: &'a Declaration<'src>,
    goals: &'a mut Vec<Goal>,
    calls: Vec<(usize, Site)>,
}

impl Checker<'_, '_> {
    fn goal(&mut self, at: Site, name: &str, ty: &'static str) -> Result<()> {
        if self.goals.len() >= 1024 {
            return Err(at.error("limit.goals"));
        }
        self.goals.push(Goal {
            at,
            name: name.into(),
            expected: ty,
            function: self.current.name.into(),
            parameters: self.current.params.iter().map(|p| p.to_string()).collect(),
            logic: None,
            scope: None,
        });
        Ok(())
    }

    fn integer(&mut self, line: &mut Line<'_>) -> Result<Option<Int>> {
        let at = line.site();
        if let Some(name) = line.hole()? {
            self.goal(at, name, "int")?;
            return Ok(None);
        }
        if line.starts_number() {
            return Ok(Some(Int::Literal(line.integer()?)));
        }
        if line.eat("true") || line.eat("false") {
            return Err(at.error("type.expected_int"));
        }
        let name = line.name()?;
        if line.eat("(") {
            return Err(at.error("type.expected_int"));
        }
        let slot = self
            .current
            .params
            .iter()
            .position(|p| *p == name)
            .ok_or(at.error("name.unknown_parameter"))?;
        Ok(Some(Int::Parameter(slot)))
    }

    fn term(&mut self, line: &mut Line<'_>) -> Result<Option<Term>> {
        let at = line.site();
        if line.eat("true") {
            return Ok(Some(Term::Constant(true)));
        }
        if line.eat("false") {
            return Ok(Some(Term::Constant(false)));
        }
        let mut probe = line.clone();
        if let Some(name) = probe.hole()? {
            let mut end = probe.clone();
            if end.done() || Logic::read(&mut end).is_some() {
                self.goal(at, name, "bool")?;
                *line = probe;
                return Ok(None);
            }
        } else if let Ok(name) = probe.name() {
            if probe.eat("(") {
                let callee = self
                    .declarations
                    .iter()
                    .position(|d| d.name == name)
                    .ok_or(at.error("name.unknown_function"))?;
                let arity = self.declarations[callee].params.len();
                let mut args = Vec::new();
                if !probe.eat(")") {
                    loop {
                        args.push(self.integer(&mut probe)?);
                        if probe.eat(")") {
                            break;
                        }
                        probe.require(",")?;
                    }
                }
                if args.len() != arity {
                    return Err(at.error("call.arity"));
                }
                // A missing argument value still leaves a known dependency.
                self.calls.push((callee, at));
                *line = probe;
                return Ok(args
                    .into_iter()
                    .collect::<Option<_>>()
                    .map(|args| Term::Call { callee, args }));
            }
        }

        let first = self.integer(line)?;
        let mut comparisons = Vec::new();
        loop {
            let site = line.site();
            let Some(op) = Operator::read(line) else {
                break;
            };
            let right = self.integer(line)?;
            comparisons.push(right.map(|right| Comparison {
                op,
                right,
                at: site,
            }));
        }
        if comparisons.is_empty() {
            // A following arithmetic operator means the predicate parser
            // only saw a prefix of a script expression, not a bare integer.
            if !line.done() && Logic::read(&mut line.clone()).is_none() {
                return Err(line.error("syntax.trailing"));
            }
            return Err(at.error("type.expected_bool"));
        }
        Ok(first
            .zip(comparisons.into_iter().collect())
            .map(|(x, rest)| Term::Chain(x, rest)))
    }

    fn body(mut self) -> Result<Function> {
        let mut line = self.current.body.clone();
        let first = self.goals.len();
        let mut terms = Vec::new();
        let mut join = None;
        loop {
            let at = line.site();
            if let Some(term) = self.term(&mut line)? {
                terms.push(LocatedTerm {
                    at,
                    end: line.site().offset,
                    term,
                });
            }
            if line.done() {
                break;
            }
            let at = line.site();
            let op = Logic::read(&mut line).ok_or(at.error("syntax.trailing"))?;
            if join.replace(op).is_some_and(|prev| prev != op) {
                return Err(at.error("syntax.mixed_logic"));
            }
        }
        for goal in &mut self.goals[first..] {
            if goal.expected == "bool" {
                goal.logic = join;
            }
        }
        Ok(Function {
            name: self.current.name.into(),
            arity: self.current.params.len(),
            examples: self.current.examples.clone(),
            terms,
            conjunction: join != Some(Logic::Or),
            calls: self.calls,
        })
    }
}

/// The owner itself and every function that can reach it, including incomplete calls.
pub(crate) fn callers(functions: &[Function], owner: usize) -> Vec<bool> {
    let mut callers = vec![vec![]; functions.len()];
    for (id, function) in functions.iter().enumerate() {
        for &(callee, _) in &function.calls {
            callers[callee].push(id);
        }
    }
    let mut seen = vec![false; callers.len()];
    let mut work = vec![owner];
    while let Some(id) = work.pop() {
        if !seen[id] {
            seen[id] = true;
            work.extend_from_slice(&callers[id]);
        }
    }
    seen
}

fn visit(id: usize, functions: &[Function], state: &mut [u8]) -> Result<()> {
    state[id] = 1;
    for &(callee, at) in &functions[id].calls {
        match state[callee] {
            0 => visit(callee, functions, state)?,
            1 => return Err(at.error("call.recursion")),
            _ => (),
        }
    }
    state[id] = 2;
    Ok(())
}

pub fn analyze(source: &str) -> Result<Analysis> {
    let declarations = crate::syntax::parse(source)?;
    let mut goals = vec![];
    let functions = declarations
        .iter()
        .map(|current| {
            Checker {
                declarations: &declarations,
                current,
                goals: &mut goals,
                calls: Vec::new(),
            }
            .body()
        })
        .collect::<Result<Vec<_>>>()?;
    let mut state = vec![0; functions.len()];
    for id in 0..functions.len() {
        if state[id] == 0 {
            visit(id, &functions, &mut state)?;
        }
    }
    if !goals.is_empty() {
        let signatures: Arc<[Signature]> = declarations
            .iter()
            .map(|decl| Signature {
                name: decl.name.into(),
                parameters: decl.params.iter().map(|p| p.to_string()).collect(),
            })
            .collect();
        // The entire graph must be known before offering a forward call.
        // Share one context between all boolean holes in the same function.
        for group in goals.chunk_by_mut(|a, b| a.function == b.function) {
            let Some(first) = group.iter().find(|g| g.expected == "bool") else {
                continue;
            };
            let owner = functions
                .iter()
                .position(|f| f.name == first.function)
                .unwrap();
            let scope = Arc::new(CallScope {
                signatures: Arc::clone(&signatures),
                recursive: callers(&functions, owner),
            });
            for goal in group.iter_mut().filter(|g| g.expected == "bool") {
                goal.scope = Some(Arc::clone(&scope));
            }
        }
        return Ok(Analysis::Draft(goals));
    }
    Ok(Analysis::Ready(Program {
        source: source.into(),
        revision: Arc::new(()),
        functions,
    }))
}
