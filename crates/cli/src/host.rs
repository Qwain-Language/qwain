//! Private request/reply pipes to a trusted parent. A network peer must never
//! supply the response stream. File and console effects stay unavailable.
use qwain_core::script::{Bytes, FileHost, HostError, Script, Usage, FRAME_BYTES};
use std::io::{self, BufRead, IsTerminal, Read, Write};

#[derive(Default)]
struct Bridge {
    read: bool,
    write: bool,
    verify: bool,
    closed: bool,
    budget: bool,
    refusal_line: bool,
}

impl Bridge {
    fn request(&mut self, op: u8, data: &[u8], signature: &[u8]) -> Result<Vec<u8>, HostError> {
        if self.closed {
            return Err(HostError::Closed);
        }
        // Never reuse a possibly misaligned stream, even if main catches Err.
        self.closed = true;
        let mut writer = io::stdout().lock();
        let mut reader = io::stdin().lock();
        let mut header = *b"QH1_\0\0\0\0";
        header[3] = op;
        header[4..].copy_from_slice(&(data.len() as u32).to_be_bytes());
        writer
            .write_all(&header)
            .and_then(|_| writer.write_all(data))
            .and_then(|_| writer.write_all(signature))
            .and_then(|_| writer.flush())
            .map_err(|_| HostError::Closed)?;
        reader
            .read_exact(&mut header)
            .map_err(|_| HostError::Closed)?;
        if &header[..3] != b"QA1" {
            return Err(HostError::Protocol);
        }
        let n = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
        match (header[3], n) {
            (0, _) => {}
            (1, 0) => return Err(HostError::Denied),
            (2, 0) => return Err(HostError::Closed),
            (3, 0) => return Err(HostError::Timeout),
            (4, 0) => return Err(HostError::Length),
            (5, 0) => return Err(HostError::Provider),
            _ => return Err(HostError::Protocol),
        }
        if n > FRAME_BYTES {
            return Err(HostError::Length);
        }
        if (op == b'W' && n != 0) || (op == b'V' && n != 1) {
            return Err(HostError::Protocol);
        }
        let mut response = vec![0; n];
        reader
            .read_exact(&mut response)
            .map_err(|_| HostError::Closed)?;
        if op == b'V' && response[0] > 1 {
            return Err(HostError::Protocol);
        }
        self.closed = false;
        Ok(response)
    }
}

impl FileHost for Bridge {
    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        Err("effect.read_denied".into())
    }

    fn receive(&mut self) -> Result<Bytes, HostError> {
        if !self.read {
            return Err(HostError::Denied);
        }
        Bytes::new(self.request(b'R', &[], &[])?).map_err(|_| HostError::Length)
    }

    fn send(&mut self, data: &[u8]) -> Result<(), HostError> {
        if !self.write {
            return Err(HostError::Denied);
        }
        self.request(b'W', data, &[]).map(|_| ())
    }

    fn verify_ml_dsa_65(&mut self, msg: &[u8], sig: &[u8]) -> Result<bool, HostError> {
        if !self.verify {
            return Err(HostError::Denied);
        }
        Ok(self.request(b'V', msg, sig)?[0] == 1)
    }

    fn report_refusal(&mut self, line: usize) {
        if self.refusal_line {
            eprintln!(r#"{{"schema":"qwain.host.refusal.v1","line":{line}}}"#);
        }
    }

    fn report_run(&mut self, usage: Usage, failure: Option<qwain_core::script::MemoryFailure>) {
        if self.budget {
            eprintln!("{}", super::budget::json(usage, failure, None));
        }
    }
}

pub(super) fn run(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    let [file, rest @ ..] = args else {
        return Err("host.options".into());
    };
    let (entry, rest) = super::manifest::select(rest)?;
    let mut typed = false;
    let mut bridge = Bridge::default();
    for flag in rest {
        let slot = match flag.as_str() {
            "--channel-read" => &mut bridge.read,
            "--channel-write" => &mut bridge.write,
            "--verify-ml-dsa-65" => &mut bridge.verify,
            "--typed" => &mut typed,
            "--budget" => &mut bridge.budget,
            "--refusal-line" => &mut bridge.refusal_line,
            _ => return Err("host.options".into()),
        };
        if *slot {
            return Err("host.options".into());
        }
        *slot = true;
    }
    // The parent chooses a role before the first frame. A standalone file
    // must never start resolving modules from a neighbouring project.
    let script = match (super::manifest::root(file), entry) {
        (Some(root), Some(name)) => {
            let files = super::manifest::Project::open(root)?.sources(Some(name))?;
            let snapshot: Vec<_> = files
                .iter()
                .map(|(p, s)| (p.as_str(), s.as_str()))
                .collect();
            Script::parse_project(snapshot[0].0, &snapshot)?
        }
        (Some(_), None) => return Err("manifest.entry_required".into()),
        (None, Some(_)) => return Err("host.project_required".into()),
        (None, None) => Script::parse(&super::read_source(file)?)?,
    };
    for effect in script.main_effects()? {
        let granted = match effect.as_str() {
            "channel.read" => bridge.read,
            "channel.write" => bridge.write,
            "crypto.verify" => bridge.verify,
            _ => false,
        };
        if !granted {
            return Err(format!("host.denied {effect}").into());
        }
    }
    if io::stdin().is_terminal() || io::stdout().is_terminal() {
        return Err("host.private_pipes_required".into());
    }
    let result = if typed {
        script.run_typed_with_host(&[], bridge)
    } else {
        script.run_with_host(&[], bridge)
    };
    match result {
        Ok(s) if s.is_empty() => Ok(true),
        // main can construct its own error text using the incoming message.
        // Never forward it to a process log.
        Err(e) if e.starts_with("main.error ") => Ok(false),
        Err(e) if e.ends_with("limit.channel") => Err("limit.channel".into()),
        Err(e) if e.ends_with("limit.verification") => Err("limit.verification".into()),
        _ => Err("host.execution_failed".into()),
    }
}
