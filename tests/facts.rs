use mipprs::facts::{Collector, Found, Make as M, Place, Probe, Rows};
use mipprs::rules::AlphaUse::*;
use mipprs::rules::{plan, Skip};
use mipprs::settings::{
    Kind::*,
    MipMode, Settings,
    Type::{self, *},
};
use mipprs::work::{edit, Job};
use modscan::facts::{
    MeshRecord, MeshTexture, RecordTexture, TextureUse, TxstLink, WinningTexture,
};
use modscan::pbr::{PbrJson, PbrKind, PbrRead};
use modscan::plugin_store::ShapeSwap;
use modscan::store::ShapeView;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
struct Scan {
    textures: Vec<WinningTexture>,
    other: Vec<MeshTexture>,
    meshes: Vec<MeshRecord>,
    records: Vec<RecordTexture>,
    links: Vec<TxstLink>,
    patcher: PbrRead,
    sets: PbrRead,
    objects: PbrRead,
    swapped: HashMap<String, Vec<ShapeView>>,
    faces: Vec<(String, PathBuf)>,
}

impl Scan {
    fn new(paths: &[&str]) -> Self {
        Self {
            textures: paths
                .iter()
                .map(|&path| WinningTexture {
                    path: path.into(),
                    origin: "mod".into(),
                    in_archive: true,
                    root: "mod.bsa".into(),
                    n_copies: 2,
                })
                .collect(),
            ..Self::default()
        }
    }

    fn collect(&self, uses: &[TextureUse<'_>]) -> Vec<Found> {
        let mut c = Collector::new(&Rows {
            textures: &self.textures,
            mesh_textures: &self.other,
            mesh_records: &self.meshes,
            record_textures: &self.records,
            txst_links: &self.links,
            patcher: &self.patcher,
            sets: &self.sets,
            objects: &self.objects,
            swapped: &self.swapped,
            face_tints: &self.faces,
        });
        for u in uses {
            c.mesh_use(u);
        }
        c.finish()
    }
}

fn lighting(texture: &str, slot: u32) -> TextureUse<'_> {
    TextureUse {
        texture,
        slot,
        shader_kind: 1,
        shader_type: Some(0),
        slsf1: None,
        slsf2: None,
        alpha_flags: None,
        alpha_threshold: None,
        mesh: "meshes/a.nif",
        shape_block: 1,
        shape_name: Some("same"),
        patched: false,
        source_mesh: None,
    }
}

fn single(u: TextureUse<'_>) -> Found {
    Scan::new(&[u.texture]).collect(&[u]).pop().unwrap()
}

fn check(f: &Found, ty: Option<Type>, make: Option<M>, probe: Probe) {
    assert!(f.fact.named, "{}", f.fact.path);
    assert_eq!(
        (f.fact.primary, f.make, f.probe),
        (ty, make, probe),
        "{}",
        f.fact.path
    );
    assert_eq!(f.fact.types, ty.into_iter().collect());
    assert!(f.fact.levels.is_empty());
}

#[test]
fn community_maps_in_standard_slots() {
    for slot in [3, 6] {
        check(
            &single(TextureUse {
                shader_type: None,
                ..lighting("plain.dds", slot)
            }),
            None,
            None,
            Probe::None,
        );
    }
    for (name, slot, sub, shader, ty, make) in [
        ("skin_RfAoS.DDS", 5, "TX02", 0, Rmaos, M::Stored),
        ("skin_wET.dds", 6, "TX06", 4, Feature1, M::Normal),
        ("skin_wet.dds", 6, "TX06", 5, Feature1, M::Normal),
        ("hair_FLOW.dds", 7, "TX07", 6, Feature2, M::Stored),
    ] {
        let mut scan = Scan::new(&[name]);
        scan.records.push(record(name, "TXST", sub, 1));
        for f in [
            scan.collect(&[]).pop().unwrap(),
            single(TextureUse {
                shader_type: Some(shader),
                ..lighting(name, slot)
            }),
            single(TextureUse {
                shader_type: None,
                ..lighting(name, slot)
            }),
        ] {
            check(&f, Some(ty), Some(make), Probe::None);
            assert!(!f.fact.pbr);
        }
    }
    for (name, shader, ty, make) in [
        ("hair.dds", 6, Shine, M::Stored),
        ("hair_flow.dds", 0, Shine, M::ColourData),
        ("hair.dds", 0, Shine, M::ColourData),
        ("skin_wet.dds", 11, Colour, M::ColourData),
    ] {
        let slot = if shader == 11 { 6 } else { 7 };
        check(
            &single(TextureUse {
                shader_type: Some(shader),
                slsf2: Some(1 << 27),
                ..lighting(name, slot)
            }),
            Some(ty),
            Some(make),
            Probe::None,
        );
    }
}

