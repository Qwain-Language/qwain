use qwain_core::script::{
    FileHost, MemoryFailure, MemoryProfile, MemoryScope, Script, Usage, Value,
};
use std::io::{BufRead, Cursor};

#[derive(Debug, Default, PartialEq, Eq)]
struct Capture {
    profile: Option<MemoryProfile>,
    report: Option<(Usage, Option<MemoryFailure>)>,
}

impl FileHost for &mut Capture {
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        self.profile.as_mut()
    }

    fn report_run(&mut self, usage: Usage, failure: Option<MemoryFailure>) {
        assert!(self.report.replace((usage, failure)).is_none());
        if let Some(p) = &self.profile {
            for (scope, total) in [(&p.main, usage.main_bytes), (&p.rows, usage.row_bytes)] {
                assert_eq!(
                    scope.lines.iter().map(|l| l.bytes).sum::<u64>() + scope.other_bytes,
                    total
                );
                for line in &scope.lines {
                    assert!(line.line > 0 && line.charges > 0 && line.bytes > 0);
                    assert_eq!(line.operations().map(|(_, n)| n).sum::<u64>(), line.bytes);
                }
            }
        }
    }

    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>, String> {
        let rows = match path {
            "a" => "x\r\n\n",
            "b" => "π\nprivate-record\nunused\n",
            _ => return Err("denied".into()),
        };
        Ok(Box::new(Cursor::new(rows)))
    }
}

fn compare(
    program: &Script,
    expected: Result<&str, &str>,
) -> (MemoryProfile, Usage, Option<MemoryFailure>) {
    let mut baseline = Capture::default();
    let output = program.run_with_host(&[], &mut baseline);
    assert_eq!(output.as_deref().map_err(String::as_str), expected);
    let mut source = Capture {
        profile: Some(MemoryProfile::default()),
        ..Default::default()
    };
    let mut typed = Capture {
        profile: Some(MemoryProfile::default()),
        ..Default::default()
    };
    assert_eq!(program.run_with_host(&[], &mut source), output);
    assert_eq!(program.run_typed_with_host(&[], &mut typed), output);
    assert_eq!(baseline.report, source.report);
    assert_eq!(source, typed);
    let (usage, failure) = source.report.unwrap();
    (source.profile.unwrap(), usage, failure)
}

fn paid(scope: &MemoryScope, line: usize, op: &str) -> u64 {
    scope
        .lines
        .iter()
        .filter(|l| l.line == line)
        .flat_map(|l| l.operations())
        .find(|(name, _)| *name == op)
        .map_or(0, |(_, bytes)| bytes)
}

#[test]
fn reductions_charge_the_original_operations_including_the_last_short_zip() {
    let program = Script::parse(
        r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let row = [7, -3, 5]
    var total = 4
    for i in [2, 0, 2]:
        total = total + row[i]
    for x, y in row, [3, 4]:
        total = total + x * y
    for n in row:
        total = total + n
    return runtime.out.write(total -> str)"#,
    )
    .unwrap();
    let (p, _, _) = compare(&program, Ok("39"));
    let size = size_of::<Value>() as u64;
    for (line, reads, results) in [(5, 9, 3), (7, 6, 4), (9, 6, 3)] {
        assert_eq!(paid(&p.main, line, "read"), reads * size);
        assert_eq!(paid(&p.main, line, "value"), results * size);
        let entry = p.main.lines.iter().find(|r| r.line == line).unwrap();
        assert_eq!(entry.charges, reads + results);
    }
}

#[test]
fn reductions_stop_on_the_first_invalid_iteration() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let row = [1, 2, -2]
    var total = 0
    for i in [0, 1, 2]:
        total = total + row[i]
    return runtime.out.write(total -> str)"#;
    let bad = source.replace("[0, 1, 2]", "[0, -1, 2]");
    let (p, _, _) = compare(&Script::parse(&bad).unwrap(), Err("5 bounds.index"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 5, "read"), 5 * size);
    assert_eq!(paid(&p.main, 5, "value"), size);
    let overflow = source.replace("total = 0", "total = 9223372036854775806");
    compare(
        &Script::parse(&overflow).unwrap(),
        Err("5 runtime.overflow"),
    );
    let narrowed = format!(
        "type Score = int in 0..=2\n{}",
        source.replace("total = 0", "total: Score = 0")
    );
    compare(
        &Script::parse(&narrowed).unwrap(),
        Err("6 type.expected Score"),
    );
    let product = source
        .replace(
            "for i in [0, 1, 2]",
            "for x, y in row, [1, 9223372036854775807]",
        )
        .replace("total + row[i]", "total + x * y");
    compare(&Script::parse(&product).unwrap(), Err("5 runtime.overflow"));
}

