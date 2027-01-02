mod kit;
use kit::*;
use mipprs::rules::Skip;
use mipprs::run::Worker;
use mipprs::settings::{Line, Match, Type};
use mipprs::window::{Runner, Status};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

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
fn families_in_preview_changes_and_skips() {
    let mut g = Game::new();
    let mask = "textures/m.dds";
    let skin = "textures/a_rfaos.dds";
    let mut bytes = dds(16);
    bytes[128..].as_chunks_mut::<4>().0.fill([70, 220, 30, 190]);
    for (path, name) in [(mask, "m"), (skin, "skin")] {
        write(g.low().join(path), &bytes);
        write(
            g.low().join(format!("meshes/{name}.nif")),
            mesh(&["", "", "", "", "", path]),
        );
    }
    let counts = "Vanilla 3, complex material 1, Community Shaders 1";
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    assert!(matches!(wait(&w), Status::Ask{ref text,..} if text.contains(counts)));
    let preview = g.report();
    w.answer(0);
    assert!(!done(&w).contains(counts));
    let report = g.report();
    assert!(report.contains(counts), "{report}");
    for (text, heading) in [(&preview, "Planned changes"), (&report, "Changed textures")] {
        let mut rest = text.split_once(heading).unwrap().1;
        for part in [
            "Vanilla (3)",
            C,
            A,
            B,
            "Complex material (1)",
            mask,
            "Community Shaders (1)",
            skin,
        ] {
            rest = rest
                .split_once(part)
                .unwrap_or_else(|| panic!("{part} in {text}"))
                .1;
        }
    }
    g.s.advanced.summary_first = false;
    g.s.pbr = false;
    g.run();
    let report = g.report();
    assert!(
        report.contains(&format!("Community Shaders (1)\n{skin}")),
        "{report}"
    );
}

#[test]
fn flow_change_replaces_a_colour_result() {
    let g = Game::new();
    let name = "textures/hair_flow.dds";
    let mut bytes = dds(16);
    bytes[128..]
        .as_chunks_mut::<8>()
        .0
        .fill([0, 0, 0, 0, 200, 200, 200, 200]);
    write(g.low().join(name), &bytes);
    for ty in [0, 6] {
        write(
            g.low().join("meshes/other.nif"),
            lighting_mesh(&["", "", "", "", "", "", "", name], ty, 1 << 27, &[]),
        );
        g.run();
        let result = fs::read(g.out(name)).unwrap();
        assert_eq!(result[bytes.len()] == 100, ty == 6, "{}", g.report());
    }
}

