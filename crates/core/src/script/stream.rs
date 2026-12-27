//! Hosts grant individual files. A line reducer runs without its caller's
//! capabilities and can carry only its checked result into the next row.
use super::*;
use std::io::{BufRead, Cursor, Read};

pub(super) fn io_error(reason: &str) -> Value {
    Value::Variant("Err".into(), vec![Value::Str(reason.into())])
}

pub trait FileHost {
    fn report_usage(&mut self, _usage: Usage) {}
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>>;
    fn create(&mut self, _name: &str, _text: &str) -> Result<()> {
        Err("effect.create_denied".into())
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
#[derive(Clone, Copy, Default, Debug)]
pub struct Usage {
    pub main_bytes: u64,
    pub row_bytes: u64,
    pub rows: usize,
    pub steps: u64,
    pub shared_read_bytes: u64,
    pub shared_return_bytes: u64,
    pub list_bindings: u64,
    pub detach_bytes: u64,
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

    fn record_line(&mut self, bytes: usize) -> Result<()> {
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
    pub(super) fn reducer(&self, name: &str) -> Result<&Function> {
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
            || self.resolve_alias(&line.ty) != "str"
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
    // Validate the seed before opening a file and every result before reading
    // another line. Charge that full size once, when a reducer receives it.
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
        self.usage.steps = (VM_STEPS - self.steps) as u64 + self.streams.steps;
        if let Some(host) = &mut self.host {
            host.report_usage(self.usage);
        }
    }

    pub(super) fn fold_lines(
        &mut self,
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
        let ty = &self.program.reducer(reducer)?.params[0].ty;
        self.program.ensure(ty, &state)?;
        let mut state_bytes = self.stream_state_size(&state)?;
        self.streams.opens += 1;
        if self.streams.opens > 128 {
            return Err("limit.stream_opens".into());
        }
        let mut reader = match self.host.as_mut().ok_or("effect.files.read")?.open(&path) {
            Ok(input) => input,
            Err(e) => return Ok(io_error(&e)),
        };
        let mut number = 0;
        loop {
            let mut line = Vec::new();
            let read = reader
                .by_ref()
                .take(self.streams.read_limit())
                .read_until(b'\n', &mut line);
            // A recoverable I/O error may still have consumed part of a row.
            self.streams.record_line(line.len())?;
            match read {
                Ok(0) => break,
                Ok(_) => number += 1,
                Err(e) => return Ok(io_error(&format!("line {} {e}", number + 1))),
            }
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            }
            if line.len() > LINE_BYTES {
                return Err(format!("line {number} limit.stream_line"));
            }
            let Ok(line) = String::from_utf8(line) else {
                return Ok(io_error(&format!("line {number} io.invalid_utf8")));
            };
            let line = Value::Str(line);
            let mut row = Vm::new(self.program, &[], None);
            row.steps = (row.steps as u64).min(STREAM_STEPS - self.streams.steps) as usize;
            row.bytes_left = (row.bytes_left as u64).min(STREAM_WORK - self.streams.work) as usize;
            let (steps, bytes) = (row.steps, row.bytes_left);
            let result = (|| {
                row.bytes_left = bytes.checked_sub(state_bytes).ok_or("limit.memory")?;
                row.charge(&line)?;
                advance(&mut row, state, line)
            })();
            self.streams.steps += (steps - row.steps) as u64;
            self.streams.work += (bytes - row.bytes_left) as u64;
            self.usage.shared_read_bytes += row.usage.shared_read_bytes;
            self.usage.shared_return_bytes += row.usage.shared_return_bytes;
            self.usage.list_bindings += row.usage.list_bindings;
            self.usage.detach_bytes += row.usage.detach_bytes;
            let result = result.map_err(|e| {
                format!("line {number} {} {reducer} {e}", row.location(self.program))
            })?;
            match result {
                Value::Variant(tag, mut items) if tag == "Ok" && items.len() == 1 => {
                    state = items.pop().unwrap();
                    state_bytes = self
                        .stream_state_size(&state)
                        .map_err(|e| format!("line {number} {e}"))?;
                }
                Value::Variant(tag, items) if tag == "Err" => {
                    let [Value::Str(message)] = items.as_slice() else {
                        return Err("stream.result".into());
                    };
                    return Ok(io_error(&format!("line {number} {message}")));
                }
                _ => return Err("stream.result".into()),
            }
        }
        Ok(eval::success(state))
    }
}
