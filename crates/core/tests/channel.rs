use qwain_core::script::{
    Bytes, Engine, FileHost, HostError, MemoryProfile, Script, Usage, FRAME_BYTES, SIGNATURE_BYTES,
};
use std::io::BufRead;

const SAMPLE: &str = include_str!("../../../examples/signed.qw");

#[derive(Default)]
struct Delivery {
    events: Vec<&'static str>,
    timeout: bool,
    refusals: Vec<usize>,
    usage: Option<Usage>,
}

impl FileHost for &mut Delivery {
    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        panic!("no file access")
    }

    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        self.events.push("start");
        None
    }

    fn receive(&mut self) -> Result<Bytes, HostError> {
        self.events.push("receive");
        Ok(Bytes::new(vec![0, 255]).unwrap())
    }

    fn send(&mut self, data: &[u8]) -> Result<(), HostError> {
        assert_eq!(data, [0, 255]);
        self.events.push("send");
        // The peer may have received the frame before the timeout.
        if self.timeout {
            Err(HostError::Timeout)
        } else {
            Ok(())
        }
    }

    fn report_usage(&mut self, usage: Usage) {
        self.events.push("finish");
        assert!(self.usage.replace(usage).is_none());
    }

    fn report_refusal(&mut self, line: usize) {
        self.events.push("refusal");
        self.refusals.push(line);
    }
}

const SEND: &str = r#"fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:
    let data = runtime.channel.receive() else return
    let receipt = runtime.channel.send(data) else return
    return Ok(())"#;

#[test]
fn a_send_is_never_replayed_after_a_timeout_an_err_or_a_trap() {
    for (tail, timeout, failure, line) in [
        ("return Ok(())", false, None, None),
        (
            "return Ok(())",
            true,
            Some("main.error channel.timeout"),
            Some(3),
        ),
        (
            r#"return Err("late")"#,
            false,
            Some("main.error late"),
            Some(4),
        ),
        (
            "let n = 1 // 0\n    return Ok(())",
            false,
            Some("4 runtime."),
            None,
        ),
    ] {
        let script = Script::parse(&SEND.replace("return Ok(())", tail)).unwrap();
        let mut previous = None;
        for engine in [Engine::Source, Engine::Typed] {
            let mut host = Delivery {
                timeout,
                ..Delivery::default()
            };
            let result = script.run_main(engine, &[], &mut host);
            match failure {
                None => assert_eq!(result, Ok(String::new())),
                Some(reason) => assert!(
                    result.as_ref().unwrap_err().starts_with(reason),
                    "{result:?}"
                ),
            }
            let mut expected = vec!["start", "receive", "send", "finish"];
            if line.is_some() {
                expected.push("refusal");
            }
            assert_eq!(host.events, expected);
            assert_eq!(host.refusals, line.into_iter().collect::<Vec<_>>());
            let usage = host.usage.unwrap();
            assert_eq!((usage.channel_reads, usage.channel_writes), (1, 1));
            let current = (result, usage);
            if let Some(first) = &previous {
                assert_eq!(first, &current);
            }
            previous = Some(current);
        }
    }
}

#[test]
fn an_unsupported_callee_stops_before_even_opening_the_host() {
    let src = SEND.replace("return Ok(())", "let x = helper()\n    return Ok(())");
    let script = Script::parse(&format!(
        "{src}\nfn helper() -> int:\n    if false:\n        let invalid = {{}}.get('key') else {{}}\n    return 1"
    ))
    .unwrap();
    let mut host = Delivery::default();
    let err = script.run_main(Engine::Typed, &[], &mut host).unwrap_err();
    assert!(err.contains("typed.dict_annotation"), "{err}");
    assert!(host.events.is_empty());
    assert_eq!(script.run_main(Engine::Source, &[], &mut host).unwrap(), "");
    assert_eq!(host.events, ["start", "receive", "send", "finish"]);
}

