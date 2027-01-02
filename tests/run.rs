mod kit;
use kit::*;
use mipprs::rules::Skip;
use mipprs::window::{Runner, Status};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

fn hashes(root: &Path, skip: &Path) -> BTreeMap<PathBuf, String> {
    let mut result = BTreeMap::new();
    for item in fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        if path == skip {
            continue;
        }
        if path.is_dir() {
            result.extend(hashes(&path, skip));
        } else {
            let hash = engine::publish::sha256_hex(&fs::read(&path).unwrap());
            result.insert(path, hash);
        }
    }
    result
}

#[test]
fn a_run_changes_textures_and_leaves_originals_alone() {
    let g = Game::new();
    let originals = || hashes(&g.s.instance, &g.s.output);
    let before = originals();
    assert!(g.run().contains("3 textures changed"));
    assert_eq!(before, originals());
    let files = hashes(&g.out("textures"), Path::new(""));
    assert_eq!(
        files.keys().cloned().collect::<Vec<_>>(),
        [g.out(A), g.out(B), g.out(C)]
    );
    assert_eq!(dimensions(g.out(A)), (32, 6));
    assert_eq!(dimensions(g.out(C)), (64, 7));
}

#[test]
fn a_second_run_writes_nothing() {
    let mut g = Game::new();
    g.run();
    g.host.free_space = |_| Some(2_000_000_000);
    assert!(g.run().starts_with("0 textures changed"));
}

#[test]
fn a_changed_source_is_done_again() {
    let g = Game::new();
    g.run();
    write(g.high().join(A), dds(128));
    assert!(g.run().starts_with("1 texture changed"));
    assert_eq!(dimensions(g.out(A)), (128, 8));
}

#[test]
fn its_own_output_is_not_a_source() {
    let g = Game::new();
    g.run();
    write(g.s.instance.join(LIST), "+Result\n+High\n+Low");
    g.run();
    assert!(g.out(A).exists());
    fs::remove_file(g.high().join(A)).unwrap();
    g.run();
    assert!(!g.out(A).exists());
}

#[test]
fn turning_a_part_off_asks() {
    let mut g = Game::new();
    g.run();
    g.s.mips = false;
    assert!(g.answer("mipmaps", 2).contains("Cancelled"));
    assert!(g.out(A).exists());
    g.answer("mipmaps", 0);
    assert!(g.out(A).exists());
    g.answer("mipmaps", 1);
    assert!(!g.out(A).exists());
    g.run();
}

#[test]
fn arrays_and_volumes_are_listed_and_replace_ordinary_results() {
    use texcore::dds::{dds_bytes, DdsDesc, Format, ResolvedHeader};

    let g = Game::new();
    g.run();
    assert!(g.out(A).exists() && g.out(B).exists());
    let mut array = dds_bytes(
        &DdsDesc {
            width: 4,
            height: 4,
            format: Format::Bc7,
            srgb: false,
            header: ResolvedHeader::Dx10,
        },
        &[vec![0; 16]],
    )
    .unwrap();
    let mut volume = array.clone();
    volume[132..136].copy_from_slice(&4u32.to_le_bytes());
    array.extend_from_within(148..);
    array[140..144].copy_from_slice(&2u32.to_le_bytes());
    write(g.high().join(A), &array);
    write(g.low().join(B), volume);
    broken_junction(&g.high().join("meshes"), &g.dir.path().join("missing"));
    let done = g.answer("meshes", 0);
    assert!(!g.out(A).exists() && !g.out(B).exists());
    assert!(!done.contains("a look"), "{done}");
    let report = g.report();
    assert!(report.contains("0 errors"), "{report}");
    assert!(report.contains(&format!("not an ordinary texture (2)\n{A}\n{B}")));
    assert!(!report.contains(Skip::Unread.text()));

    write(g.high().join(A), dds(32));
    g.run();
    fs::remove_file(g.high().join(A)).unwrap();
    write(g.low().join(A), array);
    g.run();
    assert_eq!(dimensions(g.out(A)), (32, 6));
    assert!(g
        .report()
        .contains("The earlier source could not be checked."));
}

