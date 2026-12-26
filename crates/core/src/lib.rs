//! First Qwain Core slice: pure predicates in one source snapshot.
//! Clients only receive an executable after the whole file has checked.
mod analysis;
mod answer;
mod compare;
mod impact;
mod run;
pub mod script;
mod session;
mod syntax;

use analysis::Function;
pub use analysis::{analyze, Analysis, Goal, Logic, Operator, Signature};
pub use answer::{ConfirmedExample, Trial};
pub use compare::{
    ComparisonStep, Counterexample, Observation, SearchBudget, SearchOutcome, SearchReport, Side,
    TraceStep,
};
pub use impact::{Change, Impact, Target};
pub use run::Outcome;
pub use session::{
    Answer, Boundary, BoundaryAnswer, BoundaryOutcome, BoundaryQuestion, BoundaryReport, Candidate,
    Checks, Decision, EditTarget, Expansion, ExpansionKind, GroupAnswer, Literal, Question,
    QuestionOutcome, QuestionReport, RepairRequest, RewriteRequest, Session, MAX_JOURNAL,
};
use std::sync::Arc;

pub const MAX_SOURCE: usize = 65_536;
pub const DEFAULT_STEPS: usize = 100_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Site {
    pub line: usize,
    /// One-based UTF-8 byte column.
    pub column: usize,
    pub offset: usize,
}

impl Site {
    pub const START: Self = Self {
        line: 1,
        column: 1,
        offset: 0,
    };

    fn error(self, code: &'static str) -> Diagnostic {
        Diagnostic { at: self, code }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub at: Site,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{} {}", self.at.line, self.at.column, self.code)
    }
}

impl std::error::Error for Diagnostic {}

pub type Result<T> = std::result::Result<T, Diagnostic>;

/// Immutable. A target belongs to exactly one such revision.
#[derive(Debug)]
pub struct Program {
    source: String,
    revision: Arc<()>,
    functions: Vec<Function>,
}

impl Program {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn function_count(&self) -> usize {
        self.functions.len()
    }

    /// The first formatter only canonicalizes structural indentation.
    pub fn formatted(&self) -> String {
        let mut out = String::new();
        for line in self.source.split_inclusive('\n') {
            let code = line.trim_start_matches(' ');
            if code.starts_with('#') || code.trim().is_empty() {
                out.push_str(line);
            } else {
                out.push_str(&"\t".repeat((line.len() - code.len()) / 4));
                out.push_str(code);
            }
        }
        out
    }
}
