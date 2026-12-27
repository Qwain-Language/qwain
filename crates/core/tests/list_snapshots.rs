use qwain_core::script::{FileHost, Script, Usage, Value};
use std::io::BufRead;

struct Meter<'a>(&'a mut Usage);

impl FileHost for Meter<'_> {
    fn report_usage(&mut self, usage: Usage) {
        *self.0 = usage;
    }

    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        panic!("no file effects in list tests")
    }
}

fn run(source: &str, expected: &str) -> Usage {
    let program = Script::parse(source).unwrap();
    let mut interpreted = Usage::default();
    let mut typed = Usage::default();
    assert_eq!(
        program.run_with_host(&[], Meter(&mut interpreted)).unwrap(),
        expected
    );
    assert_eq!(
        program.run_typed_with_host(&[], Meter(&mut typed)).unwrap(),
        expected
    );
    assert_eq!(typed.detach_bytes, interpreted.detach_bytes);
    assert_eq!(typed.shared_read_bytes, interpreted.shared_read_bytes);
    assert_eq!(typed.shared_return_bytes, interpreted.shared_return_bytes);
    assert_eq!(typed.main_bytes, interpreted.main_bytes);
    assert_eq!(typed.steps, interpreted.steps);
    typed
}

const MATRIX: &str = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var row: List[int] = []
    for c in 0..128:
        row.push!(c)
    var grid: List[List[int]] = []
    for r in 0..128:
        grid.push!(row)
    let before = grid
    for i in 0..12000:
        grid[64][63] = grid[64][63] + 1
    let answer = grid[64][63]
    let old = before[64][63]
    let neighbor = grid[65][63]
    return runtime.out.write("{answer} {old} {neighbor}")"#;

#[test]
fn repeated_updates_detach_the_matrix_and_row_only_once() {
    let usage = run(MATRIX, "12063 63 63");
    let page_and_table = 64 * size_of::<Value>() + 2 * size_of::<usize>();
    assert_eq!(usage.detach_bytes, 2 * page_and_table as u64);
}

#[test]
fn a_previous_iteration_cannot_keep_a_snapshot_alive() {
    let with_temporary = MATRIX.replace(
        " + 1\n",
        " + 1\n        let copy = grid\n        if copy[64][63] > 0:\n            continue\n",
    );
    let usage = run(&with_temporary, "12063 63 63");
    assert_eq!(usage.detach_bytes, run(MATRIX, "12063 63 63").detach_bytes);
}

#[test]
fn conditional_and_block_initializers_preserve_snapshot_costs() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var row: List[int] = []
    for i in 0..1024:
        row.push!(i)
    for n in 0..1300:
        let copy: List[int]
            BLOCK
        if copy[1] != 1:
            return Err("wrong copy")
    return runtime.out.write("ok")"#;
    for block in [
        "row",
        "let saved = row\n            saved",
        "if n == 0: row else: row",
        "if n == 0:\n                row\n            else:\n                row",
        "if n == 0:\n                let a = row\n                a\n            else:\n                row",
        "match n:\n                0 => row\n                else => row",
    ] {
        let usage = run(&source.replace("BLOCK", block), "ok");
        assert_eq!(usage.detach_bytes, 0);
        assert!(usage.main_bytes < 2 * 1024 * 1024, "{block}");
    }
}

#[test]
fn the_value_and_both_write_indices_run_once_in_source_interpreter_order() {
    let source = r#"fn at(ignored: Unit, n: int) -> int:
    return n

fn main() -> Result[Unit, IoError] uses [console.write]:
    var order: List[int] = []
    var grid = [[0]]
    grid[at(order.push!(2), 0)][at(order.push!(3), 0)] = at(order.push!(1), 4)
    let a = order[0]
    let b = order[1]
    let c = order[2]
    let d = grid[0][0]
    let before = grid[at(grid.insert!(0, [8]), 0)][0]
    let after = grid[0][0]
    return runtime.out.write("{a} {b} {c} {d} {before} {after}")"#;
    run(source, "1 2 3 4 4 8");
}

#[test]
fn forming_a_matrix_from_a_loop_charges_every_retained_row() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let row = [9, 8, 7]
    let grid: List[List[int]]
        for i in 0..100:
            row
    let result = grid[99][1]
    return runtime.out.write("{result}")"#;
    let usage = run(source, "8");
    assert!(usage.main_bytes >= (100 * 4 * size_of::<Value>()) as u64);
}

#[test]
fn reading_numeric_fields_shares_pages_but_forming_records_keeps_the_full_charge() {
    let source = r#"type Bag:
    values: List[int]

fn Bag.items() -> List[int]:
    return self.values

fn main() -> Result[Unit, IoError] uses [console.write]:
    var row: List[int] = []
    for i in 0..1024:
        row.push!(i)
    let bag = Bag(row)
    let from_method = bag.items()
    var total = from_method[0]
    for i in 0..1300:
        total = total + bag.values[1]
    return runtime.out.write("{total}")"#;
    let usage = run(source, "1300");
    assert!(usage.main_bytes < 2 * 1024 * 1024);
    assert_eq!(usage.shared_return_bytes, size_of::<Value>() as u64);
    // Both constructor syntaxes build a new composite, including its payload.
    for constructor in [
        "let item = Bag(row)",
        "let item: Bag\n            values: row",
    ] {
        let code = source.replace("total = total + bag.values[1]", constructor);
        let program = Script::parse(&code).unwrap();
        let closed = |_: &str| panic!("unexpected read");
        for result in [program.run(&[], closed), program.run_typed(&[], closed)] {
            assert!(result.unwrap_err().ends_with("limit.memory"));
        }
    }
}