#[test]
fn the_table_above() {
    let g = Game::new();
    g.run();
    let kept = || {
        assert_eq!(dimensions(g.out(A)), (32, 6));
        assert!(g.report().contains(A));
    };
    write(g.high().join(A), b"broken");
    g.run();
    kept();
    fs::rename(g.high(), g.dir.path().join("saved")).unwrap();
    write(g.low().join(A), dds(64));
    g.answer("High", 0);
    kept();
    fs::create_dir(g.high()).unwrap();
    g.run();
    kept();
    let link = g.high().join("textures");
    broken_junction(&link, &g.dir.path().join("missing"));
    g.answer("textures", 0);
    kept();
    fs::remove_dir(link).unwrap();
    fs::remove_file(g.low().join(A)).unwrap();
    write(g.s.instance.join(LIST), "-High\n+Low");
    g.run();
    assert!(!g.out(A).exists());
    write(g.low().join("meshes/b.nif"), b"bad mesh");
    g.answer("b.nif", 0);
    assert!(g.out(B).exists());
    fs::remove_file(g.low().join("meshes/b.nif")).unwrap();
    g.run();
    assert!(!g.out(B).exists());
    write(g.s.instance.join("profiles/Default/plugins.txt"), "");
    g.run();
    assert!(g.out(C).exists());
    assert!(g.report().contains(C));
    archive(&g.bsa(), A, 64);
    g.run();
    assert!(!g.out(C).exists());
}

