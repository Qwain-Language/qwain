//! Host-selected operations for main. Neither engine opens a connection,
//! parses a key or accepts a verdict from the message itself.
use super::*;

pub const FRAME_BYTES: usize = eval::MAX_ITEMS;
pub const SIGNATURE_BYTES: usize = 3309;
const FRAME_CALLS: u64 = 16;
const VERIFY_CALLS: u64 = 16;

/// Fixed diagnostics prevent a transport or verifier from echoing a payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    Denied,
    Closed,
    Timeout,
    Length,
    Protocol,
    Provider,
}

fn reply<T>(result: std::result::Result<T, HostError>, value: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(v) => eval::success(value(v)),
        Err(error) => stream::io_error(match error {
            HostError::Denied => "effect.host_denied",
            HostError::Closed => "channel.closed",
            HostError::Timeout => "channel.timeout",
            HostError::Length => "channel.length",
            HostError::Protocol => "host.protocol",
            HostError::Provider => "crypto.provider",
        }),
    }
}

impl Script {
    /// Declared effects only. A host must still opt in to each capability.
    pub fn main_effects(&self) -> Result<&[String]> {
        Ok(&self.functions.get("main").ok_or("name.no_main")?.effects)
    }
}

impl Vm<'_> {
    pub(super) fn frames_left(&self) -> u64 {
        FRAME_CALLS.saturating_sub(self.usage.channel_reads + self.usage.channel_writes)
    }

    fn reserve_frame(&mut self, length: usize) -> Result<()> {
        // Both directions share a per-run bound of 16 frames (at most 1 MiB).
        if self.frames_left() == 0 {
            return Err("limit.channel".into());
        }
        self.spend_steps(64 + length, "channel")
    }

    pub(super) fn receive_frame(&mut self) -> Result<Value> {
        self.reserve_frame(0)?;
        self.usage.channel_reads += 1;
        let result = self.host.as_mut().ok_or("effect.runtime_scope")?.receive();
        if let Ok(bytes) = &result {
            let count = bytes.as_slice().len();
            self.usage.channel_bytes += count as u64;
            self.spend_steps(count, "channel")?;
        }
        Ok(reply(result, Value::Bytes))
    }

    pub(super) fn send_frame(&mut self, data: &[u8]) -> Result<Value> {
        self.reserve_frame(data.len())?;
        self.usage.channel_writes += 1;
        self.usage.channel_bytes += data.len() as u64;
        let result = self.host.as_mut().ok_or("effect.runtime_scope")?.send(data);
        Ok(reply(result, |_| Value::Unit))
    }

    pub(super) fn verify_frame(&mut self, data: &[u8], signature: &[u8]) -> Result<Value> {
        if signature.len() != SIGNATURE_BYTES {
            return Ok(stream::io_error("crypto.signature_length"));
        }
        if self.usage.verification_calls >= VERIFY_CALLS {
            return Err("limit.verification".into());
        }
        let count = data.len() + signature.len();
        self.spend_steps(4096 + count, "verification")?;
        self.usage.verification_calls += 1;
        self.usage.verification_bytes += count as u64;
        let result = self
            .host
            .as_mut()
            .ok_or("effect.runtime_scope")?
            .verify_ml_dsa_65(data, signature);
        Ok(reply(result, Value::Bool))
    }
}