#[test]
fn unreadable_sidecar_keeps_the_last_result() {
    let g = Game::new();
    let path = "textures/hair_n.dds";
    let json = g.low().join("textures/hair_n.json");
    write(&json, r#"{"normal_flow":true}"#);
    write(g.low().join(path), dds(16));
    write(g.low().join("meshes/other.nif"), mesh(&["", path]));
    g.run();
    let packed = fs::read(g.out(path)).unwrap();
    let held = lock(&json);
    g.run();
    assert!(g.report().contains("hair_n.json"));
    let current = fs::read(g.out(path)).unwrap();
    assert!(current == packed);
    drop(held);
    fs::remove_file(json).unwrap();
    g.run();
    assert!(fs::read(g.out(path)).unwrap() != packed);
}

#[test]
fn archived_sidecar_marks_a_loose_normal_with_archives_off() {
    let mut g = Game::new();
    g.s.advanced.include_bsa = false;
    let normal = "textures/hair_n.dds";
    let bytes = dds(16);
    write(g.low().join(normal), &bytes);
    write(g.low().join("meshes/other.nif"), mesh(&["", normal]));
    archive_file(
        &g.low().join("Art - Textures.bsa"),
        "textures/hair_n.json",
        br#"{"normal_flow":true}"#,
    );
    g.run();
    let result = fs::read(g.out(normal)).unwrap();
    assert_eq!(result[bytes.len() + 2], 42, "{}", g.report());
    assert!(!g.out(C).exists());
}

#[test]
fn archived_hair_marker_or_sidecar_preserves_flow_in_slot_one() {
    let g = Game::new();
    let normal = "textures/hair_n.dds";
    let bytes = dds(16);
    write(g.low().join(normal), &bytes);
    let marked = lighting_mesh(&["", normal], 6, 0, &["CSHairNormalFlow"]);
    for (name, data) in [
        ("meshes/marked.nif", marked.as_slice()),
        (
            "textures/hair_n.json",
            br#"{"normal_flow":true}"#.as_slice(),
        ),
    ] {
        archive_file(&g.bsa(), name, data);
        write(
            g.low().join("meshes/normal.nif"),
            lighting_mesh(&["", normal], 0, 1 << 23, &[]),
        );
        g.run();
        let result = fs::read(g.out(normal)).unwrap_or_else(|_| panic!("{}", g.report()));
        assert_eq!(result[bytes.len() + 2], 42, "{}", g.report());
    }
}

#[test]
fn mesh_cache_keeps_hits_and_drops_unused_paths_and_roots() {
    let g = Game::new();
    let normal = "textures/hair_n.dds";
    write(g.low().join(normal), dds(16));
    let hair = lighting_mesh(&["", normal], 6, 0, &[]);
    let keep = "meshes/keep.nif";
    let old = g.low().join("meshes/old.nif");
    let other = g.high().join("meshes/other.nif");
    write(g.low().join(keep), &hair);
    write(&old, &hair);
    write(&other, &hair);
    let cache = || -> BTreeMap<PathBuf, BTreeMap<String, serde_json::Value>> {
        let bytes = fs::read(g.host.data.join("heads.json")).unwrap();
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        serde_json::from_value(data["hair"].take()).unwrap()
    };
    g.run();
    let before = cache();
    assert_eq!(before.len(), 2);
    assert_eq!(before[&g.low()].len(), 2);
    fs::remove_file(old).unwrap();
    fs::remove_file(other).unwrap();
    g.run();
    let after = cache();
    assert_eq!(after.len(), 1);
    assert_eq!(after[&g.low()].len(), 1);
    assert_eq!(after[&g.low()][keep][1], false);
}

#[test]
fn only_the_winning_hair_mesh_marks_the_normal_and_the_cache_tracks_changes() {
    let g = Game::new();
    let path = "textures/hair_n.dds";
    let mesh = "meshes/hair.nif";
    let marked = lighting_mesh(&["", path], 6, 0, &["CSHairNormalFlow"]);
    let late = lighting_mesh(&["", path], 6, 0, &[&"x".repeat(65536), "CSHairNormalFlow"]);
    write(g.low().join(path), dds(16));
    write(g.low().join(mesh), &marked);
    for (bytes, packed) in [(&late, false), (&marked, true), (&late, false)] {
        write(g.high().join(mesh), bytes);
        g.run();
        let result = fs::read(g.out(path)).unwrap_or_else(|_| panic!("{}", g.report()));
        assert_eq!(result[dds(16).len() + 2] == 42, packed, "{}", g.report());
    }
}

#[test]
fn packed_normal_wins_over_an_ordinary_use_and_never_bakes() {
    for block in [false, true] {
        let mut g = Game::new();
        let normal = "textures/x_n.dds";
        let mask = "textures/m.dds";
        let mut bytes = dds(16);
        bytes[128..].as_chunks_mut::<4>().0.fill([70, 220, 30, 190]);
        write(g.low().join(mask), &bytes);
        bytes[128..]
            .as_chunks_mut::<8>()
            .0
            .fill([64, 128, 10, 60, 192, 128, 90, 180]);
        write(g.low().join(normal), &bytes);
        write(
            g.low().join("meshes/normal.nif"),
            mesh(&["", normal, "", "", "", mask]),
        );
        let hair = g.low().join("meshes/hair.nif");
        write(
            &hair,
            lighting_mesh(&["", normal], 0, 0, &["CSHairNormalFlow"]),
        );
        let json = "textures/x_n.json";
        write(g.low().join(json), r#"{"normal_flow":true}"#);
        for value in [r#"{"normal_flow":false}"#, r#"{"normal_flow":"true"}"#, "{"] {
            write(g.high().join(json), value);
            g.run();
            assert!(g.report().contains("0 errors"));
            assert_ne!(fs::read(g.out(normal)).unwrap()[bytes.len() + 2], 50);
            assert!(fs::read(g.out(mask)).unwrap()[bytes.len() + 1] < 220);
        }
        if block {
            write(
                &hair,
                lighting_mesh(&["", normal], 6, 0, &["CSHairNormalFlow"]),
            );
        } else {
            fs::remove_file(g.high().join(json)).unwrap();
        }
        g.run();
        let result = fs::read(g.out(normal)).unwrap();
        assert_eq!(
            &result[bytes.len()..][..4],
            &[128, 128, 50, 120],
            "block {block} {}",
            g.report()
        );
        assert_eq!(fs::read(g.out(mask)).unwrap()[bytes.len() + 1], 220);
        g.s.compress = true;
        g.s.advanced.compress_min_side = 4;
        g.run();
        let result = fs::read(g.out(normal)).unwrap();
        assert_eq!(
            mipprs::read_dds_header(&result, result.len() as u64)
                .unwrap()
                .format,
            texcore::dds::DdsPixelFormat::Bc7 { srgb: false }
        );
        g.s.pbr = false;
        g.run();
        assert!(g
            .report()
            .contains(&format!("Community Shaders (1)\n{normal}")));
    }
}

#[test]
fn colour_and_inner_layer_keep_the_compression_key_and_can_add_mips() {
    let mut g = Game::new();
    g.s.mips = false;
    g.s.compress = true;
    g.s.advanced.compress_min_side = 4;
    write(
        g.low().join("meshes/other.nif"),
        lighting_mesh(&["", "", "", "", "", "", A], 11, 1 << 24, &[]),
    );
    write(
        g.low().join("meshes/pbr.nif"),
        lighting_mesh(&[A], 0, 1 << 23, &[]),
    );
    g.run();
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(g.out("mippr-record.json")).unwrap()).unwrap();
    let key = record["files"][A]["key"].as_str().unwrap();
    assert!(key.ends_with(" None None Fast None true None"), "{key}");
    g.s.mips = true;
    g.run();
    assert_eq!(dimensions(g.out(A)), (32, 6), "{}", g.report());
}

#[test]
fn packed_normal_can_share_a_stored_mask_but_not_glow() {
    let g = Game::new();
    let name = "textures/hair_n.dds";
    let bytes = dds(16);
    write(g.low().join(name), &bytes);
    write(g.low().join("meshes/plain.nif"), mesh(&["", name]));
    write(
        g.low().join("meshes/hair.nif"),
        lighting_mesh(
            &["", name, "", "", "", "", "", name],
            6,
            0,
            &["CSHairNormalFlow"],
        ),
    );
    g.run();
    let out = fs::read(g.out(name)).unwrap_or_else(|_| panic!("{}", g.report()));
    assert_eq!(&out[bytes.len()..][..4], &[42; 4]);
    write(g.low().join("meshes/glow.nif"), mesh(&["", "", name]));
    g.run();
    assert!(
        g.report().contains(Skip::SeveralTypes.text()),
        "{}",
        g.report()
    );
    assert!(!g.out(name).try_exists().unwrap());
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
fn complex_grass_cannot_share_mips_with_flat_colour() {
    use texcore::dds::{dds_bytes, DdsDesc, Format, ResolvedHeader};
    let g = Game::new();
    let grass = "textures/grass.dds";
    write(
        g.low().join("Art.esp"),
        plugin(Some((b"GRAS", b"MODL", "plant.nif"))),
    );
    write(g.low().join("meshes/plant.nif"), mesh(&[grass]));
    let desc = DdsDesc {
        width: 16,
        height: 32,
        format: Format::Rgba8,
        srgb: false,
        header: ResolvedHeader::Legacy,
    };
    let pixels = [[50; 4].repeat(256), [255, 128, 128, 70].repeat(256)].concat();
    write(g.low().join(grass), dds_bytes(&desc, &[pixels]).unwrap());
    for other in [
        lighting_mesh(&[grass], 0, 1 << 23, &[]),
        lighting_mesh(&["", "", "", "", "", "", grass], 11, 1 << 24, &[]),
    ] {
        write(g.low().join("meshes/other.nif"), other);
        g.run();
        let report = g.report();
        assert!(report.contains(Skip::SeveralTypes.text()), "{report}");
        assert!(!g.out(grass).try_exists().unwrap());
    }
    write(g.low().join(grass), dds(16));
    g.run();
    assert_eq!(dimensions(g.out(grass)), (16, 5));
}

#[test]
fn cube_and_grass_resize_from_new_mips_only_once() {
    use texcore::dds::{dds_bytes, dds_bytes_cube, DdsDesc, Format, ResolvedHeader};
    let mut g = Game::new();
    g.resize();
    let cube = "textures/sky.dds";
    let grass = "textures/grass.dds";
    write(
        g.low().join("Art.esp"),
        plugin(Some((b"GRAS", b"MODL", "plant.nif"))),
    );
    write(
        g.low().join("meshes/plant.nif"),
        mesh(&[grass, "", "", "", cube]),
    );
    let mut desc = DdsDesc {
        width: 16,
        height: 16,
        format: Format::Rgba8,
        srgb: false,
        header: ResolvedHeader::Legacy,
    };
    write(
        g.low().join(cube),
        dds_bytes_cube(&desc, &vec![vec![60; 1024]; 6]).unwrap(),
    );
    desc.height = 32;
    let pixels = [[50; 4].repeat(256), [255, 128, 128, 70].repeat(256)].concat();
    write(
        g.low().join(grass),
        dds_bytes(&desc, std::slice::from_ref(&pixels)).unwrap(),
    );
    g.run();
    for name in [cube, grass] {
        assert!(g.out(name).is_file(), "{}", g.report());
        assert_eq!(dimensions(g.out(name)), (8, 4));
    }
    assert!(g.run().starts_with("0 textures changed"));
    let broken = "textures/broken.dds";
    write(g.low().join("meshes/plant.nif"), mesh(&[broken]));
    write(
        g.low().join(broken),
        dds_bytes(&desc, &[pixels, vec![0; 512]]).unwrap(),
    );
    g.run();
    assert!(!g.out(broken).try_exists().unwrap());
    assert!(g.report().contains("complex grass"), "{}", g.report());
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
fn keep_restores_resize_when_only_the_primary_type_has_resize_on() {
    let mut g = Game::new();
    g.run();
    fs::copy(g.out(A), g.high().join(A)).unwrap();
    write(g.low().join("meshes/a.nif"), mesh(&[A, A]));
    let mut all = g.s.rules.pop().unwrap();
    g.resize();
    g.s.mips = false;
    g.answer("mipmaps", 1);
    assert_eq!(dimensions(g.out(A)), (16, 5));

    g.s.resize = false;
    all.lines.push(Line {
        ty: Some(Type::Colour),
        resize: Some(true),
        ..Line::default()
    });
    g.s.rules.push(all);
    g.answer("smaller textures", 0);
    assert_eq!(dimensions(g.out(A)), (16, 5));
}

#[test]
fn a_rule_turning_mips_off_does_not_ask() {
    let mut g = Game::new();
    g.s.mips = false;
    g.s.rules[0].matches = Match::Texture(A.into());
    g.s.rules[0].lines[0].mips = Some(true);
    assert!(g.run().starts_with("1 texture changed"));
    g.s.rules[0].lines[0].mips = Some(false);
    g.run();
    assert!(!g.out(A).exists());
}

#[test]
fn sources_updated_with_complete_mips_do_not_ask() {
    let mut g = Game::new();
    g.run();
    for path in [A, B, C] {
        fs::copy(g.out(path), g.high().join(path)).unwrap();
    }
    g.s.mips = false;
    g.run();
    assert!(!g.out(A).exists());
}

#[test]
fn keeping_a_smaller_size_depends_on_keeping_mips() {
    let mut g = Game::new();
    g.resize();
    g.run();
    assert_eq!(dimensions(g.out(A)), (16, 5));
    g.s.mips = false;
    g.s.resize = false;
    let mut w = g.start();
    ask(&mut w, "mipmaps", 0);
    ask(&mut w, "smaller textures", 0);
    done(&w);
    assert_eq!(dimensions(g.out(A)), (16, 5));
    g.answer("mipmaps", 1);
    assert!(!g.out(A).exists());
}

#[test]
fn compress_only_normals_and_repeat_without_a_question() {
    let mut g = Game::new();
    g.s.mips = false;
    write(g.high().join(A), dds(128));
    write(g.low().join(B), dds(128));
    write(g.low().join("meshes/a.nif"), mesh(&[A, B]));
    fs::remove_file(g.low().join("meshes/b.nif")).unwrap();
    g.s.rules.last_mut().unwrap().lines.push(Line {
        ty: Some(Type::Normal),
        compress: Some(true),
        ..Line::default()
    });
    assert!(g.run().starts_with("1 texture changed"));
    assert!(!g.out(A).exists());
    assert!(fs::metadata(g.out(B)).unwrap().len() < dds(128).len() as u64);
    assert!(g
        .report()
        .contains("Mipmaps off (Add) | Resize off | Compress off, on in rules"));
    assert!(g.run().starts_with("0 textures changed"));
    g.s.rules.last_mut().unwrap().lines.pop();
    g.answer("compressed textures", 1);
    assert!(!g.out(B).exists());
}

#[test]
fn ask_only_for_previous_results_that_lose_a_part() {
    let mut g = Game::new();
    g.run();
    g.s.mips = false;
    g.s.rules.last_mut().unwrap().lines[0].mips = Some(true);
    assert!(g.run().starts_with("0 textures changed"));
    assert!(g.report().contains("Mipmaps off, on in rules"));
    write(g.high().join(A), dds(4));
    g.run();
    assert!(!g.out(A).exists());
    write(g.high().join(A), dds(32));
    g.run();
    g.s.rules.last_mut().unwrap().lines[0].mips = None;
    g.s.rules[0].matches = Match::Texture(A.into());
    g.s.rules[0].lines[0].mips = Some(true);
    g.answer("mipmaps", 0);
    assert!(g.out(B).exists());
    g.answer("mipmaps", 1);
    assert!(g.out(A).exists());
    assert!(!g.out(B).exists());
    assert!(g.run().starts_with("0 textures changed"));
    g.s.rules[0].lines[0].mips = None;
    write(g.high().join(A), b"broken");
    g.run();
    assert!(g.out(A).exists());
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
    let done = g.run();
    assert!(!g.out(A).exists() && !g.out(B).exists());
    assert!(!done.contains("a look"), "{done}");
    let report = g.report();
    assert!(report.contains("0 errors"), "{report}");
    assert!(report.contains(&format!(
        "not an ordinary texture (2)\n\nVanilla (2)\n{A}\n{B}"
    )));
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
    g.run();
    kept();
    fs::create_dir(g.high()).unwrap();
    g.run();
    kept();
    let link = g.high().join("textures");
    broken_junction(&link, &g.dir.path().join("missing"));
    g.run();
    kept();
    fs::remove_dir(link).unwrap();
    fs::remove_file(g.low().join(A)).unwrap();
    write(g.s.instance.join(LIST), "-High\n+Low");
    g.run();
    assert!(!g.out(A).exists());
    write(g.low().join("meshes/b.nif"), b"bad mesh");
    g.run();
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

fn after_scan(g: &Game, action: impl FnOnce() + Send + 'static) {
    let action = Mutex::new(Some(action));
    let mut w = Worker::trial(
        g.host.clone(),
        move |phase| {
            if phase == "Reading texture headers" {
                action.lock().unwrap().take().unwrap()();
            }
        },
        Box::new(|_, _, _| None),
    );
    w.start(&g.s).unwrap();
    done(&w);
}

#[test]
fn an_unlistable_subfolder_is_not_empty() {
    let g = Game::new();
    g.run();
    let path = g.high().join("textures");
    let acl = |path: &Path, op: &str, who: &str| {
        Command::new("icacls")
            .arg(path)
            .args([op, who])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(acl(&path, "/deny", "*S-1-1-0:(RD)"));
    assert!(fs::read_dir(&path).is_err());
    after_scan(&g, move || {
        assert!(acl(&path, "/remove:d", "*S-1-1-0"));
        assert!(fs::read_dir(&path).is_ok());
    });
    assert!(g.report().contains("Gaps"));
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
    after_scan(&g, move || drop(held));
    assert!(g.report().contains("Art.bsa"));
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
fn gaps_are_reported_without_stopping_the_run() {
    let g = Game::new();
    write(g.low().join("meshes/x.nif"), b"bad");
    let text = g.run();
    assert!(
        text.contains("1 file could not be read, see mippr-report.txt."),
        "{text}"
    );
    assert_eq!(dimensions(g.out(A)), (32, 6));
    write(g.low().join("meshes/y.nif"), b"bad");
    let text = g.run();
    assert!(
        text.contains("2 files could not be read, see mippr-report.txt."),
        "{text}"
    );
    assert!(g.report().contains("x.nif") && g.report().contains("y.nif"));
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
    assert!(g.report().contains(&format!(
        "Archives are switched off (1)\n\nVanilla (1)\n{C}"
    )));
    assert!(g.out(A).exists());
}

#[test]
fn an_excluded_lower_texture_cannot_remove_an_unchecked_result() {
    let mut g = Game::new();
    g.s.complex = false;
    let mask = "textures/mask.dds";
    write(
        g.low().join("meshes/other.nif"),
        mesh(&["", "", "", "", "", mask]),
    );
    write(g.high().join(mask), dds(32));
    let mut complex = dds(16);
    complex[128..]
        .as_chunks_mut::<4>()
        .0
        .fill([70, 220, 30, 190]);
    write(g.low().join(mask), complex);
    g.run();
    let original = fs::read(g.out(mask)).unwrap();

    fs::rename(g.high(), g.dir.path().join("saved")).unwrap();
    g.run();
    let report = g.report();
    assert!(report.contains(Skip::ComplexOff.text()), "{report}");
    assert!(
        report.contains("mask.dds — The earlier source could not be checked."),
        "{report}"
    );
    assert_eq!(fs::read(g.out(mask)).unwrap(), original);

    write(g.s.instance.join(LIST), "-High\n+Low");
    g.run();
    assert!(!g.out(mask).exists());
}

#[test]
fn a_lower_archive_does_not_exclude_a_missing_loose_mod() {
    let mut g = Game::new();
    g.s.advanced.include_bsa = false;
    write(g.high().join(C), dds(32));
    g.run();
    assert_eq!(dimensions(g.out(C)), (32, 6));
    fs::rename(g.high(), g.dir.path().join("saved")).unwrap();
    g.run();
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
    let mut g = Game::new();
    g.run();
    assert!(!g.report().contains("Left alone"));
    write(g.out(B), b"my file");
    write(g.low().join(B), dds(64));
    write(g.high().join(A), b"bad");
    write(g.high().join(C), dds(4));
    write(g.low().join("textures/other.dds"), dds(16));
    for i in 0..205 {
        write(g.low().join(format!("textures/free{i}.dds")), b"");
    }
    write(g.high().join("PBRTextureSets/bad.json"), b"{");
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    assert!(matches!(wait(&w), Status::Ask { .. }));
    let preview = g.report();
    w.answer(0);
    done(&w);
    let text = g.report();
    for (report, changed, removed) in [
        (&preview, "Planned changes", "Files to remove"),
        (&text, "Changed textures", "Files removed"),
    ] {
        let mut rest = report.as_str();
        for part in [
            "bytes before",
            changed,
            "textures/other.dds",
            removed,
            C,
            "Errors (1)",
            A,
            "Gaps (1)",
            "bad.json",
            "Files kept",
            "\nLeft alone\nMippRs skipped these files, or one of the steps for them. The reason stands above each list.\n",
            Skip::Unread.text(),
            "Nothing uses these files, so their mips were not checked (205)\n\nVanilla (205)",
        ] {
            rest = rest
                .split_once(part)
                .unwrap_or_else(|| panic!("missing or misplaced {part}"))
                .1;
        }
        assert_eq!(report.matches("\nLeft alone\n").count(), 1);
        assert_eq!(rest.matches("textures/free").count(), 200);
        assert!(rest.ends_with("and 5 more\n"));
    }
    assert!(text.contains(B) && text.contains("did not write this file"));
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
    g.run();
    assert_eq!(dimensions(g.out(A)), (32, 6));
}

#[test]
fn bad_pbr_files_are_gaps_but_do_not_hide_deleted_textures() {
    let g = Game::new();
    g.run();
    let json = g.low().join("PBRNifPatcher/bad.JSON");
    write(&json, b"{");
    fs::remove_file(g.low().join(B)).unwrap();
    g.run();
    assert!(g.report().contains("bad.JSON"));
    assert!(!g.out(B).exists());

    write(g.low().join(B), dds(16));
    g.run();
    fs::remove_file(g.low().join(B)).unwrap();
    broken_junction(
        &g.low().join("PBRNifPatcher/sub"),
        &g.dir.path().join("missing"),
    );
    g.run();
    assert!(g.out(B).exists());
}

#[test]
fn a_broken_mesh_does_not_freeze_the_other_results_in_its_mod() {
    let mut g = Game::new();
    write(g.low().join("meshes/damaged.nif"), b"bad");
    g.run();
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
    g.run();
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
fn preview_and_done_combine_gaps_and_errors() {
    let mut g = Game::new();
    write(g.low().join("meshes/bad.nif"), b"bad");
    write(g.high().join(A), b"bad");
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    let Status::Ask { text, answers } = wait(&w) else {
        panic!()
    };
    assert_eq!(answers, ["Write", "Cancel"]);
    let message = "1 file could not be read and 1 needs a look, see mippr-report.txt.";
    assert!(text.contains(message), "{text}");
    assert_eq!(text.matches("mippr-report.txt").count(), 1);
    w.answer(0);
    assert!(done(&w).contains(message));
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
    g.run();
    assert!(g.out(A).exists());
    assert!(g.report().contains("missed a use"));
}

#[test]
fn a_cached_archive_changed_after_preview_is_not_written() {
    let mut g = Game::new();
    g.run();
    g.resize();
    g.s.advanced.summary_first = true;
    let mut w = g.start();
    assert!(matches!(wait(&w), Status::Ask { .. }));
    archive(&g.bsa(), C, 128);
    w.answer(0);
    assert!(done(&w).contains("1 needs a look"));
    assert!(g.report().contains("The texture changed during the run."));
    assert_eq!(dimensions(g.out(C)), (64, 7));
    assert_eq!(dimensions(g.out(A)), (16, 5));
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn prepared(w: &Worker) {
    wait_until(|| !matches!(w.status(), Status::Preparing { .. }));
    assert!(matches!(w.status(), Status::Idle), "{:?}", w.status());
}

#[test]
fn preparation_writes_only_caches_and_start_checks_for_changes() {
    let mut g = Game::new();
    let parent = g.dir.path().join("not created");
    g.s.output = parent.join("Result");
    let mut w = Worker::new(g.host.clone());
    w.prepare(&g.s);
    prepared(&w);
    assert!(!parent.exists() && !g.host.report.exists());
    assert!(g.host.data.join("scan.db").exists());
    assert!(fs::read_to_string(g.host.data.join("heads.json"))
        .unwrap()
        .contains(C));
    write(g.high().join(A), dds(128));
    w.start(&g.s).unwrap();
    done(&w);
    assert_eq!(dimensions(g.out(A)), (128, 8));
}

#[test]
fn preparation_leaves_a_locked_run_or_pgpatcher_alone() {
    for busy in [false, true] {
        let mut g = Game::new();
        let held = if busy {
            engine::publish::FileLock::take(&g.host.data.join("run.lock"), Duration::ZERO).unwrap()
        } else {
            g.host.processes = || vec!["pgpatcher.exe".into()];
            None
        };
        let mut w = Worker::new(g.host.clone());
        w.prepare(&g.s);
        prepared(&w);
        assert!(!g.host.data.join("heads.json").exists());
        assert!(!g.s.output.exists() && !g.host.report.exists());
        assert!(!g.host.data.join("scan.db").exists());
        if held.is_some() {
            w.start(&g.s).unwrap();
            assert!(matches!(wait(&w), Status::Failed(s) if s.contains("another window")));
        }
    }
}

#[test]
fn a_preparation_error_is_silent_until_start() {
    let g = Game::new();
    fs::create_dir_all(g.host.data.join("heads.json")).unwrap();
    let mut w = Worker::new(g.host.clone());
    w.prepare(&g.s);
    prepared(&w);
    assert!(g.host.data.join("scan.db").exists());
    assert!(!g.s.output.exists());
    w.start(&g.s).unwrap();
    assert!(
        matches!(wait(&w), Status::Failed(s) if s.contains("Could not save the texture headers"))
    );
}

fn paused_scan(g: &Game) -> (Worker, mpsc::Sender<()>, Arc<AtomicUsize>) {
    let scans = Arc::new(AtomicUsize::new(0));
    let count = scans.clone();
    let (release, recv) = mpsc::channel();
    let recv = Mutex::new(recv);
    let mut w = Worker::trial(
        g.host.clone(),
        move |phase| {
            if phase == "Looking at textures" && count.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = recv.lock().unwrap().recv_timeout(Duration::from_secs(8));
            }
        },
        Box::new(|_, _, _| None),
    );
    w.prepare(&g.s);
    assert!(matches!(w.status(), Status::Preparing { .. }));
    wait_until(|| scans.load(Ordering::SeqCst) == 1);
    assert!(matches!(w.status(), Status::Preparing {phase,..} if phase == "Looking at textures"));
    assert!(File::open(g.host.data.join("run.lock")).is_err());
    (w, release, scans)
}

#[test]
fn start_during_preparation_checks_output_then_uses_one_scan_and_current_settings() {
    let mut g = Game::new();
    let (mut w, release, scans) = paused_scan(&g);
    assert!(!g.s.output.exists());
    g.resize();
    w.start(&g.s).unwrap();
    wait_until(|| g.out("mippr-record.json").exists());
    assert!(matches!(w.status(), Status::Running {phase,..} if phase == "Looking at textures"));
    release.send(()).unwrap();
    done(&w);
    assert_eq!(scans.load(Ordering::SeqCst), 1);
    assert_eq!(dimensions(g.out(A)), (16, 5));
}

#[test]
fn cancelling_while_waiting_stops_the_preparation_too() {
    let g = Game::new();
    let (mut w, release, _) = paused_scan(&g);
    w.start(&g.s).unwrap();
    wait_until(|| g.out("mippr-record.json").exists());
    w.cancel();
    release.send(()).unwrap();
    assert!(done(&w).contains("Cancelled"));
    assert!(!g.host.data.join("heads.json").exists());
    assert!(!g.out(A).exists());
    File::open(g.host.data.join("run.lock")).unwrap();
}

#[test]
fn changing_profiles_replaces_the_preparation_and_different_run_inputs_rescan() {
    let mut g = Game::new();
    let (mut w, release, scans) = paused_scan(&g);
    g.s.profile = "Other".into();
    for file in ["settings.ini", "plugins.txt"] {
        write(
            g.s.instance.join("profiles/Other").join(file),
            fs::read(g.s.instance.join("profiles/Default").join(file)).unwrap(),
        );
    }
    write(g.s.instance.join("profiles/Other/modlist.txt"), "+Low");
    w.prepare(&g.s);
    release.send(()).unwrap();
    prepared(&w);
    assert_eq!(scans.load(Ordering::SeqCst), 2);
    let cache = fs::read_to_string(g.host.data.join("heads.json")).unwrap();
    assert!(cache.contains(C) && !cache.contains(A), "{cache}");

    let (mut w, release, scans) = paused_scan(&g);
    g.s.advanced.include_bsa = false;
    w.start(&g.s).unwrap();
    release.send(()).unwrap();
    done(&w);
    assert_eq!(scans.load(Ordering::SeqCst), 2);
    assert!(g.out(B).exists() && !g.out(C).exists());
}

#[test]
fn closing_during_preparation_releases_the_lock_and_stops_before_headers() {
    let g = Game::new();
    let (w, release, _) = paused_scan(&g);
    let unlock = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        release.send(()).unwrap();
    });
    let start = Instant::now();
    drop(w);
    File::open(g.host.data.join("run.lock")).unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
    unlock.join().unwrap();
    assert!(!g.host.data.join("heads.json").exists() && !g.s.output.exists());
}

#[test]
fn a_bad_output_stops_a_run_that_joins_preparation() {
    let g = Game::new();
    write(g.out("mippr-record.json"), b"damaged");
    let (mut w, release, _) = paused_scan(&g);
    w.start(&g.s).unwrap();
    release.send(()).unwrap();
    assert!(matches!(wait(&w), Status::Failed(s) if s.contains("mippr-record.json")));
    assert_eq!(fs::read(g.out("mippr-record.json")).unwrap(), b"damaged");
    assert!(!g.out(A).exists());
}

#[test]
fn optimise_checks_only_candidates_and_remembers_each_answer() {
    let mut g = Game::new();
    g.s.mips = false;
    let mut grey = dds(128);
    grey[128..].as_chunks_mut::<4>().0.fill([82, 85, 90, 255]);
    let mut colour = grey.clone();
    colour[128] = 0;
    for (name, path, data) in [("a", A, &grey), ("b", B, &colour)] {
        write(
            g.low().join(format!("meshes/{name}.nif")),
            mesh(&["", "", "", "", "", path]),
        );
        write(g.high().join(path), data);
    }
    let cache = || fs::read_to_string(g.host.data.join("heads.json")).unwrap();
    g.run();
    assert!(!cache().contains("\"grey\":"));
    g.s.rules.last_mut().unwrap().lines.push(Line {
        ty: Some(Type::Shine),
        optimise: Some(true),
        ..Line::default()
    });
    g.run();
    let first = fs::read(g.out(A)).unwrap_or_else(|_| panic!("{}", g.report()));
    assert_eq!(
        texcore::dds::read_dds(&first).unwrap().format,
        texcore::dds::DdsPixelFormat::Bc4
    );
    assert!(!g.out(B).exists());
    assert!(g.report().contains("Optimise off, on in rules"));
    assert!(g
        .report()
        .contains("not plain grey, so not stored as BC4 (1)\n\nVanilla (1)\ntextures/b.dds"));
    assert_eq!(cache().matches("\"grey\":").count(), 2);
    let held = lock(&g.high().join(B));
    g.run();
    assert!(g.report().contains("not plain grey, so not stored as BC4"));
    drop(held);
    g.s.rules.last_mut().unwrap().lines.pop();
    g.answer("optimised grey maps", 0);
    assert_eq!(fs::read(g.out(A)).unwrap(), first);
    g.answer("optimised grey maps", 1);
    assert!(!g.out(A).exists());
    write(g.high().join(B), &grey);
    File::options()
        .write(true)
        .open(g.high().join(B))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(30))
        .unwrap();
    g.s.optimise = true;
    g.run();
    assert!(g.out(B).exists(), "{}", g.report());
}

#[test]
fn grey_masks_with_low_alpha_stay_unchanged_and_black_with_height_stays_complex() {
    let mut g = Game::new();
    g.s.mips = false;
    g.s.optimise = true;
    for (name, path, value) in [("a", A, 70), ("b", B, 0)] {
        let mut bytes = dds(128);
        bytes[128..]
            .as_chunks_mut::<4>()
            .0
            .fill([value, value, value, 128]);
        write(g.high().join(path), bytes);
        write(
            g.low().join(format!("meshes/{name}.nif")),
            mesh(&["", "", "", "", "", path]),
        );
    }
    g.run();
    assert!(!g.out(B).exists());
    let cache = fs::read_to_string(g.host.data.join("heads.json")).unwrap();
    assert_eq!(cache.matches("\"complex\":true").count(), 1);
    assert!(!g.out(A).exists(), "{}", g.report());
    assert_eq!(cache.matches("\"grey\":false").count(), 1);
}

#[test]
fn keep_checks_only_changed_previous_grey_maps_before_asking() {
    let mut g = Game::new();
    g.s.mips = false;
    g.s.optimise = true;
    g.s.compress = true;
    write(g.high().join(A), dds(256));
    let mut grey = dds(128);
    grey[128..].as_chunks_mut::<4>().0.fill([70, 70, 70, 255]);
    write(g.low().join(B), &grey);
    write(g.low().join("meshes/b.nif"), mesh(&["", "", "", "", "", B]));
    g.run();
    assert!(g.out(A).exists() && g.out(B).exists());

    g.s.optimise = false;
    g.s.compress = false;
    write(g.high().join(B), &grey);
    write(g.high().join(A), &grey);
    write(g.low().join("meshes/a.nif"), mesh(&["", "", "", "", "", A]));
    let mut w = g.start();
    let status = wait(&w);
    assert!(
        matches!(status, Status::Ask { ref text, .. } if text.contains("optimised grey maps")),
        "{status:?}"
    );
    let cache = || fs::read_to_string(g.host.data.join("heads.json")).unwrap();
    assert_eq!(cache().matches("\"grey\":").count(), 1);
    w.answer(0);
    // A now qualifies for BC4, so there is no compression to ask about.
    done(&w);
    let a = fs::read(g.out(A)).unwrap();
    assert_eq!(
        texcore::dds::read_dds(&a).unwrap().format,
        texcore::dds::DdsPixelFormat::Bc4
    );
    assert!(g.out(B).exists());
    assert_eq!(cache().matches("\"grey\":").count(), 2);

    let mut colour = dds(256);
    colour[128..]
        .as_chunks_mut::<4>()
        .0
        .fill([10, 100, 10, 255]);
    for path in [A, B] {
        write(g.high().join(path), &colour);
    }
    g.run();
    assert!(!g.out(A).exists() && !g.out(B).exists());
    assert_eq!(cache().matches("\"grey\":false").count(), 2);
}

#[test]
fn keeping_bc4_restores_the_choice_to_keep_mips_and_resize() {
    use texcore::dds::{dds_bytes, resolve_header, DdsDesc, Format, HeaderForm};
    let mut g = Game::new();
    g.resize();
    g.s.optimise = true;
    let format = Format::Bc3;
    let mut bc2 = dds_bytes(
        &DdsDesc {
            width: 256,
            height: 256,
            format,
            srgb: false,
            header: resolve_header(format, false, HeaderForm::Auto),
        },
        &[vec![255; 256 * 256]],
    )
    .unwrap();
    bc2[84..88].copy_from_slice(b"DXT2");
    write(g.high().join(A), bc2);
    write(g.low().join("meshes/a.nif"), mesh(&["", "", "", "", "", A]));
    for path in [B, C] {
        write(g.high().join(path), dds(4));
    }
    g.run();
    assert_eq!(dimensions(g.out(A)), (128, 8));

    g.s.optimise = false;
    g.s.mips = false;
    g.s.resize = false;
    let mut w = g.start();
    ask(&mut w, "optimised grey maps", 0);
    ask(&mut w, "mipmaps", 0);
    ask(&mut w, "smaller textures", 0);
    assert!(done(&w).starts_with("0 textures changed"));
    assert_eq!(dimensions(g.out(A)), (128, 8));
}

#[test]
fn bc4_fails_before_writing_if_it_loses_too_much_detail() {
    let mut g = Game::new();
    g.s.optimise = true;
    let mut noise = dds(128);
    for (i, p) in noise[128..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = ((i % 4 + i / 128 % 4 * 4) * 17) as u8;
        *p = [x, x, x, 255];
    }
    write(g.high().join(A), noise);
    write(g.low().join("meshes/a.nif"), mesh(&["", "", "", "", "", A]));
    g.run();
    assert!(
        !g.out(A).exists() && g.report().contains("30 dB"),
        "{}",
        g.report()
    );
}

#[test]
fn an_unreadable_grey_map_keeps_the_previous_result_even_after_a_cache_reset() {
    let mut g = Game::new();
    g.s.optimise = true;
    g.s.mips = false;
    let mut bytes = dds(128);
    bytes[128..].as_chunks_mut::<4>().0.fill([70, 70, 70, 255]);
    let path = g.high().join(A);
    write(&path, bytes);
    write(g.low().join("meshes/a.nif"), mesh(&["", "", "", "", "", A]));
    g.run();
    let first = fs::read(g.out(A)).unwrap();
    fs::remove_file(g.host.data.join("heads.json")).unwrap();
    let held = Mutex::new(None);
    let mut w = Worker::trial(
        g.host.clone(),
        move |phase| {
            if phase == "Checking grey maps" {
                *held.lock().unwrap() = Some(lock(&path));
            }
        },
        Box::new(|_, _, _| None),
    );
    w.start(&g.s).unwrap();
    done(&w);
    drop(w);
    assert!(g.report().contains("Files kept"), "{}", g.report());
    assert_eq!(fs::read(g.out(A)).unwrap(), first);
    g.s.optimise = false;
    g.answer("optimised grey maps", 0);
    assert_eq!(fs::read(g.out(A)).unwrap(), first);
}
