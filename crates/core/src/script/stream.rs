//! Hosts grant individual files. A line reducer runs without its caller's
//! capabilities and can carry only its checked result into the next row.
use super::*;
use std::io::{BufRead, Cursor, Read};

pub(super) fn io_error(reason: &str) -> Value {
    Value::Variant("Err".into(), vec![Value::Str(reason.into())])
}

pub trait FileHost {
    /// Each operation requires a separate grant. The host chooses the channel,
    /// trusted public key and context. There is no signing or key lookup API.
    fn verify_ml_dsa_65(
        &mut self,
        _message: &[u8],
        _signature: &[u8],
    ) -> std::result::Result<bool, HostError> {
        Err(HostError::Denied)
    }
    /// Return one complete frame. Enforce a deadline and check the advertised
    /// size before buffering a body. An empty frame is distinct from EOF.
    fn receive(&mut self) -> std::result::Result<Bytes, HostError> {
        Err(HostError::Denied)
    }
    fn send(&mut self, _message: &[u8]) -> std::result::Result<(), HostError> {
        Err(HostError::Denied)
    }

    /// Return a destination to opt into line profiling. The interpreter checks
    /// at startup and fills the destination just before `report_run`, including
    /// on a runtime error. Hosts must return the same choice throughout a run.
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        None
    }

    /// Called after report_run only when main returned Err. The line
    /// identifies the return or propagating guard in the entry file.
    /// No error payload or host input crosses this boundary.
    fn report_refusal(&mut self, _line: usize) {}

    fn report_usage(&mut self, _usage: Usage) {}
    /// Called once at the end of execution. Existing hosts still receive usage
    /// on both success and failure without having to implement this method.
    fn report_run(&mut self, usage: Usage, _memory_failure: Option<MemoryFailure>) {
        self.report_usage(usage);
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>>;
    /// Raw input is opt-in. A host that only offers text may normalize it.
    fn open_bytes(&mut self, _path: &str) -> Result<Box<dyn BufRead>> {
        Err("effect.read_denied".into())
    }
    fn create(&mut self, _name: &str, _text: &str) -> Result<()> {
        Err("effect.create_denied".into())
    }

    fn create_bytes(&mut self, _name: &str, _bytes: &[u8]) -> Result<()> {
        Err("effect.create_denied".into())
    }

    /// Only a complete read_text or read_bytes can supply a prior version.
    fn observed_bytes(&mut self, _path: &str, _bytes: &[u8]) {}
    fn observed_text(&mut self, _path: &str, _text: &str) {}

    /// Validate permission and the requested path. Do not write anything.
    fn check_save(&mut self, _path: &str) -> Result<()> {
        Err("effect.save_denied".into())
    }

    /// Publish once, after main and its contracts succeed. Recheck the
    /// destination and reject a changed snapshot before replacing any file.
    fn save_bytes(&mut self, _path: &str, _bytes: &[u8]) -> Result<()> {
        Err("effect.save_denied".into())
    }

    fn save(&mut self, _path: &str, _text: &str) -> Result<()> {
        Err("effect.save_denied".into())
    }
}

// Existing embedders provide whole strings. The CLI supplies a real BufReader.
impl<F: FnMut(&str) -> Result<String>> FileHost for F {
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>> {
        Ok(Box::new(Cursor::new(self(path)?)))
    }
}

pub(super) const VM_BYTES: usize = 64 * 1024 * 1024;
pub(super) const VM_STEPS: usize = 2_000_000;
const LINE_BYTES: usize = 65_536;
const STATE_BYTES: usize = 4 * 1024 * 1024;
const STREAM_BYTES: usize = 64 * 1024 * 1024;
const STREAM_ROWS: usize = 65_536;
const STREAM_STEPS: u64 = 1_000_000_000;
const STREAM_WORK: u64 = 64 << 30;

