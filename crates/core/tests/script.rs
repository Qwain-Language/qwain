use qwain_core::script::{Script, Value};

const CUP: &str = include_str!("../../../examples/quasimodo/tournament.qwain");
const JOURNAL: &str = include_str!("../../../examples/quasimodo/cup.txt");
const REPORT: &str = include_str!("../../../examples/quasimodo/expected.txt");

fn play(script: &Script, input: &str) -> String {
    let lines = input.lines().map(|s| Value::Str(s.into())).collect();
    let result = script.call("tournament", vec![Value::List(lines)]).unwrap();
    let Value::Str(report) = result else { panic!() };
    report
}

#[test]
fn the_unedited_tournament_executes_without_host_access() {
    let script = Script::parse(CUP).unwrap();
    assert_eq!(script.function_count(), 22);
    let cases = script.test().unwrap();
    assert_eq!(cases.len(), 28);
    assert!(cases.iter().all(|c| c.passed()));
    assert_eq!(
        cases
            .iter()
            .filter(|c| c.function == "Team.revise!")
            .count(),
        2
    );
    assert_eq!(play(&script, JOURNAL), REPORT.replace("\r\n", "\n"));
    let tie = include_str!("../../../examples/quasimodo/tie.txt");
    let expected = include_str!("../../../examples/quasimodo/tie-expected.txt");
    assert_eq!(play(&script, tie), expected.replace("\r\n", "\n"));
}

#[test]
fn default_values_do_not_split_ranges_or_return_types() {
    let s = Script::parse(
        "fn f(n: int in 1..=4 = 2, label: str = \"a -> b\") -> str:\n\treturn \"{label} {n}\"\n",
    )
    .unwrap();
    assert_eq!(s.call("f", vec![]).unwrap(), Value::Str("a -> b 2".into()));
    assert!(s.call("f", vec![Value::Int(5)]).is_err());
    assert!(Script::parse("type N = int in 1..==4\nfn f(n: N) -> int:\n\treturn n\n").is_err());
}

#[test]
fn unit_main_and_aliased_main_can_finish_without_host_effects() {
    for src in [
        "fn main() -> Unit:\n\treturn ()",
        "type Done = Result[Unit, IoError]\nfn main() -> Done:\n\treturn Ok(())",
    ] {
        let s = Script::parse(src).unwrap();
        assert_eq!(s.run(&[], |_| panic!("unexpected read")).unwrap(), "");
    }
}

#[test]
fn each_unwraps_a_result_behind_an_alias() {
    let source = CUP.replace(
        "fn parse_score(raw: str) -> Result[Score, InputError]:",
        "type Mark = Result[Score, InputError]\nfn parse_score(raw: str) -> Mark:",
    );
    assert_ne!(source, CUP);
    let script = Script::parse(&source).unwrap();
    assert_eq!(play(&script, JOURNAL), REPORT.replace("\r\n", "\n"));
}

#[test]
fn input_limits_apply_to_pure_calls_and_recursive_types() {
    let script = Script::parse("fn echo(text: str) -> str:\n    return text\n").unwrap();
    let huge = Value::Str("x".repeat(1_048_577));
    assert!(script
        .call("echo", vec![huge])
        .unwrap_err()
        .contains("limit.text"));
    let circular = "type Pair = (Pair, Pair)\nfn f(p: Pair) -> Pair:\n    return p\n";
    assert!(Script::parse(circular)
        .err()
        .unwrap()
        .contains("limit.type_depth"));
}

#[test]
fn changing_the_source_changes_both_the_example_and_the_medals() {
    let changed = CUP.replace(
        "total > other_total or (total == other_total and peak > other_peak)",
        "total > other_total",
    );
    let script = Script::parse(&changed).unwrap();
    let cases = script.test().unwrap();
    let failures = cases.iter().filter(|c| !c.passed()).collect::<Vec<_>>();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].function, "leads");
    assert_eq!(failures[0].actual, Value::Bool(false));
    let report = play(&script, JOURNAL);
    let (unchanged, final_table) = report.split_once("Итоговый зачёт").unwrap();
    assert_eq!(
        unchanged,
        REPORT
            .replace("\r\n", "\n")
            .split_once("Итоговый зачёт")
            .unwrap()
            .0
    );
    assert!(final_table.contains("2. Волна — 183 (лучший тур 92) · серебро"));
    assert!(final_table.contains("3. Маяк — 183 (лучший тур 94) · бронза"));
}

