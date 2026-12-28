use qwain_core::script::{FileHost, Script, Usage};
use std::io::{self, BufRead, BufReader, Cursor, Read};

const LENGTHS: &str = r#"fn part(state: str, data: Bytes) -> Result[str, IoError]:
    let size = data.len()
    let last = data[size - 1]
    return Ok("{state}/{size}:{last}")

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let text = runtime.files.fold_bytes("in", "", part) else return
    return runtime.out.write(text)
"#;
const JOURNAL: &str = include_str!("../../../examples/chunks.qw");

struct Reader<'a> {
    input: Option<Box<dyn BufRead + Send>>,
    usage: &'a mut Usage,
}
impl FileHost for Reader<'_> {
    fn open(&mut self, path: &str) -> Result<Box<dyn BufRead>, String> {
        assert_eq!(path, "text");
        Ok(Box::new(Cursor::new(b"x\n")))
    }
    fn open_bytes(&mut self, path: &str) -> Result<Box<dyn BufRead>, String> {
        assert_eq!(path, "in");
        Ok(self.input.take().unwrap())
    }
    fn observed_bytes(&mut self, _: &str, _: &[u8]) {
        panic!("a streamed file is not a save snapshot")
    }
    fn report_usage(&mut self, usage: Usage) {
        *self.usage = usage;
    }
}

fn run(
    program: &Script,
    typed: bool,
    input: impl BufRead + Send + 'static,
) -> (Result<String, String>, Usage) {
    let mut usage = Usage::default();
    let host = Reader {
        input: Some(Box::new(input)),
        usage: &mut usage,
    };
    let args = ["in".into()];
    let result = if typed {
        program.run_typed_with_host(&args, host)
    } else {
        program.run_with_host(&args, host)
    };
    (result, usage)
}

#[test]
fn short_reads_do_not_split_chunks_or_decode_binary_data() {
    struct Short(Cursor<Vec<u8>>);
    impl Read for Short {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(37);
            self.0.read(&mut buf[..n])
        }
    }
    let script = Script::parse(LENGTHS).unwrap();
    for (n, expected) in [
        (0, ""),
        (1, "/1:255"),
        (65536, "/65536:255"),
        (65537, "/65536:255/1:255"),
        (69981, "/65536:255/4445:255"),
        (131072, "/65536:255/65536:255"),
    ] {
        let one = |typed| {
            run(
                &script,
                typed,
                BufReader::new(Short(Cursor::new(vec![255; n]))),
            )
        };
        let (output, usage) = one(false);
        assert_eq!((output.clone(), usage), one(true));
        assert_eq!(output.unwrap(), expected);
        assert_eq!(usage.stream_input_bytes, n);
        assert_eq!(usage.rows, n.div_ceil(65536));
    }
}

#[test]
fn a_partial_read_error_is_charged_but_the_partial_chunk_is_never_reduced() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("broken input"))
        }
    }
    let script = Script::parse(&LENGTHS.replace(
        "let size = data.len()",
        "if data.len() < 65536:\n        return Err(\"partial input\")\n    let size = data.len()",
    ))
    .unwrap();
    for typed in [false, true] {
        let (output, usage) = run(
            &script,
            typed,
            BufReader::new(io::repeat(7).take(65539).chain(Failure)),
        );
        assert!(output.unwrap_err().contains("chunk 2 broken input"));
        assert_eq!(usage.stream_input_bytes, 65539);
        assert_eq!(usage.rows, 2);
    }
}

#[test]
fn byte_and_line_folds_share_the_input_limit_and_probe_eof_at_the_boundary() {
    let program = Script::parse(
        r#"fn row(total: int, line: str) -> Result[int, IoError]:
    return Ok(total + 1)
fn block(total: int, data: Bytes) -> Result[int, IoError]:
    return Ok(total + data.len())
fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
    let a = runtime.files.fold_lines("text", 0, row) else return
    let b = runtime.files.fold_bytes("in", a, block) else return
    return runtime.out.write("{b}")
"#,
    )
    .unwrap();
    for typed in [false, true] {
        for extra in [0, 1] {
            let n = 64 * 1024 * 1024 - 2 + extra;
            let (out, usage) = run(&program, typed, BufReader::new(io::repeat(0).take(n)));
            assert_eq!(usage.stream_input_bytes, n as usize + 2);
            if extra == 0 {
                assert_eq!(out.unwrap(), "67108863");
            } else {
                assert!(out.unwrap_err().ends_with("limit.stream_input"));
            }
        }
    }
}

#[test]
fn reducers_need_binary_access_and_the_matching_item_type() {
    for s in [
        LENGTHS.replace("data: Bytes", "data: str"),
        LENGTHS.replace("fold_bytes", "fold_lines"),
    ] {
        assert!(Script::parse(&s)
            .err()
            .unwrap()
            .contains("stream.signature"));
    }
    assert!(Script::parse(&LENGTHS.replace("files.read, ", ""))
        .err()
        .unwrap()
        .contains("effect.denied files.read"));
    let p = Script::parse(LENGTHS).unwrap();
    for typed in [false, true] {
        let text = |_: &str| -> Result<String, String> { panic!("no text fallback") };
        let out = if typed {
            p.run_typed(&[], text)
        } else {
            p.run(&[], text)
        };
        assert!(out.unwrap_err().contains("effect.read_denied"));
    }
}

#[test]
fn journal_distinguishes_eof_from_a_partial_header_or_payload() {
    let p = Script::parse(JOURNAL).unwrap();
    let frame = |n: u32| {
        let mut data = n.to_be_bytes().to_vec();
        data.resize(n as usize + 4, 255);
        data
    };
    for typed in [false, true] {
        for n in [0, 65533, 69977, 614400] {
            let (result, usage) = run(&p, typed, Cursor::new(frame(n)));
            assert_eq!(result.unwrap(), format!("frames = 1, bytes = {}\n", n + 4));
            assert_eq!(usage.stream_input_bytes, n as usize + 4);
        }
        let mut bytes = frame(65530);
        bytes.extend(frame(12));
        let read = |b: Vec<u8>| run(&p, typed, Cursor::new(b)).0;
        assert_eq!(read(bytes.clone()).unwrap(), "frames = 2, bytes = 65550\n");
        assert!(read(bytes[..65536].to_vec())
            .unwrap_err()
            .contains("Truncated header"));
        assert!(read(bytes[..65549].to_vec())
            .unwrap_err()
            .contains("Truncated payload"));
        let (bad, usage) = run(&p, typed, Cursor::new(frame(614401)));
        assert!(bad.unwrap_err().contains("chunk 1 Frame too large"));
        assert_eq!(usage.stream_input_bytes, 65536);
    }
}
