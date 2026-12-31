use std::io::Write;
use std::process::{Command, Stdio};

const BOUNDARY: &str = include_str!("../../../examples/shop/boundary.qw");

#[test]
fn spread_reports_real_field_errors_and_forbids_an_accidental_override() {
    let input = |extra: &str, ty: &str, missing: &str| {
        format!(
        "type Data:\n\tteam: str\n{extra}\ntype Appeal:\n\tline: int\n\tteam: {ty}\n{missing}\nfn attach(d: Data) -> int:\n\tlet appeal = Appeal(..d, +line: 7)\n\treturn appeal.line\n"
    )
    };
    for (source, error) in [
        (input("\tz: int\n", "str", ""), "10 name.unknown_field z"),
        (input("", "int", ""), "9 typed.spread_field team"),
        (
            input("", "str", "\tstart: int\n"),
            "10 typed.missing_field start",
        ),
    ] {
        assert!(ide(&["inspect"], &source, 2).contains(error));
    }
    let valid = input("", "str", "");
    assert!(ide(&["inspect"], &valid, 0).contains(r#""diagnostics":[]"#));
    let conflict = input("\tline: int\n", "str", "");
    assert!(ide(&["inspect"], &conflict, 2).contains("10 call.field_exists line"));
    assert!(ide(&["inspect"], &conflict.replace("+line", "line"), 2)
        .contains("10 call.spread_override line"));
    assert!(
        ide(&["inspect"], &valid.replace("+line", "line"), 2).contains("9 call.add_required line")
    );
    let reversed = conflict.replace("..d, +line: 7", "line: 7, ..d");
    assert!(ide(&["inspect"], &reversed, 2).contains("10 call.spread_order"));
}

fn ide(args: &[&str], source: &str, code: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qwain"))
        .arg("ide")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn failed_contract_keeps_the_triggering_row_and_exact_scalar_in_both_protocols() {
    let source = "fn size(x: int) -> int where (result >= 0, result <= 3):\n\texamples:\n\t\t0 => 0\n\t\t9007199254740993 => 1\n\treturn x";
    let frame = format!("main.qw {}\n{source}", source.len());
    for reply in [
        ide(&["test"], source, 2),
        ide(&["test", "4"], source, 2),
        ide(&["project", "test", "main.qw"], &frame, 2),
    ] {
        assert!(
            reply.contains(r#""error":"1 size contract.failed size""#),
            "{reply}"
        );
        assert!(
            reply.contains(r#""example":{"line":4,"clause":2,"actual":"9007199254740993"}"#),
            "{reply}"
        );
    }
    assert!(ide(&["test", "3"], source, 0).contains(r#""passed":[3]"#));
    let unknown = ide(&["test", "5"], source, 2);
    assert!(unknown.contains("example.unknown") && !unknown.contains("\"example\":"));
}

#[test]
fn helper_and_setup_errors_do_not_report_a_rejected_outer_result() {
    for (arg, body) in [("1", "helper(x)"), ("helper(1)", "x")] {
        let source = format!("fn helper(x: int) -> int where (result == 0):\n\treturn x\n\nfn outer(x: int) -> int:\n\texamples:\n\t\t{arg} => 0\n\treturn {body}");
        let reply = ide(&["test"], &source, 2);
        assert!(reply.contains("contract.failed helper"), "{reply}");
        assert!(reply.contains(r#""example":{"line":6}"#), "{reply}");
    }
}

#[test]
fn narrow_balances_questions_without_exposing_predictions() {
    let source = include_str!("../../../examples/shop/boundary.qw");
    let ask = |fixes: &[i32], history: &str, count: usize, code| {
        let edits = fixes
            .iter()
            .map(|n| format!("e1 total >= {n}\n"))
            .collect::<String>();
        ide(
            &["narrow", "4"],
            &format!(
                "shipping\n{} {count}\n{edits}{history}{source}",
                fixes.len()
            ),
            code,
        )
    };
    for order in [[50, 49, 48, 47], [47, 49, 50, 48]] {
        // 49 is easier to find, but it would leave three candidates on one side.
        let initial = ask(&order, "", 0, 0);
        assert_eq!(
            initial.trim(),
            r#"{"schema":"qwain.ide.selection.v1","function":"shipping","remaining":[0,1,2,3],"examples":[],"question":"48 => ?","source":null,"total":3}"#
        );
        let next = ask(&order, "5 7\n48 => ?", 1, 0);
        assert!(next.contains(r#""examples":["48 => 5"],"question":"49 => ?","source":null"#));
        let result = ask(&order, "5 7\n48 => ?0 7\n49 => ?", 2, 0);
        assert!(
            result.contains(r#""remaining":[1],"examples":["48 => 5","49 => 0"],"question":null"#)
        );
        assert!(result.contains(r#"\t\t48 => 5\n\t\t49 => 0\n\n\tif total >= 49:"#));
        assert!(result.contains(r#""total":5"#));
        let rejected = ask(&order, "5 7\n48 => ?6 7\n49 => ?", 2, 0);
        assert!(rejected.contains(
            r#""remaining":[],"examples":["48 => 5","49 => 6"],"question":null,"source":null"#
        ));
    }
    let eight = [50, 49, 48, 47, 46, 45, 44, 43];
    assert!(ask(&eight, "", 0, 0).contains(r#""question":"46 => ?""#));
    assert!(ask(&eight, "0 7\n49 => ?", 1, 2).contains("question.stale_revision"));
    assert!(
        ask(&[50, 49, 48], "5 7\n49 => ?0 7\n48 => ?", 2, 2).contains("question.stale_revision")
    );
    assert!(ask(&[49, 50, 49], "", 0, 2).contains("behavior.duplicate_repair"));
    assert!(ask(&[49, 50, 51], "", 0, 2).contains("repair.example_failed"));
}

#[test]
fn narrow_skips_partial_observations_and_never_chooses_by_position() {
    let source = include_str!("../../../examples/shop/boundary.qw");
    let ask = |third, history, count| {
        ide(
            &["narrow", "4"],
            &format!(
        "shipping\n3 {count}\ne1 total >= 50\ne1 total >= 49\ne1 {third}\n{history}{source}"
    ),
            0,
        )
    };
    let tied = ask("total > 49", "5 7\n49 => ?", 1);
    assert!(
        tied.contains(r#""remaining":[0,2],"examples":["49 => 5"],"question":null,"source":null"#)
    );
    let partial = "total >= 48 and 1 // (total - 49) < 2";
    assert!(ask(partial, "", 0).contains(r#""question":"48 => ?""#));
    let next = ask(partial, "5 7\n48 => ?", 1);
    assert!(next.contains(r#""remaining":[0,1],"examples":["48 => 5"],"question":"49 => ?""#));
}

#[test]
fn narrow_rejects_bad_counts_lengths_and_integer_answers() {
    for header in ["1 0", "9 0", "3 3", "2 18446744073709551615"] {
        assert!(ide(&["narrow", "4"], &format!("shipping\n{header}\n"), 2)
            .contains("behavior.group_size"));
    }
    for history in [
        "0 1\né",
        "0 0\n",
        "0 50\nx",
        "0 -2\nx",
        "0 x\n",
        "9223372036854775808 1\n?",
    ] {
        let data = format!("shipping\n2 1\ne1 total >= 50\ne1 total >= 49\n{history}");
        assert!(ide(&["narrow", "4"], &data, 2).contains("behavior."));
    }
}

#[test]
fn editor_offers_only_supported_comparison_targets() {
    let xor = include_str!("../../../examples/why-xor/xor.qw");
    let index = ide(&["inspect"], xor, 0);
    assert!(index.contains(r#""examples":[9,10,11,12,13],"canDistinguish":true"#));
    assert!(index.contains(r#""examples":[22,23,24],"canDistinguish":false"#));
    assert_eq!(index.matches("canDistinguish").count(), 2);
}

#[test]
fn a_threshold_in_an_import_reaches_a_caller_with_no_nearby_example() {
    let order = "import rule.charge\nfn fee(n: int) -> int:\n\texamples:\n\t\t80 => 0\n\t\t35 => 5\n\treturn charge(n)\n";
    let rule = "pub fn charge(n: int) -> int:\n\tif n > 100:\n\t\treturn 0\n\treturn 5\n";
    let data = format!(
        "fee\nrule.qw:e1 n >= 50\nrule.qw:e1 n >= 49\nshop.qw {}\n{order}rule.qw {}\n{rule}",
        order.len(),
        rule.len()
    );
    let question = ide(&["project", "distinguish", "shop.qw", "4"], &data, 0);
    assert!(question.contains(r#""example":"49 => ?""#));
}

#[test]
fn two_repairs_use_the_same_project_and_ask_only_the_caller() {
    let order = include_str!("../../../examples/packing/order.qw").replace('\n', "\r\n");
    let packing = include_str!("../../../examples/packing/packing.qw");
    let files = format!(
        "order.qw {}\n{order}packing.qw {}\n{packing}",
        order.len(),
        packing.len()
    );
    let first = "packing.qw:e1 if count == 0: 0 else: (count - 1) // capacity + 1";
    let second = "packing.qw:e1 if count in 0..capacity: count else: (count - 1) // capacity + 1";
    let query = |second: &str, code| {
        ide(
            &["project", "distinguish", "order.qw", "9"],
            &format!("quote\n{first}\n{second}\n{files}"),
            code,
        )
    };
    let prompt = query(second, 0);
    assert!(prompt.contains(r#""function":"quote","args":[2,7]"#));
    assert!(prompt.contains(r#""example":"(2, 7) => ?""#));
    assert!(!["votes", "selected", "source", "capacity", "Carriers"]
        .iter()
        .any(|key| prompt.contains(key)));
    let check = |answer: &str, shown: &str, code| {
        ide(
            &["project", "confirm", "order.qw", "9"],
            &format!(
                "quote\n{first}\n{second}\n{answer} {}\n{shown}{files}",
                shown.len()
            ),
            code,
        )
    };
    for (answer, side) in [("4", "left"), ("8", "right")] {
        let response = check(answer, "(2, 7) => ?", 0);
        assert!(response.contains(&format!(r#""selected":"{side}""#)));
        assert!(response.contains(&format!("(2, 7) => {answer}\\r\\n")));
        assert!(response.contains("import packing.boxes") && response.contains(r#""total":14"#));
        assert!(!response.contains("pub fn boxes"));
    }
    let neither = check("6", "(2, 7) => ?", 0);
    assert!(neither.contains(r#""selected":null,"source":null,"total":0"#));
    assert!(check("4", "(3, 7) => ?", 2).contains("question.stale_revision"));
    assert!(query(first, 2).contains("behavior.no_witness"));
    assert!(query("other.qw:e1 0", 2).contains("repair.outside_slice"));
    assert!(
        query("packing.qw:e1 (count + capacity - 1) // capacity", 2).contains("runtime.overflow")
    );
    assert!(query("packing.qw:e1 1", 2).contains("repair.example_failed"));
    assert!(query("packing.qw:e1", 2).contains("behavior.invalid_frame"));
}

#[test]
fn two_buffers_ask_blindly_and_confirm_one_checked_edit_or_neither() {
    let a = "# 🌌\r\n".to_owned() + &BOUNDARY.replace("> 50", ">= 50").replace('\n', "\r\n");
    let b = a.replace(">= 50", ">= 49");
    let frame = format!("shipping\n{} {}\n", a.len(), b.len());
    let query = ide(&["distinguish"], &format!("{frame}{a}{b}"), 0);
    assert!(query.contains(r#""example":"49 => ?""#));
    assert!(!query.contains("selected") && !query.contains("votes") && !query.contains("total >"));
    let check = |answer: &str, shown: &str, code| {
        ide(
            &["confirm"],
            &format!("{frame}{answer}\n{a}{b}{shown}"),
            code,
        )
    };
    for (answer, side, condition) in [("5", "left", ">= 50"), ("0", "right", ">= 49")] {
        let json = check(answer, "49 => ?", 0);
        assert!(json.contains(&format!(r#""selected":"{side}""#)));
        assert!(json.contains(&format!("49 => {answer}\\r\\n")));
        assert!(json.contains(condition) && json.contains(r#""total":4"#));
    }
    let neither = check("6", "49 => ?", 0);
    assert!(neither.contains(r#""example":"49 => 6","selected":null,"source":null,"total":0"#));
    assert!(check("5", "50 => ?", 2).contains("question.stale_revision"));
    assert!(check("9223372036854775808", "49 => ?", 2).contains("behavior.expected_integer"));
    assert!(ide(&["distinguish"], &format!("{frame}{a}{a}"), 2).contains("behavior.no_witness"));
    assert!(
        ide(&["distinguish"], &format!("{frame}{a}{b}extra"), 2).contains("behavior.invalid_frame")
    );
    for frame in [
        "shipping\n3 2\n# 🌌",
        "shipping\n0 3\nabc",
        "shipping\n65537 4\n",
        "shipping\n1 2\na",
    ] {
        assert!(ide(&["distinguish"], frame, 2).contains("behavior.invalid_frame"));
    }
}

#[test]
fn inspect_links_the_reducer_to_the_function_and_the_seed_to_the_local() {
    let src = concat!(
        "fn add(state: int, line: str) -> Result[int, IoError]:\n",
        "\treturn Ok(state)\n",
        "fn seed(x: int, y: int) -> int:\n\treturn x + y\n",
        "fn main() -> Result[Unit, IoError] uses [files.read, console.write]:\n",
        "\tlet add = 3\n",
        "\tlet total = runtime.files.fold_lines(\n",
        "\t\t\"a,b\", seed(0, add), add\n",
        "\t) else return\n",
        "\treturn runtime.out.write(\"{total}\")\n",
    );
    let binary = src
        .replace("fold_lines", "fold_bytes")
        .replace("line: str", "line: Bytes");
    for src in [src, &binary] {
        let out = ide(&["inspect"], src, 0);
        for (kind, decl, name) in [
            (
                "function",
                src.find("add(").unwrap(),
                src.rfind("add").unwrap(),
            ),
            (
                "local",
                src.find("add =").unwrap(),
                src.find("add),").unwrap(),
            ),
        ] {
            let key = format!(r#""name":"add","kind":"{kind}","definition":{decl},"#);
            let entry = out.split_once(&key).unwrap().1.split('}').next().unwrap();
            assert!(
                entry.contains(&format!(r#""rename":true,"refs":[[{name},"name"]]"#)),
                "{out}"
            );
        }
    }
}

#[test]
fn inspect_finds_edit_zip_and_rest_bindings_without_rebinding_the_inputs() {
    let src = concat!(
        "fn weighted(marks: List[int]) -> int:\n",
        "\tvar total = 0\n",
        "\tfor position, mark in 1.., marks:\n",
        "\t\ttotal = total + position * mark\n",
        "\treturn total\n",
        "fn changed(index: int) -> int:\n",
        "\tvar grid = [[1, 2]]\n",
        "\tedit grid[index] as row:\n",
        "\t\trow[0] = 3\n",
        "\telse:\n\t\treturn 0\n",
        "\tlet head, ..tail = grid[0] else return 0\n",
        "\treturn head + tail[0]\n",
    );
    let out = ide(&["inspect"], src, 0);
    for (name, read) in [
        ("marks", "marks:"),
        ("mark", "mark\n"),
        ("position", "position *"),
        ("index", "index]"),
        ("row", "row[0]"),
        ("head", "head +"),
        ("tail", "tail[0]"),
    ] {
        let offset = src.rfind(read).unwrap();
        let key = format!(r#""name":"{name}","kind":"#);
        let entry = out.split_once(&key).unwrap().1.split('}').next().unwrap();
        assert!(
            entry.contains(&format!(r#""refs":[[{offset},"name"]]"#)),
            "{out}"
        );
    }
}

#[test]
fn long_examples_keep_the_same_answer_in_both_editor_protocols() {
    let src = "fn pixels(pattern: str) -> int:\n\texamples:\n\t\t\"00000\" => 0\n\tvar count = 0\n\tfor row in 0..7:\n\t\tfor i in 0..32:\n\t\t\tif pattern == \"11111\":\n\t\t\t\tcount = count + 1\n\treturn count\n";
    for result in [
        ide(&["why", "3"], src, 0),
        ide(&["views"], &format!("@3\n{src}"), 0),
        ide(&["call"], &format!("pixels('00000')\n{src}"), 0),
    ] {
        assert!(result.contains(r#""actual":0,"status":"passed""#));
        assert!(result.contains(r#""truncated":false"#));
    }
    let pair = ide(&["compare"], &format!("@3\npixels('11111')\n{src}"), 0);
    assert!(pair.contains(r#""changed":true"#) && pair.contains(r#""actual":224"#));
    let too_long = src.replace("0..32", "0..1500");
    assert!(ide(&["views"], &format!("@3\n{too_long}"), 2).contains("why.incomplete_trace"));
}

#[test]
fn field_origins_follow_the_typed_constructor_and_the_original_bytes() {
    let src = include_str!("../../../examples/records.qw")
        .replace("\r\n", "\n")
        .replace(
            "Player(..person, +team, +score)",
            "Player(\n\t\t..person, # +extra: 1\n\t\t+team, +score: score + 0)",
        )
        .replace('\n', "\r\n");
    let reply = ide(&["inspect"], &src, 0);
    for (offset, base) in src.match_indices("..person") {
        assert!(reply.contains(&format!(
            r#""offset":{offset},"end":{},"target":"Player","base":"person""#,
            offset + base.len()
        )));
    }
    assert_eq!(reply.matches(r#""base":"person""#).count(), 2);
    assert!(reply.contains(r#""name":"name","kind":"copied","value":null"#));
    assert!(reply.contains(r#""name":"team","kind":"added","value":"team""#));
    assert!(reply.contains(r#""name":"score","kind":"added","value":"score + 0""#));
    assert!(reply.contains(r#""name":"score","kind":"updated","value":"points""#));
}

#[test]
fn only_a_unique_statically_valid_addition_is_offered_without_running_examples() {
    let valid = "type Data:\n\tid: int\ntype Row:\n\tid: int\n\tline: int\n\
        fn attach(d: Data, line: int) -> Row:\n\treturn Row(..d, line: line)\n\
        fn never() -> int:\n\texamples:\n\t\t() => 5\n\treturn 1 // 0\n";
    for (old, expected) in [
        ("line: line", "line"),
        (".line", ".line"),
        ("line:", "line:"),
    ] {
        let src = valid.replace("line: line", old);
        let out = ide(&["inspect"], &src, 2);
        assert!(
            out.contains(&format!(r#""original":"{expected}","replacement":"+line""#)),
            "{out}"
        );
    }
    for bad in [
        valid.replace("type Row:", "\tline: int\ntype Row:"),
        valid.replace("line: line", "line: 'wrong'"),
        valid.replace("line: line", "line: unknown"),
        valid.replace("line: line", "line: line, line: line"),
        valid.replace("1 // 0", "unknown"),
    ] {
        assert!(!ide(&["inspect"], &bad, 2).contains("fieldFix"));
    }
}

#[test]
fn inspection_does_not_run_examples_and_selection_skips_other_cases() {
    let source = "fn half(n: int) -> int:\n\texamples:\n\t\t2 => 1\n\t\t0 => 2\n\treturn 2 // n\n";
    let out = ide(&["inspect"], source, 0);
    assert!(out.contains(r#""examples":[3,4]"#));
    assert!(out.contains(r#""params":[["n","int"]]"#));
    assert!(ide(&["test", "3"], source, 0).contains(r#""passed":[3]"#));
    assert!(ide(&["test"], source, 2).contains(r#""error":"#));
    assert!(ide(&["why", "5"], source, 2).contains("example.unknown"));
    assert!(ide(&["test", "5"], source, 2).contains("example.unknown"));
}

#[test]
fn the_same_snapshot_drives_diagnostics_graph_and_checked_replace() {
    let source = format!(
        "# Тариф 🌍\r\n{}",
        BOUNDARY.replace("\r\n", "\n").replace('\n', "\r\n")
    );
    assert!(
        ide(&["test"], &source, 0).contains(r#""line":5,"inputs":[50],"expected":0,"actual":5"#)
    );
    let graph = ide(&["why", "5"], &source, 0);
    assert!(graph.contains(r#""example":{"line":5,"expected":0}"#));
    assert!(graph.contains(r#""control":[2]"#));
    assert_eq!(graph, ide(&["call"], &format!("shipping(50)\n{source}"), 0));
    let offset = source.find("total > 50").unwrap();
    let fixes = ide(&["fixes"], &source, 0);
    assert!(fixes.contains(&format!(
        r#""offset":{offset},"original":"total > 50","replacement":"total >= 50""#
    )));
    let fixed = source.replace("total > 50", "total >= 50");
    assert!(ide(&["fixes"], &fixed, 0).contains(r#""fixes":[]"#));
}

#[test]
fn receiver_state_is_included_in_the_selected_trace_and_failure() {
    let source = include_str!("../../../examples/warehouse.qw").replace("held: 5\n", "held: 4\n");
    let source = source.replace("held: 5\r\n", "held: 4\r\n");
    let trace = ide(&["why", "22"], &source, 0);
    assert!(trace.contains(r#""status":"failed""#));
    assert!(trace.contains(r#""expected_after":{"record":"Stock""#));
    assert!(ide(&["test", "22"], &source, 0)
        .contains(r#""field":"held","before":2,"expected":4,"actual":5"#));
}

#[test]
fn bad_source_and_wrong_locations_are_structured_errors() {
    assert!(ide(&["inspect"], "fn f() -> int:\n\treturn true\n", 2).contains("2 type.expected int"));
    assert!(ide(&["inspect"], &" ".repeat(65537), 2).contains("limit.source"));
    assert!(ide(&["why", "0"], BOUNDARY, 2).contains("example.unknown"));
    assert!(ide(&["call"], "shipping(50)", 2).contains("why.query"));
    assert!(ide(&["call"], &format!("main()\n{BOUNDARY}"), 2).contains(r#""error":"#));
}

#[test]
fn explain_one_supplied_edit_in_a_single_stdin_snapshot() {
    let args = ["repair", "4", "--explain", "--replace", "e1"];
    let result = ide(&args, &format!("true\n{BOUNDARY}"), 0);
    assert!(result.contains(r#""status":"explained""#));
    assert!(result.contains(r#""probes":1,"#));
    assert!(result.contains(r#""fixed":1,"regressed":1,"remaining":0"#));
    assert!(result.contains(r#""before":5,"after":0,"expected":5"#));
    assert!(!result.contains("total >= 50"));
    let outside = ["repair", "4", "--explain", "--replace", "e99"];
    let error = ide(&outside, &format!("true\n{BOUNDARY}"), 2);
    assert!(error.contains("repair.outside_slice"));
    ide(&args, BOUNDARY, 2);
}