#[test]
fn an_unlistable_subfolder_is_not_empty() {
    let g = Game::new();
    g.run();
    let path = g.high().join("textures");
    let acl = |op: &str, who: &str| {
        Command::new("icacls")
            .arg(&path)
            .args([op, who])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(acl("/deny", "*S-1-1-0:(RD)"));
    let blocked = fs::read_dir(&path).is_err();
    let mut w = g.start();
    let result = wait(&w);
    assert!(acl("/remove:d", "*S-1-1-0"));
    assert!(blocked);
    assert!(matches!(result, Status::Ask { .. }), "{result:?}");
    w.answer(0);
    done(&w);
    assert!(g.out(A).exists());
}
fn lock(path: &Path) -> File {
    File::options().read(true).share_mode(0).open(path).unwrap()
}

#[test]
fn a_locked_archive_stays_unknown_even_after_it_opens() {
    let mut g = Game::new();
    g.run();
    write(g.high().join(C), dds(4));
    let held = lock(&g.bsa());
    let mut w = g.start();
    assert!(matches!(wait(&w),Status::Ask{ref text,..} if text.contains("Art.bsa")));
    drop(held);
    w.answer(0);
    done(&w);
    assert_eq!(dimensions(g.out(C)), (64, 7));
    write(g.high().join(C), dds(128));
    let _held = lock(&g.bsa());
    g.run();
    assert_eq!(dimensions(g.out(C)), (64, 7));
    g.s.advanced.include_bsa = false;
    fs::remove_file(g.high().join(C)).unwrap();
    g.run();
    assert!(!g.out(C).exists());
}

#[test]
fn new_gaps_are_asked_about_once() {
    let g = Game::new();
    g.run();
    let bad = g.low().join("meshes/x.nif");
    write(&bad, b"bad");
    write(g.high().join(A), dds(128));
    assert!(g.answer("x.nif", 1).contains("Cancelled"));
    assert_eq!(dimensions(g.out(A)), (32, 6));
    g.answer("x.nif", 0);
    assert_eq!(dimensions(g.out(A)), (128, 8));
    g.run();
    write(g.low().join("meshes/y.nif"), b"bad");
    g.answer("y.nif", 0);
    fs::remove_file(&bad).unwrap();
    g.run();
    write(&bad, b"bad");
    g.answer("x.nif", 0);
}

#[test]
fn broken_and_excluded_textures_never_reach_the_planner_with_sizes() {
    let mut g = Game::new();
    g.resize();
    g.s.pbr = false;
    let pbr = "textures/pbr/t.dds";
    write(g.low().join("meshes/other.nif"), mesh(&[pbr]));
    write(g.low().join(pbr), b"bad PBR");
    write(g.high().join(A), b"bad DDS");
    write(g.low().join("textures/free.dds"), b"bad unused");
    g.run();
    assert!(!g.out(A).exists());
    assert!(!g.out(pbr).exists());
    assert_eq!(dimensions(g.out(B)), (8, 4));
    let text = g.report();
    for skip in [Skip::NotNamed, Skip::PbrOff, Skip::Unread] {
        assert!(text.contains(skip.text()), "{text}");
    }
    assert!(
        text.contains("1 need") || text.contains("1 error"),
        "{text}"
    );
}

#[test]
fn a_second_program_is_told_to_wait() {
    let mut g = Game::new();
    if let Some(path) = std::env::var_os("MIPPRS_TEST_LOCK") {
        g.host.data = path.into();
        g.s.output = g.s.instance.join("mods/Other");
        g.s.profile = "Other".into();
        write(g.s.instance.join("profiles/Other/modlist.txt"), "+Low");
        write(
            g.s.instance.join("profiles/Other/settings.ini"),
            "[General]\nLocalSettings=true",
        );
        assert!(matches!(wait(&g.start()),Status::Failed(s) if s.contains("another window")));
        assert!(!g.s.output.exists());
        return;
    }
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    assert!(matches!(wait(&w), Status::Ask { .. }));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_second_program_is_told_to_wait"])
        .env("MIPPRS_TEST_LOCK", &g.host.data)
        .output()
        .unwrap();
    w.cancel();
    done(&w);
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}

fn many() -> Game {
    let g = Game::new();
    for i in 0..8 {
        write(
            g.high()
                .join(format!("textures/actors/character/facegendata/{i}.dds")),
            dds(128),
        );
    }
    g
}

#[test]
fn cancel_keeps_what_is_written_and_goes_on() {
    static READY: AtomicBool = AtomicBool::new(false);
    static RESUME: AtomicBool = AtomicBool::new(false);
    let mut g = many();
    g.host.free_space = |out| {
        if out.join("textures").exists() {
            READY.store(true, Ordering::Release);
            while !RESUME.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
        }
        Some(u64::MAX)
    };
    let mut w = g.start();
    while !READY.load(Ordering::Acquire) {
        assert!(matches!(w.status(), Status::Running { .. }));
        std::thread::yield_now();
    }
    w.cancel();
    RESUME.store(true, Ordering::Release);
    let status = done(&w);
    let n = hashes(&g.out("textures"), Path::new("")).len();
    assert!((1..11).contains(&n));
    assert!(status.contains(&format!("Cancelled. {n} of 11")));
    assert!(g.run().starts_with(&format!("{} textures changed", 11 - n)));
}

#[test]
fn planning_reports_progress_without_a_trial() {
    static READY: AtomicBool = AtomicBool::new(false);
    static RESUME: AtomicBool = AtomicBool::new(false);
    let mut g = Game::new();
    g.run();
    fs::remove_file(g.high().join(A)).unwrap();
    g.host.free_space = |_| {
        READY.store(true, Ordering::Release);
        while !RESUME.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        Some(u64::MAX)
    };
    let w = g.start();
    while !READY.load(Ordering::Acquire) {
        assert!(matches!(w.status(), Status::Running { .. }));
        std::thread::yield_now();
    }
    let status = w.status();
    RESUME.store(true, Ordering::Release);
    assert!(
        matches!(&status, Status::Running { phase, done: 3, total: 3 } if phase == "Planning edits"),
        "{status:?}"
    );
    done(&w);
}

#[test]
fn too_little_space_writes_nothing() {
    let mut g = Game::new();
    g.run();
    write(g.high().join(A), dds(16));
    fs::remove_file(g.low().join(B)).unwrap();
    g.host.free_space = |_| Some(2_000_000_001);
    assert!(
        matches!(wait(&g.start()),Status::Failed(s) if s.contains("needs")&&s.contains("free"))
    );
    assert_eq!(dimensions(g.out(A)), (32, 6));
    assert!(g.out(B).exists());
}

#[test]
fn a_panic_after_publishing_asks_for_a_restart_and_recovers_ownership() {
    let mut g = Game::new();
    g.s.advanced.threads = 1;
    g.host.free_space = |_| {
        mipprs::output::on_step("published", |_| panic!("interrupted"));
        Some(u64::MAX)
    };
    let status = wait(&g.start());
    assert!(
        matches!(&status, Status::Failed(text) if text.contains("press Start again")),
        "{status:?}"
    );
    assert_eq!(dimensions(g.out(C)), (64, 7));
    g.host.free_space = |_| Some(u64::MAX);
    write(g.high().join(C), dds(32));
    g.run();
    assert_eq!(dimensions(g.out(C)), (32, 6));
}

#[test]
fn a_full_disk_stops_cleanly() {
    let mut g = many();
    g.host.free_space = |out| {
        Some(if out.join("textures").exists() {
            0
        } else {
            u64::MAX
        })
    };
    assert!(matches!(wait(&g.start()),Status::Failed(s) if s.contains("written")));
    let n = hashes(&g.out("textures"), Path::new("")).len();
    assert!((1..11).contains(&n));
    g.host.free_space = |_| Some(u64::MAX);
    assert!(g.run().starts_with(&format!("{} textures changed", 11 - n)));
}

#[test]
fn summary_first_writes_only_after_the_answer() {
    let mut g = Game::new();
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    assert!(
        matches!(wait(&w),Status::Ask{ref text,ref answers} if text.contains("3 textures would change")&&answers==&["Write","Cancel"])
    );
    assert!(g.report().contains(A));
    assert!(!g.out(A).exists());
    w.answer(1);
    done(&w);
    assert!(!g.out(A).exists());
    g.answer("Write them now?", 0);
    assert!(g.out(A).exists());
}

#[test]
fn pgpatcher_running_waits() {
    let mut g = Game::new();
    g.host.processes = || vec!["pgpatcher.exe".into()];
    let mut w = g.start();
    loop {
        match w.status() {
            Status::Running { phase, .. } => {
                if phase == "Waiting for PGPatcher to finish" {
                    break;
                }
            }
            s => panic!("{s:?}"),
        }
        std::thread::yield_now();
    }
    let t = Instant::now();
    w.cancel();
    assert!(done(&w).contains("Cancelled"));
    assert!(t.elapsed().as_secs() < 1);
    assert!(!g.out(A).exists());
}

#[test]
fn archives_can_be_left_out() {
    let mut g = Game::new();
    g.run();
    g.s.advanced.include_bsa = false;
    g.run();
    assert!(!g.out(C).exists());
    assert!(g.out(A).exists());
}

#[test]
fn a_lower_archive_does_not_exclude_a_missing_loose_mod() {
    let mut g = Game::new();
    g.s.advanced.include_bsa = false;
    write(g.high().join(C), dds(32));
    g.run();
    assert_eq!(dimensions(g.out(C)), (32, 6));
    fs::rename(g.high(), g.dir.path().join("saved")).unwrap();
    g.answer("High", 0);
    assert_eq!(dimensions(g.out(C)), (32, 6));
    write(g.s.instance.join(LIST), "-High\n+Low");
    g.run();
    assert!(!g.out(C).exists());
}

#[test]
fn a_listed_archive_entry_is_here_even_if_its_data_is_truncated() {
    let g = Game::new();
    g.run();
    write(g.s.instance.join("profiles/Default/plugins.txt"), "");
    let mut bytes = fs::read(g.bsa()).unwrap();
    bytes.pop();
    write(g.bsa(), bytes);
    let bsa = vfs::bsa::Bsa::open(&g.bsa()).unwrap();
    assert!(bsa.read(&bsa.entries[0]).is_err());
    g.run();
    assert!(
        g.report().contains("The earlier source is still there."),
        "{}",
        g.report()
    );
    assert!(g.out(C).exists());
}

#[test]
fn face_tints_are_resized_without_a_mesh() {
    let mut g = Game::new();
    g.resize();
    archive(&g.bsa(), FACE, 128);
    g.run();
    assert_eq!(dimensions(g.out(FACE)), (64, 7));
    write(g.low().join(FACE), dds(64));
    write(g.high().join(FACE), dds(32));
    g.run();
    assert_eq!(dimensions(g.out(FACE)), (16, 5));
}

#[test]
fn the_report_names_each_reason() {
    let g = Game::new();
    g.run();
    write(g.out(B), b"my file");
    write(g.low().join(B), dds(64));
    write(g.high().join(A), b"bad");
    for i in 0..205 {
        write(g.low().join(format!("textures/free{i}.dds")), b"");
    }
    write(g.high().join("PBRTextureSets/bad.json"), b"{");
    g.answer("bad.json", 0);
    let text = g.report();
    for part in [
        A,
        B,
        "did not write this file",
        "bad.json",
        Skip::NotNamed.text(),
        "5 more",
        "bytes",
    ] {
        assert!(text.contains(part), "missing {part}");
    }
    assert_eq!(text.matches("textures/free").count(), 200);
    assert_eq!(fs::read(g.out(B)).unwrap(), b"my file");
}

#[test]
fn an_excluded_normal_makes_the_same_mips_and_key_as_bake_off() {
    let mut g = Game::new();
    let mask = "textures/mask.dds";
    let normal = "textures/pbr/rock_n.dds";
    write(
        g.low().join("meshes/other.nif"),
        mesh(&["", normal, "", "", "", mask]),
    );
    let mut bytes = dds(16);
    bytes[128..].as_chunks_mut::<4>().0.fill([70, 220, 30, 190]);
    write(g.high().join(mask), &bytes);
    write(g.low().join(normal), dds(16));
    g.s.pbr = false;
    let status = g.run();
    assert!(!status.contains("a look"), "{}", g.report());
    assert_eq!(fs::read(g.out(mask)).unwrap()[bytes.len() + 1], 220);
    g.s.bake = false;
    g.host.free_space = |_| Some(2_000_000_000);
    g.run();
    g.host.free_space = |_| Some(u64::MAX);
    g.s.pbr = true;
    g.s.bake = true;
    let held = lock(&g.low().join(normal));
    g.run();
    assert!(g.report().contains(&format!("{mask} —")), "{}", g.report());
    assert!(g.report().contains("Files kept"));
    drop(held);

    fs::remove_file(g.low().join(normal)).unwrap();
    archive(&g.bsa(), normal, 16);
    g.s.advanced.include_bsa = false;
    g.host.free_space = |_| Some(2_000_000_000);
    assert!(!g.run().contains("a look"), "{}", g.report());
    assert!(g.report().contains("3 up to date"));
}

#[test]
fn a_bake_follows_its_normal_in_another_mod() {
    let mut g = Game::new();
    let mask = "textures/mask.dds";
    let normal = "textures/n.dds";
    write(
        g.low().join("meshes/other.nif"),
        mesh(&["", normal, "", "", "", mask]),
    );
    let mut bytes = dds(16);
    bytes[128..].as_chunks_mut::<4>().0.fill([70, 220, 30, 190]);
    write(g.high().join(mask), &bytes);
    let mut bumpy = dds(16);
    bumpy[128..]
        .as_chunks_mut::<8>()
        .0
        .fill([64, 128, 255, 255, 191, 128, 255, 255]);
    write(g.low().join(normal), &bumpy);
    g.run();
    let baked = fs::read(g.out(mask)).unwrap();
    assert!(baked[bytes.len() + 1] < 220);
    write(g.low().join(normal), b"invalid normal");
    g.run();
    let plain = fs::read(g.out(mask)).unwrap();
    assert_eq!(plain[bytes.len() + 1], 220);
    assert!(g.report().contains("without the normal map"));
    write(g.low().join(normal), bumpy);
    g.run();
    assert_eq!(fs::read(g.out(mask)).unwrap(), baked);
    g.s.complex = false;
    g.run();
    assert!(!g.out(mask).exists());
}

#[test]
fn a_failure_after_preview_keeps_only_that_earlier_result() {
    let mut g = Game::new();
    g.run();
    g.s.advanced.summary_first = true;
    write(g.high().join(A), dds(64));
    write(g.low().join(B), dds(128));
    let mut w = g.start();
    assert!(matches!(wait(&w), Status::Ask { .. }));
    let _held = lock(&g.high().join(A));
    w.answer(0);
    assert!(done(&w).contains("needs a look"));
    assert_eq!(dimensions(g.out(A)), (32, 6));
    assert_eq!(dimensions(g.out(B)), (128, 8));
    assert!(g.report().contains(A));
}

#[test]
fn a_mod_name_case_change_does_not_hide_a_missing_mod() {
    let g = Game::new();
    g.run();
    fs::rename(g.high(), g.dir.path().join("saved")).unwrap();
    write(g.s.instance.join(LIST), "+HIGH\n+Low");
    g.answer("HIGH", 0);
    assert_eq!(dimensions(g.out(A)), (32, 6));
}

#[test]
fn bad_pbr_files_are_gaps_but_do_not_hide_deleted_textures() {
    let g = Game::new();
    g.run();
    let json = g.low().join("PBRNifPatcher/bad.JSON");
    write(&json, b"{");
    fs::remove_file(g.low().join(B)).unwrap();
    g.answer("bad.JSON", 0);
    assert!(g.report().contains("bad.JSON"));
    assert!(!g.out(B).exists());

    write(g.low().join(B), dds(16));
    g.run();
    fs::remove_file(g.low().join(B)).unwrap();
    broken_junction(
        &g.low().join("PBRNifPatcher/sub"),
        &g.dir.path().join("missing"),
    );
    g.answer("sub", 0);
    assert!(g.out(B).exists());
}

#[test]
fn a_broken_mesh_does_not_freeze_the_other_results_in_its_mod() {
    let mut g = Game::new();
    write(g.low().join("meshes/damaged.nif"), b"bad");
    g.answer("damaged.nif", 0);
    assert_eq!(dimensions(g.out(B)), (16, 5));
    g.resize();
    g.run();
    assert_eq!(dimensions(g.out(B)), (8, 4));
    assert_eq!(dimensions(g.out(C)), (32, 6));
    fs::remove_file(g.low().join(B)).unwrap();
    g.run();
    assert!(g.report().contains("damaged.nif"));
    assert!(!g.out(B).exists());
}

fn broken_junction(link: &Path, target: &Path) {
    assert!(Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(std::path::absolute(link).unwrap())
        .arg(std::path::absolute(target).unwrap())
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn a_gap_naming_the_old_mod_protects_a_result_from_a_lower_copy() {
    let mut g = Game::new();
    g.run();
    broken_junction(&g.high().join("meshes"), &g.dir.path().join("missing"));
    g.resize();
    g.answer("meshes", 0);
    assert_eq!(dimensions(g.out(A)), (16, 5));
    fs::remove_file(g.high().join(A)).unwrap();
    write(g.low().join(A), dds(4));
    g.run();
    assert_eq!(dimensions(g.out(A)), (16, 5));
}

#[test]
fn resize_and_compression_are_kept_independently() {
    let mut g = Game::new();
    g.resize();
    g.s.compress = true;
    write(g.high().join(A), dds(256));
    g.run();
    let before = fs::read(g.out(A)).unwrap();
    g.s.resize = false;
    g.s.compress = false;
    let mut w = g.start();
    ask(&mut w, "smaller textures", 0);
    ask(&mut w, "compressed textures", 1);
    done(&w);
    assert_eq!(dimensions(g.out(A)), (128, 8));
    assert!(fs::read(g.out(A)).unwrap().len() > before.len());
    g.answer("smaller textures", 1);
    assert_eq!(dimensions(g.out(A)), (256, 9));
}

#[test]
fn go_on_remembers_the_gap_even_when_preview_is_cancelled() {
    let mut g = Game::new();
    write(g.low().join("meshes/bad.nif"), b"bad");
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    ask(&mut w, "bad.nif", 0);
    ask(&mut w, "Write them now?", 1);
    assert!(done(&w).contains("Cancelled"));
    g.s.advanced.summary_first = false;
    g.run();
}

#[test]
fn the_next_batch_must_fit_before_cleanup() {
    let mut g = Game::new();
    g.run();
    fs::remove_file(g.low().join(B)).unwrap();
    for i in 0..8 {
        write(
            g.high()
                .join(format!("textures/actors/character/facegendata/{i}.dds")),
            dds(64),
        );
    }
    g.host.free_space = |out| {
        Some(if out.join("textures/actors").exists() {
            1
        } else {
            u64::MAX
        })
    };
    assert!(matches!(wait(&g.start()),Status::Failed(s) if s.contains("written")));
    assert!(g.out(B).exists());
    assert_eq!(hashes(&g.out("textures/actors"), Path::new("")).len(), 4);
}

#[test]
fn when_the_only_mesh_is_unreadable_in_another_mod() {
    let g = Game::new();
    g.run();
    write(g.low().join("meshes/a.nif"), b"broken");
    g.answer("a.nif", 0);
    assert!(g.out(A).exists());
    assert!(g.report().contains("missed a use"));
}
