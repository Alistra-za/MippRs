use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use engine::publish::sha256_hex;
use mipprs::files::Stamp;
use mipprs::output::{self, safe_path, Entry, Gone, Origin, Output, Put};
use modscan::mo2::Instance;
use tempfile::TempDir;

const PATH: &str = "textures/armor/a.dds";
const RECORD: &str = "mippr-record.json";
const JOURNAL: &str = "mippr-journal.jsonl";
const TMP: &str = "mippr-record.json.tmp";

fn setup() -> (TempDir, Instance, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("MO2");
    let inst = Instance {
        game_data: dir.path().join("Game/Data"),
        mods: root.join("mods"),
        overwrite: root.join("overwrite"),
        profiles: root.join("profiles"),
        root,
        profile: "Default".into(),
        leave_out: None,
    };
    for path in [&inst.mods, &inst.game_data, &inst.overwrite] {
        fs::create_dir_all(path).unwrap();
    }
    let out = inst.mods.join("Output");
    (dir, inst, out)
}

fn entry(key: &str) -> Entry {
    Entry {
        sha256: String::new(),
        size: 0,
        mtime: 0,
        source: Origin {
            root: "Mod/a.bsa".into(),
            mod_folder: Some("Mod".into()),
            in_archive: true,
        },
        source_stamp: Stamp {
            size: 123,
            mtime: 456,
        },
        key: key.into(),
        mips: true,
        compressed: false,
        optimised: false,
        resized: true,
    }
}

fn current(out: &Output, e: &Entry) -> bool {
    out.current(PATH, &e.source, &e.source_stamp, &e.key)
}

fn put(out: &Output, bytes: &str) {
    assert_eq!(
        out.put(PATH, bytes.as_bytes(), entry(bytes)).unwrap(),
        Put::Written
    );
}

#[test]
fn a_second_run_finds_its_files_current() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    assert_eq!(out.put(PATH, b"old", entry("new")).unwrap(), Put::Same);
    out.save().unwrap();
    drop(out);
    assert_eq!(fs::metadata(dir.join(JOURNAL)).unwrap().len(), 0);
    let record = dir.join(RECORD);
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    old["accepted_gaps"] = serde_json::json!(["missing"]);
    fs::write(&record, old.to_string()).unwrap();
    let out = Output::open(&dir, &inst).unwrap();
    assert!(!fs::read_to_string(record)
        .unwrap()
        .contains("accepted_gaps"));
    let mut e = entry("new");
    e.size = 3;
    e.sha256 = sha256_hex(b"old");
    let file = dir.join(PATH);
    e.mtime = fs::metadata(&file)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    assert_eq!(out.entries(), vec![(PATH.to_owned(), e.clone())]);
    assert!(current(&out, &e));
    let touch = || {
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(123456))
            .unwrap()
    };
    touch();
    assert!(current(&out, &e));
    fs::write(&file, b"abc").unwrap();
    touch();
    assert!(!current(&out, &e));
}

#[test]
fn a_changed_source_or_key_is_not_current() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "one");
    let e = entry("one");
    assert!(current(&out, &e));
    let mut other = e.clone();
    other.source.root = "another.bsa".into();
    assert!(!current(&out, &other));
    other = e.clone();
    other.source_stamp.mtime += 1;
    assert!(!current(&out, &other));
    assert!(!current(&out, &entry("two")));
    fs::remove_file(dir.join(PATH)).unwrap();
    assert!(!current(&out, &e));
}

fn junction(link: &Path, target: &Path) {
    let result = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(std::path::absolute(link).unwrap())
        .arg(std::path::absolute(target).unwrap())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn foreign_files_stay() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    let file = dir.join(PATH);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let refuse = || {
        for bytes in [b"mod", b"new"] {
            assert!(matches!(
                out.put(PATH, bytes, entry("x")),
                Ok(Put::Foreign(_))
            ));
            assert!(matches!(out.remove(PATH), Ok(Gone::Foreign(_))));
        }
    };
    fs::write(&file, b"mod").unwrap();
    refuse();
    assert!(out.entries().is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"mod");
    fs::remove_file(&file).unwrap();
    put(&out, "old");
    out.save().unwrap();
    fs::write(&file, b"mod").unwrap();
    refuse();
    assert_eq!(fs::read(&file).unwrap(), b"mod");
    fs::remove_file(&file).unwrap();
    junction(&file, &inst.game_data);
    refuse();
    assert_eq!(
        fs::canonicalize(&file).unwrap(),
        fs::canonicalize(&inst.game_data).unwrap()
    );
    drop(out);
    assert_eq!(fs::metadata(dir.join(JOURNAL)).unwrap().len(), 0);
}

