use qwain_core::script::{FileHost, Script};
use std::io::{BufRead, Cursor};

const SOURCE: &str = r#"fn append(text: str, line: str) -> Result[str, IoError]:
	if line == "stop":
		return Err("bad row")
	return Ok(text + "[" + line + "]")

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let text = runtime.files.fold_lines("in", "seed", append) else return
	return runtime.out.write(text)
"#;

fn both(input: &str, expected: &str) {
    let program = Script::parse(SOURCE).unwrap();
    let reader = |path: &str| {
        assert_eq!(path, "in");
        Ok(input.to_owned())
    };
    assert_eq!(program.run(&[], reader).unwrap(), expected);
    assert_eq!(program.run_typed(&[], reader).unwrap(), expected);
}

#[test]
fn empty_seed_crlf_empty_rows_and_final_unterminated_line() {
    both("", "seed");
    both("\n", "seed[]");
    both("a\r\n\nπ\n", "seed[a][][π]");
    both("a\nb\r", "seed[a][b\r]");
    both("a\nb", "seed[a][b]");
    assert!(Script::parse(SOURCE)
        .unwrap()
        .typed_entry()
        .unwrap()
        .callees()
        .any(|f| f.name() == "append"));
}

struct Memory(Vec<u8>);
impl FileHost for Memory {
    fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
        Ok(Box::new(Cursor::new(std::mem::take(&mut self.0))))
    }
}

#[test]
fn first_error_stops_before_later_invalid_utf8_and_no_output_escapes() {
    let p = Script::parse(SOURCE).unwrap();
    for typed in [false, true] {
        let run = |data: Vec<u8>| {
            if typed {
                p.run_typed_with_host(&[], Memory(data))
            } else {
                p.run_with_host(&[], Memory(data))
            }
        };
        let error = run(b"first\nstop\n\xff".to_vec()).unwrap_err();
        assert!(error.contains("line 2 bad row"), "{error}");
        assert!(run(b"first\n\xff".to_vec())
            .unwrap_err()
            .contains("line 2 io.invalid_utf8"));
        let mut line = vec![b'a'; 65536];
        line.extend_from_slice(b"\r\n");
        assert_eq!(run(line).unwrap().len(), 65542);
        assert!(run(vec![b'a'; 65537])
            .unwrap_err()
            .contains("limit.stream_line"));
    }
}

#[test]
fn reducer_must_be_named_pure_and_preserve_its_state_type() {
    for (from, to, error) in [
        ("str, line: str", "str, line: int", "stream.signature"),
        (
            "Result[str, IoError]",
            "Result[int, IoError]",
            "stream.signature",
        ),
        ("line: str", "line: str = 'x'", "stream.signature"),
        (", append)", ", 'append')", "stream.reducer"),
        (", append)", ", missing)", "name.unknown_function"),
        (
            "[files.read, console.write]",
            "[console.write]",
            "effect.denied files.read",
        ),
        (
            "return Err(\"bad row\")",
            "return runtime.out.write(line)",
            "effect.runtime_scope",
        ),
    ] {
        let failure = Script::parse(&SOURCE.replace(from, to)).err().unwrap();
        assert!(failure.contains(error), "{failure}");
    }
    let p = Script::parse(&SOURCE.replace("\"seed\", append", "12, append")).unwrap();
    let closed = |_: &str| -> Result<String, String> { panic!("read before state validation") };
    assert!(p.run_typed(&[], closed).is_err());
    assert!(p.run(&[], closed).is_err());
}

#[test]
fn streams_share_the_job_limit_in_both_engines() {
    let src = "fn increment(n: int, line: str) -> Result[int, IoError]:\n\treturn Ok(n + 1)\n\
        fn main() -> Result[Unit, IoError] uses [files.read, console.write]:\n\
        \tlet a = runtime.files.fold_lines('first', 0, increment) else return\n\
        \tlet b = runtime.files.fold_lines('second', a, increment) else return\n\
        \treturn runtime.out.write('{b}')";
    let p = Script::parse(src).unwrap();
    for typed in [false, true] {
        let run = |last: usize| {
            let open = |path: &str| Ok("\n".repeat(if path == "first" { 65535 } else { last }));
            if typed {
                p.run_typed(&[], open)
            } else {
                p.run(&[], open)
            }
        };
        assert_eq!(run(1).unwrap(), "65536");
        assert!(run(2).unwrap_err().contains("limit.stream_input"));
    }
}

#[test]
fn empty_files_and_failed_creates_also_count_toward_the_job_limits() {
    let reads = Script::parse(&SOURCE.replace(
        "let text = runtime.files.fold_lines",
        "for i in 0..128:\n\t\tlet ignored = runtime.files.fold_lines('in', 'seed', append) else return\n\tlet text = runtime.files.fold_lines",
    )).unwrap();
    let writes = Script::parse(
        "fn main() -> Result[Unit, IoError] uses [files.create]:
    for i in 0..129:
        let attempt = runtime.files.create('x', '')
    return Ok(())",
    )
    .unwrap();
    for (p, expected) in [(reads, "limit.stream_opens"), (writes, "limit.file_output")] {
        let empty = |_: &str| Ok(String::new());
        for result in [p.run(&[], empty), p.run_typed(&[], empty)] {
            let error = result.unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }
}