/// Cumulative interpreter charges. No program data or allocator statistics.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Usage {
    pub main_bytes: u64,
    pub row_bytes: u64,
    /// Nonempty input reads across all folds, including a partial read on failure.
    pub rows: usize,
    /// Total bytes consumed by line and binary folds, including delimiters.
    pub stream_input_bytes: usize,
    pub steps: u64,
    pub dict_lookups: u64,
    pub dict_steps: u64,
    pub channel_reads: u64,
    pub channel_writes: u64,
    pub channel_bytes: u64,
    pub verification_calls: u64,
    pub verification_bytes: u64,
    pub step_failure: Option<StepFailure>,
    pub shared_read_bytes: u64,
    pub shared_return_bytes: u64,
    pub list_bindings: u64,
    pub detach_bytes: u64,
}

/// First failed step reservation. No keys, paths or source text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct StepFailure {
    pub scope: &'static str,
    pub operation: &'static str,
    pub line: usize,
    pub input_line: Option<usize>,
    pub requested_steps: usize,
    pub remaining_steps: usize,
}

/// The first unpaid charge, in bytes of interpreter work. Labels are fixed by
/// the VM. Never put source text, identifiers, path names or values in them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct MemoryFailure {
    /// "main", "row" or "stream" (the shared work limit over all rows).
    pub scope: &'static str,
    pub operation: &'static str,
    pub component: &'static str,
    /// One-based source line within the module named by the diagnostic.
    pub line: usize,
    /// Built-in module and the source line that called it, if applicable.
    pub standard_call: Option<(&'static str, usize)>,
    /// One-based line or chunk within this fold, independent of Usage::rows.
    pub input_line: Option<usize>,
    pub requested_bytes: u64,
    pub remaining_bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    Lines,
    Chunks,
}
impl Input {
    pub(super) fn method(service: &str, name: &str) -> Option<Self> {
        match (service, name) {
            ("files", "fold_lines") => Some(Self::Lines),
            ("files", "fold_bytes") => Some(Self::Chunks),
            _ => None,
        }
    }

    fn item_type(self) -> &'static str {
        match self {
            Self::Lines => "str",
            Self::Chunks => "Bytes",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Lines => "line",
            Self::Chunks => "chunk",
        }
    }
}

#[derive(Default)]
pub(super) struct Budget {
    opens: usize,
    bytes: usize,
    rows: usize,
    steps: u64,
    work: u64,
    outputs: usize,
    written: usize,
}

impl Budget {
    // At a job limit, read just enough to distinguish EOF from another row.
    fn read_limit(&self) -> u64 {
        if self.rows == STREAM_ROWS {
            return 1;
        }
        // Allow CRLF and one byte to detect an oversized line.
        (LINE_BYTES + 3).min(STREAM_BYTES - self.bytes + 1) as u64
    }

    fn record_input(&mut self, bytes: usize) -> Result<()> {
        if bytes != 0 {
            self.rows += 1;
            self.bytes += bytes;
            if self.rows > STREAM_ROWS || self.bytes > STREAM_BYTES {
                return Err("limit.stream_input".into());
            }
        }
        Ok(())
    }

    pub(super) fn reserve_output(&mut self, bytes: usize) -> Result<()> {
        self.outputs += 1;
        self.written += bytes;
        if self.outputs > 128 || self.written > 4 * 1024 * 1024 {
            return Err("limit.file_output".into());
        }
        Ok(())
    }
}

impl Script {
    pub(super) fn reducer(&self, name: &str, input: Input) -> Result<&Function> {
        let f = self
            .functions
            .get(name)
            .ok_or_else(|| format!("name.unknown_function {name}"))?;
        let invalid = || format!("stream.signature {name}");
        let [state, line] = f.params.as_slice() else {
            return Err(invalid());
        };
        let Some(("Result", parts)) = types::components(self.resolve_alias(&f.result)) else {
            return Err(invalid());
        };
        if f.aggregate
            || f.generic_item
            || !f.effects.is_empty()
            || name == "main"
            || name.ends_with('!')
            || name.contains('.')
            || self.records.contains_key(name)
            || self.variants.contains_key(name)
            || f.params.iter().any(|p| p.default.is_some())
            || self.resolve_alias(&line.ty) != input.item_type()
            || parts.len() != 2
            || self.resolve_alias(parts[0]) != self.resolve_alias(&state.ty)
            || !matches!(self.resolve_alias(parts[1]), "IoError" | "str")
        {
            return Err(invalid());
        }
        Ok(f)
    }
}

