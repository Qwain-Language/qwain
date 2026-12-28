//! Attribute paid work to source lines. Calls into the standard library
//! belong to the line that called them. A refused charge lives separately
//! in MemoryFailure and never appears in these totals.
use super::{Script, Vm};
use std::collections::BTreeSet;

const TOP: usize = 16;

#[derive(Clone, Copy)]
pub(super) enum Charge {
    Value,
    Read,
    Return,
    Iterate,
    Materialize,
    Detach,
    Carry,
    Input,
}

impl Charge {
    const ALL: [Self; 8] = [
        Self::Value,
        Self::Read,
        Self::Return,
        Self::Iterate,
        Self::Materialize,
        Self::Detach,
        Self::Carry,
        Self::Input,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Read => "read",
            Self::Return => "return",
            Self::Iterate => "iterate",
            Self::Materialize => "materialize",
            Self::Detach => "detach",
            Self::Carry => "carry",
            Self::Input => "input",
        }
    }
}

/// Cumulative memory budget spent in one run. Contains no source text,
/// file names, identifiers or program values.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MemoryProfile {
    pub main: MemoryScope,
    /// Combined across fold_lines and fold_bytes, including a failing item.
    pub rows: MemoryScope,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MemoryScope {
    /// Up to 16 lines by decreasing bytes, breaking ties by module and line.
    pub lines: Vec<MemoryLine>,
    pub other_lines: usize,
    pub other_bytes: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MemoryLine {
    /// Zero for the entry point. See [Script::profile_modules].
    pub module: usize,
    /// One-based physical source line.
    pub line: usize,
    pub bytes: u64,
    /// Paid, nonzero charges. One expression can incur many charges.
    pub charges: u64,
    by_operation: [u64; Charge::ALL.len()],
}

impl MemoryLine {
    /// Nonzero byte counts, in a fixed order. They add up to `bytes`.
    pub fn operations(&self) -> impl Iterator<Item = (&'static str, u64)> + '_ {
        Charge::ALL.into_iter().filter_map(|op| {
            let bytes = self.by_operation[op as usize];
            (bytes != 0).then(|| (op.name(), bytes))
        })
    }
}

impl Script {
    /// Module numbers in a memory profile. Entry first ("" for a standalone
    /// script), then reachable project modules in dotted name order.
    pub fn profile_modules(&self) -> Vec<&str> {
        fn visit<'a>(script: &'a Script, names: &mut BTreeSet<&'a str>) {
            for child in script.imported_modules() {
                if names.insert(child.module_name()) {
                    visit(child, names);
                }
            }
        }
        let mut names = BTreeSet::new();
        visit(self, &mut names);
        std::iter::once(self.module_name()).chain(names).collect()
    }
}

/// Index the bounded source files, never the number of input rows, calls
/// or steps. Pay for full counters only on lines that actually incur work.
#[derive(Default)]
struct Lines {
    indices: Vec<Vec<u32>>,
    totals: Vec<MemoryLine>,
}

impl Lines {
    #[inline]
    fn get(&mut self, module: usize, line: usize) -> &mut MemoryLine {
        let index = match self.indices.get(module).and_then(|v| v.get(line)) {
            None | Some(0) => self.insert(module, line),
            Some(&slot) => slot as usize - 1,
        };
        &mut self.totals[index]
    }

    #[cold]
    fn insert(&mut self, module: usize, line: usize) -> usize {
        if self.indices.len() <= module {
            self.indices.resize_with(module + 1, Vec::new);
        }
        let indices = &mut self.indices[module];
        if indices.len() <= line {
            indices.resize(line + 1, 0);
        }
        self.totals.push(MemoryLine {
            module,
            line,
            ..Default::default()
        });
        // At most 32 source modules of 64 KiB each. Zero means unseen.
        indices[line] = self.totals.len() as u32;
        self.totals.len() - 1
    }

    fn finish(mut self) -> MemoryScope {
        self.totals
            .sort_unstable_by_key(|l| (std::cmp::Reverse(l.bytes), l.module, l.line));
        let hidden = self.totals.get(TOP..).unwrap_or_default();
        let other_lines = hidden.len();
        let other_bytes = hidden.iter().map(|l| l.bytes).sum();
        self.totals.truncate(TOP);
        self.totals.shrink_to_fit();
        MemoryScope {
            lines: self.totals,
            other_lines,
            other_bytes,
        }
    }
}

pub(super) struct Collector<'a> {
    modules: Vec<&'a str>,
    module: usize,
    main: Lines,
    rows: Lines,
}

impl<'a> Collector<'a> {
    pub(super) fn new(root: &'a Script) -> Self {
        Self {
            modules: root.profile_modules(),
            module: 0,
            main: Lines::default(),
            rows: Lines::default(),
        }
    }

    pub(super) fn finish(self) -> MemoryProfile {
        MemoryProfile {
            main: self.main.finish(),
            rows: self.rows.finish(),
        }
    }
}

impl Vm<'_> {
    /// All successful debits, including bulk charges, pass through here.
    #[inline]
    pub(super) fn debit(&mut self, bytes: usize, operation: Charge, count: usize) {
        self.bytes_left -= bytes;
        if self.profile.is_some() && bytes != 0 {
            self.record_debit(bytes, operation, count);
        }
    }

    // Keep source lookup and counter updates out of the default execution path.
    #[inline(never)]
    fn record_debit(&mut self, bytes: usize, operation: Charge, count: usize) {
        let profile = self.profile.as_mut().unwrap();
        let module = self.program.module_name();
        if profile.modules.len() > 1 && module != profile.modules[profile.module] {
            profile.module = profile
                .modules
                .iter()
                .position(|&s| s == module)
                .expect("running module is reachable from the entry point");
        }
        let line = self.standard_call.map_or(self.line, |(_, caller)| caller);
        // Only the entry VM has a host. Its reducer VMs borrow the
        // collector for one row without inheriting file permissions.
        let scope = if self.host.is_some() {
            &mut profile.main
        } else {
            &mut profile.rows
        };
        let total = scope.get(profile.module, line);
        total.bytes += bytes as u64;
        total.charges += count as u64;
        total.by_operation[operation as usize] += bytes as u64;
    }
}