fn crash(point: &'static str, run: impl FnOnce()) {
    output::on_step(point, |_| panic!("interrupted"));
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"interrupted"), "{point}");
}

fn check_after_crash(dir: &Path, inst: &Instance, expected: Option<&str>) {
    let out = Output::open(dir, inst).unwrap();
    match expected {
        Some(s) => {
            assert_eq!(fs::read(dir.join(PATH)).unwrap(), s.as_bytes());
            assert!(current(&out, &entry(s)));
            assert_eq!(out.entries()[0].1.sha256, sha256_hex(s.as_bytes()));
        }
        None => {
            assert!(out.entries().is_empty());
            assert!(!dir.join(PATH).try_exists().unwrap());
        }
    }
}

#[test]
fn a_crash_at_every_point_is_recovered() {
    for initial in [None, Some("old")] {
        for (point, expected) in [
            ("before start", initial),
            ("start", initial),
            ("published", Some("new")),
            ("done", Some("new")),
        ] {
            let (_dir, inst, dir) = setup();
            let out = Output::open(&dir, &inst).unwrap();
            assert!(dir.join(RECORD).is_file());
            if let Some(bytes) = initial {
                put(&out, bytes);
            }
            crash(point, || put(&out, "new"));
            drop(out);
            check_after_crash(&dir, &inst, expected);
        }
    }
    for (point, expected) in [
        ("before removing", Some("old")),
        ("removing", Some("old")),
        ("deleted", None),
        ("removed", None),
    ] {
        let (_dir, inst, dir) = setup();
        let out = Output::open(&dir, &inst).unwrap();
        put(&out, "old");
        crash(point, || {
            out.remove(PATH).unwrap();
        });
        drop(out);
        check_after_crash(&dir, &inst, expected);
    }
}

#[test]
fn a_crash_while_saving() {
    for point in ["before rename", "renamed", "before truncate"] {
        let (_dir, inst, dir) = setup();
        let out = Output::open(&dir, &inst).unwrap();
        put(&out, "old");
        out.save().unwrap();
        assert_eq!(out.remove(PATH).unwrap(), Gone::Removed);
        put(&out, "new");
        crash(point, || out.save().unwrap());
        drop(out);
        assert_eq!(dir.join(TMP).exists(), point == "before rename");
        assert!(fs::metadata(dir.join(JOURNAL)).unwrap().len() > 0);
        check_after_crash(&dir, &inst, Some("new"));
        assert!(!dir.join(TMP).exists());
    }
}

#[test]
fn an_unfinished_step_never_claims_other_bytes() {
    for point in ["start", "removing"] {
        let (_dir, inst, dir) = setup();
        let out = Output::open(&dir, &inst).unwrap();
        put(&out, "old");
        out.save().unwrap();
        crash(point, || {
            if point == "start" {
                put(&out, "new")
            } else {
                out.remove(PATH).unwrap();
            }
        });
        drop(out);
        fs::write(dir.join(PATH), "mod").unwrap();
        let out = Output::open(&dir, &inst).unwrap();
        assert!(out.entries().is_empty());
        assert!(matches!(out.remove(PATH), Ok(Gone::Foreign(_))));
        assert_eq!(fs::read(dir.join(PATH)).unwrap(), b"mod");
    }
}

#[test]
fn an_equal_file_appearing_after_start_stays_foreign() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    output::on_step("start", |file| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "mod").unwrap();
    });
    assert!(matches!(
        out.put(PATH, b"mod", entry("mod")),
        Ok(Put::Foreign(_))
    ));
    drop(out);
    let out = Output::open(&dir, &inst).unwrap();
    assert!(out.entries().is_empty());
    assert!(matches!(out.remove(PATH), Ok(Gone::Foreign(_))));
    assert_eq!(fs::read(dir.join(PATH)).unwrap(), b"mod");
}

#[test]
fn a_foreign_file_that_replaces_ours_during_a_removal_is_kept_and_named() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    let held = std::rc::Rc::new(std::cell::RefCell::new(None));
    let lock = held.clone();
    output::on_step("removing", move |file| {
        fs::write(file, "user").unwrap();
        // Allow the move aside, but deny the read after it.
        lock.replace(Some(
            File::options().read(true).share_mode(4).open(file).unwrap(),
        ));
    });
    let result = out.remove(PATH).unwrap();
    drop(held);
    let Gone::Kept { at, why } = result else {
        panic!("{result:?}")
    };
    assert!(!why.is_empty());
    assert_eq!(fs::read(at).unwrap(), b"user");
    drop(out);
    let out = Output::open(&dir, &inst).unwrap();
    assert!(matches!(out.remove(PATH), Ok(Gone::Foreign(_))));
}