#[test]
fn branching_and_join_keep_each_lines_steps_and_charges() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let xs = [1,0,2,-1]
    var n = 0
    var word = ""
    for x in xs:
        if x > 0:
            n = n + x
        else:
            n = n - 1
    let parts = ["x","яя","🙂",""]
    let sep = "|"
    for i, part in 0.., parts:
        if i > 0:
            word = word + sep
        word = word + part
    return runtime.out.write("{word}/{n}")"#;
    let (p, usage, _) = compare(&Script::parse(src).unwrap(), Ok("x|яя|🙂|/1"));
    let size = size_of::<Value>() as u64;
    assert_eq!(usage.steps, 114);
    for (line, reads, values, payload) in [
        (6, 4, 8, 0),
        (7, 4, 2, 0),
        (9, 2, 4, 0),
        (13, 4, 8, 0),
        (14, 6, 3, 3),
        (15, 8, 4, 9),
    ] {
        assert_eq!(paid(&p.main, line, "read"), reads * size + payload);
        assert_eq!(paid(&p.main, line, "value"), values * size + payload);
    }
    let overflow = src.replace("n = 0", "n = 9223372036854775807");
    compare(
        &Script::parse(&overflow).unwrap(),
        Err("7 runtime.overflow"),
    );
    let constrained = format!(
        "type Small = int in 0..=1\n{}",
        src.replace("n = 0", "n: Small = 0")
    );
    compare(
        &Script::parse(&constrained).unwrap(),
        Err("8 type.expected Small"),
    );
}

#[test]
fn folds_respect_outer_names_changing_bounds_and_early_exits() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let i = 99
    let limit = 2
    var total = 0
    for i in 0..6:
        if i >= limit:
            total = total + i
    for x in [9, 6, 1]:
        if x < total:
            total = total - x
    for x in [3,0,4]:
        if x == 0:
            continue
        if x > 0:
            let i = x
            total = total + i
    var text = "π"
    for i, part in 0..2, ["A", "", "skipped"]:
        if i != 0:
            text = text + "🙂"
        text = text + part
    let saved = text
    for j in 0..2:
        text = text + text
    return runtime.out.write("{total}/{i}/{saved}/{text}")"#;
    compare(
        &Script::parse(src).unwrap(),
        Ok("11/99/πA🙂/πA🙂πA🙂πA🙂πA🙂"),
    );
}

#[test]
fn string_appends_charge_utf8_bytes_and_keep_prior_values() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var text = "Я"
    let before = text
    let suffix = "🙂"
    text = text + suffix
    text = text + "!"
    text = text + text
    let ok = true
    let n = -17
    return runtime.out.write("{{{before}}} {text} {n} {ok}")"#;
    let (p, _, _) = compare(&Script::parse(src).unwrap(), Ok("{Я} Я🙂!Я🙂! -17 true"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 5, "read"), 2 * size + 4);
    assert_eq!(paid(&p.main, 5, "value"), size + 4);
    assert_eq!(paid(&p.main, 6, "read"), size);
    assert_eq!(paid(&p.main, 6, "value"), 2 * size + 2);
    assert_eq!(paid(&p.main, 7, "read"), 2 * size + 7);
    assert_eq!(paid(&p.main, 7, "value"), size + 7);
}