#[test]
fn contracts_and_expected_state_are_live_even_when_the_return_value_matches() {
    let change = CUP.replace("attempts: self.attempts - 1", "attempts: self.attempts");
    let rows = Script::parse(&change).unwrap().test().unwrap();
    let miss = rows.iter().find(|r| !r.passed()).unwrap();
    assert_eq!(miss.function, "Team.revise!");
    assert_eq!(miss.expected, miss.actual);
    assert_ne!(miss.expected_receiver, miss.actual_receiver);
    let violation = CUP.replace("attempts: self.attempts - 1", "attempts: self.attempts + 1");
    assert!(Script::parse(&violation)
        .unwrap()
        .test()
        .unwrap_err()
        .contains("contract.failed Team.revise!"));
}

#[test]
fn edit_keeps_arbitrary_team_names_as_data() {
    let program = Script::parse(CUP).unwrap();
    let report = play(
        &program,
        "лист|{unknown} # Q|1,1,1|2,2,2|3,3,3\nспор|{unknown} # Q|2|9,9,9",
    );
    assert!(report.contains("2. {unknown} # Q — принято, сумма 5 → 12"));
}

#[test]
fn no_tournament_symbols_are_needed_for_another_program() {
    let code = r#"import std.stats.count
import std.text.join

type Chunk = int in 1..=4
fn summarize(items: List[str], n: Chunk = 2) -> str:
    examples:
        ["x", "y"] => "2 # x + y"
        (["a", "b", "c"], 1) => "3 # a"

    let number = count(items)
    let text = join(items[0..n], " + ")
    return "{number} # {text}" # outside the string
"#;
    let s = Script::parse(&code.replace('\n', "\r\n")).unwrap();
    assert!(s.test().unwrap().iter().all(|r| r.passed()));
    assert!(s
        .call("summarize", vec![Value::List(vec![].into()), Value::Int(5)])
        .unwrap_err()
        .contains("type.expected Chunk"));
}

#[test]
fn data_errors_propagate_without_reading_or_printing_anything_in_test_mode() {
    let program = Script::parse(CUP).unwrap();
    let no_access = program.call("main", vec![]).unwrap_err();
    assert!(no_access.contains("effect.runtime_scope"));
    let mut reads = vec![];
    let result = program
        .run(&[], |path| {
            reads.push(path.to_owned());
            Err("blocked".into())
        })
        .unwrap_err();
    assert_eq!(reads, ["cup.txt"]);
    assert!(result.contains("blocked"));
    let report = program
        .run(&["other.txt".into()], |path| {
            assert_eq!(path, "other.txt");
            Ok(JOURNAL.replace('\n', "\r\n").replace("\r\r\n", "\r\n"))
        })
        .unwrap();
    assert_eq!(report, REPORT.replace("\r\n", "\n"));
}

#[test]
fn conversion_errors_and_empty_each_keep_their_types() {
    let s = Script::parse(
        r#"fn parse(x: str) -> Result[int, ConvertError]:
    examples:
        "01" => Err(InvalidInteger)
        "123" => Ok(123)
    return x -> int
fn values(xs: List[str]) -> Result[List[int], ConvertError]:
    examples:
        [] => Ok([])
        ["1", ""] => Err(InvalidInteger)
    let ns = each parse in xs else return
    return Ok(ns)
"#,
    )
    .unwrap();
    assert_eq!(s.test().unwrap().iter().filter(|c| c.passed()).count(), 4);
}

#[test]
fn invalid_slice_assignments_fail_at_the_index_before_writing() {
    let code =
        "fn f(xs:List[int]) -> List[int]:\n\tvar copy = xs\n\tcopy[1..0] = []\n\treturn copy";
    let args = vec![Value::List(vec![Value::Int(5)].into())];
    let s = Script::parse(code).unwrap();
    assert_eq!(s.call("f", args.clone()).unwrap(), args[0]);
    for (range, err) in [
        ("0..=-1", "bounds.slice"),
        ("2..0", "bounds.slice"),
        ("0..1", "slice.length"),
    ] {
        let s = Script::parse(&code.replace("1..0", range)).unwrap();
        assert!(s.call("f", args.clone()).unwrap_err().contains(err));
    }
}