#[test]
fn temporary_files_are_only_listed() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    let file = dir.join(PATH);
    let yours = file.with_file_name(".sdc-del-0.tmp");
    let kept = file.with_file_name("a.dds.kept-1");
    let aside = file.with_file_name(".sdc-del-1.tmp");
    fs::write(&yours, "old").unwrap();
    fs::write(&kept, "kept").unwrap();
    fs::write(file.with_file_name("other.tmp"), "other").unwrap();
    crash("removing", || {
        out.remove(PATH).unwrap();
    });
    drop(out);
    fs::rename(&file, &aside).unwrap();
    let out = Output::open(&dir, &inst).unwrap();
    assert!(out.entries().is_empty());
    assert!(!file.exists());
    assert_eq!(out.interrupted().len(), 3);
    for (path, bytes) in [(yours, "old"), (kept, "kept"), (aside, "old")] {
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
        assert!(out.interrupted().contains(&(
            fs::canonicalize(path).unwrap(),
            "MippRs was interrupted here. This may be a file of yours."
        )));
    }
}

#[test]
fn an_unreadable_record_stops() {
    for name in [RECORD, JOURNAL] {
        let (_dir, inst, dir) = setup();
        let out = Output::open(&dir, &inst).unwrap();
        assert!(Output::open(&dir, &inst).is_err());
        drop(out);
        let file = dir.join(name);
        let held = File::options()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let reason = Output::open(&dir, &inst).err().unwrap();
        assert!(reason.contains(name), "{reason}");
        drop(held);
        fs::write(&file, b"bad\n").unwrap();
        assert!(Output::open(&dir, &inst).is_err());
        assert_eq!(fs::read(file).unwrap(), b"bad\n");
    }
}

#[test]
fn an_unreadable_texture_is_not_missing() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    out.save().unwrap();
    let lock = || {
        File::options()
            .read(true)
            .share_mode(0)
            .open(dir.join(PATH))
            .unwrap()
    };
    let held = lock();
    assert!(out.remove(PATH).is_err());
    assert!(out.put(PATH, b"new", entry("new")).is_err());
    drop(held);
    crash("start", || put(&out, "new"));
    drop(out);
    let before = fs::read(dir.join(JOURNAL)).unwrap();
    let held = lock();
    assert!(Output::open(&dir, &inst).is_err());
    assert_eq!(fs::read(dir.join(JOURNAL)).unwrap(), before);
    drop(held);
    check_after_crash(&dir, &inst, Some("old"));
}

#[test]
fn a_cut_off_last_line() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    drop(out);
    let mut file = File::options()
        .append(true)
        .open(dir.join(JOURNAL))
        .unwrap();
    file.write_all(b"{\"path\":\"textures/\xe2").unwrap();
    drop(file);
    check_after_crash(&dir, &inst, Some("old"));
}

#[test]
fn a_hard_linked_journal_is_never_written() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    drop(out);
    for name in [JOURNAL, TMP] {
        let path = dir.join(name);
        if name == TMP {
            fs::write(&path, "user").unwrap();
        }
        let original = inst.root.join(name);
        fs::hard_link(&path, &original).unwrap();
        let before = fs::read(&original).unwrap();
        let out = Output::open(&dir, &inst).unwrap();
        put(&out, name);
        out.save().unwrap();
        assert_eq!(fs::read(&original).unwrap(), before);
    }
}

#[test]
fn record_and_journal_links_are_refused() {
    for name in [RECORD, JOURNAL, TMP] {
        let (_dir, inst, dir) = setup();
        drop(Output::open(&dir, &inst).unwrap());
        let file = dir.join(name);
        let target = inst.root.join(name);
        if name == TMP {
            fs::write(&file, "user").unwrap();
        }
        fs::rename(&file, &target).unwrap();
        let bytes = fs::read(&target).unwrap();
        if let Err(e) = std::os::windows::fs::symlink_file(&target, &file) {
            assert_eq!(e.raw_os_error(), Some(1314));
            junction(&file, &inst.root);
        }
        assert!(Output::open(&dir, &inst).is_err());
        assert_eq!(fs::read(target).unwrap(), bytes);
        assert!(engine::publish::is_reparse_point(
            &fs::symlink_metadata(file).unwrap()
        ));
    }
}

