//! Small, bounded Qwain programs. Each family supplies its own reference
//! calculation, independent of both interpreters. No user source is executed.
use std::fmt::Write;

pub const FAMILIES: &[&str] = &[
    "index",
    "append",
    "copy",
    "mixed",
    "matrix",
    "slice",
    "dict",
    "arithmetic",
    "short-circuit",
    "save",
    "why",
    "overflow",
    "sort",
    "get",
    "result",
    "stream",
];

pub const MAX_CASES: u64 = 1_000_003;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    family: usize,
    x: u64,
    width: u64,
    rounds: u64,
    variant: u64,
}

#[derive(Debug)]
pub enum Expected {
    Output(String),
    Rejected(&'static str),
    Error(String),
}

#[derive(Debug)]
pub enum Budget {
    // Exact agreement between engines is required in every family.
    // Different source expressions can legitimately cost different amounts.
    Ordinary,
    Same,
    Index(u64),
}

#[derive(Debug)]
pub struct Pair {
    pub sources: [String; 2],
    pub expected: Expected,
    pub budget: Budget,
    pub why: Option<(String, i64)>,
    pub events: Vec<String>,
    pub input: Option<String>,
}

const MAIN: &str = "fn main() -> Result[Unit, IoError] uses [console.write]:\n";

fn returned(value: &str) -> String {
    format!("    return runtime.out.write({value})\n")
}

fn pair(left: String, right: String, expected: Expected) -> Pair {
    Pair {
        sources: [left, right],
        expected,
        budget: Budget::Ordinary,
        why: None,
        events: Vec::new(),
        input: None,
    }
}

fn output(left: String, right: String, expected: impl ToString) -> Pair {
    pair(left, right, Expected::Output(expected.to_string()))
}

// SplitMix64. Draws for a case do not depend on earlier cases or their outcomes.
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

impl Case {
    pub fn new(seed: u64, index: u64) -> Self {
        assert!(index < MAX_CASES);
        let bits = mix(seed.wrapping_add(index.wrapping_mul(0x9e3779b97f4a7c15)));
        Self {
            family: index as usize % FAMILIES.len(),
            // Permute the input domain without replacement. x is used in
            // executable code in every family, never as a distinguishing comment.
            x: (index * 104729 + mix(seed) % MAX_CASES) % MAX_CASES + 2,
            width: 2 + bits % 12,
            rounds: 2 + (bits >> 16) % 31,
            variant: (bits >> 32) % 256,
        }
    }

    pub fn name(&self) -> &'static str {
        FAMILIES[self.family]
    }

    // Minimise parameters of the grammar rather than deleting arbitrary lines.
    // Regenerate the reference answer at every step. The family stays fixed.
    pub fn shrink(mut self, mut preserves: impl FnMut(&Self) -> bool) -> Self {
        loop {
            let before = self;
            for field in 0..4 {
                let (original, min) = match field {
                    0 => (self.width, 2),
                    1 => (self.rounds, 2),
                    2 => (self.variant, 0),
                    _ => (self.x, 2),
                };
                for next in [min, original / 2, original.saturating_sub(1)] {
                    // A million successive probes would cost more than the audit.
                    if next < min || next >= original || (next + 1 == original && original > 32) {
                        continue;
                    }
                    let mut trial = self;
                    match field {
                        0 => trial.width = next,
                        1 => trial.rounds = next,
                        2 => trial.variant = next,
                        _ => trial.x = next,
                    }
                    if preserves(&trial) {
                        self = trial;
                        break;
                    }
                }
            }
            if self == before {
                return self;
            }
        }
    }

