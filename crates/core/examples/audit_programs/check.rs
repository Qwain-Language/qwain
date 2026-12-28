use super::cases::{Budget, Expected, Pair};
use qwain_core::script::{FileHost, MemoryProfile, Script, Usage, Value, WhyAction};
use std::io::BufRead;

#[derive(Default, Debug, PartialEq, Eq)]
struct Meter {
    events: Vec<String>,
    input: Option<String>,
    usage: Usage,
    lines: MemoryProfile,
}

impl FileHost for &mut Meter {
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>, String> {
        self.events.push(format!("open {path}"));
        if path == "data" {
            if let Some(data) = self.input.take() {
                return Ok(Box::new(std::io::Cursor::new(data.into_bytes())));
            }
        }
        Err("effect.read_denied".into())
    }
    fn check_save(&mut self, path: &str) -> Result<(), String> {
        self.events.push(format!("check {path}"));
        Ok(())
    }
    fn save(&mut self, path: &str, text: &str) -> Result<(), String> {
        self.events.push(format!("save {path} {text}"));
        Ok(())
    }
    fn report_usage(&mut self, usage: Usage) {
        self.usage = usage;
    }
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        Some(&mut self.lines)
    }
}

#[derive(Debug)]
pub struct Failure {
    pub side: usize,
    pub kind: &'static str,
    pub details: String,
}

impl Failure {
    pub fn signature(&self) -> (usize, &'static str) {
        (self.side, self.kind)
    }
}

fn diagnostic(message: &str, code: &str, source: &str) -> bool {
    if code.starts_with("main.error ") {
        return message == code;
    }
    message.split_once(' ').is_some_and(|(line, reason)| {
        reason == code
            && line
                .parse::<usize>()
                .is_ok_and(|n| (1..=source.lines().count()).contains(&n))
    })
}

fn check_side(pair: &Pair, side: usize) -> Result<Meter, Failure> {
    let source = &pair.sources[side];
    let fail = |kind, details| Failure {
        side,
        kind,
        details,
    };
    let program = match (Script::parse(source), &pair.expected) {
        (Err(e), Expected::Rejected(code)) if diagnostic(&e, code, source) => {
            return Ok(Meter::default())
        }
        (Err(e), _) => return Err(fail("check.diagnostic", e)),
        (Ok(_), Expected::Rejected(code)) => return Err(fail("check.accepted", code.to_string())),
        (Ok(program), _) => program,
    };
    let meter = || Meter {
        input: pair.input.clone(),
        ..Meter::default()
    };
    let mut plain = meter();
    let mut typed = meter();
    let left = program.run_with_host(&[], &mut plain);
    let right = program.run_typed_with_host(&[], &mut typed);
    if left != right {
        return Err(fail(
            "engines.result",
            format!("source {left:?}, typed {right:?}"),
        ));
    }
    match (&left, &pair.expected) {
        (Ok(actual), Expected::Output(expected)) if expected == actual => {}
        (Err(message), Expected::Error(code)) if diagnostic(message, code, source) => {}
        _ => {
            return Err(fail(
                "reference.result",
                format!("expected {:?}, got {left:?}", pair.expected),
            ))
        }
    }
    if plain.events != pair.events || typed.events != pair.events {
        return Err(fail(
            "host.events",
            format!(
                "expected {:?}, source {:?}, typed {:?}",
                pair.events, plain.events, typed.events
            ),
        ));
    }
    if plain.usage != typed.usage || plain.usage.steps == 0 {
        return Err(fail(
            "engines.usage",
            format!("source {:?}, typed {:?}", plain.usage, typed.usage),
        ));
    }
    if plain.lines != typed.lines {
        return Err(fail(
            "engines.profile",
            format!("source {:?}, typed {:?}", plain.lines, typed.lines),
        ));
    }
    if let Some((query, answer)) = &pair.why {
        let why = program
            .why_view(query)
            .map_err(|e| fail("why.explain", e))?;
        let views = why.views(None).map_err(|e| fail("why.graph", e))?;
        if why.actual != Value::Int(*answer)
            || why.truncated
            || views.roots.is_empty()
            || !views
                .selected
                .iter()
                .any(|id| matches!(&why.steps[id-1].action,WhyAction::Input(n) if n=="x"))
            || !views
                .selected
                .iter()
                .any(|id| matches!(&why.steps[id-1].action,WhyAction::Bind(n) if n=="amount"))
            || !why.steps.iter().any(|s| s.action == WhyAction::Branch)
        {
            return Err(fail(
                "why.result",
                format!("answer {:?}, selected {:?}", why.actual, views.selected),
            ));
        }
    }
    Ok(plain)
}

pub fn check(pair: &Pair) -> Result<(), Failure> {
    let left = check_side(pair, 0)?;
    let right = check_side(pair, 1)?;
    let a = left.usage;
    let b = right.usage;
    let mismatch = match pair.budget {
        Budget::Same => left != right,
        // i + 1 adds two scalar evaluations to the read of j. Copying
        // an entire list here would grow with its length as well.
        Budget::Index(n) => {
            a.main_bytes.abs_diff(b.main_bytes) > 2 * n * std::mem::size_of::<Value>() as u64
                || a.detach_bytes != b.detach_bytes
                || a.steps.abs_diff(b.steps) > 2 * n
        }
        Budget::Ordinary => false,
    };
    if mismatch {
        return Err(Failure {
            side: 1,
            kind: "pair.budget",
            details: format!("left {a:?}, right {b:?}"),
        });
    }
    Ok(())
}
