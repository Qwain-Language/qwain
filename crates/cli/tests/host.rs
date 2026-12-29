mod common;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Project {
    fn run(&self, args: &[&str], typed: bool, input: &[u8], code: i32, requests: &[u8]) -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_qwain"));
        cmd.current_dir(&self.0).arg("host").args(args);
        if typed {
            cmd.arg("--typed");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !input.is_empty() {
            child.stdin.take().unwrap().write_all(input).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        assert_eq!(out.stdout, requests, "{args:?} {out:?}");
        String::from_utf8(out.stderr).unwrap().replace("\r\n", "\n")
    }
}

#[test]
fn the_parent_selects_the_entry_and_grants_before_the_first_frame() {
    let dir = Project(common::temp_dir("host-roles"));
    fs::write(
        dir.0.join("qwain.toml"),
        "[project]\nentry = 'send.qw'\nmodules = ['shared.qw']\n[entries]\nverify = 'verify.qw'\n",
    )
    .unwrap();
    fs::write(
        dir.0.join("shared.qw"),
        "pub fn accept(data: Bytes) -> bool:\n\treturn data == \"x\".bytes()\n",
    )
    .unwrap();
    let source = "import shared.accept\nfn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:\n\tlet data = runtime.channel.receive() else return\n\tif not accept(data):\n\t\treturn Err(\"private\")\n\treturn runtime.channel.send(data)\n";
    fs::write(dir.0.join("send.qw"), source).unwrap();
    for typed in [false, true] {
        // The unselected entry need not even exist.
        assert_eq!(
            dir.run(
                &[
                    ".",
                    "--entry",
                    "default",
                    "--channel-read",
                    "--channel-write",
                    "--refusal-line"
                ],
                typed,
                b"QA1\0\0\0\0\x01xQA1\0\0\0\0\0",
                0,
                b"QH1R\0\0\0\0QH1W\0\0\0\x01x"
            ),
            ""
        );
    }
    fs::write(
        dir.0.join("verify.qw"),
        include_str!("../../../examples/signed.qw"),
    )
    .unwrap();
    for typed in [false, true] {
        for (args, reason) in [
            (&["."][..], "manifest.entry_required"),
            (&[".", "--entry", "other"], "manifest.unknown_entry other"),
            (&["send.qw", "--entry", "verify"], "host.project_required"),
            (
                &[".", "--entry", "default", "--entry", "verify"],
                "host.options",
            ),
            (
                &[".", "--entry", "default", "--module", "verify.qw"],
                "host.options",
            ),
            (
                &[
                    ".",
                    "--entry",
                    "default",
                    "--refusal-line",
                    "--refusal-line",
                ],
                "host.options",
            ),
            (
                &[
                    "qwain.toml",
                    "--entry",
                    "verify",
                    "--channel-read",
                    "--channel-write",
                    "--refusal-line",
                ],
                "host.denied crypto.verify",
            ),
        ] {
            assert_eq!(dir.run(args, typed, b"", 2, b"").trim_end(), reason);
        }
    }
}

#[test]
fn only_a_declined_main_reports_its_own_return_or_guard() {
    let dir = Project(common::temp_dir("host-lines"));
    let file = dir.0.join("app.qw");
    let args = ["app.qw", "--channel-read", "--refusal-line", "--budget"];
    let read = b"QH1R\0\0\0\0";
    fs::write(
        &file,
        r#"fn reject() -> Result[Unit, IoError]:
    return Err("sensitive")
fn main() -> Result[Unit, IoError] uses [channel.read]:
    let x = runtime.channel.receive() else return
    if x == "x".bytes():
        return reject()
    return Err("other")
"#,
    )
    .unwrap();
    for typed in [false, true] {
        for (input, line) in [
            (&b"QA1\x01\0\0\0\0"[..], 4),
            (b"QA1\0\0\0\0\x01x", 6),
            (b"QA1\0\0\0\0\x01y", 7),
        ] {
            let record = format!("{{\"schema\":\"qwain.host.refusal.v1\",\"line\":{line}}}\n");
            assert_eq!(dir.run(&args[..2], typed, input, 1, read), "");
            assert_eq!(dir.run(&args[..3], typed, input, 1, read), record);
            let budget = dir.run(
                &["app.qw", "--channel-read", "--budget"],
                typed,
                input,
                1,
                read,
            );
            assert!(budget.contains("qwain.budget.v1"));
            assert_eq!(budget.lines().count(), 1);
            assert_eq!(dir.run(&args, typed, input, 1, read), budget + &record);
        }
    }
    fs::write(
        &file,
        r#"fn main() -> Result[Unit, IoError] uses [channel.read]:
    let x = runtime.channel.receive() else return Err("private")
    return Ok(())
"#,
    )
    .unwrap();
    for typed in [false, true] {
        assert_eq!(
            dir.run(&args[..3], typed, b"QA1\x01\0\0\0\0", 1, read),
            "{\"schema\":\"qwain.host.refusal.v1\",\"line\":2}\n"
        );
    }
    fs::write(
        &file,
        "fn main() -> Result[Unit, IoError]:\n\tlet n = 1 // 0\n\treturn Err(\"private\")\n",
    )
    .unwrap();
    for typed in [false, true] {
        assert_eq!(
            dir.run(&args[..3], typed, b"", 2, b""),
            "host.execution_failed\n"
        );
    }
}