    pub fn render(self) -> Pair {
        let Self {
            x,
            width: w,
            rounds: n,
            variant: v,
            ..
        } = self;
        let i = v % w;
        let items: Vec<_> = (0..w).map(|k| x + k).collect();
        match self.name() {
            "index" => {
                let program = |key| {
                    format!(
                        r#"{MAIN}    let xs = {items:?}
    var total = 0
    for k in 0..{n}:
        let i = k % {}
        let j = i + 1
        total = total + xs[{key}]
{}"#,
                        w - 1,
                        returned("total -> str")
                    )
                };
                let sum: u64 = (0..n).map(|k| x + 1 + k % (w - 1)).sum();
                let mut p = output(
                    program(["i + 1", "1 + i", "(i + 1)", "j + 0"][v as usize % 4]),
                    program("j"),
                    sum,
                );
                p.budget = Budget::Index(n);
                p
            }
            "append" => {
                let part = format!("{x}{}", ["Яя", "🙂", "ab", "Ω"][v as usize % 4]);
                let prefix = "a".repeat(w as usize);
                let body = |s| {
                    format!(
                        r#"{MAIN}    let part = "{part}"
    var text = "{prefix}"
    let saved = text
    for k in 0..{n}:
        text = {s}
{}"#,
                        returned(r#""{saved}:{text}""#)
                    )
                };
                let mut p = output(
                    body("text + part"),
                    body(r#""{text}{part}""#),
                    format!("{prefix}:{prefix}{}", part.repeat(n as usize)),
                );
                p.budget = Budget::Same;
                p
            }
            "copy" => {
                let y = [x + 1, 0, x, x + 1][(v / 4 % 4) as usize];
                let write = match v % 4 {
                    0 => format!("copy[0] = {y}"),
                    1 => format!("copy.push!({y})"),
                    2 => format!("copy[0..1] = [{y}]"),
                    _ => format!("copy = [{y}]"),
                };
                let origin =
                    ["source", "source[0..1]", "(source)", "second"][(v / 16 % 4) as usize];
                let binding = if v & 64 == 0 {
                    format!("var copy = {origin}")
                } else {
                    [
                        "var ..copy = source",
                        "var _, copy = [source, source]",
                        "var copy, _ = (source, 0)",
                        "let ..tail = Some(source) else source\n    var copy = tail",
                    ][(v / 16 % 4) as usize]
                        .to_owned()
                };
                let program = |binding: &str| {
                    format!(
                        r#"type Score = int in 0..={x}
{MAIN}    let source: List[Score] = [1]
    let second = source
    {binding}
    {write}
    let a = source[0]
    let b = copy[{}]
{}"#,
                        u64::from(v % 4 == 1),
                        returned(r#""{a},{b}""#)
                    )
                };
                let expected = if y > x {
                    Expected::Error("type.expected List[Score]".into())
                } else {
                    Expected::Output(format!("1,{y}"))
                };
                pair(
                    program(&binding),
                    program(&format!("var copy: List[Score] = {origin}")),
                    expected,
                )
            }
            "sort" | "get" | "result" => {
                let origin = match self.name() {
                    "sort" => [
                        "xs.sort()",
                        "xs[0..2].sort()",
                        "(xs.sort())",
                        "xs.sort().sort()",
                    ],
                    "get" => [
                        "matrix.get(0) else return Err(\"missing\")",
                        "xs.get(0..2) else return Err(\"missing\")",
                        "matrix.get(0) else xs",
                        "matrix.get(1) else xs",
                    ],
                    _ => [
                        "load() else return",
                        "load() else xs",
                        "maybe() else xs",
                        "maybe() else return Err(\"missing\")",
                    ],
                }[(v / 2 % 4) as usize];
                let top = x + n;
                let update = if v % 2 == 0 { top + 1 } else { top };
                let helper = if self.name() == "result" {
                    format!(
                        r#"fn load() -> Result[Row, IoError]:
    return Ok([{x}, 1])
fn maybe() -> Option[Row]:
    return Some([{x}, 1])
"#
                    )
                } else {
                    String::new()
                };
                let matrix = if self.name() == "get" {
                    "    let matrix: List[Row] = [xs]\n"
                } else {
                    ""
                };
                let run = |annotation| {
                    format!(
                        r#"type Score = int in 0..={top}
type Row = List[Score]
{helper}{MAIN}    let xs: Row = [{x}, 1]
{matrix}    var row{annotation} = {origin}
    row[0] = {update}
    let a = xs[0]
    let b = row[0]
    let c = row[1]
{}"#,
                        returned(r#""{a},{b},{c}""#)
                    )
                };
                let tail = if self.name() == "sort" { x } else { 1 };
                let expected = if update > top {
                    Expected::Error("type.expected List[Score]".into())
                } else {
                    Expected::Output(format!("{x},{update},{tail}"))
                };
                pair(run(""), run(": List[Score]"), expected)
            }
            "stream" => {
                let invalid = v & 1 == 0;
                let mut records: Vec<_> = items.iter().map(u64::to_string).collect();
                if invalid {
                    records[i as usize] = "bad".into();
                }
                let text = records.join(if v & 2 == 0 { "\r\n" } else { "\n" });
                let total = x * w + w * (w - 1) / 2 + x + n;
                let run = |add| {
                    format!(
                        r#"fn add(state: int, line: str) -> Result[int, IoError]:
    let item = line -> int else return Err("bad row")
    return Ok({add})
fn main() -> Result[Unit, IoError] uses [files.read, files.save, console.write]:
    let total = runtime.files.fold_lines("data", {x} + {n}, add) else return
    let saved = runtime.files.save("state", total -> str) else return
{}"#,
                        returned("total -> str")
                    )
                };
                let mut p = pair(
                    run("state + item"),
                    run("item + state"),
                    if invalid {
                        Expected::Error(format!("main.error line {} bad row", i + 1))
                    } else {
                        Expected::Output(total.to_string())
                    },
                );
                p.input = Some(text);
                p.events.push("open data".into());
                if !invalid {
                    p.events
                        .extend(["check state".into(), format!("save state {total}")]);
                }
                p
            }
            "mixed" => {
                let bad = if v & 1 == 0 { "\"bad\"" } else { "false" };
                let write = match v / 2 % 4 {
                    0 => format!("xs[{i}] = {bad}"),
                    1 => format!("xs.push!({bad})"),
                    2 => format!("xs.insert!({i}, {bad})"),
                    _ => format!("if false:\n        xs[{i}] = {bad}"),
                };
                let a = format!(
                    "{MAIN}    var xs = {items:?}\n    {write}\n{}",
                    returned("xs.to_json()")
                );
                let b = if v & 8 == 0 {
                    format!("var xs = [{x}, {bad}]")
                } else {
                    format!("var xs = []\n    xs.push!({x})\n    xs.push!({bad})")
                };
                pair(
                    a,
                    format!("{MAIN}    {b}\n{}", returned("xs.to_json()")),
                    Expected::Rejected("type.expected int"),
                )
            }
            "matrix" => {
                let row = v % 2;
                let pre = format!(
                    "{MAIN}    let xs = {items:?}\n    var rows = [xs, xs]\n    let saved = rows\n"
                );
                let end = format!(
                    r#"    let a = saved[{row}][{i}]
    let b = rows[{row}][{i}]
    let c = rows[{}][{i}]
{}"#,
                    1 - row,
                    returned(r#""{a},{b},{c}""#)
                );
                output(
                    format!("{pre}    rows[{row}][{i}] = {n}\n{end}"),
                    format!(
                        r#"{pre}    edit rows[{row}] as r:
        r[{i}] = {n}
    else:
        return Err("missing")
{end}"#
                    ),
                    format!("{},{n},{}", x + i, x + i),
                )
            }
            "slice" => {
                let stop = i + 1 + (n % (w - i));
                let k = (v / 8) % (stop - i);
                let run = |source| {
                    format!(
                        r#"{MAIN}    let xs = {items:?}
    var part = {source}
    part[{k}] = {n}
    let original = xs[{}]
    let changed = part[{k}]
{}"#,
                        i + k,
                        returned(r#""{original},{changed}""#)
                    )
                };
                output(
                    run(format!("xs[{i}..{stop}]")),
                    run(format!("xs[{i}..={}]", stop - 1)),
                    format!("{},{n}", x + i + k),
                )
            }
            "dict" if v & 128 != 0 => {
                let update = x + v % 2;
                let binding = [
                    "var copy = source",
                    "var copy, _ = (source, 0)",
                    "var _, copy = [source, source]",
                    "var copy = Some(source) else source",
                ][(v / 2 % 4) as usize];
                let run = |binding: &str| {
                    format!(
                        r#"type Score = int in 0..={x}
{MAIN}    var source: Dict[str, Score] = {{}}
    source["k"] = 1
    {binding}
    copy["k"] = {update}
    let a = source["k"]
    let b = copy["k"]
{}"#,
                        returned(r#""{a},{b}""#)
                    )
                };
                let expected = if update > x {
                    Expected::Error("type.expected Dict[str, Score]".into())
                } else {
                    Expected::Output(format!("1,{x}"))
                };
                pair(
                    run(binding),
                    run("var copy: Dict[str, Score] = source"),
                    expected,
                )
            }
            "dict" => {
                let key = format!("k{i}");
                let run = |ty| {
                    format!(
                        r#"{MAIN}    var groups{ty} = {{}}
    groups["{key}"] = {items:?}
    let old = groups
    edit groups["{key}"] as row:
        row[{i}] = {n}
    else:
        return Err("missing")
    let a = old["{key}"][{i}]
    let b = groups["{key}"][{i}]
{}"#,
                        returned(r#""{a},{b}""#)
                    )
                };
                output(
                    run(""),
                    run(": Dict[str, List[int]]"),
                    format!("{},{n}", x + i),
                )
            }
            "arithmetic" => {
                let mut value = x as i64;
                let mut expr = x.to_string();
                let mut locals = format!("    let s0 = {x}\n");
                let depth = 1 + w % 6;
                for k in 0..depth {
                    let term = (2 + mix(n * 257 + v + k) % 15) as i64;
                    let op = match mix(v * 31 + k) % 3 {
                        0 => {
                            value += term;
                            "+"
                        }
                        1 => {
                            value -= term;
                            "-"
                        }
                        _ => {
                            value *= term;
                            "*"
                        }
                    };
                    expr = format!("({expr} {op} {term})");
                    writeln!(&mut locals, "    let s{} = s{k} {op} {term}", k + 1).unwrap();
                }
                output(
                    format!("{MAIN}{}", returned(&format!("{expr} -> str"))),
                    format!("{MAIN}{locals}{}", returned(&format!("s{depth} -> str"))),
                    value,
                )
            }
            "short-circuit" => {
                let divisor = if v % 3 == 0 { 0 } else { w };
                let run = |expr| {
                    format!(
                        "{MAIN}    let d = {divisor}\n    let yes = {expr}\n{}",
                        returned(r#""{yes}""#)
                    )
                };
                output(
                    run(format!("d != 0 and {x} // d > {n}")),
                    run(format!("if d == 0: false else: {x} // d > {n}")),
                    divisor != 0 && x / divisor > n,
                )
            }
            "save" => {
                let text = format!("p{x}");
                let stop = v % 2 == 0;
                let finish = if stop {
                    "Err(\"cancelled\")"
                } else {
                    "runtime.out.write(\"done\")"
                };
                let run = |expr| {
                    format!(
                        r#"fn main() -> Result[Unit, IoError] uses [files.save, console.write]:
    let label = "{text}"
    let staged = runtime.files.save("state", {expr}) else return
    return {finish}
"#
                    )
                };
                let mut p = pair(
                    run(r#"label + "!""#),
                    run(r#""{label}!""#),
                    if stop {
                        Expected::Error("main.error cancelled".into())
                    } else {
                        Expected::Output("done".into())
                    },
                );
                p.events.push("check state".to_string());
                if !stop {
                    p.events.push(format!("save state {text}!"));
                }
                p
            }
            "why" => {
                let threshold = if v % 2 == 0 { x + w } else { x - 1 };
                let run = |condition| {
                    format!(
                        r#"fn price(x: int) -> int:
    let amount = x + {n}
    if {condition}:
        return amount + {w}
    return amount
{MAIN}{}"#,
                        returned(&format!("price({x}) -> str"))
                    )
                };
                let answer = (x + n + if x > threshold { w } else { 0 }) as i64;
                let mut p = output(
                    run(format!("x > {threshold}")),
                    run(format!("{threshold} < x")),
                    answer,
                );
                p.why = Some((format!("price({x})"), answer));
                p
            }
            "overflow" => {
                let base = i64::MAX as u64 - x;
                let add = if v % 2 == 0 { x + n } else { x - i.min(x) };
                let run = |a, b| {
                    format!(
                        "{MAIN}    let answer = {a} + {b}\n{}",
                        returned("answer -> str")
                    )
                };
                let expected = if add > x {
                    Expected::Error("runtime.overflow".into())
                } else {
                    Expected::Output((base + add).to_string())
                };
                pair(run(base, add), run(add, base), expected)
            }
            _ => unreachable!(),
        }
    }
}