#[test]
fn standard_slots() {
    for (slot, shader, ty, make) in [
        (0, 0, Some(Colour), Some(M::Colour)),
        (1, 0, Some(Normal), Some(M::Normal)),
        (2, 0, Some(Shine), Some(M::ColourData)),
        (3, 0, None, None),
        (3, 3, Some(Parallax), Some(M::Stored)),
        (3, 7, Some(Parallax), Some(M::Stored)),
        (3, 4, Some(Shine), Some(M::Stored)),
        (4, 0, Some(Cubemap), None),
        (5, 0, Some(Shine), Some(M::Stored)),
        (6, 0, None, None),
        (6, 4, Some(Colour), Some(M::ColourData)),
        (6, 11, Some(Colour), Some(M::ColourData)),
        (7, 0, Some(Shine), Some(M::Stored)),
        (8, 0, None, None),
    ] {
        let f = single(TextureUse {
            shader_type: Some(shader),
            ..lighting("a", slot)
        });
        check(
            &f,
            ty,
            make,
            if slot == 5 {
                Probe::Complex
            } else {
                Probe::None
            },
        );
        assert!(!f.fact.pbr);
        assert_eq!(
            f.place,
            Place {
                root: "mod.bsa".into(),
                in_archive: true
            }
        );
    }
}

#[test]
fn pbr_slots() {
    for (slot, ty, make) in [
        (0, Some(PbrColour), Some(M::Colour)),
        (1, Some(PbrNormal), Some(M::Normal)),
        (2, Some(Shine), Some(M::ColourData)),
        (3, Some(Parallax), Some(M::Stored)),
        (4, None, None),
        (5, Some(Rmaos), Some(M::Stored)),
        (6, None, None),
        (7, Some(Feature2), Some(M::ColourData)),
        (8, None, None),
    ] {
        let f = single(TextureUse {
            slsf1: Some(1 << 12),
            slsf2: Some(1 << 23),
            ..lighting("a", slot)
        });
        check(&f, ty, make, Probe::None);
        assert!(f.fact.pbr);
    }
}

#[test]
fn effect_slots() {
    for (slot, ty, make) in [(0, Some(Colour), Some(M::Colour)), (1, None, None)] {
        let f = single(TextureUse {
            shader_kind: 2,
            ..lighting("a", slot)
        });
        check(&f, ty, make, Probe::None);
        assert_eq!(f.fact.gradient, slot == 1);
        assert_eq!(f.fact.kinds.contains(&Untouched), slot == 1);
    }
}

#[test]
fn coat_and_fuzz_differ() {
    for (shader, flags, make) in [
        (11, 1 << 24, Some(M::Normal)),
        (11, 3 << 24, Some(M::Normal)),
        (11, 1 << 25, Some(M::ColourData)),
        (11, 0, None),
        (0, 1 << 24, None),
        (0, 1 << 25, None),
    ] {
        let f = single(TextureUse {
            shader_type: Some(shader),
            slsf2: Some((1 << 23) | flags),
            ..lighting("textures/pbr/a_f.dds", 6)
        });
        check(&f, make.map(|_| Feature1), make, Probe::None);
    }
}

#[test]
fn slot_7_with_both_flags() {
    for (a, b, make) in [
        (0, 0, M::Stored),
        (1 << 12, 0, M::Stored),
        (0, 1 << 27, M::ColourData),
        (1 << 12, 1 << 27, M::Stored),
    ] {
        assert_eq!(
            single(TextureUse {
                slsf1: Some(a),
                slsf2: Some(b),
                ..lighting("a", 7)
            })
            .make,
            Some(make)
        );
    }
}

#[test]
fn a_mesh_beats_the_name() {
    let path = "textures/wall_n.dds";
    let mut s = Scan::new(&[path]);
    assert!(!s.collect(&[])[0].fact.named);
    s.other.push(MeshTexture {
        texture: path.into(),
        mesh: "meshes/x.nif".into(),
        block_type: "BSSkyShaderProperty".into(),
    });
    check(
        &s.collect(&[])[0],
        Some(Normal),
        Some(M::Normal),
        Probe::None,
    );
    check(
        &s.collect(&[lighting(path, 0)])[0],
        Some(Colour),
        Some(M::Colour),
        Probe::None,
    );
    check(&single(lighting(path, 8)), None, None, Probe::None);
}