#[derive(Default)]
struct Host {
    frames: Vec<Vec<u8>>,
    outgoing: Vec<Vec<u8>>,
    checks: usize,
    usage: Usage,
    verdict: Option<bool>,
}

impl FileHost for &mut Host {
    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        panic!("no file access")
    }
    fn receive(&mut self) -> Result<Bytes, HostError> {
        let v = self.frames.pop().ok_or(HostError::Closed)?;
        Bytes::new(v).map_err(|_| HostError::Length)
    }
    fn send(&mut self, data: &[u8]) -> Result<(), HostError> {
        self.outgoing.push(data.to_vec());
        Ok(())
    }
    fn verify_ml_dsa_65(&mut self, msg: &[u8], sig: &[u8]) -> Result<bool, HostError> {
        assert_eq!(msg, [0, 255, 13, 10]);
        assert_eq!(sig, [17; SIGNATURE_BYTES]);
        self.checks += 1;
        self.verdict.ok_or(HostError::Provider)
    }
    fn report_usage(&mut self, usage: Usage) {
        self.usage = usage;
    }
}

fn run(src: &str, typed: bool, host: &mut Host) -> Result<String, String> {
    let program = Script::parse(src).unwrap();
    if typed {
        program.run_typed_with_host(&[], host)
    } else {
        program.run_with_host(&[], host)
    }
}

#[test]
fn verify_exact_slices_and_distinguish_rejection_from_failure() {
    for (length, verdict, expected) in [
        (3308, Some(true), "crypto.signature_length"),
        (3310, Some(true), "crypto.signature_length"),
        (3309, Some(false), "Invalid signature"),
        (3309, None, "crypto.provider"),
        (3309, Some(true), ""),
    ] {
        let mut usage = None;
        for typed in [false, true] {
            let mut host = Host {
                frames: vec![vec![17; length], vec![8, 0, 255, 13, 10, 9]],
                verdict,
                ..Host::default()
            };
            let src = SAMPLE
                .replace("let valid =", "let message2 = message[1..5]\n\tlet valid =")
                .replace("65(message,", "65(message2,")
                .replace("send(message)", "send(message2)");
            let result = run(&src, typed, &mut host);
            if expected.is_empty() {
                assert_eq!(result.unwrap(), "");
                assert_eq!(host.outgoing, [vec![0, 255, 13, 10]]);
            } else {
                assert_eq!(result.unwrap_err(), format!("main.error {expected}"));
                assert!(host.outgoing.is_empty());
            }
            assert_eq!(host.checks, usize::from(length == SIGNATURE_BYTES));
            assert_eq!(host.usage.verification_calls, host.checks as u64);
            assert_eq!(
                host.usage.verification_bytes,
                host.usage.verification_calls * 3313
            );
            assert_eq!(host.usage.channel_reads, 2);
            if let Some(first) = usage {
                assert_eq!(host.usage, first);
            }
            usage = Some(host.usage);
        }
    }
}

#[test]
fn limits_precede_the_first_unpaid_host_call() {
    let program = "fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:\n\
        \tlet data = runtime.channel.receive() else return\n\
        \tfor i in 0..16:\n\
        \t\tlet sent = runtime.channel.send(data) else return\n\
        \treturn Ok(())";
    for typed in [false, true] {
        let mut host = Host {
            frames: vec![vec![255; FRAME_BYTES]],
            ..Host::default()
        };
        let err = run(program, typed, &mut host).unwrap_err();
        assert!(err.ends_with("limit.channel"), "{err}");
        assert_eq!(host.outgoing.len(), 15);
        assert_eq!(host.usage.channel_bytes, 16 * 65536);
        let mut host = Host {
            frames: vec![vec![17; SIGNATURE_BYTES], vec![0, 255, 13, 10]],
            verdict: Some(true),
            ..Host::default()
        };
        let src=format!("{}\tfor i in 0..17:\n\t\tlet ok = runtime.crypto.verify_ml_dsa_65(message, signature) else return\n\treturn Ok(())", SAMPLE.split("\tlet valid =").next().unwrap());
        let err = run(&src, typed, &mut host).unwrap_err();
        assert!(err.ends_with("limit.verification"), "{err}");
        assert_eq!(host.checks, 16);
        assert_eq!(host.usage.verification_calls, 16);
    }
}

