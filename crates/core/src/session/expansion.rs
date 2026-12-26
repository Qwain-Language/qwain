//! Small, typed set of edits. Clients never supply a replacement source range.
use crate::syntax::{is_name, Line};
use crate::{Diagnostic, Goal, Logic, Operator, Result, Site};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Literal {
    Int(i64),
    Bool(bool),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(n) => n.fmt(f),
            Self::Bool(b) => b.fmt(f),
        }
    }
}

impl FromStr for Literal {
    type Err = Diagnostic;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "true" => Ok(Self::Bool(true)),
            "false" => Ok(Self::Bool(false)),
            _ => s
                .parse::<i64>()
                .ok()
                .filter(|n| n.to_string() == s)
                .map(Self::Int)
                .ok_or(Site::START.error("edit.invalid_literal")),
        }
    }
}

/// Shapes available at a goal, before checking a particular edit's budget.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpansionKind {
    Int,
    Bool,
    Parameter,
    Chain,
    Call,
    And,
    Or,
    Predicate,
}

impl Goal {
    /// All parameters in the current predicate profile have type int.
    pub fn allowed(&self) -> Vec<ExpansionKind> {
        use ExpansionKind::*;
        let mut kinds = vec![];
        if self.expected == "int" {
            kinds.push(Int);
            if !self.parameters.is_empty() {
                kinds.push(Parameter);
            }
        } else if self.expected == "bool" {
            kinds.push(Bool);
            if !self.parameters.is_empty() {
                kinds.push(Chain);
            }
            if self.callees().next().is_some() {
                kinds.push(Call);
            }
            if self.logic != Some(Logic::Or) {
                kinds.push(And);
            }
            if self.logic != Some(Logic::And) {
                kinds.push(Or);
            }
        }
        kinds
    }
}

/// One structural edit. A call names only the callee. The analyzer supplies the slots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Expansion {
    /// Complete expression checked exclusively by Session::propose_rewrite.
    Predicate(String),
    Literal(Literal),
    Parameter(String),
    Call(String),
    Logic(Logic),
    Chain {
        first: String,
        left: Operator,
        parameter: String,
        right: Operator,
        last: String,
    },
}

impl From<Literal> for Expansion {
    fn from(value: Literal) -> Self {
        Self::Literal(value)
    }
}

impl Expansion {
    pub fn call(function: impl Into<String>) -> Self {
        Self::Call(function.into())
    }

    pub fn bounds(parameter: impl Into<String>) -> Self {
        Self::Chain {
            first: "min".into(),
            left: Operator::Le,
            parameter: parameter.into(),
            right: Operator::Le,
            last: "max".into(),
        }
    }

    pub fn kind(&self) -> ExpansionKind {
        match self {
            Self::Predicate(_) => ExpansionKind::Predicate,
            Self::Literal(Literal::Int(_)) => ExpansionKind::Int,
            Self::Literal(Literal::Bool(_)) => ExpansionKind::Bool,
            Self::Parameter(_) => ExpansionKind::Parameter,
            Self::Chain { .. } => ExpansionKind::Chain,
            Self::Call(_) => ExpansionKind::Call,
            Self::Logic(Logic::And) => ExpansionKind::And,
            Self::Logic(Logic::Or) => ExpansionKind::Or,
        }
    }

    /// Check direct Rust callers and parsed edits through the same gate.
    pub(super) fn plan<'a>(&'a self, goal: &'a Goal) -> Result<Plan<'a>> {
        if let Self::Parameter(parameter) | Self::Chain { parameter, .. } = self {
            if !goal.parameters.contains(parameter) {
                return Err(goal.at.error("name.unknown_parameter"));
            }
        }
        if let Self::Call(name) = self {
            let signature = goal.resolve(name)?;
            let args = signature
                .parameters
                .iter()
                .map(|p| format!("?{p}"))
                .collect::<Vec<_>>();
            return Ok(Plan {
                text: format!("{}({})", signature.name, args.join(", ")),
                children: signature
                    .parameters
                    .iter()
                    .map(|p| (p.as_str(), "int"))
                    .collect(),
            });
        }
        if let Self::Logic(op) = self {
            if goal.logic.is_some_and(|existing| existing != *op) {
                return Err(goal.at.error("syntax.mixed_logic"));
            }
        }
        if !goal.allowed().contains(&self.kind()) {
            return Err(goal.at.error("edit.type_mismatch"));
        }
        let children = match self {
            Self::Chain { first, last, .. } => {
                for name in [first, last] {
                    if !name.is_empty() && !is_name(name) {
                        return Err(goal.at.error("edit.invalid_hole"));
                    }
                }
                vec![(first.as_str(), "int"), (last.as_str(), "int")]
            }
            Self::Logic(_) => vec![("", "bool"), ("", "bool")],
            _ => vec![],
        };
        Ok(Plan {
            text: self.to_string(),
            children,
        })
    }
}

pub(super) struct Plan<'a> {
    pub text: String,
    pub children: Vec<(&'a str, &'static str)>,
}

impl fmt::Display for Expansion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Predicate(expression) => f.write_str(expression),
            Self::Literal(value) => value.fmt(f),
            Self::Parameter(name) => f.write_str(name),
            Self::Call(name) => write!(f, "call {name}"),
            Self::Logic(op) => write!(f, "? {} ?", op.spelling()),
            Self::Chain {
                first,
                left,
                parameter,
                right,
                last,
            } => {
                write!(
                    f,
                    "?{first} {} {parameter} {} ?{last}",
                    left.spelling(),
                    right.spelling()
                )
            }
        }
    }
}

impl FromStr for Expansion {
    type Err = Diagnostic;

    fn from_str(text: &str) -> Result<Self> {
        if let Ok(value) = text.parse::<Literal>() {
            return Ok(Self::Literal(value));
        }
        if is_name(text) {
            return Ok(Self::Parameter(text.into()));
        }
        if let Some(name) = text.strip_prefix("call ").filter(|s| is_name(s)) {
            return Ok(Self::call(name));
        }

        // A logical step creates two fresh bool holes. Only a chain names its bounds.
        let mut line = Line::fragment(text);
        let invalid = Site::START.error("edit.invalid_expansion");
        let first = line.hole().map_err(|_| invalid)?.ok_or(invalid)?;
        if let Some(op) = Logic::read(&mut line) {
            if !first.is_empty() || line.hole() != Ok(Some("")) || !line.done() {
                return Err(invalid);
            }
            return Ok(Self::Logic(op));
        }
        let left = Operator::read(&mut line).ok_or(invalid)?;
        let parameter = line.name().map_err(|_| invalid)?;
        let right = Operator::read(&mut line).ok_or(invalid)?;
        let last = line.hole().map_err(|_| invalid)?.ok_or(invalid)?;
        line.finish().map_err(|_| invalid)?;
        Ok(Self::Chain {
            first: first.into(),
            left,
            parameter: parameter.into(),
            right,
            last: last.into(),
        })
    }
}