fn record(texture: &str, sig: &str, sub: &str, id: u32) -> RecordTexture {
    RecordTexture {
        texture: texture.into(),
        sig: sig.into(),
        subrecord: sub.into(),
        formid: id,
        edid: None,
        txst_flags: None,
    }
}

#[test]
fn txst_without_a_shape_distinguishes_detail_from_height() {
    for (path, ty) in [
        ("textures/femaleheaddetail_age40.dds", Shine),
        ("textures/stone_p.dds", Parallax),
        ("textures/stone_p_old.dds", Shine),
        ("textures/pbr/stone_height.dds", Parallax),
    ] {
        let mut s = Scan::new(&[path]);
        s.records.push(record(path, "TXST", "TX04", 1));
        check(&s.collect(&[])[0], Some(ty), Some(M::Stored), Probe::None);
    }
}

#[test]
fn pbr_slot_six_without_a_shape_uses_the_suffix() {
    for (path, make) in [
        ("textures/pbr/a_f.dds", M::ColourData),
        ("textures/pbr/a.dds", M::Normal),
    ] {
        let mut s = Scan::new(&[path]);
        s.records.push(record(path, "TXST", "TX06", 1));
        check(&s.collect(&[])[0], Some(Feature1), Some(make), Probe::None);
        s.records.clear();
        s.patcher.files.push(file(
            PbrKind::Patcher,
            "a",
            json!([{"slot7":path.trim_start_matches("textures/"), "match1":"wall.dds"}]),
        ));
        check(&s.collect(&[])[0], Some(Feature1), Some(make), Probe::None);
    }
}