#[test]
fn append_cost_is_linear_but_a_copy_still_charges_the_whole_string() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var text: str = "π"
    let part = "🙂"
    for i in 0..20000:
        text = ((text) + (part))
    let copy = text
    text = text + "!"
    return runtime.out.write(copy)"#;
    let (p, _, _) = compare(
        &Script::parse(src).unwrap(),
        Ok(&format!("π{}", "🙂".repeat(20000))),
    );
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 5, "read"), 20000 * (2 * size + 4));
    assert_eq!(paid(&p.main, 5, "value"), 20000 * (size + 4));
    assert_eq!(paid(&p.main, 6, "read"), size + 80002);
    let other = src
        .replace("0..20000", "0..20")
        .replace("let copy = text", "let copy = text + part");
    let (p, _, _) = compare(
        &Script::parse(&other).unwrap(),
        Ok(&format!("π{}", "🙂".repeat(21))),
    );
    assert_eq!(paid(&p.main, 6, "read"), 2 * size + 86);
    assert_eq!(paid(&p.main, 6, "value"), size + 86);
}

#[test]
fn each_increment_keeps_the_budget_of_the_stepwise_body() {
    let src = r#"agg tally[T](item: T) -> int:
    var amount = 5
    each:
        amount = amount + 1
    return amount

fn main() -> Result[Unit, IoError] uses [console.write]:
    let a = tally(["x", "y", "z"])
    let b = tally([1, 2])
    return runtime.out.write("{a}/{b}")"#;
    let (p, _, _) = compare(&Script::parse(src).unwrap(), Ok("8/7"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 4, "read"), 5 * size);
    assert_eq!(paid(&p.main, 4, "value"), 10 * size);
    assert_eq!(
        p.main.lines.iter().find(|r| r.line == 4).unwrap().charges,
        15
    );
    let overflow = src.replace("amount = 5", "amount = 9223372036854775806");
    compare(
        &Script::parse(&overflow).unwrap(),
        Err("4 runtime.overflow"),
    );
    let range = format!(
        "type Small = int in 0..=6\n{}",
        src.replace("amount = 5", "amount: Small = 5")
    );
    compare(
        &Script::parse(&range).unwrap(),
        Err("5 type.expected Small"),
    );
}

#[test]
fn module_numbers_follow_dotted_names_and_library_costs_stay_with_their_callers() {
    let app = "import z.last\nimport a.first\nfn main() -> Result[Unit, IoError] uses [console.write]:\n\treturn runtime.out.write((first() + last()) -> str)";
    let a = "import z.last\npub fn first() -> int:\n\treturn last() + 1";
    let z = "import std.stats.sum\npub fn last() -> int:\n\treturn sum([2, 3, 5, 7, 11])";
    let mut files = [("z.qw", z), ("start.qw", app), ("a.qwain", a)];
    let mut previous = None;
    for _ in 0..2 {
        let program = Script::parse_project("start.qw", &files).unwrap();
        assert_eq!(program.profile_modules(), ["start", "a", "z"]);
        let (p, _, _) = compare(&program, Ok("57"));
        let top = &p.main.lines[0];
        assert_eq!((top.module, top.line), (2, 3));
        assert!(p.main.lines.iter().any(|l| (l.module, l.line) == (1, 3)));
        assert!(p.main.lines.iter().all(|l| l.line <= 4));
        if let Some(first) = previous {
            assert_eq!(p, first);
        }
        previous = Some(p);
        files.reverse();
    }
}

#[test]
fn moving_each_module_changes_only_its_source_lines_in_both_budgets() {
    let app = r#"import prices.cost
fn add(n: int, row: str) -> Result[int, IoError]:
    return Ok(n + cost())

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let total = runtime.files.fold_lines("a", cost(), add) else return
    return runtime.out.write(total -> str)"#;
    let prices = "import std.stats.sum\npub fn cost() -> int:\n    return sum([2, 3, 5])";
    let run = |entry: &str, library: &str| {
        let files = [("start.qw", entry), ("prices.qw", library)];
        compare(
            &Script::parse_project("start.qw", &files).unwrap(),
            Ok("30"),
        )
    };
    let (mut original, usage, failure) = run(app, prices);
    let moved = run(
        &format!("# Prices\r\n\r\n{}", app.replace('\n', "\r\n")),
        &format!("\n\n\n# Helper\n{prices}"),
    );
    for scope in [&mut original.main, &mut original.rows] {
        assert!(scope.lines.iter().any(|l| l.module == 0));
        assert!(scope.lines.iter().any(|l| l.module == 1 && l.line == 3));
        for line in &mut scope.lines {
            line.line += [2, 4][line.module];
        }
    }
    assert_eq!(moved, (original, usage, failure));
}