impl<'a> Vm<'a> {
    // The component can depend on a value's shape. Inspect it only on failure.
    #[inline]
    pub(super) fn take_bytes(
        &mut self,
        bytes: usize,
        operation: Charge,
        component: impl FnOnce() -> &'static str,
    ) -> Result<()> {
        if bytes <= self.bytes_left {
            self.debit(bytes, operation, 1);
            Ok(())
        } else {
            Err(self.refused_charge(bytes as u64, operation, component()))
        }
    }

    #[cold]
    pub(super) fn refused_charge(
        &mut self,
        bytes: u64,
        operation: Charge,
        component: &'static str,
    ) -> String {
        self.memory_failure = Some(MemoryFailure {
            scope: "main",
            operation: operation.name(),
            component,
            line: self.line,
            standard_call: self.standard_call,
            input_line: None,
            requested_bytes: bytes,
            remaining_bytes: self.bytes_left as u64,
        });
        "limit.memory".into()
    }

    // Validate the seed before opening a file and every result before reading
    // another item. Charge that full size once, when a reducer receives it.
    fn stream_state_size(&self, state: &Value) -> Result<usize> {
        let mut check = Vm::new(self.program, &[], None);
        check.bytes_left = STATE_BYTES;
        check.charge(state).map_err(|_| "limit.stream_state")?;
        Ok(STATE_BYTES - check.bytes_left)
    }

    pub(super) fn report_usage(&mut self) {
        self.usage.main_bytes = (VM_BYTES - self.bytes_left) as u64;
        self.usage.row_bytes = self.streams.work;
        self.usage.rows = self.streams.rows;
        self.usage.stream_input_bytes = self.streams.bytes;
        self.usage.steps = (VM_STEPS - self.steps) as u64 + self.streams.steps;
        if let Some(host) = &mut self.host {
            if let Some(profile) = self.profile.take() {
                if let Some(out) = host.memory_profile() {
                    *out = profile.finish();
                }
            }
            host.report_run(self.usage, self.memory_failure);
        }
    }