#[test]
fn records_name_and_type() {
    let mut s = Scan::new(&["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "a", "b"]);
    for i in 0..8 {
        let mut r = record(&i.to_string(), "TXST", &format!("TX0{i}"), 7);
        r.txst_flags = Some(4);
        s.records.push(r);
    }
    s.links.push(TxstLink {
        txst_formid: 7,
        sig: "LTEX".into(),
        subrecord: "TNAM".into(),
        formid: 2,
        edid: None,
        part_type: None,
    });
    s.records.extend([
        record("8", "EFSH", "NAM8", 8),
        record("9", "WTHR", "00TX", 9),
        record("a", "RACE", "TINT", 10),
        record("b", "RACE", "MODL", 11),
    ]);
    let fs = s.collect(&[]);
    assert!(fs[4].fact.red_only);
    s.records[0].texture = "textures/pbr/rock.dds".into();
    assert!(!s.collect(&[])[4].fact.red_only);
    assert!(!fs[2].fact.red_only);
    for (i, (ty, make)) in [
        (Colour, Some(M::Colour)),
        (Normal, Some(M::ModelSpace)),
        (Shine, Some(M::Stored)),
        (Shine, Some(M::ColourData)),
        (Parallax, Some(M::Stored)),
        (Cubemap, None),
        (Colour, Some(M::ColourData)),
        (Shine, Some(M::Stored)),
    ]
    .into_iter()
    .enumerate()
    {
        check(
            &fs[i],
            Some(ty),
            make,
            if i == 2 { Probe::Complex } else { Probe::None },
        );
        assert!(fs[i].fact.kinds.contains(&Landscape));
        assert_eq!(fs[i].fact.colours, ["0"]);
        assert!(!fs[i].fact.has_normal);
    }
    assert!(fs[8].fact.gradient && fs[8].fact.kinds.contains(&Untouched));
    assert!(fs[9].fact.kinds.contains(&Untouched));
    assert_eq!(fs[9].fact.primary, Some(Colour));
    check(&fs[10], Some(Shine), Some(M::Stored), Probe::None);
    assert!(fs[11].fact.kinds.contains(&Skin));
}

fn file(kind: PbrKind, name: &str, content: serde_json::Value) -> PbrJson {
    PbrJson {
        kind,
        file: format!("dir\\{name}.json"),
        path: PathBuf::new(),
        origin: "mod".into(),
        text: content.to_string(),
        content,
    }
}

#[test]
fn pbr_folder_by_suffix_and_put_by_slot() {
    let mut s = Scan::new(&[
        "textures/wall.dds",
        "textures/pbr/x/rock/a_n.dds",
        "textures/pbr/bedrock/a_n.dds",
        "textures/pbr/b_f.dds",
        "textures/pbr/c_n.dds",
        "textures/pbr/d.dds",
        "textures/pbr/unrelated.dds",
    ]);
    s.patcher.files.push(file(
        PbrKind::Patcher,
        "a",
        json!([
            {"match_diffuse":"rock\\a","rename":"b"},
            {"slot6":"pbr\\c_n.dds","slot4":"pbr\\d.dds","match1":"wall.dds"}
        ]),
    ));
    let fs = s.collect(&[]);
    assert_eq!(fs[0].fact.path, "textures/pbr/b_f.dds");
    check(&fs[0], Some(Feature1), Some(M::ColourData), Probe::None);
    assert!(!fs[1].fact.named);
    check(&fs[2], Some(Rmaos), Some(M::Stored), Probe::None);
    check(&fs[3], Some(Parallax), Some(M::Stored), Probe::None);
    assert!(!fs[4].fact.named && fs[4].fact.pbr);
    check(&fs[5], Some(PbrNormal), Some(M::Normal), Probe::None);
    assert!(!fs[6].fact.named && !fs[6].fact.pbr);
}

#[test]
fn only_unpatched_shapes_name_matching_pbr_files() {
    let mut s = Scan::new(&[
        "textures/pbr/a/stone.dds",
        "textures/pbr/b/stone.dds",
        "textures/pbr/c_n.dds",
        "textures/pbr/d.dds",
    ]);
    s.patcher.files.push(file(
        PbrKind::Patcher,
        "a",
        json!([
            {"path_contains":"stone","nif_filter":"a.nif"},{"match2":"c_n.dds"},{"match1":"d.dds"}
        ]),
    ));
    let fs = s.collect(&[
        lighting("textures/a/stone.dds", 0),
        TextureUse {
            mesh: "meshes/b.nif",
            ..lighting("textures/b/stone.dds", 0)
        },
        lighting("textures/c_n.dds", 1),
        TextureUse {
            patched: true,
            shape_block: 2,
            ..lighting("textures/d.dds", 0)
        },
    ]);
    assert_eq!(
        fs.iter().map(|f| f.fact.named).collect::<Vec<_>>(),
        [true, false, true, false]
    );
}

#[test]
fn renamed_stems_accept_both_pbr_prefixes() {
    for rename in ["Textures\\PBR\\Snow\\Peak.DDS", "pBr/Snow/Peak"] {
        let mut s = Scan::new(&["textures/pbr/snow/peak_n.dds"]);
        s.patcher.files.push(file(
            PbrKind::Patcher,
            "a",
            json!([{"match_diffuse":"rock/cliff", "rename":rename}]),
        ));
        check(
            &s.collect(&[])[0],
            Some(PbrNormal),
            Some(M::Normal),
            Probe::None,
        );
    }
}

#[test]
fn match2_renames_the_whole_path() {
    let mut s = Scan::new(&[
        "textures/pbr/other/snow/peak_n.dds",
        "textures/pbr/rock/cliff_n.dds",
        "textures/pbr/snow/peak_n.dds",
    ]);
    s.patcher.files.push(file(
        PbrKind::Patcher,
        "a",
        json!({
            "default": {"rename": "textures\\pbr\\snow\\peak"},
            "entries": [{"match2": "rock\\cliff_n.dds"}]
        }),
    ));
    let fs = s.collect(&[lighting("textures/rock/cliff_n.dds", 1)]);
    assert!(!fs[0].fact.named);
    assert!(!fs[1].fact.named);
    check(&fs[2], Some(PbrNormal), Some(M::Normal), Probe::None);
    s.patcher.files[0].content["default"]["rename"] = json!("PbR/Snow/Peak");
    let fs = s.collect(&[lighting("textures/rock/cliff_n.dds", 1)]);
    assert!(!fs[0].fact.named);
    check(&fs[2], Some(PbrNormal), Some(M::Normal), Probe::None);
}

#[test]
fn pbr_suffixes_apply_to_mesh_blocks_and_slotless_records() {
    let mut s = Scan::new(&["textures/pbr/rock_s.dds", "textures/wall_rmaos.dds"]);
    s.other.push(MeshTexture {
        texture: "textures/pbr/rock_s.dds".into(),
        mesh: "meshes/x.nif".into(),
        block_type: "BSSkyShaderProperty".into(),
    });
    s.objects
        .files
        .push(file(PbrKind::MaterialObject, "Wall", json!({})));
    s.records.push(RecordTexture {
        edid: Some("Wall".into()),
        ..record("textures/wall_rmaos.dds", "MATO", "DNAM", 1)
    });
    let fs = s.collect(&[]);
    check(&fs[0], Some(Feature2), Some(M::ColourData), Probe::None);
    check(&fs[1], Some(Rmaos), Some(M::Stored), Probe::None);
}

#[test]
fn pbr_by_edid() {
    let mut s = Scan::new(&["a", "b", "c"]);
    s.sets
        .files
        .push(file(PbrKind::TextureSet, "Foo", json!({})));
    s.objects
        .files
        .push(file(PbrKind::MaterialObject, "Bar", json!({})));
    for (path, sig, sub, id, edid) in [
        ("a", "TXST", "TX02", 1, "Foo"),
        ("b", "MATO", "DNAM", 2, "Bar"),
        ("c", "TXST", "TX02", 3, "Bar"),
    ] {
        s.records.push(RecordTexture {
            edid: Some(edid.into()),
            ..record(path, sig, sub, id)
        });
    }
    let fs = s.collect(&[]);
    assert_eq!(fs[0].fact.primary, Some(Rmaos));
    assert!(fs[0].fact.pbr && fs[1].fact.pbr);
    assert!(!fs[2].fact.pbr);
}

fn mesh(path: &str, sig: &str) -> MeshRecord {
    MeshRecord {
        mesh: path.into(),
        sig: sig.into(),
        formid: 9,
        edid: None,
        model_slot: 0,
        part_type: None,
        via_arma: None,
        swaps: vec![],
    }
}

#[test]
fn a_swap_goes_on_its_shape() {
    let mut s = Scan::new(&["a", "b", "c", "height", "detail"]);
    let mut m = mesh("meshes/a.nif", "ARMA");
    for (id, index, path) in [(1, Some(8), "a"), (2, None, "b"), (3, Some(20), "c")] {
        m.swaps.push(ShapeSwap {
            shape_name: "same".into(),
            index,
            txst_formid: id,
            txst_edid: None,
        });
        s.records.push(record(path, "TXST", "TX00", id));
    }
    let shape = ShapeView {
        block: 8,
        name: Some("same".into()),
        kind: "BSTriShape".into(),
        shader_kind: 1,
        shader_type: Some(5),
        slsf1: None,
        slsf2: None,
        textures: vec![],
        raw: vec![],
        alpha_flags: Some(1),
        alpha_threshold: None,
        params: None,
        skinned: false,
        vertex_desc: None,
        num_vertices: None,
        num_triangles: None,
        index3d: Some(0),
    };
    let other = ShapeView {
        block: 9,
        index3d: Some(8),
        shader_type: Some(0),
        slsf2: Some(1 << 23),
        alpha_flags: Some(512),
        alpha_threshold: Some(150),
        ..shape.clone()
    };
    s.swapped.insert(m.mesh.clone(), vec![shape, other]);
    s.meshes.push(m);
    let fs = s.collect(&[]);
    check(&fs[0], Some(PbrColour), Some(M::Colour), Probe::None);
    assert_eq!(fs[0].fact.alpha, Cutout(150));
    assert!(!fs[0].fact.kinds.contains(&Skin));
    check(&fs[1], Some(Colour), Some(M::Colour), Probe::None);
    assert_eq!(fs[1].fact.alpha, Blend);
    assert!(fs[1].fact.kinds.contains(&Skin));
    check(&fs[2], Some(Colour), Some(M::Colour), Probe::None);
    assert_eq!(fs[2].fact.alpha, Data);

    s.records.push(record("height", "TXST", "TX04", 1));
    s.records.push(RecordTexture {
        edid: Some("Foo".into()),
        ..record("detail", "TXST", "TX04", 2)
    });
    s.sets
        .files
        .push(file(PbrKind::TextureSet, "Foo", json!({})));
    let fs = s.collect(&[]);
    for t in &fs[3..] {
        check(t, Some(Parallax), Some(M::Stored), Probe::None);
        assert_eq!(t.fact.red_only, t.fact.path == "height");
    }
    s.records[3].edid = Some("Foo".into());
    let fs = s.collect(&[]);
    assert_eq!(fs[4].fact.path, "height");
    assert!(!fs[4].fact.red_only);
}

#[test]
fn uses_add_up() {
    let s = Scan::new(&["a"]);
    let pbr = TextureUse {
        shape_block: 2,
        slsf2: Some(1 << 23),
        ..lighting("a", 5)
    };
    let t = &s.collect(&[pbr.clone(), lighting("a", 0)])[0];
    let f = &t.fact;
    assert_eq!(f.types, [Colour, Rmaos].into());
    assert_eq!(f.primary, Some(Colour));
    assert!(!f.one_way);
    assert_eq!(t.make, Some(M::Colour));
    assert!(f.pbr);
    let f = &s.collect(&[lighting("a", 0), TextureUse { slot: 0, ..pbr }])[0].fact;
    assert_eq!(f.primary, Some(PbrColour));
    assert!(f.one_way);
    let f = &s.collect(&[
        lighting("a", 1),
        TextureUse {
            shape_block: 2,
            slsf1: Some(1 << 12),
            ..lighting("a", 1)
        },
    ])[0];
    check(f, Some(Normal), None, Probe::None);
    assert!(!f.fact.one_way);
}

#[test]
fn coat_and_normal_share_mips_with_plain_roughness() {
    use texcore::dds::{dds_bytes, DdsDesc, Format, ResolvedHeader};
    let scan = Scan::new(&["a"]);
    let desc = DdsDesc {
        width: 8,
        height: 8,
        format: Format::Rgba8,
        srgb: false,
        header: ResolvedHeader::Legacy,
    };
    for block in [1, 2] {
        let coat = TextureUse {
            shader_type: Some(11),
            slsf2: Some((1 << 23) | (1 << 24)),
            ..lighting("a", 6)
        };
        let normal = TextureUse {
            shape_block: block,
            slot: 1,
            ..coat.clone()
        };
        let mut t = scan.collect(&[coat, normal]).pop().unwrap();
        assert_eq!(t.fact.types, [PbrNormal, Feature1].into());
        assert_eq!(t.fact.primary, Some(PbrNormal));
        assert_eq!(t.make, Some(M::Normal));
        for mip_mode in [MipMode::Add, MipMode::Rebuild] {
            let s = Settings {
                mip_mode,
                ..Settings::default()
            };
            t.fact.levels = vec![(8, 8)];
            if mip_mode == MipMode::Rebuild {
                t.fact.levels.push((4, 4));
            }
            let e = plan(&s, std::slice::from_ref(&t.fact)).unwrap().remove(0);
            assert!(e.mips.is_some(), "{:?}", e.skips);
            let job = Job::new(&e, PbrNormal, t.make, t.fact.alpha, s.quality).unwrap();
            for pair in [
                [16, 128, 190, 20, 240, 128, 190, 180],
                [255, 255, 255, 20, 255, 255, 255, 180],
                [0, 0, 0, 20, 0, 0, 0, 180],
            ] {
                let levels = [pair.repeat(32), vec![7; 64]];
                let bytes = dds_bytes(&desc, &levels[..t.fact.levels.len()]).unwrap();
                let out = edit(&bytes, None, &job).unwrap();
                assert_eq!(out.last(), Some(&100), "{mip_mode:?} {pair:?}");
            }
        }
    }
}

#[test]
fn fuzz_and_colour_share_only_data_alpha() {
    let scan = Scan::new(&["a"]);
    let fuzz = TextureUse {
        shader_type: Some(11),
        slsf2: Some((1 << 23) | (1 << 25)),
        ..lighting("a", 6)
    };
    let colour = TextureUse {
        slot: 0,
        ..fuzz.clone()
    };
    for flags in [0, 1, 512] {
        let other = TextureUse {
            shape_block: 2,
            alpha_flags: Some(flags),
            ..colour.clone()
        };
        let mut t = scan
            .collect(&[fuzz.clone(), colour.clone(), other])
            .pop()
            .unwrap();
        assert_eq!(t.fact.types, [PbrColour, Feature1].into());
        assert_eq!(t.make, Some(M::Colour));
        t.fact.levels.push((16, 16));
        let e = plan(&Settings::default(), &[t.fact]).unwrap().remove(0);
        assert_eq!(e.mips.is_some(), flags == 0);
        if flags != 0 {
            assert_eq!(e.skips, [Skip::SeveralTypes]);
        }
    }
}

#[test]
fn shine_can_share_stored_data_but_not_a_cubemap_slot() {
    let scan = Scan::new(&["a"]);
    for (shine, slot) in [(7, 3), (7, 4), (2, 4)] {
        let at = |slot| TextureUse {
            shader_type: Some(3),
            ..lighting("a", slot)
        };
        let mut t = scan.collect(&[at(shine), at(slot)]).pop().unwrap();
        assert!(t.fact.types.contains(&Shine));
        t.fact.levels.push((16, 16));
        let e = plan(&Settings::default(), &[t.fact]).unwrap().remove(0);
        if slot == 3 {
            assert_eq!(t.make, Some(M::Stored));
            assert!(e.mips.is_some());
        } else {
            assert_eq!(e.skips, [Skip::SeveralTypes]);
            assert!(!e.changes());
        }
    }
}

#[test]
fn alpha_use_takes_the_strictest() {
    let s = Scan::new(&["a"]);
    let mut uses = vec![lighting("a", 0)];
    for (flags, threshold, expected) in [
        (0, 255, Data),
        (1, 0, Blend),
        (512, 128, Cutout(128)),
        (513, 200, Cutout(200)),
        (512, 100, Cutout(200)),
        (1, 0, Cutout(200)),
    ] {
        uses.push(TextureUse {
            alpha_flags: Some(flags),
            alpha_threshold: Some(threshold),
            shape_block: uses.len() as u32 + 1,
            ..lighting("a", 0)
        });
        assert_eq!(s.collect(&uses)[0].fact.alpha, expected);
    }
}

#[test]
fn colours_and_normal_come_from_the_same_shape() {
    let s = Scan::new(&["a", "b", "c", "m", "n", "z"]);
    let at = |block, texture, slot| TextureUse {
        shape_block: block,
        ..lighting(texture, slot)
    };
    let fs = s.collect(&[
        at(1, "m", 5),
        at(2, "b", 0),
        at(1, "z", 1),
        at(2, "n", 1),
        at(1, "a", 0),
        at(3, "m", 5),
        at(3, "c", 0),
    ]);
    assert_eq!(fs[3].fact.colours, ["a", "c"]);
    assert!(fs[3].fact.has_normal);
    assert_eq!(fs[3].normal.as_deref(), Some("z"));
    assert_eq!(fs[4].fact.colours, ["b"]);
    assert_eq!(fs[2].normal, None);
    let fs = s.collect(&[at(1, "m", 5), at(2, "m", 5), at(1, "z", 1), at(2, "n", 1)]);
    assert_eq!(fs[3].normal.as_deref(), Some("n"));
    let fs = s.collect(&[
        at(1, "m", 5),
        at(2, "m", 5),
        at(1, "absent", 1),
        at(2, "z", 1),
    ]);
    assert_eq!(fs[3].normal.as_deref(), Some("z"));
}

#[test]
fn a_missing_txst_normal_cannot_be_baked() {
    let mut s = Scan::new(&["m"]);
    s.records.push(record("m", "TXST", "TX02", 1));
    s.records.push(record("absent", "TXST", "TX01", 1));
    let fs = s.collect(&[]);
    assert!(!fs[0].fact.has_normal);
    assert_eq!(fs[0].normal, None);
}

#[test]
fn kinds() {
    for (path, kind) in [
        ("dlc01/landscape/mountains", Mountains),
        ("actors/dragon", Dragons),
        ("dlc02/actors/durnehviir", Dragons),
        ("_byoh/architecture", Buildings),
        ("dungeons", Buildings),
        ("clutter", Clutter),
        ("furniture", Clutter),
    ] {
        let source = format!("meshes/{path}/x.nif");
        let f = single(TextureUse {
            mesh: "meshes/_pgpatcher_dups/a.nif",
            source_mesh: Some(&source),
            patched: true,
            ..lighting("a", 0)
        });
        assert_eq!(f.fact.kinds, [kind].into());
        assert_eq!(f.fact.meshes[0].as_ref(), source);
    }
    for (shader, kind) in [(4, Skin), (5, Skin), (6, Hair)] {
        assert!(single(TextureUse {
            shader_type: Some(shader),
            ..lighting("a", 0)
        })
        .fact
        .kinds
        .contains(&kind));
    }
    for (sig, kind) in [
        ("ARMO", Armour),
        ("ARMA", Armour),
        ("WEAP", Weapons),
        ("AMMO", Weapons),
        ("MISC", Clutter),
        ("CONT", Clutter),
        ("FURN", Clutter),
        ("GRAS", Grass),
        ("HDPT", Hair),
    ] {
        let mut s = Scan::new(&["a"]);
        let mut m = mesh("meshes/a.nif", sig);
        if sig == "ARMO" {
            m.via_arma = Some(10);
        }
        if sig == "HDPT" {
            m.part_type = Some(3);
        }
        s.meshes.push(m);
        let fs = s.collect(&[lighting("a", 0)]);
        assert_eq!(fs[0].fact.kinds, [kind].into());
        assert_eq!(
            fs[0].probe,
            if kind == Grass {
                Probe::Grass
            } else {
                Probe::None
            }
        );
        if sig == "HDPT" {
            s.meshes[0].part_type = Some(2);
            assert!(s.collect(&[lighting("a", 0)])[0].fact.kinds.is_empty());
        }
    }
    for folder in [
        "interface",
        "sky",
        "terrain",
        "lod",
        "dyndolod",
        "x/lod",
        "effects/gradients",
    ] {
        let fs = Scan::new(&[&format!("textures/{folder}/a.dds")]).collect(&[]);
        assert!(fs[0].fact.named && fs[0].fact.kinds.contains(&Untouched));
        assert_eq!(fs[0].fact.gradient, folder == "effects/gradients");
    }
}

#[test]
fn face_tints_need_no_use() {
    let mut s = Scan::default();
    s.faces.push(("b".into(), "mod.BSA".into()));
    s.faces.push(("a".into(), "loose".into()));
    let fs = s.collect(&[TextureUse {
        shader_type: Some(6),
        ..lighting("a", 1)
    }]);
    assert_eq!(fs.len(), 2);
    check(&fs[1], Some(Colour), Some(M::ColourData), Probe::None);
    assert_eq!(
        fs[1].place,
        Place {
            root: "mod.BSA".into(),
            in_archive: true
        }
    );
    check(&fs[0], Some(Colour), Some(M::ColourData), Probe::None);
    assert!(fs[0].fact.kinds.is_empty());
    assert_eq!(
        fs[0].place,
        Place {
            root: "loose".into(),
            in_archive: false
        }
    );
}

#[test]
fn matches_use_the_slot_base_and_drop_the_pbr_prefix() {
    let mut s = Scan::new(&[
        "textures/pbr/ash_n.dds",
        "textures/pbr/ice/blue_s.dds",
        "textures/pbr/other/ash_n.dds",
    ]);
    s.patcher.files.push(file(
        PbrKind::Patcher,
        "a",
        json!([
            {"match1":"ashmask.dds"},{"path_contains":"textures\\ice\\"}
        ]),
    ));
    let fs = s.collect(&[
        lighting("textures/ashmask.dds", 0),
        TextureUse {
            shape_block: 2,
            ..lighting("textures/pbr/ice/blue.dds", 0)
        },
    ]);
    check(&fs[0], Some(PbrNormal), Some(M::Normal), Probe::None);
    check(&fs[1], Some(Feature2), Some(M::ColourData), Probe::None);
    assert!(!fs[2].fact.named);
}

#[test]
fn a_record_without_a_slot_uses_only_known_suffixes() {
    for (suffix, ty, make, probe) in [
        ("_n", Some(Normal), Some(M::Normal), Probe::None),
        ("_msn", Some(Normal), Some(M::ModelSpace), Probe::None),
        ("_g", Some(Shine), Some(M::ColourData), Probe::None),
        ("_sk", Some(Shine), Some(M::ColourData), Probe::None),
        ("_m", Some(Shine), Some(M::Stored), Probe::Complex),
        ("_em", Some(Shine), Some(M::Stored), Probe::Complex),
        ("_s", Some(Shine), Some(M::Stored), Probe::None),
        ("_p", Some(Parallax), Some(M::Stored), Probe::None),
        ("_e", Some(Cubemap), None, Probe::None),
        ("_i", Some(Colour), Some(M::ColourData), Probe::None),
        ("", None, None, Probe::None),
    ] {
        let path = format!("textures/wall{suffix}.dds");
        let mut s = Scan::new(&[&path]);
        s.records.push(record(&path, "MATO", "DNAM", 1));
        check(&s.collect(&[])[0], ty, make, probe);
    }
}

#[test]
fn every_use_must_read_only_red() {
    let pbr = 1 << 23;
    let model = 1 << 12;
    let mask = lighting("x.dds", 5);
    for (slot, ty, first, second, red) in [
        (3, 3, 0, 0, true),
        (3, 7, 0, 0, true),
        (3, 0, 0, pbr, true),
        (3, 3, 0, pbr | 1 << 25, false),
        (3, 11, 0, pbr | 3 << 24, true),
        (3, 4, 0, 0, false),
        (3, 0, 0, 0, false),
        (5, 0, 0, 0, true),
        (5, 0, 0, pbr, false),
        (7, 5, model, 0, true),
        (7, 6, model, 0, false),
        (7, 0, 0, 1 << 27, false),
        (7, 5, model, pbr, false),
        (2, 0, 0, 0, false),
        (0, 0, 0, 0, false),
    ] {
        let u = TextureUse {
            slot,
            shader_type: Some(ty),
            slsf1: Some(first),
            slsf2: Some(second),
            ..mask.clone()
        };
        for uses in [
            vec![u.clone()],
            vec![u.clone(), mask.clone()],
            vec![mask.clone(), u.clone()],
        ] {
            assert_eq!(
                Scan::new(&["x.dds"]).collect(&uses)[0].fact.red_only,
                red,
                "{u:?}"
            );
        }
    }
    assert!(!single(lighting("X_RFAOS.dds", 5)).fact.red_only);
    let mut s = Scan::new(&["x.dds"]);
    s.records.push(record("x.dds", "RACE", "TINT", 1));
    assert!(!s.collect(&[mask])[0].fact.red_only);
}
