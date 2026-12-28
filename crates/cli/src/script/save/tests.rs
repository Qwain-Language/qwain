use super::Target;
use std::fs;

mod common {
    include!("../../../tests/common/mod.rs");
}

#[cfg(windows)]
#[test]
fn only_unsupported_package_links_allow_a_direct_write() {
    let dir = common::temp_dir("exfat");
    let path = dir.join("rates.qw");
    let target = Target::grant(path.to_str().unwrap()).unwrap();
    let finish = |code| target.package_link_error(std::io::Error::from_raw_os_error(code), "rate");
    assert_eq!(finish(5), Err("save.publish"));
    assert!(!path.exists());
    finish(1).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"rate");
    fs::write(&path, "edited").unwrap();
    assert_eq!(finish(50), Err("save.changed"));
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    drop(target);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_package_without_hard_links_keeps_the_file_exclusive_and_never_replaces_it() {
    use std::io::Write;
    let dir = common::temp_dir("exclusive");
    let path = dir.join("rates.qw");
    let name = path.to_str().unwrap();
    let mut file = super::exclusive_new(name).unwrap();
    file.write_all(b"first").unwrap();
    assert!(fs::read(&path).is_err());
    assert!(super::exclusive_new(name).is_err());
    drop(file);
    assert_eq!(super::exclusive_new(name).unwrap_err(), "save.changed");
    assert_eq!(fs::read(&path).unwrap(), b"first");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_first_snapshot_is_not_refreshed_by_another_read() {
    let dir = common::temp_dir("stale");
    let file = dir.join("data.json");
    let name = file.to_str().unwrap();
    fs::write(&file, "ABC\r\n").unwrap();
    let mut target = Target::grant(name).unwrap();
    target.observe("ABC\r\n");
    fs::write(&file, "ABD\r\n").unwrap();
    assert_eq!(target.publish(name, "new"), Err("save.changed".into()));
    assert_eq!(fs::read(&file).unwrap(), b"ABD\r\n");
    assert!(!target.temp.exists());
    target.observe("ABD\r\n");
    fs::write(&file, "ABC\r\n").unwrap();
    assert_eq!(target.publish(name, "new"), Err("save.changed".into()));
    assert_eq!(fs::read(&file).unwrap(), b"ABC\r\n");
    drop(target);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn creation_and_replacement_are_never_interchangeable() {
    let dir = common::temp_dir("changed");
    let path = dir.join("app.txt");
    let name = path.to_str().unwrap();
    let missing = Target::grant(name).unwrap();
    fs::write(&path, "other").unwrap();
    assert_eq!(missing.publish(name, "mine"), Err("save.changed".into()));
    assert_eq!(fs::read(&path).unwrap(), b"other");
    let mut existing = Target::grant(name).unwrap();
    existing.observe("other");
    fs::remove_file(&path).unwrap();
    assert_eq!(existing.publish(name, "mine"), Err("save.changed".into()));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    drop((existing, missing));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn two_writers_of_the_same_version_cannot_both_win() {
    let dir = common::temp_dir("compete");
    let path = dir.join("state");
    let name = path.to_str().unwrap();
    fs::write(&path, "old").unwrap();
    let barrier = std::sync::Barrier::new(2);
    let save = |value| {
        let mut target = Target::grant(name).unwrap();
        target.observe("old");
        barrier.wait();
        target.publish(name, value)
    };
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| save("alice"));
        let b = save("bob");
        (a.join().unwrap(), b)
    });
    let text = fs::read_to_string(path).unwrap();
    assert_eq!(a.is_ok(), text == "alice", "{a:?} {b:?}");
    assert_eq!(b.is_ok(), text == "bob", "{a:?} {b:?}");
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn moved_parents_and_links_do_not_redirect_a_save() {
    use std::os::unix::fs::symlink;
    let dir = common::temp_dir("link");
    let dest = dir.join("store");
    fs::create_dir(&dest).unwrap();
    let path = dest.join("db");
    let name = path.to_str().unwrap();
    let other = dir.join("unrelated");
    fs::write(&other, "other").unwrap();
    let target = Target::grant(name).unwrap();
    symlink(&other, &path).unwrap();
    assert!(matches!(Target::grant(name), Err("save.not_file")));
    assert_eq!(target.publish(name, "new"), Err("save.not_file".into()));
    fs::rename(&dest, dir.join("moved")).unwrap();
    fs::create_dir(&dest).unwrap();
    assert_eq!(target.publish(name, "new"), Err("save.directory".into()));
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    assert_eq!(fs::read(other).unwrap(), b"other");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn publish_errors_retain_the_os_number_without_copying_arbitrary_error_text() {
    let code = "save.replace";
    let message = super::publication_error(code, std::io::Error::from_raw_os_error(12345));
    assert!(message.starts_with("save.replace os_error=12345 kind="));
    let local = std::io::Error::other("private file name and data");
    assert_eq!(super::publication_error(code, local), code);
}

#[test]
fn binary_replacement_requires_the_exact_observed_bytes() {
    let dir = common::temp_dir("binary-changed");
    let path = dir.join("state.bin");
    let name = path.to_str().unwrap();
    fs::write(&path, [0, 255, 1]).unwrap();
    let mut target = Target::grant(name).unwrap();
    target.observe([0, 255, 1]);
    fs::write(&path, [0, 254, 1]).unwrap();
    assert_eq!(target.publish(name, [42]), Err("save.changed".into()));
    assert_eq!(fs::read(&path).unwrap(), [0, 254, 1]);
    drop(target);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}
