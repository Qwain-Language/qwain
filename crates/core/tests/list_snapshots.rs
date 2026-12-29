use qwain_core::script::{FileHost, MemoryFailure, MemoryProfile, Script, Usage, Value};
use std::io::BufRead;

struct Meter<'a>(&'a mut Usage, &'a mut MemoryProfile);

impl FileHost for Meter<'_> {
    fn memory_profile(&mut self) -> Option<&mut MemoryProfile> {
        Some(self.1)
    }

    fn report_usage(&mut self, usage: Usage) {
        *self.0 = usage;
    }

    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        panic!("no file effects in list tests")
    }
}

fn run(source: &str, expected: &str) -> Usage {
    let (result, usage) = measured(source);
    assert_eq!(result.unwrap(), expected);
    usage
}

fn measured(source: &str) -> (Result<String, String>, Usage) {
    let program = Script::parse(source).unwrap();
    let mut interpreted = Usage::default();
    let mut typed = Usage::default();
    let mut lines = MemoryProfile::default();
    let mut typed_lines = MemoryProfile::default();
    let output = program.run_with_host(&[], Meter(&mut interpreted, &mut lines));
    let typed_output = program.run_typed_with_host(&[], Meter(&mut typed, &mut typed_lines));
    assert_eq!(typed_output, output, "{source}");
    assert_eq!(typed, interpreted, "{source}");
    assert_eq!(typed_lines, lines, "{source}");
    (output, typed)
}

#[test]
fn copies_keep_element_constraints_before_writes_and_detaches() {
    let source = r#"type Score = int in 0..=9
fn main() -> Result[Unit, IoError] uses [console.write]:
    var source: List[Score] = [1]
    var copy = source
    copy[0] = 9
    let a = source[0]
    let b = copy[0]
    return runtime.out.write("{a},{b}")"#;
    for from in ["source", "(source)", "source[0..1]", "other"] {
        let init = if from == "other" {
            "let other = source\n    var copy = other".to_owned()
        } else {
            format!("var copy = {from}")
        };
        let code = source.replace("var copy = source", &init);
        run(&code, "1,9");
        for update in [
            "copy[0] = 11",
            "copy.push!(11)",
            "copy[0..1] = [11]",
            "copy = [11]",
        ] {
            let bad = code.replace("copy[0] = 9", update);
            let (result, usage) = measured(&bad);
            assert!(
                result.unwrap_err().contains("type.expected List[Score]"),
                "{bad}"
            );
            assert_eq!(usage.detach_bytes, 0);
        }
    }
}

#[test]
fn unpacked_collections_keep_their_own_constraints_across_aliases_and_guards() {
    let src = r#"type Score = int in 0..=4
type Row = List[Score]
fn missing() -> Option[Row]:
    return None
fn main() -> Result[Unit, IoError] uses [console.write]:
    let xs: Row = [1, 2, 3]
    let rows: List[Row] = [xs, xs]
    let pair: (Row, int) = (xs, 1)
    INIT
    row[0] = 4
    let before = xs[0]
    let after = row[0]
    return runtime.out.write("{before},{after}")"#;
    for init in [
        "var _, ..row = xs",
        "let _, ..tail, _ = xs\n    var row = tail",
        "var ..row, _ = xs",
        "var ..row = xs",
        "var _, ..row = Some(xs) else xs",
        "var _, ..row = missing() else xs",
        "var _, ..row = xs[0..0] else xs",
        "var row, _ = rows",
        "var _, row = rows",
        "var row, _ = pair",
        "var row, _ = (xs, 2)",
        "var row, _ = (xs, xs.get(0))",
        "var row, _ = (xs, [])",
        "let tagged = ([], xs)\n    var _, row = tagged",
        "let pair2 = (xs, xs.get(0))\n    var row, _ = pair2",
        "let maybe = xs.get(0..1)\n    var row = maybe else xs",
        "let _, part = (1, xs)\n    var row = part",
        "var row, ..others = rows else return Err(\"short\")",
    ] {
        let valid = src.replace("INIT", init);
        run(&valid, "1,4");
        let bad = valid.replace("row[0] = 4", "row[0] = 5");
        let (error, usage) = measured(&bad);
        let line = bad
            .lines()
            .position(|row| row.contains("row[0] = 5"))
            .unwrap()
            + 1;
        assert_eq!(
            error.unwrap_err(),
            format!("{line} type.expected List[Score]"),
            "{init}"
        );
        assert_eq!(usage.detach_bytes, 0);
    }
}