#[test]
fn ties_keep_the_earliest_lines_and_the_tail_still_balances() {
    let src = format!(
        "fn main() -> Unit:\n{}    return ()",
        "    let _ = 1\n".repeat(32)
    );
    let (p, _, _) = compare(&Script::parse(&src).unwrap(), Ok(""));
    assert_eq!(p.main.lines.len(), 16);
    assert_eq!(p.main.other_lines, 17);
    assert!(p
        .main
        .lines
        .iter()
        .enumerate()
        .all(|(i, l)| l.line == i + 2 && l.charges == 1));
    assert_eq!(p.main.other_bytes, 17 * size_of::<Value>() as u64);
    assert_eq!(p.rows, MemoryScope::default());
}

#[test]
fn collecting_a_list_charges_the_loop_even_when_the_last_branch_changes() {
    let src = r#"fn pick() -> int:
    let values: List[int]
        for x in 0..3:
            if x == 2:
                8
            else:
                3
    return values[2]

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(pick() -> str)"#;
    let size = size_of::<Value>() as u64;
    for (test, expected) in [("x == 2", "8"), ("x == 0", "3")] {
        let program = Script::parse(&src.replace("x == 2", test)).unwrap();
        let (p, _, _) = compare(&program, Ok(expected));
        assert_eq!(paid(&p.main, 5, "value"), size);
        assert_eq!(paid(&p.main, 7, "value"), 2 * size);
        // Two range endpoints, the range itself, a list header and three items.
        assert_eq!(paid(&p.main, 3, "value"), 7 * size);
    }
}

#[test]
fn fields_of_a_local_named_runtime_are_reads() {
    let src = r#"type Order:
    prices: List[int]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let runtime = Order([7, 9])
    let prices = runtime.prices
    return runtime.out.write(prices[0] -> str)"#;
    let (p, usage, _) = compare(&Script::parse(src).unwrap(), Ok("7"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 5, "read"), size);
    assert_eq!(usage.shared_read_bytes, size);
}

#[test]
fn inferring_a_dictionary_preserves_the_explicit_budget_and_profile() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var prices = {}
    prices["coffee"] = 150
    prices["tea"] = 90
    let old = prices
    prices["tea"] = prices["tea"] + 5
    return runtime.out.write((old["coffee"] + prices["tea"]) -> str)"#;
    let explicit = src.replace("var prices =", "var prices: Dict[str, int] =");
    let run = |source| compare(&Script::parse(source).unwrap(), Ok("245"));
    assert_eq!(run(src), run(&explicit));
}

#[test]
fn record_writes_check_the_declared_field_even_when_the_local_type_is_inferred() {
    let src = r#"type Score = int in 0..=9
type Person:
    score: Score

fn main() -> Result[Unit, IoError] uses [console.write]:
    var person = Person(1)
    person.score = 10
    return runtime.out.write(person.score -> str)"#;
    for local in ["var person", "var person: Person"] {
        let body = src.replace("var person", local);
        compare(&Script::parse(&body).unwrap(), Err("7 type.expected Score"));
        compare(
            &Script::parse(&body.replace("= 10", "= 9")).unwrap(),
            Ok("9"),
        );
    }
}

