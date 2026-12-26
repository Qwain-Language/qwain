use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
const SRC:&str="## Выбор места\r\nfn pick(xs: List[int], place: int) -> int:\r\n\texamples:\r\n\t\t([5, 9], 1) => 5\r\n\treturn xs[place] # сохранить\r\n";
struct Trial(PathBuf);
impl Trial {
    fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("qwain-targets-{}-{now}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("app.qw"), SRC).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str], code: i32) -> String {
        let p = Command::new(env!("CARGO_BIN_EXE_qwain"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert_eq!(p.status.code(), Some(code), "{p:?}");
        if code == 0 {
            assert!(p.stderr.is_empty());
        }
        String::from_utf8(p.stdout).unwrap()
    }
    fn snapshot(&self) -> String {
        self.run(&["targets", "app.qw", "--out", "snapshot", "--json"], 0)
    }
    fn replace(&self, id: &str, text: &str, code: i32) -> String {
        self.run(
            &[
                "replace",
                "app.qw",
                id,
                text,
                "--snapshot",
                "snapshot",
                "--out",
                "change",
                "--json",
            ],
            code,
        )
    }
    fn read(&self, p: &str) -> String {
        fs::read_to_string(self.0.join(p)).unwrap()
    }
}
impl Drop for Trial {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn an_index_change_is_an_independent_typed_preview() {
    let dir = Trial::new();
    let map = dir.snapshot();
    assert_eq!(dir.read("snapshot/source.qw"), SRC);
    assert_eq!(dir.run(&["targets", "app.qw", "--json"], 0), map);
    assert!(map.contains(r#""schema":"qwain.targets.v1""#));
    assert!(map.contains(r#""id":"e2","function":"pick","line":5"#));
    assert!(map.contains(
        r#""expression":"place","expected":"int","variables":["place","xs"],"examples":[4]"#
    ));
    let result = dir.replace("e2", "place - 1", 0);
    assert_eq!(result, dir.read("change/replacement.json"));
    assert!(result.contains(r#""candidate":"candidate.qw""#));
    assert_eq!(dir.read("app.qw"), SRC);
    let revised = SRC.replace("xs[place]", "xs[place - 1]");
    assert_eq!(dir.read("change/candidate.qw"), revised);
    assert!(dir
        .run(&["test", "change/candidate.qw", "--typed", "pick"], 0)
        .contains("1/1"));
    dir.replace("e2", "0", 2);
    assert_eq!(dir.read("change/candidate.qw"), revised);
}

#[test]
fn failed_lookup_stale_source_or_scope_violation_never_writes_output() {
    let dir = Trial::new();
    dir.snapshot();
    for (id, new) in [
        ("e9", "0"),
        ("e2", "place"),
        ("e2", "false"),
        ("e2", "unknown"),
        ("e2", "1\n\treturn 0"),
        ("e1", "return 0"),
    ] {
        let diagnostic = dir.replace(id, new, 2);
        assert!(diagnostic.contains(r#""error":"#), "{diagnostic}");
        assert!(!dir.0.join("change").exists());
    }
    fs::write(dir.0.join("app.qw"), format!("{SRC}\r\n")).unwrap();
    assert!(dir.replace("e2", "0", 2).contains("edit.stale_revision"));
    fs::write(dir.0.join("app.qw"), SRC).unwrap();
    fs::write(dir.0.join("snapshot/sites.txt"), "e2 0 0\n").unwrap();
    assert!(dir.replace("e2", "0", 2).contains("edit.stale_revision"));
    assert!(!dir.0.join("change").exists());
}

#[test]
fn a_well_typed_but_wrong_edit_remains_available_for_diagnosis() {
    let dir = Trial::new();
    dir.snapshot();
    dir.replace("e1", "9", 0);
    assert!(dir
        .run(&["test", "change/candidate.qw", "--json"], 1)
        .contains(r#""passed":0"#));
    assert_eq!(dir.read("app.qw"), SRC);
}