#[test]
fn escaping_paths_are_refused() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    assert_eq!(safe_path(PATH).unwrap(), Path::new(PATH));
    for path in [
        "textures/../../x.dds",
        r"textures\..\x",
        "c:/x",
        "textures/con.dds",
        "textures/a./b.dds",
        "textures/aux .dds",
        "textures/CoM1",
        "textures/lpt².dds",
        "textures/a /x",
        "textures/b:c",
        "textures//x",
        "textures/",
        "textures/./x",
        "textures/a*",
        "textures/PRN.txt",
        "textures/nuL",
        "textures/<>",
        "textures/a\0",
    ] {
        assert!(safe_path(path).is_none(), "{path}");
        assert!(!matches!(
            out.put(path, b"x", entry("x")),
            Ok(Put::Written | Put::Same)
        ));
        assert!(!matches!(out.remove(path), Ok(Gone::Removed)));
    }
    put(&out, "old");
    out.save().unwrap();
    drop(out);
    let outside = inst.mods.join("x.dds");
    fs::write(&outside, "old").unwrap();
    let bad = "textures/../../x.dds";
    let record = fs::read_to_string(dir.join(RECORD)).unwrap();
    fs::write(dir.join(RECORD), record.replace(PATH, bad)).unwrap();
    assert!(Output::open(&dir, &inst).is_err());
    fs::write(dir.join(RECORD), record).unwrap();
    let out = Output::open(&dir, &inst).unwrap();
    crash("removing", || {
        out.remove(PATH).unwrap();
    });
    drop(out);
    let log = fs::read_to_string(dir.join(JOURNAL)).unwrap();
    fs::write(dir.join(JOURNAL), log.replace(PATH, bad)).unwrap();
    assert!(Output::open(&dir, &inst).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"old");
}

#[test]
fn a_junction_inside_the_output_is_never_followed() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    let other = inst.mods.join("Other");
    let armor = dir.join("textures/armor");
    fs::rename(&armor, &other).unwrap();
    junction(&armor, &other);
    let why = "a folder on the way is a link";
    assert!(!current(&out, &entry("old")));
    assert_eq!(
        out.put(PATH, b"new", entry("new")).unwrap(),
        Put::Foreign(why.into())
    );
    assert_eq!(out.remove(PATH).unwrap(), Gone::Foreign(why.into()));
    assert_eq!(fs::read(other.join("a.dds")).unwrap(), b"old");
    assert_eq!(
        fs::canonicalize(armor).unwrap(),
        fs::canonicalize(other).unwrap()
    );
}

#[test]
fn remove_cleans_empty_folders_only() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    let keep = dir.join("textures/armor/keep");
    fs::write(&keep, "user").unwrap();
    assert_eq!(out.remove(PATH).unwrap(), Gone::Removed);
    assert_eq!(fs::read(&keep).unwrap(), b"user");
    fs::remove_file(keep).unwrap();
    let path = "textures/armor/more/a.dds";
    assert_eq!(out.put(path, b"old", entry("old")).unwrap(), Put::Written);
    assert_eq!(out.remove(path).unwrap(), Gone::Removed);
    assert!(!dir.join("textures/armor").exists());
    assert!(dir.join("textures").is_dir());
    drop(out);
    assert!(Output::open(&dir, &inst).unwrap().entries().is_empty());
}

#[test]
fn cleanup_checks_the_folders_again() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    put(&out, "old");
    let other = inst.mods.join("Other");
    fs::create_dir_all(other.join("armor")).unwrap();
    let textures = dir.join("textures");
    let target = other.clone();
    output::on_step("deleted", move |_| {
        fs::rename(&textures, textures.with_file_name("away")).unwrap();
        junction(&textures, &target);
    });
    out.remove(PATH).unwrap();
    assert!(other.join("armor").is_dir());
}