#[test]
fn field_assignment_charges_the_record_once_and_preserves_earlier_snapshots() {
    let src = r#"type Pair:
    left: int
    right: int

fn change(n: int) -> int:
    examples:
        7 => 127
    var p = Pair(1, 2)
    let before = p
    p.left = n + p.right
    p.right = p.left - 2
    return 100 * before.left + 10 * before.right + p.right

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(change(7) -> str)"#;
    let script = Script::parse(src).unwrap();
    let (_, usage, _) = compare(&script, Ok("127"));
    assert_eq!(usage.steps, 39);
    let targets = script.expression_targets().unwrap();
    // The effectful entry point stays outside the editable functions.
    assert!(matches!(targets.unsupported(), [(name, _)] if name == "main"));
    assert!(targets
        .items()
        .iter()
        .any(|t| t.line == 10 && t.expression == "n + p.right"));
    let plan = script.typed("change").unwrap().to_string();
    assert!(plan.contains(".left = ") && plan.contains(".right = "));
    for (assignment, diagnostic) in [
        ("p.unknown = n", "name.unknown_field unknown"),
        ("p.left = true", "typed.expected Int"),
    ] {
        let invalid = Script::parse(&src.replace("p.left = n + p.right", assignment)).unwrap();
        let error = invalid.typed("change").unwrap_err();
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn zipped_assignments_restore_the_outer_local_and_charge_every_operand() {
    let src = r#"fn total(xs: List[int], base: int) -> int:
    var x: int = base
    var acc = 0
    for x, factor in xs, [2, 3, 5]:
        acc = acc + x * factor
    x = x + acc
    return x

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(total([4, 5, 6, 7], 10) -> str)"#;
    let script = Script::parse(src).unwrap();
    let (p, usage, _) = compare(&script, Ok("63"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 4, "iterate"), 6 * size);
    assert_eq!(paid(&p.main, 5, "read"), 9 * size);
    assert_eq!(paid(&p.main, 5, "value"), 6 * size);
    assert_eq!(usage.steps, 49);
    let trace = script.why_graph("total([4,5,6,7],10)").unwrap();
    assert_eq!(trace.actual, Value::Int(63));
    let assignments: Vec<_> = trace
        .slice(None)
        .unwrap()
        .into_iter()
        .filter(|s| s.line == 5 && matches!(s.action, qwain_core::script::WhyAction::Assign(_)))
        .map(|s| s.value.clone().unwrap())
        .collect();
    assert_eq!(assignments, [Value::Int(8), Value::Int(23), Value::Int(53)]);
}

#[test]
fn zip_storage_materialization_and_detaching_pages_are_charged_once() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [1, 2, 3]
    let old = xs
    xs[0] = 4
    var rows: List[List[int]] = []
    rows.push!(xs)
    var total = 0
    for x, y in xs, old:
        total = total + x + y
    return runtime.out.write(total -> str)"#;
    let (p, usage, _) = compare(&Script::parse(src).unwrap(), Ok("15"));
    let size = size_of::<Value>() as u64;
    assert_eq!(paid(&p.main, 8, "iterate"), 6 * size);
    assert_eq!(paid(&p.main, 6, "materialize"), 4 * size);
    assert_eq!(paid(&p.main, 4, "detach"), usage.detach_bytes);
    assert!(usage.detach_bytes > 0);
}

#[test]
fn multiple_folds_attribute_input_and_carry_to_the_fold_and_keep_a_failed_row() {
    let src = r#"fn count(n: int, row: str) -> Result[int, IoError]:
    if row == "private-record":
        var text = "x"
        for k in 0..19:
            text = text + text
        for i in 0..160:
            let copy = text
    return Ok(n + 1)

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let first = runtime.files.fold_lines("a", 0, count) else return
    let second = runtime.files.fold_lines("b", first, count) else return
    return runtime.out.write("{second}")"#;
    let size = size_of::<Value>() as u64;
    let (p, usage, failure) = compare(
        &Script::parse(src).unwrap(),
        Err("12 line 2 7 count limit.memory"),
    );
    assert_eq!(usage.rows, 4);
    let failure = failure.unwrap();
    assert_eq!(failure.input_line, Some(2));
    assert_eq!(failure.scope, "row");
    assert_eq!(p.rows.lines[0].line, 7);
    assert_eq!(paid(&p.rows, 11, "carry"), 2 * size);
    assert_eq!(paid(&p.rows, 12, "carry"), 2 * size);
    assert_eq!(paid(&p.rows, 11, "input"), 2 * size + 1);
    assert_eq!(
        paid(&p.rows, 12, "input"),
        2 * size + "πprivate-record".len() as u64
    );
    assert!(!format!("{p:?}").contains("private-record"));
    let all = src.replace("private-record", "never");
    let (p, usage, failure) = compare(&Script::parse(&all).unwrap(), Ok("5"));
    assert_eq!(usage.rows, 5);
    assert!(failure.is_none());
    assert_eq!(paid(&p.rows, 12, "carry"), 3 * size);
}
