//! Measure the public Script::audit entry point on already parsed programs.
//! Each line is a batch mean. Include the worker, candidate search and both VMs.
use qwain_core::script::Script;
use std::time::Instant;

const PAIR: &str = include_str!("../../../examples/shop/pair.qw");
const SCALARS: &str = "fn qualify(a: int in 0..=15, b: int in 0..=15) -> bool:
\texamples where symmetric(a, b):
\t\t(7, 3) => true
\t\t(0, 7) => false
\treturn (a >= 7 and b >= 3) or (b >= 7 and a >= 3)
";

struct Case {
    name: &'static str,
    script: Script,
    probes: usize,
    exhaustive: bool,
    status: &'static str,
}

impl Case {
    fn check(&self) {
        let report = self.script.audit().unwrap();
        assert_eq!(report.status(), self.status);
        assert_eq!(report.functions.len(), 1);
        let row = &report.functions[0];
        assert_eq!(row.probes, self.probes);
        assert_eq!(row.exhaustive, self.exhaustive);
        if let Some(finding) = &row.finding {
            assert_eq!(finding.code(), "audit.property");
        }
    }
}

fn main() {
    let fixed = PAIR.replace(
        "a.points >= 7 and b.points >= 3",
        "((a.points >= 7 and b.points >= 3) or (b.points >= 7 and a.points >= 3))",
    );
    let small = fixed
        .replace("0..=10", "0..=7")
        .replace("Player(9,", "Player(7,");
    let cases = [
        ("counterexample", PAIR, 3, false, "counterexample"),
        ("sample", &fixed, 96, false, "no_counterexample"),
        ("records", &small, 256, true, "no_counterexample"),
        ("scalars", SCALARS, 256, true, "no_counterexample"),
    ]
    .map(|(name, source, probes, exhaustive, status)| Case {
        name,
        script: Script::parse(source).unwrap(),
        probes,
        exhaustive,
        status,
    });
    let quick = std::env::args().nth(1).as_deref() == Some("--check");
    let (rounds, batch) = if quick { (1, 1) } else { (15, 20) };
    for trial in 0..=rounds {
        for offset in 0..cases.len() {
            let case = &cases[(trial + offset) % cases.len()];
            let start = Instant::now();
            for _ in 0..batch {
                case.check();
            }
            let ns = start.elapsed().as_nanos() / batch;
            if trial != 0 {
                println!(
                    r#"{{"case":"{}","trial":{},"batch":{},"probes":{},"ns":{}}}"#,
                    case.name, trial, batch, case.probes, ns
                );
            }
        }
    }
}
