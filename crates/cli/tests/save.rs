mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const NEW: &str = r#"fn main() -> Result[Unit, IoError] uses [files.save]:
    return runtime.files.save("state.json", "first\r\n")"#;
const UPDATE: &str = r#"fn main() -> Result[Unit, IoError] uses [files.read, files.save, console.write]:
    let text = runtime.files.read_text("state.json") else return
    let staged = runtime.files.save("state.json", text + "next\n") else return
    return runtime.out.write("saved\n")"#;
const GRANTS: &[&str] = &["--allow-read", "state.json", "--allow-save", "state.json"];

fn run(dir: &Path, typed: bool, source: &str, flags: &[&str]) -> Output {
    fs::write(dir.join("app.qw"), source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_qwain"));
    command.current_dir(dir).args(["run", "app.qw"]);
    if typed {
        command.arg("--typed");
    }
    command.args(flags).output().unwrap()
}

fn reject(out: Output, code: i32, error: &str) {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(error),
        "{out:?}"
    );
}

#[test]
fn permissions_do_not_spread_to_other_paths_or_other_operations() {
    for typed in [false, true] {
        let dir = common::temp_dir("save-rights");
        for flags in [
            &["state.json"][..],
            &["--allow-read", "state.json"],
            &["--out", "new-folder"],
            &["--", "--allow-save", "state.json"],
            &["--allow-save", "other.json"],
            &["--allow-save", "./state.json"],
        ] {
            reject(run(&dir, typed, NEW, flags), 1, "effect.save_denied");
        }
        let create = NEW.replace("files.save", "files.create");
        let grant = &["--allow-save", "state.json"];
        reject(run(&dir, typed, &create, grant), 1, "effect.create_denied");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let created = run(&dir, typed, NEW, grant);
        assert!(
            created.status.success() && created.stdout.is_empty(),
            "{created:?}"
        );
        let path = dir.join("state.json");
        assert_eq!(fs::read(&path).unwrap(), b"first\r\n");
        reject(run(&dir, typed, NEW, GRANTS), 1, "save.read_required");
        reject(run(&dir, typed, UPDATE, grant), 1, "effect.read_denied");
        reject(
            run(
                &dir,
                typed,
                UPDATE,
                &["--allow-save", "state.json", "state.json"],
            ),
            1,
            "effect.read_denied",
        );
        let lines = UPDATE
            .replace("read_text", "read_lines")
            .replace("text + ", "");
        reject(run(&dir, typed, &lines, GRANTS), 1, "save.read_required");
        assert_eq!(fs::read(&path).unwrap(), b"first\r\n");
        for i in 1..=2 {
            let saved = run(&dir, typed, UPDATE, GRANTS);
            assert!(saved.status.success(), "{saved:?}");
            assert_eq!(saved.stdout, b"saved\n");
            assert!(saved.stderr.is_empty());
            assert_eq!(
                fs::read(&path).unwrap(),
                format!("first\r\n{}", "next\n".repeat(i)).as_bytes()
            );
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_failed_main_or_a_busy_destination_never_publishes_a_partial_answer() {
    let dir = common::temp_dir("save-abort");
    let file = dir.join("state.json");
    let pending = dir.join(".qwain-state.json.pending");
    for typed in [false, true] {
        let fail = UPDATE.replace(
            r#"return runtime.out.write("saved\n")"#,
            "return Err('cancel')",
        );
        fs::write(&file, "old").unwrap();
        reject(run(&dir, typed, &fail, GRANTS), 1, "main.error cancel");
        let twice = UPDATE.replace(
            r#"return runtime.out.write("saved\n")"#,
            "return runtime.files.save('state.json', 'more')",
        );
        reject(run(&dir, typed, &twice, GRANTS), 2, "limit.save");
        assert!(!pending.exists());
        fs::write(&pending, "someone else").unwrap();
        reject(run(&dir, typed, UPDATE, GRANTS), 1, "save.busy");
        assert_eq!(fs::read(&pending).unwrap(), b"someone else");
        assert_eq!(fs::read(&file).unwrap(), b"old");
        fs::remove_file(&pending).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn a_generic_result_guard_handles_errors_before_saving() {
    let source = r#"type Row:
    n: int

fn Row.to_json() -> Result[str, str]:
    if self.n == 0:
        return Ok("ok")
    return Err("bad")

agg head[T](item: T) -> T:
    let empty: List[T] = []
    let value = first else empty[0]
    return value

agg encode[T](item: T) -> str:
    let x = first else return "0"
    let p = x.to_json()
    let a, b = each head in [[p], [p]] else return "0"
    return "1"

fn main() -> Result[Unit, IoError] uses [files.save]:
    return runtime.files.save("state.json", encode([Row(2)]))"#;
    let grouped = source.replace("each head in [[p], [p]]", "(each head in [[p], [p]])");
    for typed in [false, true] {
        for (src, expected) in [(source, b"0"), (grouped.as_str(), b"1")] {
            let dir = common::temp_dir("save-guard");
            let out = run(&dir, typed, src, &["--allow-save", "state.json"]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(fs::read(dir.join("state.json")).unwrap(), expected);
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn a_chain_of_custom_encoders_writes_the_same_bytes_in_both_engines() {
    let source = r#"type Row:
    qty: int
type Payload:
    qty: int

fn Row.to_json() -> Payload:
    return Payload(self.qty)

fn Payload.to_json() -> str:
    return self.qty -> str

agg encode[T](item: T) -> str:
    let x = first else return "null"
    let payload = x.to_json()
    return payload.to_json()

fn main() -> Result[Unit, IoError] uses [files.save]:
    return runtime.files.save("state.json", encode([Row(2)]))"#;
    for typed in [false, true] {
        let dir = common::temp_dir("save-custom");
        let out = run(&dir, typed, source, &["--allow-save", "state.json"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read(dir.join("state.json")).unwrap(), b"2");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn an_override_inside_an_aggregate_publishes_the_same_bytes_in_both_engines() {
    let source = r#"type Item:
    qty: int

fn Item.to_json() -> str:
    return self.qty -> str

agg first_json[T](item: T) -> str:
    let value = first else return "null"
    return value.to_json()

fn main() -> Result[Unit, IoError] uses [files.save]:
    return runtime.files.save("state.json", first_json([Item(2)]))"#;
    for typed in [false, true] {
        let dir = common::temp_dir("save-custom");
        let out = run(&dir, typed, source, &["--allow-save", "state.json"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read(dir.join("state.json")).unwrap(), b"2");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_failed_stdout_flush_reports_the_error_after_saving() {
    let dir = common::temp_dir("save-stdout");
    let file = dir.join("state.json");
    let short = UPDATE.replace(r#""saved\n""#, r#""ok""#);
    fs::write(dir.join("app.qw"), short).unwrap();
    for typed in [false, true] {
        fs::write(&file, "old").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_qwain"));
        command.current_dir(&dir).args(["run", "app.qw"]);
        if typed {
            command.arg("--typed");
        }
        let full = fs::File::options().write(true).open("/dev/full").unwrap();
        let result = command.args(GRANTS).stdout(full).output().unwrap();
        reject(result, 2, "io.stdout");
        assert_eq!(fs::read(&file).unwrap(), b"oldnext\n");
        assert!(!dir.join(".qwain-state.json.pending").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grants_reject_bad_names_and_duplicate_flags_without_writing() {
    let dir = common::temp_dir("save-path");
    for name in [
        ".qwain-data.pending",
        "name.",
        "NUL.txt",
        "aux",
        "LPT¹",
        "a:stream",
        "C:state.json",
        "state.json:stream",
        "dir/",
        "COM2 .txt",
    ] {
        reject(
            run(&dir, false, NEW, &["--allow-save", name]),
            2,
            "save.name",
        );
    }
    for flags in [
        &["--allow-save"][..],
        &["--allow-save", "--"],
        &["--allow-save", "state.json", "--allow-save", "state.json"],
    ] {
        assert_eq!(run(&dir, false, NEW, flags).status.code(), Some(2));
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let source = NEW.replace("state.json", "мой склад.json");
    let out = run(&dir, true, &source, &["--allow-save", "мой склад.json"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(dir.join("мой склад.json")).unwrap(), b"first\r\n");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn shared_readers_can_block_the_open_or_the_rename_without_losing_the_original() {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    const READ: u32 = 1;
    const WRITE: u32 = 2;
    const DELETE: u32 = 4;
    let dir = common::temp_dir("shared-readers");
    let file = dir.join("state.json");
    let pending = dir.join(".qwain-state.json.pending");
    let open = |share| {
        fs::File::options()
            .read(true)
            .share_mode(share)
            .open(&file)
            .unwrap()
    };
    // Some volumes (including exFAT) refuse to replace an open destination
    // even with FILE_SHARE_DELETE. Check the same rename on this volume.
    let control = dir.join("control");
    fs::write(&file, "old").unwrap();
    fs::write(&control, "new").unwrap();
    let reader = open(READ | WRITE | DELETE);
    let allowed = match fs::rename(&control, &file) {
        Ok(()) => true,
        Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => false,
        Err(e) => panic!("unexpected control rename error: {e}"),
    };
    drop(reader);
    if !allowed {
        assert_eq!(fs::read(&file).unwrap(), b"old");
        fs::rename(&control, &file).unwrap();
    }
    assert_eq!(fs::read(&file).unwrap(), b"new");
    for typed in [false, true] {
        let mut blocked = vec![(READ, "save.access"), (READ | WRITE, "save.replace")];
        if !allowed {
            blocked.push((READ | WRITE | DELETE, "save.replace"));
        }
        for (share, code) in blocked {
            fs::write(&file, "original\r\n").unwrap();
            let held = open(share);
            let failure = run(&dir, typed, UPDATE, GRANTS);
            let message = String::from_utf8_lossy(&failure.stderr);
            let prefix = format!("main.error {code} os_error=");
            let number = message
                .split_once(&prefix)
                .and_then(|(_, tail)| tail.split_whitespace().next())
                .and_then(|n| n.parse::<i32>().ok());
            assert!(matches!(number, Some(5 | 32 | 33)), "{message}");
            assert!(
                message.contains("kind=") && !message.contains("original"),
                "{message}"
            );
            assert!(!message.contains(dir.to_str().unwrap()));
            if code == "save.replace" {
                assert!(message.contains("FileShare.Delete"));
            }
            reject(failure, 1, code);
            assert_eq!(fs::read(&file).unwrap(), b"original\r\n");
            assert!(!pending.exists());
            drop(held);

            // A new run must read the latest version, even if an external
            // writer changed it after the first attempt was rejected.
            fs::write(&file, "changed\r\n").unwrap();
            let next = run(&dir, typed, UPDATE, GRANTS);
            assert!(next.status.success(), "{next:?}");
            assert_eq!(next.stdout, b"saved\n");
            assert_eq!(fs::read(&file).unwrap(), b"changed\r\nnext\n");
            assert!(!pending.exists());
        }
        if !allowed {
            continue;
        }
        fs::write(&file, "old\n").unwrap();
        let mut reader = open(READ | WRITE | DELETE);
        let saved = run(&dir, typed, UPDATE, GRANTS);
        assert!(saved.status.success(), "{saved:?}");
        assert_eq!(saved.stdout, b"saved\n");
        assert_eq!(fs::read(&file).unwrap(), b"old\nnext\n");
        let mut old = String::new();
        reader.read_to_string(&mut old).unwrap();
        assert_eq!(old, "old\n");
        assert!(!pending.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

const PACKET: &str = include_str!("../../../examples/packet.qw");

#[test]
fn binary_io_needs_explicit_independent_grants_and_preserves_every_octet() {
    for typed in [false, true] {
        let dir = common::temp_dir("binary-grants");
        let input = dir.join("packet.bin");
        let output = dir.join("payload.bin");
        let raw: Vec<u8> = (0..=255).cycle().take(65534).collect();
        fs::write(&input, [b"QW".as_slice(), &raw].concat()).unwrap();
        for flags in [
            &["packet.bin"][..],
            &["--", "packet.bin"],
            &["--allow-read", "other", "--", "packet.bin"],
            &["--allow-save", "payload.bin", "--", "packet.bin"],
        ] {
            reject(run(&dir, typed, PACKET, flags), 1, "effect.read_denied");
        }
        reject(
            run(
                &dir,
                typed,
                PACKET,
                &["--allow-read", "packet.bin", "--", "packet.bin"],
            ),
            1,
            "effect.save_denied",
        );
        assert!(!output.exists());
        let flags = &[
            "--allow-read",
            "packet.bin",
            "--allow-save",
            "payload.bin",
            "--",
            "packet.bin",
        ];
        let result = run(&dir, typed, PACKET, flags);
        assert!(
            result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert_eq!(fs::read(&output).unwrap(), raw);
        reject(run(&dir, typed, PACKET, flags), 1, "save.read_required");
        fs::write(&input, vec![255; 65537]).unwrap();
        reject(run(&dir, typed, PACKET, flags), 2, "limit.input");
        assert_eq!(fs::read(&output).unwrap(), raw);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn checkpoint_and_deferred_save_have_distinct_commit_points() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [files.read, files.create, files.save]:
    let data = runtime.files.read_bytes("state.json") else return
    let staged = runtime.files.save_bytes("state.json", data[1..]) else return
    let done = runtime.files.create_bytes("part.bin", data) else return
    return Err("cancelled")"#;
    for typed in [false, true] {
        let dir = common::temp_dir("binary-commit");
        let path = dir.join("state.json");
        let raw = b"\x80\xff\0\r\n";
        fs::write(&path, raw).unwrap();
        let flags = &[
            "--allow-read",
            "state.json",
            "--allow-save",
            "state.json",
            "--out",
            "fresh",
        ];
        reject(run(&dir, typed, source, flags), 1, "cancelled");
        assert_eq!(fs::read(&path).unwrap(), raw);
        assert_eq!(fs::read(dir.join("fresh/part.bin")).unwrap(), raw);
        let twice = source.replace(
            "runtime.files.create_bytes(\"part.bin\", data)",
            "runtime.files.save(\"state.json\", \"second\")",
        );
        reject(run(&dir, typed, &twice, GRANTS), 2, "limit.save");
        assert_eq!(fs::read(&path).unwrap(), raw);
        let ok = source.split("    let done").next().unwrap().to_owned() + "    return Ok(())";
        let result = run(&dir, typed, &ok, GRANTS);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(fs::read(&path).unwrap(), &raw[1..]);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn binary_checkpoints_reuse_name_checks_and_empty_files_round_trip() {
    let source = r#"fn main() -> Result[Unit, IoError] uses [files.read, files.create]:
    let data = runtime.files.read_bytes("empty.bin") else return
    return runtime.files.create_bytes("copy.bin", data)"#;
    for typed in [false, true] {
        let dir = common::temp_dir("binary-empty");
        fs::write(dir.join("empty.bin"), []).unwrap();
        let flags = &["--allow-read", "empty.bin", "--out", "files"];
        reject(
            run(&dir, typed, &source.replace("copy.bin", "../other"), flags),
            1,
            "output.name",
        );
        assert!(!dir.join("files").exists());
        let out = run(&dir, typed, source, flags);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read(dir.join("files/copy.bin")).unwrap(), b"");
        reject(run(&dir, typed, source, flags), 2, "output.exists");
        fs::remove_dir_all(dir).unwrap();
    }
}