#[test]
fn no_implicit_grant_or_example_io() {
    for effect in ["crypto.verify", "channel.read", "channel.write"] {
        let denied = SAMPLE.replacen(effect, "console.write", 1);
        assert!(Script::parse(&denied)
            .unwrap_err()
            .contains(&format!("effect.denied {effect}")));
    }
    let script = Script::parse(SAMPLE).unwrap();
    assert_eq!(script.audit().unwrap().status(), "no_rules");
    assert!(script.test().unwrap().is_empty());
    assert!(script.test_typed_all().unwrap().is_empty());
    assert!(Script::parse(&SAMPLE.replace("fn main()", "fn other()")).is_err());
    assert!(Script::parse(&SAMPLE.replace("channel.read", "net.listen"))
        .unwrap_err()
        .contains("effect.unknown"));
    assert!(Script::parse(&SAMPLE.replace("65(message,", "65(123,"))
        .unwrap_err()
        .contains("type.expected Bytes"));
}

#[test]
fn a_batch_can_stop_before_reading_an_item_it_cannot_acknowledge() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:
    let first = runtime.channel.receive() else return
    let second = runtime.channel.receive() else return
    let ready = runtime.channel.send(second) else return
    while runtime.channel.remaining() >= 2:
        let item = runtime.channel.receive() else return
        let sent = runtime.channel.send(item) else return
    if runtime.channel.remaining() != 1:
        return Err("unbalanced")
    return Ok(())"#;
    let mut previous = None;
    for typed in [false, true] {
        let mut host = Host {
            frames: (0..9).rev().map(|n| vec![n]).collect(),
            ..Host::default()
        };
        assert_eq!(run(source, typed, &mut host).unwrap(), "");
        assert_eq!(host.frames, [vec![8]]);
        assert_eq!(host.outgoing, (1..8).map(|n| vec![n]).collect::<Vec<_>>());
        assert_eq!(
            (host.usage.channel_reads, host.usage.channel_writes),
            (8, 7)
        );
        assert_eq!(host.usage.channel_bytes, 15);
        if let Some(usage) = previous {
            assert_eq!(host.usage, usage);
        }
        previous = Some(host.usage);
    }
}

#[test]
fn even_failed_calls_count_but_a_local_query_is_not_a_grant() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [channel.read]:
    if runtime.channel.remaining() != 16:
        return Err("start")
    for i in 0..16:
        let data = runtime.channel.receive() else "".bytes()
        if runtime.channel.remaining() != 15 - i:
            return Err("wrong count")
    return Ok(())"#;
    for typed in [false, true] {
        let mut host = Host::default();
        assert_eq!(run(source, typed, &mut host).unwrap(), "");
        assert_eq!(host.usage.channel_reads, 16);
        assert_eq!(host.usage.channel_bytes, 0);
        let unguarded = source.replace("0..16", "0..17");
        assert!(run(&unguarded, typed, &mut host)
            .unwrap_err()
            .ends_with("limit.channel"));
        assert_eq!(host.usage.channel_reads, 16);
    }
    for (bad, expected) in [
        (
            source.replace(" uses [channel.read]", ""),
            "effect.denied channel.read",
        ),
        (source.replace("remaining()", "remaining(1)"), "call.arity"),
        (
            "fn f() -> int:\n    return runtime.channel.remaining()".into(),
            "effect.runtime_scope",
        ),
    ] {
        let err = Script::parse(&bad).unwrap_err();
        assert!(err.contains(expected), "{err}");
    }
}