#[test]
fn check_folder() {
    let (_dir, inst, dir) = setup();
    let game = inst.game_data.parent().unwrap();
    let mut reasons = BTreeSet::new();
    for path in [
        Path::new(""),
        &inst.mods,
        game,
        &inst.overwrite,
        &inst.mods.join("Mod/inside"),
    ] {
        let reason = output::check_folder(path, &inst).unwrap_err();
        assert!(reasons.insert(reason));
        assert!(Output::open(path, &inst).is_err());
    }
    let link = inst.root.join("linked");
    junction(&link, &inst.mods);
    for path in [
        &link,
        &inst.root,
        &inst.game_data.join("new"),
        &link.join("mod/new"),
        &inst.mods.join("mod/../.."),
    ] {
        assert!(
            output::check_folder(path, &inst).is_err(),
            "{}",
            path.display()
        );
    }
    output::check_folder(&dir, &inst).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("meta.ini"), "user").unwrap();
    fs::write(dir.join(TMP), "cut").unwrap();
    output::check_folder(&dir, &inst).unwrap();
    fs::write(dir.join("file"), "user").unwrap();
    assert!(reasons.insert(output::check_folder(&dir, &inst).unwrap_err()));
    fs::remove_file(dir.join("file")).unwrap();
    drop(Output::open(&dir, &inst).unwrap());
    assert_eq!(fs::read(dir.join("meta.ini")).unwrap(), b"user");
    output::check_folder(&dir, &inst).unwrap();
    let mut other = inst.clone();
    other.profile.push('2');
    assert!(reasons.insert(output::check_folder(&dir, &other).unwrap_err()));
    other = inst.clone();
    other.root = inst.game_data.clone();
    assert!(reasons.insert(output::check_folder(&dir, &other).unwrap_err()));
}

#[test]
fn saving_during_steps_loses_none() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    let barrier = std::sync::Barrier::new(9);
    thread::scope(|scope| {
        let out = &out;
        let barrier = &barrier;
        for i in 0..8 {
            scope.spawn(move || {
                barrier.wait();
                for j in 0..8 {
                    let path = format!("textures/{i}/{j}.dds");
                    assert_eq!(out.put(&path, b"old", entry("old")).unwrap(), Put::Written);
                }
            });
        }
        barrier.wait();
        for _ in 0..8 {
            out.save().unwrap();
        }
    });
    drop(out);
    let out = Output::open(&dir, &inst).unwrap();
    assert_eq!(out.entries().len(), 64);
    for (path, e) in out.entries() {
        assert!(out.current(&path, &e.source, &e.source_stamp, "old"));
    }
}

#[test]
fn save_waits_for_publication() {
    let (_dir, inst, dir) = setup();
    let out = Output::open(&dir, &inst).unwrap();
    thread::scope(|scope| {
        let (start, ready) = std::sync::mpsc::channel();
        let (finish, saved) = std::sync::mpsc::channel();
        let out = &out;
        scope.spawn(move || {
            ready.recv().unwrap();
            out.save().unwrap();
            let _ = finish.send(());
        });
        output::on_step("published", move |_| {
            start.send(()).unwrap();
            assert_eq!(
                saved.recv_timeout(Duration::from_millis(300)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
        });
        put(out, "old");
    });
    drop(out);
    check_after_crash(&dir, &inst, Some("old"));
}

#[test]
fn a_link_created_during_a_step_blocks_the_write_or_removal() {
    for point in ["start", "removing"] {
        let (_dir, inst, dir) = setup();
        let out = Output::open(&dir, &inst).unwrap();
        put(&out, "old");
        let other = inst.mods.join("Other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("a.dds"), "old").unwrap();
        let armor = dir.join("textures/armor");
        let target = other.clone();
        output::on_step(point, move |_| {
            fs::rename(&armor, armor.with_file_name("away")).unwrap();
            junction(&armor, &target);
        });
        if point == "start" {
            assert!(matches!(
                out.put(PATH, b"new", entry("new")),
                Ok(Put::Foreign(_))
            ));
        } else {
            assert!(matches!(out.remove(PATH), Ok(Gone::Foreign(_))));
        }
        assert_eq!(fs::read(other.join("a.dds")).unwrap(), b"old");
        drop(out);
        assert!(Output::open(&dir, &inst).is_ok());
    }
}

#[test]
fn overlapping_puts_leave_a_readable_journal() {
    let (_dir, inst, dir) = setup();
    let out = std::sync::Arc::new(Output::open(&dir, &inst).unwrap());
    let other = out.clone();
    output::on_step("start", move |_| {
        let _ = other.put(PATH, b"two", entry("two"));
    });
    let _ = out.put(PATH, b"one", entry("one"));
    drop(out);
    let bytes = fs::read_to_string(dir.join(PATH)).unwrap();
    assert!(matches!(bytes.as_str(), "one" | "two"));
    check_after_crash(&dir, &inst, Some(&bytes));
}