#[test]
fn an_unpack_annotation_checks_each_destination_and_each_later_store() {
    let src = r#"type Score = int in 0..=4
fn main() -> Result[Unit, IoError] uses [console.write]:
    var a, b: Score = INIT
    a = 4
    return runtime.out.write("{a},{b}")"#;
    for init in [
        "[1, 2]",
        "(1, 2)",
        "[] else [1, 2]",
        "Some([1, 2]) else return Err(\"short\")",
    ] {
        let valid = src.replace("INIT", init);
        run(&valid, "4,2");
        let bad = valid.replace("a = 4", "b = 5");
        assert_eq!(measured(&bad).0.unwrap_err(), "4 type.expected Score");
    }
    let bad = src.replace("INIT", "[1, 5]");
    assert_eq!(measured(&bad).0.unwrap_err(), "3 type.expected Score");
    let strings = src
        .replace("Score = int in 0..=4", "Score = str")
        .replace("INIT", r#"["a", "b"]"#)
        .replace("a = 4", r#"a = "x""#);
    run(&strings, "x,b");
    for init in [r#"[] else ["a", "b"]"#, r#"Some([]) else ["a", "b"]"#] {
        run(&strings.replace(r#"["a", "b"]"#, init), "x,b");
    }
}

#[test]
fn dictionary_copies_retain_ranges_in_plain_and_guarded_bindings() {
    let src = r#"type Score = int in 0..=4
type Marks = Dict[str, Score]
fn main() -> Result[Unit, IoError] uses [console.write]:
    var source: Marks = {}
    source["a"] = 1
    INIT
    marks["a"] = 4
    let before = source["a"]
    let after = marks["a"]
    return runtime.out.write("{before},{after}")"#;
    for init in [
        "var marks = source",
        "var marks = Some(source) else source",
        "var _, marks = (1, source)",
        "var marks, _ = [source, source]",
        "let old = source\n    var marks = old",
    ] {
        let valid = src.replace("INIT", init);
        run(&valid, "1,4");
        let bad = valid.replace("] = 4", "] = 5");
        assert!(
            measured(&bad)
                .0
                .unwrap_err()
                .ends_with("type.expected Dict[str, Score]"),
            "{init}"
        );
    }
}

#[test]
fn two_destinations_on_one_line_can_have_different_bounds() {
    let src = r#"type Score = int in 0..=4
type Count = int in 0..=10
fn main() -> Result[Unit, IoError] uses [console.write]:
    let a: List[Score] = [1]
    let b: List[Count] = [2]
    var high, low = (b, a)
    high[0] = 9
    low[0] = 4
    let h = high[0]
    let l = low[0]
    return runtime.out.write("{h},{l}")"#;
    run(src, "9,4");
    assert_eq!(
        measured(&src.replace("low[0] = 4", "low[0] = 5"))
            .0
            .unwrap_err(),
        "8 type.expected List[Score]"
    );
    assert_eq!(
        measured(&src.replace("high[0] = 9", "high[0] = 11"))
            .0
            .unwrap_err(),
        "7 type.expected List[Count]"
    );
}

#[test]
fn sorting_and_guarded_bindings_preserve_list_ranges() {
    let source = r#"type Score = int in 0..=9
type Row = List[Score]
fn load() -> Result[Row, IoError]:
    return Ok([1, 2])
fn maybe() -> Option[Row]:
    return Some([1, 2])
fn main() -> Result[Unit, IoError] uses [console.write]:
    let xs: Row = [1, 2]
    let m: List[Row] = [xs]
    var row = INIT
    row[0] = 9
    let a = xs[0]
    let b = row[0]
    return runtime.out.write("{a},{b}")"#;
    for init in [
        "xs.sort()",
        "xs[0..2].sort()",
        "m.get(0) else xs",
        "m.get(1) else xs",
        "xs.get(0..2) else return Err(\"missing\")",
        "load() else return",
        "maybe() else xs",
    ] {
        for binding in ["var row = INIT", "let part = INIT\n    var row = part"] {
            let code = source
                .replace("var row = INIT", binding)
                .replace("INIT", init);
            run(&code, "1,9");
            let invalid = code.replace(" = 9\n", " = 10\n");
            let (result, usage) = measured(&invalid);
            assert!(
                result.unwrap_err().contains("type.expected List[Score]"),
                "{invalid}"
            );
            assert_eq!(usage.detach_bytes, 0);
        }
    }
}

#[test]
fn rows_and_nested_writes_keep_the_declared_domain() {
    let source = r#"type Score = int in 0..=9
type Row = List[Score]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let matrix: List[Row] = [[2]]
    var copy = matrix
    var row = copy[0]
    copy[0][0] = 8
    row[0] = 9
    let a = matrix[0][0]
    let b = copy[0][0]
    let c = row[0]
    return runtime.out.write("{a},{b},{c}")"#;
    run(source, "2,8,9");
    for bad in [
        source.replace(" = 8", " = 10"),
        source.replace(" = 9", " = -1"),
    ] {
        assert!(measured(&bad)
            .0
            .unwrap_err()
            .contains("type.expected List["));
    }
}

#[test]
fn inferred_list_item_mismatches_are_rejected_even_on_an_untaken_path() {
    for update in [r#"xs[1] = "bad""#, "xs.push!(false)", "xs[0] = false"] {
        let src = format!("fn f() -> int:\n    var xs = [1, 2]\n    if false:\n        {update}\n    return xs[0]");
        assert_eq!(Script::parse(&src).unwrap_err(), "4 type.expected int");
    }
}

#[test]
fn list_indices_are_checked_before_reading_any_element() {
    for (body, error) in [
        (
            "let a: Row = [1]\nlet x = a['0']",
            "type.list_index expected int or range got str",
        ),
        (
            "let a = []\nlet copy = a\nlet x = copy[false]",
            "type.list_index expected int or range got bool",
        ),
        (
            "let x = [1].get([false][0])",
            "type.list_index expected int or range got bool",
        ),
        (
            "let x = [1][if true: 0 else: 'x']",
            "type.list_index expected int or range got str",
        ),
        ("let x = [1][if true: 0 else: 0..1]", "type.index_mismatch"),
        (
            "let x = [1][0..1][true]",
            "type.list_index expected int or range got bool",
        ),
        (
            "let i = [true].get(0) else return 0\nlet x = [1][i]",
            "type.list_index expected int or range got bool",
        ),
        ("var xs = [1]\nxs.insert!(0..1, 2)", "type.expected int"),
        ("var xs = [1]\nxs[0..1] = [true]", "type.expected int"),
        (
            "var m = [[1]]\nm[0][false] = 2",
            "type.list_index expected int or range got bool",
        ),
        (
            "var m = [[1]]\nedit m[0] as row:\n\trow['x'] = 1\nelse:\n\treturn 0",
            "type.list_index expected int or range got str",
        ),
    ] {
        let body = body.replace('\n', "\n\t\t");
        let source =
            format!("type Row = List[int]\nfn f() -> int:\n\tif false:\n\t\t{body}\n\treturn 0");
        let err = Script::parse(&source).unwrap_err();
        assert!(err.ends_with(error), "{body}: {err}");
    }
}

#[test]
fn computed_items_keep_their_types_in_calls_and_operators() {
    for (body, reason) in [
        ("let x = [n, [false][0]]", "type.expected int"),
        ("let x = [[false][0], n]", "type.expected bool"),
        (
            "let x = [[], [n], [false]]",
            "type.list_item 3 expected List[int] got List[bool]",
        ),
        (
            "let x = [Some(n), Some([false][0])]",
            "type.list_item 2 expected Option[int] got Option[bool]",
        ),
        (
            "let x = [n, if true: n else: [false][0]]",
            "type.expected int",
        ),
        ("let x = f(n: [false][0])", "type.expected int"),
        ("let x = f([n][0..1])", "type.expected int"),
        ("let x = each f in [false]", "type.expected int"),
        ("let x = -[true][0]", "type.expected int"),
        ("let x = [1][0] and true", "type.expected bool"),
        ("let x = 1 + [true]", "type.arithmetic +"),
        ("let x = false in [n]", "type.expected int"),
        ("let x = 1..[true][0]", "type.expected int"),
    ] {
        let src = format!("fn f(n: int) -> int:\n\tif false:\n\t\t{body}\n\treturn n");
        assert_eq!(
            Script::parse(&src).unwrap_err(),
            format!("3 {reason}"),
            "{body}"
        );
    }
}

#[test]
fn a_range_keeps_the_list_and_a_missing_position_stays_a_runtime_choice() {
    run(
        r#"type Row = List[int]
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs: Row = [8, 5, 3]
    let slice = 1..2
    let before = xs.get(slice) else return Err("slice")
    xs[slice] = [7]
    let missing = xs.get(9) else 0
    let head = if false: xs[9] else: xs[0]
    let hit = "x" in ["x"]
    let data = [before[0], xs[1], missing, head]
    return runtime.out.write(data.to_json())"#,
        "[5,7,0,8]",
    );
}

#[test]
fn scalar_list_conflicts_are_caught_before_lowering() {
    for (source, error) in [
        ("fn f(n: int) -> int:\n\treturn g(n)\nfn g(n: int) -> int:\n\tif false:\n\t\tlet ys = [n, false]\n\treturn n", "5 type.expected int"),
        ("fn f() -> int:\n\treturn 1\n\tlet a = [1, false]", "3 type.expected int"),
        ("fn f(x: List[int] = [1, true]) -> int:\n\treturn x[0]", "1 type.expected int"),
        ("fn f() -> int:\n\tvar xs = [1, 'bad']\n\treturn 0", "2 type.expected int"),
        ("fn f() -> int:\n\tvar xs = []\n\txs.push!(1)\n\txs.push!('bad')\n\treturn 0", "4 type.expected int"),
        ("fn f(x: bool) -> int:\n\tvar xs = []\n\tif x:\n\t\txs.push!(true)\n\telse:\n\t\txs.insert!(0, 3)\n\treturn 0", "6 type.expected bool"),
    ] {
        assert_eq!(Script::parse(source).unwrap_err(), error, "{source}");
    }
    let valid = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = []
    xs.push!("yes")
    if true:
        var xs = []
        xs.push!(42)
    return runtime.out.write(xs[0])"#;
    run(valid, "yes");
}

#[test]
fn templates_borrow_only_the_first_destination_read() {
    let src = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var text = ""
    let token = "abcdefgh"
    for i in 0..4096:
        text = "{text}{token}"
    return runtime.out.write(text)"#;
    let expected = "abcdefgh".repeat(4096);
    let cost = run(src, &expected);
    assert_eq!(
        cost,
        run(
            &src.replace(r#""{text}{token}""#, "text + token"),
            &expected
        )
    );
    let more = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var text = "ø"
    let before = text
    let n = 3
    let done = false
    text = "{text}{{{n}}}{done}:{text}"
    text = "{text}!"
    text = "[{text}]"
    return runtime.out.write("{before} {text}")"#;
    run(more, "ø [ø{3}false:ø!]");
}

#[test]
fn collecting_unit_preserves_each_evaluated_expression_including_generic_items() {
    let src = r#"import std.stats.count
agg copies[T](item: T) -> List[T]:
    let value = first else return []
    let xs: List[T]
        for i in 0..2:
            value
    return xs

fn main() -> Result[Unit, IoError] uses [console.write]:
    var seen: List[int] = []
    let xs: List[Unit]
        for i in 0..2:
            seen.push!(i)
    let n = 100 * count(copies([()])) + 10 * count(xs) + count(seen)
    return runtime.out.write(n -> str)"#;
    run(src, "222");
    run(&src.replace("seen.push!(i)", "()"), "220");
    run(
        &src.replace("seen.push!(i)", "seen.push!(i)\n            ()"),
        "222",
    );
    run(&src.replace("0..2", "0..0"), "0");
    run(
        &src.replace(
            "seen.push!(i)",
            "if i == 1:\n                ()\n            else:\n                ()",
        ),
        "220",
    );
}

#[test]
fn a_skipped_or_unfinished_iteration_has_no_value_to_collect() {
    let source = r#"import std.stats.count
fn main() -> Result[Unit, IoError] uses [console.write]:
    var n = 0
    let xs: List[Unit]
        for i in 0..4:
            if i == 0:
                continue
            if i == 3:
                break
            n = n + 1
    let total = 10 * n + count(xs)
    return runtime.out.write(total -> str)"#;
    for (tail, expected) in [
        ("n = n + 1", "20"),
        ("n = n + 1\n            ()", "22"),
        ("let seen = i", "0"),
        ("continue", "0"),
        ("break", "0"),
        ("if i == 1:\n                ()", "1"),
        (
            "if i == 1:\n                n = n + 1\n            else:\n                ()",
            "11",
        ),
    ] {
        run(&source.replace("n = n + 1", tail), expected);
    }
}

#[test]
fn filtering_and_return_from_an_initializer_leave_no_partial_list() {
    let src = r#"import std.stats.sum
fn total(stop: int) -> int:
    let values: List[int]
        for i in 0..10:
            if i == stop:
                return 42
            if i % 2 == 0:
                i
    return sum(values)

fn main() -> Result[Unit, IoError] uses [console.write]:
    let done = total(10)
    let cutoff = total(4)
    return runtime.out.write("{done} {cutoff}")"#;
    run(src, "20 42");
    let nested = src.replace("if i == stop:\n                return 42", "let value: int\n                if i == stop:\n                    return 42\n                i");
    run(&nested, "20 42");
    let guarded = src.replace(
        "if i == stop:\n                return 42",
        "let k: Option[int] = if i == stop: None else: Some(i)\n            let value = k else return 42",
    );
    run(&guarded, "20 42");
}

#[test]
fn only_the_builtin_list_sort_materializes_a_new_list() {
    let program = r#"type Box:
    nums: List[int]

fn Box.sort() -> List[int]:
    return self.nums

fn main() -> Result[Unit, IoError] uses [console.write]:
    let xs = [9, 3, 5]
    let bag = Box(xs)
    let row = bag.sort()
    let first = row[0]
    return runtime.out.write("{first}")"#;
    let user = run(program, "9");
    let control = run(&program.replace("sort", "items"), "9");
    assert_eq!(user.main_bytes, control.main_bytes);
    assert_eq!(
        user.shared_return_bytes,
        std::mem::size_of::<Value>() as u64
    );
    let primitive = run(&program.replace("bag.sort()", "xs.sort()"), "3");
    assert_eq!(primitive.shared_return_bytes, 0);
}

#[test]
fn rest_patterns_work_with_or_without_a_fallback_and_keep_the_original_snapshot() {
    let src = r#"import std.stats.count
fn main() -> Result[Unit, IoError] uses [console.write]:
    let scores = [2, 3, 5, 7]
    var low, ..middle, high = scores
    middle[0] = 9
    let ..all = scores
    let ..front, last = scores
    let first, .._ = scores
    let a, ..empty, b = [1, 2]
    let .._, tail = scores
    let original = all[1]
    let updated = middle[0]
    let n = 10 * count(front) + count(empty)
    return runtime.out.write("{low} {high} {original} {updated} {last} {first} {tail} {n}")"#;
    let expected = "2 7 3 9 7 2 7 30";
    run(src, expected);
    run(
        &src.replace("high = scores", "high = scores else return Err(\"short\")"),
        expected,
    );
    let display = Script::parse(src)
        .unwrap()
        .typed_entry()
        .unwrap()
        .to_string();
    assert!(
        display
            .lines()
            .any(|s| s.contains("..%") && s.contains(" = unpack ")),
        "{display}"
    );
    let short = src.replace("high = scores", "high = [7]");
    assert_eq!(measured(&short).0.unwrap_err(), "4 pattern.arity");
}

#[test]
fn rest_only_propagates_none_and_err_and_accepts_empty_successes() {
    let src = r#"import std.stats.count
fn copy(input: Option[List[int]]) -> Option[List[int]]:
    let ..xs = input else return
    return Some(xs)

fn main() -> Result[Unit, IoError] uses [console.write]:
    let rows = copy(INPUT) else return runtime.out.write("missing")
    return runtime.out.write(count(rows) -> str)"#;
    for (input, expected) in [("None", "missing"), ("Some([])", "0"), ("Some([3,5])", "2")] {
        let program = src.replace("INPUT", input);
        run(&program, expected);
        run(
            &program
                .replace("Option[List[int]]", "Result[List[int], str]")
                .replace("Some(", "Ok(")
                .replace("None", r#"Err("bad")"#),
            expected,
        );
    }

    // A successful Some([]) has no failure variant for a short match to
    // propagate. The programmer must supply an explicit fallback.
    let short = src
        .replace("INPUT", "Some([])")
        .replace("let ..xs", "let first, ..xs");
    assert!(Script::parse(&short)
        .err()
        .unwrap()
        .starts_with("3 type.pattern_fallback "));
    run(
        &short.replacen("input else return", "input else return None", 1),
        "missing",
    );
}

#[test]
fn tuple_destinations_infer_distinct_writes_without_changing_the_original() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let original = ({}, [], 7, {}, [])
    let snapshot = original
    var counts, words, n, names, ids = snapshot
    counts["x"] = n
    words.push!("open")
    names["x"] = words[0]
    ids.push!(counts["x"])
    let old, saved, _, other, empty = original
    if "x" in old or "x" in other or saved != [] or empty != []:
        return Err("snapshot changed")
    let word = names["x"]
    let number = ids[0]
    return runtime.out.write("{word} {number}")"#;
    run(source, "open 7");
    run(
        &source.replace(" = snapshot", " = ({}, [], 7, {}, [])"),
        "open 7",
    );
    let conflict = source.replace(
        "ids.push!",
        "if false:\n        counts[\"x\"] = \"bad\"\n    ids.push!",
    );
    let err = Script::parse(&conflict).err().unwrap();
    assert!(err.contains("type.dict_conflict counts"), "{err}");
}

#[test]
fn unpacked_empty_lists_preserve_zero_trip_reads_and_can_seed_a_copy() {
    run(
        r#"import std.stats.count
fn main() -> Result[Unit, IoError] uses [console.write]:
    let items, label = ([], "still empty")
    var other = items
    other.push!("x")
    for item in items:
        return Err("loop")
    if 1 in items or count(items.sort()) != 0:
        return Err("read")
    let value = items.get(0) else return runtime.out.write(label)
    return Err("present")"#,
        "still empty",
    );
}

#[test]
fn empty_get_uses_the_fallback_type_but_still_evaluates_the_key() {
    let source = r#"fn index(i: int) -> int:
    let keys = [0]
    return keys[i]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let empty = []
    let text = empty.get(index(0)) else "missing"
    let flag = [].get(0) else false
    let count = {}.get("x") else 7
    if flag:
        return Err("unexpected value")
    return runtime.out.write("{text} {count}")"#;
    run(source, "missing 7");
    run(&source.replace("empty.get", "[].get"), "missing 7");
    let bad = source.replace("index(0)", "index(1)");
    assert!(measured(&bad).0.unwrap_err().contains("bounds.index"));
}

#[test]
fn empty_dict_get_keeps_the_key_and_takes_its_type_from_the_caller() {
    let source = r#"fn key(i: int) -> str:
    let keys = ["missing"]
    return keys[i]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let d, i = ({}, 0)
    let option: Option[int] = d.get("a")
    let n = option else 7
    let text = d.get(key(i)) else "missing"
    let value = d.get("b") else return runtime.out.write("{text} {n}")
    return Err("present")"#;
    run(source, "missing 7");
    for pair in [r#"d.get("a"), Some(7)"#, r#"Some(7), d.get("a")"#] {
        let rows = source.replace(
            "let n = option",
            &format!("let rows = [{pair}]\n    let n = rows[0]"),
        );
        run(&rows, "missing 7");
    }
    let bad_key = source.replace("key(i)", "key(1)");
    assert!(measured(&bad_key).0.is_err());
    let direct = source.replace(r#"d.get("a")"#, r#"d["a"]"#);
    assert!(measured(&direct).0.unwrap_err().contains("bounds.index"));
    let guarded = source.replace(
        r#"return Err("present")"#,
        r#"if value[0] + 1 > 0:
        return Err("unreachable")
    return Err("present")"#,
    );
    run(&guarded, "missing 7");
}

#[test]
fn tuple_rows_take_context_from_both_sides_and_keep_order() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    var values = {}
    values["key"] = 9
    let rows = [({}, ["word"]), (values, [])]
    let a, b = rows[0]
    let c, d = rows[1]
    let selected = if "key" in a: (a, b) else: (c, d)
    let data, labels = selected
    if labels != []:
        return Err("bad order")
    let n = data["key"]
    let word = b[0]
    return runtime.out.write("{word} {n}")"#;
    run(source, "word 9");
    run(
        &source
            .replace(
                r#"({}, ["word"]), (values, [])"#,
                r#"(values, []), ({}, ["word"])"#,
            )
            .replace("a, b = rows[0]", "a, b = rows[1]")
            .replace("c, d = rows[1]", "c, d = rows[0]"),
        "word 9",
    );
}

#[test]
fn tuple_rest_only_requires_the_middle_fields_to_share_a_type() {
    let src = r#"import std.stats.sum
fn main() -> Result[Unit, IoError] uses [console.write]:
    let label, ..middle, active = ("prices", 2, 4, true)
    if active:
        let subtotal = sum(middle)
        return runtime.out.write("{label} {subtotal}")
    return runtime.out.write("disabled")"#;
    run(src, "prices 6");
    run(&src.replace("2, 4, ", ""), "prices 0");
    run(
        &src.replace(
            r#"("prices", 2, 4, true)"#,
            r#"Some(("prices", 2, 4, true)) else return Err("none")"#,
        ),
        "prices 6",
    );
    let mixed = Script::parse(&src.replace("2, 4", r#"2, "4""#)).unwrap_err();
    assert_eq!(mixed, "3 type.rest_type field 3 expected int got str");
}

#[test]
fn each_resolves_the_generic_result_before_processing_any_rows() {
    let source = r#"import std.stats.count
type Outcome = Result[int, str]
type Rows = List[List[Outcome]]
type Item = T

agg head[T](item: T) -> Item:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

fn extract(rows: Rows) -> Result[List[int], str]:
    let ys = each head in rows else return
    return Ok(ys)

fn main() -> Result[Unit, IoError] uses [console.write]:
    let answer: int
        match extract(INPUT):
            Ok(.xs) => count(xs)
            Err(.reason) => if reason == "bad": -1 else: -2
    return runtime.out.write(answer -> str)"#;
    for (input, expected) in [
        ("[]", "0"),
        ("[[Ok(3)], [Ok(5)]]", "2"),
        // Calling head on the last row would fail with bounds.index.
        (r#"[[Ok(3)], [Err("bad")], []]"#, "-1"),
    ] {
        run(&source.replace("INPUT", input), expected);
    }
    let nested = source
        .replace(
            "type Outcome = Result[int",
            "type Answer = Result[int, str]\ntype Outcome = Result[Answer",
        )
        .replace("Result[List[int]", "Result[List[Answer]")
        .replace("INPUT", r#"[[Ok(Err("inner"))], [Ok(Ok(3))]]"#);
    run(&nested, "2");
}

#[test]
fn each_uses_the_lexical_item_type_and_only_unwraps_a_direct_guard() {
    let source = r#"import std.stats.count
type Outcome = Result[int, str]
agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

agg pair[T](item: T) -> List[T]:
    var rows: List[List[T]] = []
    each:
        rows.push!([item])
    let a, b = each head in rows else return []
    return [a, b]

fn box(value: Outcome) -> List[Outcome]:
    return [value]

fn main() -> Result[Unit, IoError] uses [console.write]:
    let input: List[Outcome] = [Err("bad"), Ok(3)]
    let rows = each box in input
    let a, b = each head in rows else [0, 0]
    let saved = each head in rows
    let n = 100 * count(pair(input)) + 10 * count(saved) + a + b
    return runtime.out.write(n -> str)"#;
    run(source, "220");
    run(&source.replace(r#"[Err("bad"), Ok(3)]"#, "[]"), "0");
    let grouped = source.replace(
        "each head in rows else return []",
        "(each head in rows) else return []",
    );
    run(&grouped, "220");

    // An unused literal needs no item type. It still costs a binding.
    let immutable = source.replace("let rows = each", "let unused = {}\n    let rows = each");
    run(&immutable, "220");

    // Keep checking guard discovery when a tuple field has no element type.
    // The known return type of box still determines this guard.
    let dynamic = source.replace(
        "let rows = each",
        "let unused = ({}, 1)\n    let rows = each",
    );
    run(&dynamic, "220");
    let explicit = dynamic.replace("let rows = each", "let rows: List[List[Outcome]] = each");
    run(&explicit, "220");
}

#[test]
fn each_substitutes_the_callers_item_across_source_only_locals() {
    let src = r#"import std.stats.count
type Item = T
type Row = List[Result[int, str]]
agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

agg nest[T](x: T) -> List[List[Item]]:
    var out: List[List[T]] = []
    each:
        out.push!([x])
    return out

fn main() -> Result[Unit, IoError] uses [console.write]:
    let input: Row = [Err("bad"), Ok(3)]
    let first, ..rest = each head in nest(input) else [0]
    let n = count(rest)
    return runtime.out.write(n -> str)"#;
    run(src, "0");
    for expr in ["nest(input)", "rows"] {
        let body = src
            .replace(
                "let first, ..rest",
                "let unused = {}\n    let rows = nest(input)\n    let first, ..rest",
            )
            .replace("in nest(input) else", &format!("in {expr} else"));
        for (input, expected) in [
            (r#"[Err("bad"), Ok(3)]"#, "0"),
            ("[]", "0"),
            ("[Ok(2), Ok(3)]", "1"),
        ] {
            let source = body.replace(r#"[Err("bad"), Ok(3)]"#, input);
            let program = Script::parse(&source).unwrap();
            assert_eq!(program.run(&[], |_| unreachable!()).unwrap(), expected);
        }
    }

    // An unknown inner variable must not resolve to the outer list. A
    // declaration is needed when the source really has no static shape.
    let shadowed = src
        .replace(
            "let first, ..rest",
            "if true:\n        let input = {}\n        let first, ..rest",
        )
        .replace("let n = count(rest)", "let n = 0");
    let error = Script::parse(&shadowed).unwrap_err();
    assert!(error.contains("type.each_source"), "{error}");
}

#[test]
fn each_with_else_charges_the_first_error_and_skips_later_elements() {
    let program = r#"fn convert(row: List[int]) -> Result[int, List[int]]:
    if row[0] == 0:
        return Err(row)
    return Ok(row[1])

fn guarded(rows: List[List[int]]) -> Result[List[int], List[int]]:
    let items = each convert in rows else return
    return Ok(items)

fn main() -> Result[Unit, IoError] uses [console.write]:
    let nums = guarded([[0, 5], [1]]) else [7]
    let first = nums[0]
    return runtime.out.write("{first}")"#;
    run(program, "7");
    run(&program.replace("[[0, 5], [1]]", "[[1, 5], [1, 6]]"), "5");
}

#[test]
fn dictionary_comprehensions_bind_only_the_row_and_restore_shadowed_names() {
    let program = r#"fn wrap(dummy: Unit, n: int) -> int:
    return n

fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [1]
    var n = 20
    let state = {for n in [5, 7]: last "a" => wrap(xs.push!(n), n)}
    n = n + 1
    let x = xs[1]
    let y = state["a"]
    return runtime.out.write("{x} {y} {n}")"#;
    run(program, "5 7 21");
}

const VALUE_LOOP: &str = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let selected: int
        while true limit 1:
            break 7
        else: 3
    return runtime.out.write("{selected}")"#;

#[test]
fn value_loop_budget_counts_the_header_once_on_every_exit() {
    for (from, to, result, steps) in [
        ("limit 1", "limit 1", "7", 12),
        (" limit 1", "", "7", 11),
        ("true", "false", "3", 12),
        ("limit 1", "limit 0", "3", 10),
        ("break 7", "continue", "3", 13),
        ("break 7", "return runtime.out.write(\"ok\")", "ok", 9),
    ] {
        let source = VALUE_LOOP.replace(from, to);
        assert_eq!(run(&source, result).steps, steps, "{source}");
    }
    let fallback = VALUE_LOOP.replace("true", "false").replace(
        "else: 3",
        "else:\n            let initial = 1\n            initial + 2",
    );
    assert_eq!(run(&fallback, "3").steps, 16);
    let statement = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    while true limit 1:
        break
    else: 3
    return runtime.out.write("ok")"#;
    assert_eq!(run(statement, "ok").steps, 9);
    assert_eq!(run(&statement.replace("true", "false"), "ok").steps, 10);
}

#[test]
fn value_loop_errors_keep_the_physical_test_limit_body_and_else_lines() {
    let source = VALUE_LOOP.replace("        while", "\n        while");
    for (from, to, error, steps) in [
        ("true", "1 // 0 > 0", "4 runtime.division_by_zero", 9),
        ("limit 1", "limit -1", "4 type.expected int in 0..", 4),
        ("break 7", "break 1 // 0", "5 runtime.division_by_zero", 10),
        ("break 7", "continue", "6 runtime.division_by_zero", 11),
    ] {
        let code = source.replace(from, to).replace("else: 3", "else: 1 // 0");
        let (result, usage) = measured(&code);
        assert_eq!(result.unwrap_err(), error, "{code}");
        assert_eq!(usage.steps, steps, "{code}");
    }
}

#[test]
fn early_breaks_in_initializers_cannot_escape_the_step_limit() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    for outer in 0..4:
        for i in 0..65000:
            let local: int
                while true limit 1:
                    break i
                else: 0
    return runtime.out.write("ok")"#;
    assert_eq!(run(&source.replace("65000", "5"), "ok").steps, 188);
    let (result, usage) = measured(source);
    assert_eq!(result.unwrap_err(), "6 limit.steps");
    assert_eq!(usage.steps, 2_000_000);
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
fn records_and_variants_charge_their_contents_as_constructed_values() {
    struct Capture<'a>(&'a mut Option<MemoryFailure>);
    impl FileHost for Capture<'_> {
        fn report_run(&mut self, usage: Usage, failure: Option<MemoryFailure>) {
            assert!(self.0.is_none());
            assert_eq!(
                failure.unwrap().remaining_bytes + usage.main_bytes,
                64 << 20
            );
            *self.0 = failure;
        }
        fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
            unreachable!()
        }
    }

    let template = r#"type Bag:
    values: List[int]
type Packet:
    Empty
    Packed(values: List[int])
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs: List[int] = []
    for k in 0..1024:
        xs.push!(k)
    for i in 0..1300:
        let item: CONSTRUCTOR
    return runtime.out.write("unexpected")"#;
    for constructor in [
        "Bag = Bag(xs)",
        "Bag\n            values: xs",
        "Packet = Packed(xs)",
        "Option[List[int]] = Some(xs)",
        "Result[List[int], str] = Ok(xs)",
        "Result[str, List[int]] = Err(xs)",
    ] {
        let program = Script::parse(&template.replace("CONSTRUCTOR", constructor)).unwrap();
        let (mut interpreted, mut typed) = (None, None);
        let a = program.run_with_host(&[], Capture(&mut interpreted));
        let b = program.run_typed_with_host(&[], Capture(&mut typed));
        assert_eq!(a, b, "{constructor}");
        assert!(a.unwrap_err().ends_with("limit.memory"));
        assert_eq!(interpreted, typed, "{constructor}");
        let failure = interpreted.unwrap();
        assert_eq!(failure.operation, "value", "{constructor}");
        assert_eq!(failure.component, "int", "{constructor}");
    }
}

#[test]
fn rejected_payloads_and_overridden_fields_do_not_keep_a_list_alive() {
    let recover = r#"fn fail(xs: List[int]) -> Result[Unit, List[int]]:
    return Err(xs)
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [0]
    for i in 0..1080:
        let _ = fail(xs) else xs.push!(i)
    return runtime.out.write("ok")"#;
    let early = r#"fn fail(xs: List[int]) -> Result[Unit, List[int]]:
    return Err(xs)
fn recover() -> Unit:
    var xs = [0]
    let _ = fail(xs) else return xs.push!(1)
    return ()
fn main() -> Result[Unit, IoError] uses [console.write]:
    let _ = recover()
    return runtime.out.write("ok")"#;
    let replace = r#"type Bag:
    values: List[int]
fn fresh(dummy: Unit) -> List[int]:
    return []
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [0]
    for i in 0..1520:
        let _ = Bag(..Bag(xs), values: fresh(xs.push!(i)))
    return runtime.out.write("ok")"#;
    for code in [recover, early, replace] {
        assert_eq!(run(code, "ok").detach_bytes, 0, "{code}");
    }
}

#[test]
fn a_retained_field_still_owns_its_snapshot_during_argument_evaluation() {
    let code = r#"import std.stats.count
type Bag:
    values: List[int]
    label: int
fn label(dummy: Unit) -> int:
    return 17
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = [0]
    let bag = Bag(..Bag(xs, 0), label: label(xs.push!(1)))
    let n = count(bag.values)
    let m = count(xs)
    return runtime.out.write("{n} {m}")"#;
    assert!(run(code, "1 2").detach_bytes > 0);
}

#[test]
fn default_comprehensions_never_overwrite_an_argument_or_result() {
    let source = r#"fn pick(d: Dict[str, List[int]] = {for n in [7]: last "a" => [n]}, alt: Dict[str, List[int]] = {for m in [8]: last "a" => [m, m]}) -> int:
    return d["a"][0]

fn main() -> Result[Unit, IoError] uses [console.write]:
    let first = pick()
    let named = pick(alt: {for x in [9]: last "a" => [x]})
    let given = pick({for x in [4]: last "a" => [x]})
    let both = pick(alt: {for x in [9]: last "a" => [x]}, d: {for x in [3]: last "a" => [x]})
    return runtime.out.write("{first} {named} {given} {both}")"#;
    run(source, "7 7 4 3");
    let script = Script::parse(source).unwrap();
    let plan = script.typed("pick").unwrap();
    assert_eq!(plan.result_slot(), 2);
    for (i, name) in ["d", "alt", "result"].iter().enumerate() {
        assert_eq!(&plan.slots()[i].name, name);
    }
    assert_eq!(plan.call(vec![]).unwrap(), Value::Int(7));
    let dict = Value::Dict(vec![].into());
    let error = plan
        .call(vec![dict.clone(), dict.clone(), dict])
        .unwrap_err();
    assert!(error.ends_with("call.arity"), "{error}");
}

#[test]
fn a_method_default_can_read_earlier_parameters_and_keep_its_receiver() {
    let source = r#"type Seat:
    value: int
fn Seat.lookup(n: int, names: Dict[str, int] = {for i in [n]: last "key" => i}, extra: int = names["key"]) -> int where result > 0:
    return self.value + extra
fn main() -> Result[Unit, IoError] uses [console.write]:
    let seat = Seat(10)
    let first = seat.lookup(3)
    let second = seat.lookup(4, extra: 7)
    return runtime.out.write("{first} {second}")"#;
    run(source, "13 17");
}

#[test]
fn rejected_aggregate_items_name_the_declared_type_before_charging_first() {
    let src = r#"type Score = int in 0..=9
type Row = List[Score]
agg total(item: Score) -> int:
    var n = 0
    each:
        n = n + item
    return n
fn main() -> Unit:
    let _ = total([1, 10])
    return ()"#;
    for (ty, source) in [
        ("Score", src.to_owned()),
        (
            "Row",
            src.replace("item: Score", "item: Row")
                .replace("n + item", "n + item[0]")
                .replace("[1, 10]", "[[1], [10]]"),
        ),
    ] {
        let (output, usage) = measured(&source);
        assert_eq!(output.unwrap_err(), format!("3 type.expected {ty}"));
        assert_eq!(usage.list_bindings, 0);
    }
}

#[test]
fn a_rejected_list_is_not_a_binding() {
    let (result, usage) = measured(
        r#"type Score = int in 0..=9
fn firstValue(xs: List[Score]) -> int:
    return xs[0]
fn main() -> Unit:
    let _ = firstValue([10])
    return ()"#,
    );
    assert_eq!(result.unwrap_err(), "2 type.expected List[Score]");
    assert_eq!(usage.list_bindings, 0);
}

#[test]
fn failed_writeback_and_record_construction_point_to_the_same_source_line() {
    let update = r#"type Score = int in 0..=9
type Board = List[List[Score]]
fn main() -> Result[Unit, IoError] uses [console.write]:
    var grid: Board = [[1, 2]]
    edit grid[0] as row:
        row[1] = 10
    else:
        return Err("missing")
    return runtime.out.write("unexpected")"#;
    let record = r#"type Bag:
    values: List[int]
fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs: List[int] = []
    for k in 0..1024:
        xs.push!(k)
    for i in 0..1300:
        let bag: Bag
            values: xs
    return runtime.out.write("unexpected")"#;
    for (source, expected) in [
        (update, "5 type.expected Board"),
        (record, "9 limit.memory"),
    ] {
        assert_eq!(measured(source).0.unwrap_err(), expected);
    }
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

#[test]
fn zipped_dictionaries_preserve_key_value_pairs_between_other_columns() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [console.write]:
    let first = {for n in [2, 1]: last "a{n}" => n}
    let second = {for n in [9, 7, 5]: last "b{n}" => [n, n + 1]}
    var text = ""
    for i, key, value, add, name, pair in 1.., first, [11, 13, 17], second:
        let end = pair[1]
        text = text + "{i} {key} {value} {add} {name} {end}."
    return runtime.out.write(text)"#;
    run(source, "1 a2 2 11 b9 10.2 a1 1 13 b7 8.");
}

#[test]
fn collected_rows_bind_adjacent_dictionaries_and_stop_at_an_empty_source() {
    let source = r#"import std.stats.count

fn main() -> Result[Unit, IoError] uses [console.write]:
    let left = {for n in [2, 1]: last "a{n}" => n}
    let right = {for n in [9, 7, 5]: last "b{n}" => [n, n + 1]}
    let sums: List[int]
        for name, x, key, row in left, right:
            x + row[0]
    let totals = {for key, value, i in left, 10..: last key => value + i}
    let empty: List[int] = []
    let none: List[int]
        for name, a, b, key, c in left, empty, right:
            a + b + c[0]
    let size = count(none)
    let first = sums[0]
    let second = sums[1]
    let a = totals["a1"]
    return runtime.out.write("{first} {second} {a} {size}")"#;
    run(source, "11 8 12 0");
}
#[test]
fn a_generic_item_is_opaque_until_a_result_type_is_visible() {
    let source = r#"agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

agg pair[T](item: T) -> int:
    let p = first else return 0
    let a, b = each head in [[p], [p]] else return 0
    return 1

fn value(n: int) -> Result[int, str]:
    return Err("bad")

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(pair([value(1)]) -> str)"#;
    // T is opaque here, even when the caller supplied an Err as data.
    run(source, "1");
    let single = source.replace("let a, b =", "let values =");
    assert!(Script::parse(&single)
        .unwrap_err()
        .contains("type.each_source"));
    // A concrete Result in the same position makes both guards propagate.
    for body in [source, &single] {
        let concrete = body.replace("agg pair[T](item: T)", "agg pair(item: Result[int, str])");
        run(&concrete, "0");
    }
}

#[test]
fn absent_values_borrow_only_real_context_and_keep_sibling_constraints() {
    let src = r#"type Score = int in 0..=4
type Row = List[Score]
fn main() -> Result[Unit, IoError] uses [console.write]:
    let xs: Row = [1, 2, 3]
    let tagged: (Row, Option[int]) = (xs, None)
    var row, _ = tagged
    row[0] = 4
    return runtime.out.write(row.to_json())"#;
    run(src, "[4,2,3]");
    let error = measured(&src.replace(" = 4", " = 5")).0.unwrap_err();
    assert!(error.ends_with("type.expected List[Score]"));
    for (value, expected) in [
        ("[None, Some(1), None]", "[null,1,null]"),
        ("[Some(1), None]", "[1,null]"),
        ("if true: None else: Some(1)", "null"),
        ("if true: Some(1) else: None", "1"),
        ("None.to_json()", r#""null""#),
    ] {
        run(&format!("fn main() -> Result[Unit, IoError] uses [console.write]:\n    let x = {value}\n    return runtime.out.write(x.to_json())"),expected);
    }
    for value in ["None", "(None)", "[None, None]", "if true: None else: None"] {
        let source = format!("fn f() -> int:\n    let x = {value}\n    return 0");
        assert!(Script::parse(&source)
            .err()
            .unwrap()
            .starts_with("2 type.option_annotation "));
    }
    run("fn main() -> Result[Unit, IoError] uses [console.write]:\n    let None = 1\n    let x = None\n    return runtime.out.write(x -> str)","1");
}

#[test]
fn short_payloads_require_an_explicit_exit_even_in_dead_code() {
    for wrapper in ["Option[Rows]", "Result[Rows, str]"] {
        for pattern in ["first, ..rest", "..rest, last", "first, last"] {
            let src=format!("type Rows = List[int]\nfn copy(xs: {wrapper}) -> {wrapper}:\n    if false:\n        let {pattern} = xs else return\n    return xs");
            assert!(Script::parse(&src)
                .err()
                .unwrap()
                .starts_with("4 type.pattern_fallback "));
        }
    }
    let tuple = r#"fn pick(xs: Option[(int, int)]) -> Option[int]:
    let first, last = xs else return
    return Some(first)
fn main() -> Result[Unit, IoError] uses [console.write]:
    let n = pick(Some((2, 3))) else return runtime.out.write("none")
    return runtime.out.write(n -> str)"#;
    run(tuple, "2");
    let explicit = r#"fn pick(xs: Result[List[int], str]) -> Result[int, str]:
    let first, ..rest = xs else return Err("short")
    return Ok(first)
fn main() -> Result[Unit, IoError] uses [console.write]:
    let n = pick(Ok([])) else return runtime.out.write("short")
    return runtime.out.write(n -> str)"#;
    run(explicit, "short");
}

#[test]
fn direct_record_arguments_observe_each_update_and_keep_old_snapshots() {
    let source = r#"type Entry:
    score: int
    enabled: bool

fn first(rows: List[Entry]) -> int:
    return rows[0].score

fn main() -> Result[Unit, IoError] uses [console.write]:
    var rows = [Entry(2, true)]
    let old = rows
    let a = first((rows))
    rows[0] = Entry(7, false)
    let b = first(rows: rows)
    let c = first(old)
    return runtime.out.write("{a} {b} {c}")"#;
    let usage = run(source, "2 7 2");
    assert_eq!(usage.list_bindings, 3);
    assert!(usage.shared_read_bytes > 0);
    // Text fields still require a full read.
    let mixed = r#"type Entry:
    score: int
    name: str
fn first(rows: List[Entry]) -> int:
    return rows[0].score
fn main() -> Result[Unit, IoError] uses [console.write]:
    let rows = [Entry(2, "Ada")]
    let a = first(rows)
    return runtime.out.write("{a}")"#;
    assert_eq!(run(mixed, "2").shared_read_bytes, 0);
}
