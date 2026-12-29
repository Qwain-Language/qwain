use qwain_core::script::{FileHost, Script, Usage};
use std::io::{self, BufRead, BufReader, Cursor, Read};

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

fn run_bytes(program: &Script, typed: bool, input: Vec<u8>) -> Result<String, String> {
    if typed {
        program.run_typed_with_host(&[], Memory(input))
    } else {
        program.run_with_host(&[], Memory(input))
    }
}

#[test]
fn first_error_stops_before_later_invalid_utf8_and_no_output_escapes() {
    let p = Script::parse(SOURCE).unwrap();
    for typed in [false, true] {
        let run = |data| run_bytes(&p, typed, data);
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
fn read_lines_and_fold_lines_agree_on_newlines_and_invalid_utf8() {
    let read = Script::parse(
        r#"fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let lines = runtime.files.read_lines("in") else return
    var text = "seed"
    for line in lines:
        text = text + "[" + line + "]"
    return runtime.out.write(text)
"#,
    )
    .unwrap();
    let fold = Script::parse(SOURCE).unwrap();
    for typed in [false, true] {
        for data in [
            &b""[..],
            b"\r\n\nabc\r",
            "α\nβ\r\n".as_bytes(),
            b"x\n\r\n\xff",
        ] {
            assert_eq!(
                run_bytes(&read, typed, data.to_vec()),
                run_bytes(&fold, typed, data.to_vec())
            );
        }
        // A byte cap can fall inside a valid UTF-8 character.
        let mut data = vec![b'x'; 1 << 20];
        data.extend_from_slice("π".as_bytes());
        let error = run_bytes(&read, typed, data).unwrap_err();
        assert!(error.ends_with("limit.input"), "{error}");
    }
}

#[test]
fn a_partial_row_on_io_failure_counts_as_input_but_never_reaches_the_reducer() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("read failed"))
        }
    }

    struct Host<'a>(&'static [u8], &'a mut Vec<Usage>);
    impl FileHost for Host<'_> {
        fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
            Ok(Box::new(BufReader::new(self.0.chain(Failure))))
        }
        fn report_usage(&mut self, usage: Usage) {
            self.1.push(usage);
        }
    }

    let program = Script::parse(SOURCE).unwrap();
    for typed in [false, true] {
        let mut reports = Vec::new();
        for data in [&b"first\n"[..], b"first\nstop"] {
            let host = Host(data, &mut reports);
            let result = if typed {
                program.run_typed_with_host(&[], host)
            } else {
                program.run_with_host(&[], host)
            };
            assert!(result.unwrap_err().contains("line 2 read failed"));
        }
        assert_eq!(reports.len(), 2);
        assert_eq!((reports[0].rows, reports[1].rows), (1, 2));
        assert!(reports[0].row_bytes > 0);
        assert_eq!(reports[0].row_bytes, reports[1].row_bytes);
        assert_eq!(reports[0].steps, reports[1].steps);
    }
}

#[test]
fn oversized_state_fails_before_open_or_the_next_line() {
    let source = r#"fn grow(xs: List[str], line: str) -> Result[List[str], IoError]:
    var s = "x"
    for i in 0..20:
        s = s + s
    return Ok([s, s, s, s])

fn main() -> Result[Unit, IoError] uses [files.read]:
    let seed = ["x"]
    let value = runtime.files.fold_lines("in", seed, grow) else return
    return Ok(())
"#;
    let big_seed = source.replace(
        r#"let seed = ["x"]"#,
        r#"let seed = grow(["x"], "") else return"#,
    );
    let initial = Script::parse(&big_seed).unwrap();
    let closed = |_: &str| -> Result<String, String> { panic!("opened before state check") };
    for result in [initial.run(&[], closed), initial.run_typed(&[], closed)] {
        let error = result.unwrap_err();
        assert!(error.ends_with("limit.stream_state"), "{error}");
    }
    let growing = Script::parse(source).unwrap();
    for typed in [false, true] {
        for data in [&b"first\n"[..], b"first\n\xff"] {
            let error = run_bytes(&growing, typed, data.to_vec()).unwrap_err();
            assert!(error.ends_with("line 1 limit.stream_state"), "{error}");
        }
    }
}

#[test]
fn reducer_must_be_named_pure_and_preserve_its_state_type() {
    for (from, to, error) in [
        (
            "str, line: str",
            "str, line: int",
            "type.comparison int == str",
        ),
        (
            "str, line: str",
            "str, extra: str, line: str",
            "stream.signature",
        ),
        (
            "Result[str, IoError]",
            "Result[int, IoError]",
            "type.expected Result[int, IoError]",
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

#[test]
fn output_byte_limit_is_checked_before_the_host_receives_the_extra_write() {
    struct Writer<'a>(&'a mut usize);
    impl FileHost for Writer<'_> {
        fn open(&mut self, _: &str) -> Result<Box<dyn BufRead>, String> {
            panic!("unexpected read")
        }
        fn create(&mut self, _: &str, text: &str) -> Result<(), String> {
            *self.0 += text.len();
            Ok(())
        }
    }
    let program = Script::parse(
        r#"fn main() -> Result[Unit, IoError] uses [files.create]:
    var s = "x"
    for i in 0..20:
        s = s + s
    for i in 0..4:
        let saved = runtime.files.create("part-{i}", s) else return
    return runtime.files.create("extra", "x")
"#,
    )
    .unwrap();
    for typed in [false, true] {
        let mut written = 0;
        let result = if typed {
            program.run_typed_with_host(&[], Writer(&mut written))
        } else {
            program.run_with_host(&[], Writer(&mut written))
        };
        assert!(result.unwrap_err().ends_with("limit.file_output"));
        assert_eq!(written, 4 << 20);
    }
}
