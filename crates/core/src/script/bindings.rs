//! A declaration has one initializer, but each destination can have a
//! different constraint. Both lowering and source execution use this layout.
use super::{Expr, Pattern, Script};
use std::collections::BTreeMap;

pub(super) const SHORT_LIST: &str =
    "type.pattern_fallback A successful list can be too short. Write an explicit fallback such as else return None or else return Err(...).";

// Each imported script owns its table. Bundled modules can share a Script
// and use the same line numbers as the caller.
// Several independently mutable destinations can share one source line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Site {
    pub module: Option<&'static str>,
    pub line: usize,
    pub index: usize,
}
pub(super) type Inferences = BTreeMap<Site, Inferred>;

// A literal can describe a whole tree of empty collections without
// specifying a single element type. Keep that information separate from
// declared types, so it never becomes a runtime annotation or a wildcard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Vacant {
    List,
    Dict,
    Rows(Box<Vacant>),
    Table(Box<Vacant>),
    Tuple(Vec<Vacant>),
}

impl Vacant {
    pub fn container(self, dict: bool) -> Self {
        if dict {
            Self::Table(Box::new(self))
        } else {
            Self::Rows(Box::new(self))
        }
    }

    pub fn leaf(&self) -> Option<Self> {
        match self {
            Self::Rows(v) | Self::Table(v) if matches!(**v, Self::List | Self::Dict) => {
                Some(*v.clone())
            }
            _ => None,
        }
    }

    // The empty list can be another row of a matrix. Combine evidence
    // recursively, so leading and trailing empty rows have the same type.
    pub fn merge(&mut self, other: Self) -> bool {
        match (&mut *self, other) {
            (Self::List, rows @ Self::Rows(_)) | (Self::Dict, rows @ Self::Table(_)) => {
                *self = rows;
                true
            }
            (Self::Rows(_), Self::List) | (Self::Table(_), Self::Dict) => true,
            (Self::Rows(a), Self::Rows(b)) | (Self::Table(a), Self::Table(b)) => a.merge(*b),
            (a, b) => *a == b,
        }
    }

    pub fn literal(expr: &Expr) -> Option<Self> {
        match expr.ungrouped() {
            Expr::Dict => Some(Self::Dict),
            Expr::List(xs) if xs.is_empty() => Some(Self::List),
            Expr::List(xs) => {
                let (first, rest) = xs.split_first()?;
                let mut item = Self::literal(first)?;
                for other in rest {
                    if !item.merge(Self::literal(other)?) {
                        return None;
                    }
                }
                Some(Self::Rows(Box::new(item)))
            }
            Expr::Tuple(fields) if fields.len() >= 2 => Some(Self::Tuple(
                fields.iter().map(Self::literal).collect::<Option<_>>()?,
            )),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(super) enum Inferred {
    Vacant(Vacant),
    Collection(String),
    // Conflicting contexts cannot fix an empty literal's element type.
    Ambiguous,
    // A generic encoder can only be resolved at specialization time.
    Encoded,
}

#[derive(Clone, Copy)]
pub(super) struct Bindings<'a> {
    pub names: &'a [Pattern],
    pub rest: Option<usize>,
    declared: Option<&'a str>,
    site: Site,
    inferred: &'a Inferences,
}

impl Script {
    pub(super) fn bindings<'a>(
        &'a self,
        (module, line): (Option<&'static str>, usize),
        names: &'a [Pattern],
        declared: Option<&'a str>,
    ) -> Bindings<'a> {
        Bindings {
            names,
            rest: names.iter().position(|p| matches!(p, Pattern::Rest(_))),
            declared,
            site: Site {
                module,
                line,
                index: 0,
            },
            inferred: &self.inferred,
        }
    }
}

impl<'a> Bindings<'a> {
    pub fn unpacks(self) -> bool {
        self.names.len() != 1 || self.rest.is_some()
    }

    pub fn annotation(self) -> Option<&'a str> {
        self.declared
    }

    fn inference(self, index: usize) -> Option<&'a Inferred> {
        if self.declared.is_some() {
            return None;
        }
        self.inferred.get(&Site { index, ..self.site })
    }

    pub fn vacant(self, index: usize) -> Option<&'a Vacant> {
        match self.inference(index) {
            Some(Inferred::Vacant(shape)) => Some(shape),
            _ => None,
        }
    }

    pub fn ambiguous(self) -> bool {
        matches!(self.inference(0), Some(Inferred::Ambiguous))
    }

    pub fn encoded(self) -> bool {
        matches!(self.inference(0), Some(Inferred::Encoded))
    }

    pub fn constraint(self, index: usize) -> Option<&'a str> {
        match self.inference(index) {
            Some(Inferred::Collection(ty)) => Some(ty),
            _ => self.declared,
        }
    }
}

// The rest takes exactly the fields between the fixed prefix and suffix.
// Use the same positions for type projection and for the materialized values.
pub(super) fn rest_span(width: usize, rest: usize, len: usize) -> Option<std::ops::Range<usize>> {
    let count = len.checked_sub(width - 1)?;
    Some(rest..rest + count)
}
