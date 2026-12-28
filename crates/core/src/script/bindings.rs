//! A declaration has one initializer, but each destination can have a
//! different constraint. Both lowering and source execution use this layout.
use super::{Pattern, Script};
use std::collections::BTreeMap;

pub(super) const SHORT_LIST: &str =
    "type.pattern_fallback A successful list can be too short. Write an explicit fallback such as else return None or else return Err(...).";

// Each imported script owns its table. Bundled modules can share a Script
// and use the same line numbers as the caller.
pub(super) type Site = (Option<&'static str>, usize);
pub(super) type Inferences = BTreeMap<Site, Inferred>;

#[derive(Debug)]
pub(super) enum Inferred {
    Collection(String),
    // Conflicting contexts cannot fix an empty literal's element type.
    Ambiguous,
    Unpack(Vec<Option<String>>),
    // A generic encoder can only be resolved at specialization time.
    Encoded,
}

#[derive(Clone, Copy)]
pub(super) struct Bindings<'a> {
    pub names: &'a [Pattern],
    pub rest: Option<usize>,
    declared: Option<&'a str>,
    inferred: Option<&'a Inferred>,
}

impl Script {
    pub(super) fn bindings<'a>(
        &'a self,
        site: Site,
        names: &'a [Pattern],
        declared: Option<&'a str>,
    ) -> Bindings<'a> {
        Bindings {
            names,
            rest: names.iter().position(|p| matches!(p, Pattern::Rest(_))),
            declared,
            inferred: if declared.is_none() {
                self.inferred.get(&site)
            } else {
                None
            },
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

    pub fn ambiguous(self) -> bool {
        matches!(self.inferred, Some(Inferred::Ambiguous))
    }

    pub fn encoded(self) -> bool {
        matches!(self.inferred, Some(Inferred::Encoded))
    }

    pub fn constraint(self, index: usize) -> Option<&'a str> {
        match self.inferred {
            Some(Inferred::Collection(ty)) => Some(ty),
            Some(Inferred::Unpack(items)) => items[index].as_deref(),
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