    pub(super) fn fold_file(
        &mut self,
        input: Input,
        path: Value,
        mut state: Value,
        reducer: &str,
        mut advance: impl FnMut(&mut Vm<'a>, Value, Value) -> Result<Value>,
    ) -> Result<Value> {
        if !self.in_main
            || self.depth != 1
            || !self.program.functions["main"]
                .effects
                .iter()
                .any(|e| e == "files.read")
        {
            return Err("effect.runtime_scope".into());
        }
        let Value::Str(path) = path else {
            return Err("type.expected str".into());
        };
        let ty = &self.program.reducer(reducer, input)?.params[0].ty;
        self.program.ensure(ty, &state)?;
        let mut state_bytes = self.stream_state_size(&state)?;
        self.streams.opens += 1;
        if self.streams.opens > 128 {
            return Err("limit.stream_opens".into());
        }
        let host = self.host.as_mut().ok_or("effect.files.read")?;
        let label = input.label();
        let opened = match input {
            Input::Lines => host.open(&path),
            Input::Chunks => host.open_bytes(&path),
        };
        let mut reader = match opened {
            Ok(input) => input,
            Err(e) => return Ok(io_error(&e)),
        };
        let mut number = 0;
        loop {
            let mut data = Vec::new();
            let read = match input {
                Input::Lines => reader
                    .by_ref()
                    .take(self.streams.read_limit())
                    .read_until(b'\n', &mut data),
                Input::Chunks => {
                    // Fill a chunk despite short OS reads. At a shared limit
                    // only probe for EOF, never pass an unpaid byte to user code.
                    let max = if self.streams.rows == STREAM_ROWS {
                        1
                    } else {
                        (STREAM_BYTES - self.streams.bytes).clamp(1, eval::MAX_ITEMS)
                    };
                    reader.by_ref().take(max as u64).read_to_end(&mut data)
                }
            };
            // Partial input on an I/O failure still consumes the shared quota.
            self.streams.record_input(data.len())?;
            match read {
                Ok(0) => break,
                Ok(_) => number += 1,
                Err(e) => return Ok(io_error(&format!("{label} {} {e}", number + 1))),
            }
            let item = match input {
                Input::Chunks => Value::Bytes(Bytes::new(data)?),
                Input::Lines => {
                    if data.last() == Some(&b'\n') {
                        data.pop();
                        if data.last() == Some(&b'\r') {
                            data.pop();
                        }
                    }
                    if data.len() > LINE_BYTES {
                        return Err(format!("line {number} limit.stream_line"));
                    }
                    let Ok(line) = String::from_utf8(data) else {
                        return Ok(io_error(&format!("line {number} io.invalid_utf8")));
                    };
                    Value::Str(line)
                }
            };
            let mut row = Vm::new(self.program, &[], None);
            row.profile = self.profile.take();
            // Before the reducer starts, the caller's fold owns the charge.
            row.line = self.line;
            row.steps = (row.steps as u64).min(STREAM_STEPS - self.streams.steps) as usize;
            row.bytes_left = (row.bytes_left as u64).min(STREAM_WORK - self.streams.work) as usize;
            let (steps, bytes) = (row.steps, row.bytes_left);
            let result = (|| {
                row.take_bytes(state_bytes, Charge::Carry, || "state")?;
                row.charge_for(&item, Charge::Input)?;
                advance(&mut row, state, item)
            })();
            self.profile = row.profile.take();
            self.streams.steps += (steps - row.steps) as u64;
            self.streams.work += (bytes - row.bytes_left) as u64;
            self.usage.shared_read_bytes += row.usage.shared_read_bytes;
            self.usage.shared_return_bytes += row.usage.shared_return_bytes;
            self.usage.list_bindings += row.usage.list_bindings;
            self.usage.detach_bytes += row.usage.detach_bytes;
            self.usage.dict_lookups += row.usage.dict_lookups;
            self.usage.dict_steps += row.usage.dict_steps;
            if let Some(mut failure) = row.usage.step_failure {
                failure.input_line = Some(number);
                failure.scope = if steps < VM_STEPS { "stream" } else { "row" };
                self.usage.step_failure = Some(failure);
            }
            if let Some(mut failure) = row.memory_failure {
                failure.input_line = Some(number);
                failure.scope = if bytes < VM_BYTES { "stream" } else { "row" };
                self.memory_failure = Some(failure);
            }
            let result = result.map_err(|e| {
                format!(
                    "{label} {number} {} {reducer} {e}",
                    row.location(self.program)
                )
            })?;
            match result {
                Value::Variant(tag, mut items) if tag == "Ok" && items.len() == 1 => {
                    state = items.pop().unwrap();
                    state_bytes = self
                        .stream_state_size(&state)
                        .map_err(|e| format!("{label} {number} {e}"))?;
                }
                Value::Variant(tag, items) if tag == "Err" => {
                    let [Value::Str(message)] = items.as_slice() else {
                        return Err("stream.result".into());
                    };
                    return Ok(io_error(&format!("{label} {number} {message}")));
                }
                _ => return Err("stream.result".into()),
            }
        }
        Ok(eval::success(state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_charge_may_spend_the_last_byte_but_the_next_one_must_fit_in_full() {
        let program = Script::default();
        let mut vm = Vm::new(&program, &[], None);
        let cost = size_of::<Value>();
        vm.bytes_left = cost;
        vm.charge_read(&Value::Int(1)).unwrap();
        assert_eq!(vm.bytes_left, 0);
        assert!(vm.memory_failure.is_none());
        vm.line = 17;
        assert_eq!(
            vm.charge_return(&Value::Int(1)).unwrap_err(),
            "limit.memory"
        );
        let failure = vm.memory_failure.unwrap();
        assert_eq!(failure.scope, "main");
        assert_eq!(failure.line, 17);
        assert_eq!((failure.operation, failure.component), ("return", "int"));
        assert_eq!(
            (failure.requested_bytes, failure.remaining_bytes),
            (cost as u64, 0)
        );
        assert_eq!(failure.input_line, None);
        assert_eq!(failure.standard_call, None);
    }

    #[test]
    fn batched_scalar_charges_report_the_first_unpaid_element() {
        let program = Script::default();
        let mut host = |_: &str| Err("no input".into());
        let mut vm = Vm::new(&program, &[], Some(&mut host));
        vm.profile = Some(Box::new(profile::Collector::new(&program)));
        let cost = size_of::<Value>();
        let list = Value::List((0..32).map(Value::Int).collect());
        vm.bytes_left = 4 * cost - 1;
        assert_eq!(vm.charge_materialized(&list).unwrap_err(), "limit.memory");
        let failure = vm.memory_failure.unwrap();
        assert_eq!(vm.bytes_left, cost - 1);
        assert_eq!(failure.component, "int");
        assert_eq!(failure.operation, "materialize");
        assert_eq!(failure.requested_bytes, cost as u64);
        assert_eq!(failure.remaining_bytes, (cost - 1) as u64);
        let profile = vm.profile.unwrap().finish();
        let line = &profile.main.lines[0];
        assert_eq!(line.charges, 3); // List header and two paid elements.
        assert_eq!(line.bytes, 3 * cost as u64);
        assert_eq!(
            line.operations().collect::<Vec<_>>(),
            [("materialize", line.bytes)]
        );
    }

    #[test]
    fn a_nested_key_keeps_the_outer_operation_and_never_its_text() {
        let program = Script::default();
        let mut vm = Vm::new(&program, &[], None);
        let dict = Value::Dict(vec![("sensitive".into(), Value::Int(42))].into());
        vm.bytes_left = size_of::<Value>() + 3;
        assert_eq!(vm.charge_read(&dict).unwrap_err(), "limit.memory");
        let failure = vm.memory_failure.unwrap();
        assert_eq!((failure.operation, failure.component), ("read", "key"));
        assert_eq!(failure.requested_bytes, (size_of::<String>() + 9) as u64);
        assert_eq!(failure.remaining_bytes, 3);
        assert!(!format!("{failure:?}").contains("sensitive"));
    }

    #[test]
    fn shared_stream_budget_can_run_out_on_state_or_input_before_the_reducer() {
        let src = r#"fn add(total: int, row: str) -> Result[int, IoError]:
    return Ok(total + 1)

fn main() -> Result[Unit, IoError] uses [files.read]:
    let total = runtime.files.fold_lines("in", 0, add) else return
    return Ok(())
"#;
        let program = Script::parse(src).unwrap();
        let size = size_of::<Value>() as u64;
        for (left, op, part, needed) in [
            (0, "carry", "state", size),
            (size, "input", "str", size + 3),
        ] {
            let mut reader = |_: &str| Ok("abc\n".to_owned());
            let mut vm = Vm::new(&program, &[], Some(&mut reader));
            vm.profile = Some(Box::new(profile::Collector::new(&program)));
            vm.streams.work = STREAM_WORK - left;
            vm.streams.rows = 7;
            vm.in_main = true;
            vm.depth = 1;
            vm.line = 5;
            let error = vm
                .fold_file(
                    Input::Lines,
                    Value::Str("in".into()),
                    Value::Int(0),
                    "add",
                    |_, _, _| panic!("should fail before entering the reducer"),
                )
                .unwrap_err();
            assert!(error.ends_with("limit.memory"));
            let failure = vm.memory_failure.unwrap();
            assert_eq!(failure.scope, "stream");
            let profile = vm.profile.unwrap().finish();
            assert_eq!(profile.rows.lines.len(), usize::from(left != 0));
            assert_eq!(
                profile.rows.lines.iter().map(|l| l.bytes).sum::<u64>(),
                left
            );
            assert_eq!(failure.input_line, Some(1));
            assert_eq!(failure.line, 5);
            assert_eq!((failure.operation, failure.component), (op, part));
            assert_eq!(
                (failure.requested_bytes, failure.remaining_bytes),
                (needed, 0)
            );
            assert_eq!(vm.streams.rows, 8);
            assert_eq!(vm.streams.work, STREAM_WORK);
        }
    }
}