#[test]
fn discarded_expressions_and_wildcards_do_not_retain_old_pages() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [1, 2]
    for i in 0..100:
        xs
        let _ = xs
        xs[0] = i
        xs
    let value = xs[0]
    return runtime.out.write("{value}")"#;
    assert_eq!(run(source, "99").detach_bytes, 0);
}

#[test]
fn collected_rows_and_materialized_rest_patterns_still_cost_their_full_size() {
    for body in [
        "let rows: List[List[int]]\n        for i in 0..1300:\n            xs",
        "for i in 0..1300:\n        let first, ..rest = xs else return -1",
        "for i in 0..1300:\n        let copy = xs[0..]",
        "var rows: List[List[int]] = []\n    for i in 0..1300:\n        rows.push!(xs)",
    ] {
        let source = format!("fn run(xs: List[int]) -> int:\n    {body}\n    return xs[0]");
        let program = Script::parse(&source).unwrap();
        let input = Value::List((0..1024).map(Value::Int).collect());
        for result in [
            program.call("run", vec![input.clone()]),
            program.call_typed("run", vec![input]),
        ] {
            let error = result.unwrap_err();
            assert!(error.ends_with("limit.memory"), "{body}: {error}");
        }
    }
}

#[test]
fn zipped_ranges_preflight_the_whole_snapshot_even_if_the_body_would_return() {
    let source = "fn first(xs: List[int], start: int) -> int:
    for item, i in xs, start..:
        return item
    return -1";
    let program = Script::parse(source).unwrap();
    for n in [0, 1, 2] {
        let args = vec![
            Value::List((0..n).map(Value::Int).collect()),
            Value::Int(i64::MAX),
        ];
        for result in [
            program.call("first", args.clone()),
            program.call_typed("first", args),
        ] {
            match n {
                0 => assert_eq!(result.unwrap(), Value::Int(-1)),
                1 => assert_eq!(result.unwrap(), Value::Int(0)),
                _ => assert!(result.unwrap_err().ends_with("range.integer")),
            }
        }
    }
}

#[test]
fn loop_sources_are_snapshots_even_when_later_pages_are_updated() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs: List[int] = []
    for i in 0..130:
        xs.push!(i)
    var total = 0
    for original, i in xs, 0..:
        if i == 0:
            xs[129] = 999
            xs.push!(1000)
        total = total + original
    let last = xs[129]
    return runtime.out.write("{total} {last}")"#;
    run(source, "8385 999");
}

#[test]
fn edit_drops_the_lookup_snapshot_before_committing_the_changed_row() {
    let source = MATRIX.replace("12000", "3").replace(
        "grid[64][63] = grid[64][63] + 1",
        "edit grid[64] as line:\n            line[63] = line[63] + 1\n        else:\n            return Err(\"missing\")",
    );
    let usage = run(&source, "66 63 63");
    let page_and_table = 64 * size_of::<Value>() + 2 * size_of::<usize>();
    // The local row stays isolated from the matrix throughout each edit.
    assert_eq!(usage.detach_bytes, 4 * page_and_table as u64);
}

#[test]
fn a_slice_crossing_pages_detaches_each_affected_page_once() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs: List[int] = []
    for i in 0..130:
        xs.push!(i)
    let saved = xs
    for j in 0..100:
        xs[63..=64] = xs[62..64]
    xs[130..] = []
    let a = xs[63]
    let b = xs[64]
    let c = saved[64]
    return runtime.out.write("{a} {b} {c}")"#;
    let usage = run(source, "62 62 64");
    let two_pages_and_table = 128 * size_of::<Value>() + 3 * size_of::<usize>();
    assert_eq!(usage.detach_bytes, two_pages_and_table as u64);
}

#[test]
fn aliased_restricted_rows_reject_invalid_updates_and_bad_bounds() {
    let source = "type Score = int in 0..=9
type Row = List[Score]
type Board = List[Row]
fn update() -> int:
    var grid: Board = [[1], [2]]
    UPDATE
    return grid[1][0]";
    for (update, expected) in [
        ("grid[1][0] = 10", "type.expected Board"),
        ("grid[1] = [10]", "type.expected Board"),
        ("grid[0..2] = [[3], [10]]", "type.expected Board"),
        ("grid.push!([10])", "type.expected Board"),
        ("grid[2][0] = 10", "bounds.index"),
        ("grid[1][-1] = 10", "bounds.index"),
        ("grid[0..3] = [[3]]", "bounds.slice"),
        ("grid[1..] = [[3], [4]]", "slice.length"),
        (
            "edit grid[0] as row:\n        row[0] = 10\n    else:\n        return 0",
            "type.expected Board",
        ),
    ] {
        let script = Script::parse(&source.replace("UPDATE", update)).unwrap();
        for result in [
            script.call("update", vec![]),
            script.call_typed("update", vec![]),
        ] {
            let failure = result.unwrap_err();
            assert!(failure.ends_with(expected), "{update}: {failure}");
        }
    }
}
