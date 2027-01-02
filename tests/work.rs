use engine::config::Effort;
use engine::mip_edit::{self, Alpha, Content};
use mipprs::facts::{Make, Place, Probe};
use mipprs::files::{head, Stamp};
use mipprs::rules::{AlphaUse, Edit, Layout, Mips};
use mipprs::settings::{Quality, Type};
use mipprs::work::{check, edit, edit_with_report, memory, result_bytes, Job, NormalId};
use texcore::dds::{
    header_bytes_with, level_size, read_dds_header, resolve_header, DdsDesc, DdsFile,
    DdsPixelFormat as Pixel, Format, HeaderForm,
};
use texcore::mip_edit::patch;

fn texture(format: Format, w: u32, h: u32, levels: u32, cube: bool) -> Vec<u8> {
    let srgb = format == Format::Bc7;
    let desc = DdsDesc {
        width: w,
        height: h,
        format,
        srgb,
        header: resolve_header(format, srgb, HeaderForm::Auto),
    };
    let mut bytes = header_bytes_with(&desc, levels, cube).unwrap();
    for face in 0..if cube { 6 } else { 1 } {
        for level in 0..levels {
            let len = level_size(format, (w >> level).max(1), (h >> level).max(1));
            bytes.extend(std::iter::repeat_n(17 + face * 32 + level as u8, len));
        }
    }
    bytes
}

fn header(bytes: &[u8]) -> DdsFile {
    read_dds_header(bytes, bytes.len() as u64).unwrap()
}

fn level(bytes: &[u8], face: usize, i: usize) -> &[u8] {
    let d = header(bytes);
    let offset = d.payload_offset() + face * d.levels.last().unwrap().2.end;
    &bytes[offset..][d.levels[i].2.clone()]
}

const ADD: Mips = Mips {
    rebuild: false,
    bake: false,
    fill: false,
};

fn job(mips: Option<Mips>, to: Option<(u32, u32)>, compress: bool) -> Job {
    Job {
        layout: Layout::Flat,
        mips,
        to,
        compress,
        optimise: false,
        content: Some(Content::Linear),
        effort: Effort::Fast,
        ty: Type::Rmaos,
    }
}

#[test]
fn adds_rebuilds_and_resizes() {
    for f in [Format::Bc1, Format::Bc3, Format::Bc7, Format::Rgba8] {
        let src = texture(f, 32, 16, 2, false);
        let added = edit(&src, None, &job(Some(ADD), None, false)).unwrap();
        assert_eq!(header(&added).format, header(&src).format);
        assert_eq!(header(&added).mip_count, 6);
        for i in 0..2 {
            assert_eq!(level(&added, 0, i), level(&src, 0, i));
        }
        let rebuild = Mips {
            rebuild: true,
            ..ADD
        };
        let rebuilt = edit(&src, None, &job(Some(rebuild), None, false)).unwrap();
        assert_eq!(header(&rebuilt).mip_count, 6);
        assert_eq!(level(&rebuilt, 0, 0), level(&src, 0, 0));
        assert_ne!(level(&rebuilt, 0, 1), level(&src, 0, 1));
        let small = edit(&src, None, &job(None, Some((16, 8)), false)).unwrap();
        assert_eq!(header(&small).mip_count, 1);
        assert_eq!(level(&small, 0, 0), level(&src, 0, 1));
        let full = edit(&added, None, &job(Some(ADD), Some((8, 4)), false)).unwrap();
        assert_eq!(header(&full).mip_count, 4);
        for i in 0..4 {
            assert_eq!(level(&full, 0, i), level(&added, 0, i + 2));
        }
    }
}

#[test]
fn resize_after_add_uses_a_made_level() {
    let src = texture(Format::Rgba8, 256, 256, 1, false);
    let out = edit(&src, None, &job(Some(ADD), Some((64, 64)), false)).unwrap();
    let d = header(&out);
    assert_eq!((d.width, d.height, d.mip_count), (64, 64, 7));
    assert_eq!(level(&out, 0, 0), vec![17; 64 * 64 * 4]);
}

#[test]
fn each_make_gives_its_content() {
    let plan = Edit {
        mips: Some(ADD),
        to: Some((8, 4)),
        compress: true,
        ..Edit::default()
    };
    let make = |kind, alpha| Job::new(&plan, Type::Colour, kind, alpha, Quality::Max);
    let content = |kind, alpha| make(Some(kind), alpha).unwrap().content.unwrap();
    assert!(matches!(
        content(Make::Colour, AlphaUse::Cutout(109)),
        Content::Colour(Alpha::Cutout { threshold: 109 })
    ));
    assert!(matches!(
        content(Make::Colour, AlphaUse::Data),
        Content::Colour(Alpha::Data)
    ));
    assert!(matches!(
        content(Make::Colour, AlphaUse::Blend),
        Content::Colour(Alpha::Blend)
    ));
    assert!(matches!(
        content(Make::ColourData, AlphaUse::Blend),
        Content::Colour(Alpha::Data)
    ));
    assert!(matches!(
        content(Make::Normal, AlphaUse::Data),
        Content::Normal
    ));
    assert!(matches!(
        content(Make::ModelSpace, AlphaUse::Data),
        Content::ModelSpaceNormal
    ));
    let j = make(Some(Make::Stored), AlphaUse::Blend).unwrap();
    assert!(matches!(j.content, Some(Content::Linear)));
    assert_eq!(
        (j.mips, j.to, j.compress, j.effort, j.ty),
        (plan.mips, plan.to, true, Effort::Max, Type::Colour)
    );
    assert!(make(None, AlphaUse::Data).is_err());
    let only = Edit { mips: None, ..plan };
    let j = Job::new(&only, Type::Cubemap, None, AlphaUse::Data, Quality::Fast).unwrap();
    assert!(j.content.is_none());
}

#[test]
fn the_check_catches() {
    let src = texture(Format::Bc7, 16, 16, 2, false);
    let add = job(Some(ADD), None, false);
    let good = texture(Format::Bc7, 16, 16, 5, false);
    check(&src, &good, &add).unwrap();
    let mut changed = good.clone();
    changed[src.len() - 1] ^= 1;
    assert!(check(&src, &changed, &add).is_err());
    assert!(check(&src, &texture(Format::Bc7, 16, 16, 4, false), &add).is_err());
    for (at, value) in [(128, 77), (128, 98), (144, 2), (28, 6)] {
        let mut bad = good.clone();
        patch(&mut bad, at, value);
        assert!(check(&src, &bad, &add).is_err());
    }
    let cube = texture(Format::Rgba8, 16, 16, 3, true);
    let resize = job(None, Some((8, 8)), false);
    let mut out = mip_edit::resize(&cube, 8).unwrap();
    check(&cube, &out, &resize).unwrap();
    *out.last_mut().unwrap() ^= 1;
    assert!(check(&cube, &out, &resize).is_err());
    let compressed = job(None, Some((8, 8)), true);
    let mut short = mip_edit::compress(&out, Content::Linear, Effort::Fast).unwrap();
    check(&cube, &short, &compressed).unwrap();
    patch(&mut short, 28, 1);
    assert!(check(&cube, &short, &compressed).is_err());
}

#[test]
fn the_key_changes_with_every_input() {
    let j = job(Some(ADD), None, false);
    let key = j.key(None);
    let manifest = include_str!("../Cargo.toml")
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    for name in ["engine", "texcore"] {
        let pin = manifest["dependencies"][name]["rev"].as_str().unwrap();
        assert_eq!(pin.len(), 40);
        assert_eq!(key.split_whitespace().next(), Some(pin));
    }
    let cutout = |threshold| Job {
        content: Some(Content::Colour(Alpha::Cutout { threshold })),
        ..j
    };
    assert_ne!(cutout(1).key(None), cutout(2).key(None));
    for other in [
        Job { mips: None, ..j },
        Job {
            mips: Some(Mips {
                rebuild: true,
                ..ADD
            }),
            ..j
        },
        Job {
            mips: Some(Mips { fill: true, ..ADD }),
            ..j
        },
        Job {
            mips: Some(Mips { bake: true, ..ADD }),
            ..j
        },
        Job {
            content: Some(Content::Normal),
            ..j
        },
        Job {
            effort: Effort::Default,
            ..j
        },
        Job {
            to: Some((4, 8)),
            ..j
        },
        Job {
            compress: true,
            ..j
        },
    ] {
        assert_ne!(key, other.key(None), "{other:?}");
    }
    let bake = Job {
        mips: Some(Mips { bake: true, ..ADD }),
        ..j
    };
    let n = NormalId {
        path: "a.dds".into(),
        place: Place {
            root: "mod.bsa".into(),
            in_archive: true,
        },
        stamp: Stamp { size: 9, mtime: 8 },
    };
    let key = bake.key(Some(&n));
    assert_ne!(key, bake.key(None));
    assert_ne!(
        key,
        Job {
            ty: Type::Complex,
            ..bake
        }
        .key(Some(&n))
    );
    for other in [
        NormalId {
            path: "b.dds".into(),
            ..n.clone()
        },
        NormalId {
            place: Place {
                root: "other.bsa".into(),
                in_archive: true,
            },
            ..n.clone()
        },
        NormalId {
            place: Place {
                in_archive: false,
                ..n.place.clone()
            },
            ..n.clone()
        },
        NormalId {
            stamp: Stamp {
                size: 10,
                ..n.stamp
            },
            ..n.clone()
        },
        NormalId {
            stamp: Stamp {
                mtime: 9,
                ..n.stamp
            },
            ..n.clone()
        },
    ] {
        assert_ne!(key, bake.key(Some(&other)));
    }
}

#[test]
fn memory_counts_the_normal() {
    let mask = head(&texture(Format::R8, 128, 64, 2, false), Probe::None).unwrap();
    let mut normal = mask.clone();
    normal.levels = vec![(4096, 4096)];
    let mut j = job(Some(ADD), None, false);
    assert_eq!(memory(&mask, 12000, None, &j), 24000 + 64 * 32 * 10);
    j.mips = Some(Mips {
        rebuild: true,
        bake: true,
        ..ADD
    });
    let base = memory(&mask, 12000, None, &j);
    assert_eq!(base, 24000 + 128 * 64 * 10);
    assert!(
        memory(&mask, 12000, Some((&normal, 8000000)), &j) >= base + 8000000 + 4096 * 4096 * 24
    );
    normal.format = "Bc6hUf16".into();
    assert!(
        memory(&mask, 12000, Some((&normal, 17000000)), &j) >= base + 17000000 + 4096 * 4096 * 28
    );
    let cube = head(&texture(Format::R8, 32, 32, 2, true), Probe::None).unwrap();
    assert!(
        memory(&cube, 8000, None, &job(None, None, true)) >= 16000 + 6 * (32 * 32 + 16 * 16) * 9
    );
    j.content = Some(Content::Colour(Alpha::Blend));
    j.mips = Some(Mips { fill: true, ..ADD });
    assert_eq!(memory(&mask, 12000, None, &j), 24000 + 64 * 32 * 40);
}

fn measured(src: &[u8], j: &Job) -> Vec<u8> {
    let estimate = result_bytes(&head(src, Probe::None).unwrap(), j);
    let result = edit(src, None, j).unwrap();
    let len = result.len() as u64;
    assert!(
        (len..=len + 148).contains(&estimate),
        "{estimate} for {len} bytes"
    );
    result
}

#[test]
fn result_bytes_is_never_too_small() {
    for f in Format::ALL {
        let src = texture(f, 32, 16, 3, false);
        measured(&src, &job(None, Some((16, 8)), false));
        measured(&src, &job(Some(ADD), None, false));
    }
    let cube = texture(Format::Bc1, 32, 32, 3, true);
    measured(&cube, &job(None, Some((16, 16)), false));
}

#[test]
fn bake_and_fill_change_only_new_levels() {
    let mut mask = texture(Format::Rgba8, 16, 16, 2, false);
    mask[128..].as_chunks_mut::<4>().0.fill([70, 220, 30, 190]);
    let mut normal = texture(Format::Rg8, 8, 8, 1, false);
    normal[148..]
        .as_chunks_mut::<4>()
        .0
        .fill([64, 128, 191, 128]);
    let plain = edit(&mask, None, &job(Some(ADD), None, false)).unwrap();
    let mut j = job(Some(Mips { bake: true, ..ADD }), None, false);
    let (rough, warning) = edit_with_report(&mask, Some(&normal), &j).unwrap();
    assert!(warning.is_none());
    assert!(rough.len() > mask.len());
    assert_eq!(&rough[128..mask.len()], &mask[128..]);
    assert!(rough[mask.len() + 2] > plain[mask.len() + 2]);
    assert_eq!(rough[mask.len() + 1], plain[mask.len() + 1]);
    j.ty = Type::Complex;
    let gloss = edit(&mask, Some(&normal), &j).unwrap();
    assert_eq!(&gloss[128..mask.len()], &mask[128..]);
    assert!(gloss[mask.len() + 1] < plain[mask.len() + 1]);
    assert_eq!(gloss[mask.len() + 2], plain[mask.len() + 2]);
    let (fallback, warning) = edit_with_report(&mask, Some(b"bad normal"), &j).unwrap();
    assert_eq!(fallback, plain);
    assert!(warning.is_some());
    assert!(edit(&mask, None, &j).is_err());
    for f in [Format::Rgba16f, Format::Bc6hUf16] {
        assert!(edit(&texture(f, 8, 8, 1, false), Some(&normal), &j).is_err());
    }
    j.content = Some(Content::Colour(Alpha::Blend));
    assert!(edit(&mask, Some(&normal), &j).is_err());
    let half = mask.len() - 128;
    mask[half..].fill(0);
    j.mips = Some(ADD);
    let hidden = edit(&mask, None, &j).unwrap();
    j.mips = Some(Mips { fill: true, ..ADD });
    let filled = edit(&mask, None, &j).unwrap();
    assert_eq!(&filled[128..mask.len()], &mask[128..]);
    assert_eq!(&hidden[128..mask.len()], &mask[128..]);
    assert_ne!(level(&filled, 0, 2), level(&hidden, 0, 2));
}

#[test]
fn compresses_by_the_table() {
    for (f, expected) in [
        (Format::Rgba8, Pixel::Bc7 { srgb: false }),
        (Format::Rgb8, Pixel::Bc7 { srgb: false }),
        (Format::Rg8, Pixel::Bc5),
        (Format::R8, Pixel::Bc4),
    ] {
        let src = texture(f, 16, 8, 2, false);
        let out = edit(&src, None, &job(None, None, true)).unwrap();
        assert_eq!(header(&out).format, expected);
        assert_eq!(header(&out).mip_count, 2);
        let small = measured(&src, &job(Some(ADD), Some((8, 4)), true));
        let d = header(&small);
        assert_eq!(
            (d.format, d.width, d.height, d.mip_count),
            (expected, 8, 4, 4)
        );
        assert_eq!(level(&small, 0, 0), level(&out, 0, 1));
    }
    for (dxgi, srgb) in [(29, true), (88, false)] {
        let mut src = texture(Format::Rgba8, 16, 16, 1, false);
        src.splice(128..128, [0; 20]);
        patch(&mut src, 80, 4);
        src[84..88].copy_from_slice(b"DX10");
        patch(&mut src, 128, dxgi);
        patch(&mut src, 132, 3);
        patch(&mut src, 140, 1);
        patch(&mut src, 144, 2);
        let d = header(&measured(&src, &job(None, None, true)));
        assert_eq!(d.format, Pixel::Bc7 { srgb });
        assert_eq!(d.dx10.unwrap().misc2, 2);
    }
    let cube = texture(Format::R8, 16, 16, 3, true);
    let mut j = job(None, Some((8, 8)), true);
    j.content = None;
    let out = measured(&cube, &j);
    assert!(header(&out).is_cubemap);
    for face in 0..6 {
        for i in 0..2 {
            let codes = texcore::decode::decode_level_rgba(
                Pixel::Bc4,
                8 >> i,
                8 >> i,
                level(&out, face, i),
            )
            .unwrap();
            assert_eq!(
                texcore::image::code8(codes[0][0]),
                18 + 32 * face as u8 + i as u8
            );
        }
    }
    for (f, w) in [(Format::R8, 7), (Format::L16, 8), (Format::Bc1, 8)] {
        assert!(edit(&texture(f, w, 8, 1, false), None, &job(None, None, true)).is_err());
    }
    let mut array = texture(Format::R8, 8, 8, 1, false);
    array.extend_from_within(148..);
    patch(&mut array, 140, 2);
    assert!(edit(&array, None, &job(None, None, true)).is_err());
}

#[test]
fn odd_sizes() {
    for (w, h, expected) in [
        (20, 12, vec![(20, 12), (10, 6), (5, 3), (2, 1), (1, 1)]),
        (1, 8, vec![(1, 8), (1, 4), (1, 2), (1, 1)]),
    ] {
        for f in [Format::Bc3, Format::Rgba8] {
            let src = texture(f, w, h, 1, false);
            let out = edit(&src, None, &job(Some(ADD), None, false)).unwrap();
            assert_eq!(head(&out, Probe::None).unwrap().levels, expected);
        }
    }
}

#[test]
fn cube_edges_use_neighbours_and_game_gamma() {
    let mut src = texture(Format::Rgba8, 8, 8, 2, true);
    for face in 0..6 {
        let start = 128 + face * 320;
        src[start..start + 256].fill(if face == 0 { 0 } else { 255 });
        src[start + 256..start + 320]
            .as_chunks_mut::<4>()
            .0
            .fill([31, 76, 177, 42]);
    }
    let mut j = Job {
        layout: Layout::Cube,
        ..job(Some(ADD), None, false)
    };
    let added = measured(&src, &j);
    assert_eq!(header(&added).payload_offset(), 128);
    for face in 0..6 {
        for i in 0..2 {
            assert_eq!(level(&added, face, i), level(&src, face, i));
        }
        for i in 2..4 {
            assert!(level(&added, face, i)
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [31, 76, 177, 42]));
        }
    }
    let mut bad = added.clone();
    bad[128 + 5 * 340 + 256] ^= 1;
    assert!(check(&src, &bad, &j).is_err());
    let mut dx10 = added.clone();
    dx10.splice(128..128, [0; 20]);
    patch(&mut dx10, 80, 4);
    dx10[84..88].copy_from_slice(b"DX10");
    patch(&mut dx10, 128, 87);
    patch(&mut dx10, 132, 3);
    patch(&mut dx10, 136, 4);
    patch(&mut dx10, 140, 1);
    assert_eq!(header(&dx10).format, header(&src).format);
    assert!(check(&src, &dx10, &j).is_err());
    j.mips.as_mut().unwrap().rebuild = true;
    let rebuilt = measured(&src, &j);
    for face in 0..6 {
        assert_eq!(level(&rebuilt, face, 0), level(&src, face, 0));
    }
    let edge = &level(&rebuilt, 0, 1)[4..8];
    assert!((1..40).contains(&edge[3]), "{edge:?}");
    let expected = (f32::from(edge[3]) / 255.).powf(1. / 1.6) * 255.;
    assert!((f32::from(edge[0]) - expected).abs() < 2.);
    assert_eq!(&level(&rebuilt, 0, 1)[20..24], &[0; 4]);
    let h = head(&src, Probe::None).unwrap();
    assert!(memory(&h, 0, None, &j) >= 6 * 8 * 8 * 16);
}

#[test]
fn bc6h_cube_stays_above_white() {
    use engine::config::{Subtype, Target};
    use engine::encode::{encode_level, EncodeCtx};
    use engine::presets::PresetRegistry;
    use engine::quantize::EncoderInput;
    let mut p = PresetRegistry::builtin()
        .unwrap()
        .base_profile(Target::Cs, Subtype::GenericData);
    p.format = Format::Bc6hUf16;
    p.encoder.effort = Effort::Fast;
    let block = encode_level(
        &EncoderInput::Hdr(vec![[0x4400; 4]; 16]),
        4,
        4,
        &p,
        &EncodeCtx::default(),
    )
    .unwrap();
    let mut src = texture(p.format, 4, 4, 1, true);
    src[148..].copy_from_slice(&block.repeat(6));
    let j = Job {
        layout: Layout::Cube,
        ..job(Some(ADD), None, false)
    };
    let out = measured(&src, &j);
    let px = texcore::decode::decode_input_level_rgba(header(&out).format, 1, 1, level(&out, 5, 2))
        .unwrap();
    assert!((px[0][0] - 4.).abs() < 0.1);
}

#[test]
fn cube_keeps_hdr_and_dx10_fields() {
    let j = Job {
        layout: Layout::Cube,
        ..job(Some(ADD), None, false)
    };
    let mut src = texture(Format::Rgba16f, 4, 4, 1, true);
    let start = header(&src).payload_offset();
    let pixel = [0, 0x44, 0, 0xc0, 0, 0x3c, 0, 0x38];
    src[start..].as_chunks_mut::<8>().0.fill(pixel);
    let out = measured(&src, &j);
    assert_eq!(level(&out, 5, 2), pixel);
    let mut bc7 = texture(Format::Bc7, 8, 8, 1, true);
    patch(&mut bc7, 144, 1);
    let out = measured(&bc7, &j);
    assert_eq!(&out[128..148], &bc7[128..148]);
    assert_eq!(header(&out).format, Pixel::Bc7 { srgb: true });
    let mut bc1 = texture(Format::Bc1, 4, 4, 1, true);
    bc1[128..]
        .as_chunks_mut::<8>()
        .0
        .fill([0, 0, 0, 0, 255, 255, 255, 255]);
    let out = measured(&bc1, &j);
    let rgba =
        texcore::decode::decode_input_level_rgba(header(&out).format, 1, 1, level(&out, 0, 2))
            .unwrap();
    assert_eq!(rgba[0][3], 0.);
}

fn grass() -> Vec<u8> {
    let mut src = texture(Format::Rgba8, 8, 16, 1, false);
    src[128..384]
        .as_chunks_mut::<8>()
        .0
        .fill([21, 105, 202, 0, 21, 105, 202, 255]);
    src[384..]
        .as_chunks_mut::<8>()
        .0
        .fill([255, 128, 128, 20, 128, 128, 255, 60]);
    src
}

fn grass_job() -> Job {
    Job {
        layout: Layout::Grass,
        content: Some(Content::Colour(Alpha::Cutout { threshold: 127 })),
        ..job(Some(ADD), None, false)
    }
}

#[test]
fn bc3_grass_guards_the_mesh_threshold() {
    let mut src = texture(Format::Bc3, 8, 16, 1, false);
    let blocks = src[128..].as_chunks_mut::<16>().0;
    blocks.fill([0, 0, 0, 0, 0, 0, 0, 0, 31, 132, 0, 0, 0, 0, 0, 0]);
    for (block, alpha) in blocks.iter_mut().zip([0, 82, 87, 168]) {
        block[0] = alpha;
    }
    let j = Job {
        content: Some(Content::Colour(Alpha::Cutout { threshold: 84 })),
        effort: Effort::Default,
        ..grass_job()
    };
    let out = edit(&src, None, &j).unwrap();
    let top = texcore::decode::decode_input_level_rgba(
        header(&out).format,
        4,
        4,
        &level(&out, 0, 1)[..16],
    )
    .unwrap();
    assert_eq!(top.iter().filter(|q| q[3] > 84. / 255.).count(), 8);
}

fn opaque_bc1(layout: Layout) {
    let cube = layout == Layout::Cube;
    let mut src = texture(Format::Bc1, 8, if cube { 8 } else { 16 }, 1, cube);
    src[128..]
        .as_chunks_mut::<8>()
        .0
        .fill([0, 0, 1, 0, 170, 170, 170, 170]);
    if !cube {
        src[160..]
            .as_chunks_mut::<8>()
            .0
            .fill([31, 132, 0, 0, 0, 0, 0, 0]);
    }
    let j = Job {
        layout,
        ..grass_job()
    };
    let out = edit(&src, None, &j).unwrap();
    for i in 1..4 {
        for b in level(&out, 0, i).as_chunks::<8>().0 {
            assert!(
                u16::from_le_bytes([b[0], b[1]]) > u16::from_le_bytes([b[2], b[3]]),
                "{layout:?} {i} {b:?}"
            );
        }
    }
}

#[test]
fn opaque_bc1_cube_uses_four_colours() {
    opaque_bc1(Layout::Cube);
}

#[test]
fn opaque_bc1_grass_uses_four_colours() {
    opaque_bc1(Layout::Grass);
}

#[test]
fn bc1_grass_keeps_transparent_texels() {
    let mut src = texture(Format::Bc1, 4, 8, 1, false);
    src[128..136].copy_from_slice(&[0, 0, 0, 0, 255, 255, 255, 255]);
    src[136..].copy_from_slice(&[31, 132, 0, 0, 0, 0, 0, 0]);
    let out = edit(&src, None, &grass_job()).unwrap();
    let px = texcore::decode::decode_input_level_rgba(header(&out).format, 1, 2, level(&out, 0, 2))
        .unwrap();
    assert_eq!([px[0][3], px[1][3]], [0., 1.]);
}

#[test]
fn grass_fill_changes_only_hidden_colour_in_new_levels() {
    let mut src = grass();
    src[128..256].fill(0);
    let j = grass_job();
    let plain = edit(&src, None, &j).unwrap();
    let filled = edit(
        &src,
        None,
        &Job {
            mips: Some(Mips { fill: true, ..ADD }),
            ..j
        },
    )
    .unwrap();
    assert_eq!(&filled[128..src.len()], &src[128..]);
    let a = level(&plain, 0, 1);
    let b = level(&filled, 0, 1);
    assert_ne!(&a[..32], &b[..32]);
    assert_eq!(&a[32..], &b[32..]);
}

#[test]
fn grass_memory_covers_the_stored_halves_even_when_resizing() {
    let mut h = head(&grass(), Probe::Grass).unwrap();
    h.block = true;
    h.format = "Bc7 { srgb: false }".into();
    h.levels = vec![(1024, 2048), (512, 1024), (256, 512), (128, 256), (64, 128)];
    let j = Job {
        to: Some((32, 64)),
        ..grass_job()
    };
    assert!(memory(&h, 2800000, None, &j) >= 1024 * 2048 * 16);
}

#[test]
fn grass_keeps_coverage_and_normalizes_only_the_bottom() {
    let src = grass();
    let j = grass_job();
    let out = edit(&src, None, &j).unwrap();
    assert_eq!(header(&out).mip_count, 4);
    assert_eq!(
        result_bytes(&head(&src, Probe::Grass).unwrap(), &j),
        out.len() as u64 + 20
    );
    let mut other = src.clone();
    other[384..]
        .as_chunks_mut::<4>()
        .0
        .fill([128, 255, 128, 255]);
    let second = edit(&other, None, &j).unwrap();
    for i in 1..4 {
        let data = level(&out, 0, i);
        let (top, bottom) = data.split_at(data.len() / 2);
        assert_eq!(top, &level(&second, 0, i)[..top.len()]);
        assert_eq!(
            top.as_chunks::<4>().0.iter().filter(|p| p[3] > 127).count(),
            (top.len() / 4).div_ceil(2)
        );
        for p in bottom.as_chunks::<4>().0 {
            assert_eq!(p[3], 40);
            assert!(p[0].abs_diff(218) <= 1 && p[2].abs_diff(218) <= 1, "{p:?}");
        }
    }
    let extra = mip_edit::add(&src, j.content.unwrap(), mip_edit::Options::new(j.effort)).unwrap();
    assert!(check(&src, &extra, &j).is_err());
    let mut resize = Job {
        to: Some((4, 8)),
        mips: None,
        ..j
    };
    let mut bad = out.clone();
    bad[640..768].fill(0);
    assert!(edit(&bad, None, &resize)
        .unwrap_err()
        .contains("complex grass"));
    resize.compress = true;
    assert!(edit(&bad, None, &resize)
        .unwrap_err()
        .contains("complex grass"));
}

#[test]
fn grass_add_continues_even_inside_one_block() {
    let j = grass_job();
    let mut src = grass();
    src[384..].as_chunks_mut::<4>().0.fill([255, 128, 128, 60]);
    let compressed = mip_edit::compress(&src, Content::Linear, Effort::Fast).unwrap();
    let mut full = edit(&compressed, None, &j).unwrap();
    assert_eq!(header(&full).mip_count, 4);
    assert_eq!(level(&full, 0, 0), level(&compressed, 0, 0));
    for i in [2, 3] {
        let w = 8 >> i;
        let px =
            texcore::decode::decode_level_rgba(header(&full).format, w, 2 * w, level(&full, 0, i))
                .unwrap();
        let (top, bottom) = px.split_at(px.len() / 2);
        assert!(top.iter().all(|p| p[0] > 0.65 && p[2] < 0.25));
        assert!(bottom.iter().all(|p| p[2] > 0.9 && p[0] < 0.6));
    }
    full.truncate(full.len() - 16);
    patch(&mut full, 28, 3);
    let added = edit(&full, None, &j).unwrap();
    assert_eq!(&added[148..full.len()], &full[148..]);
    assert_eq!(added.len(), full.len() + 16);
    let mut partial = texture(Format::Rgba8, 8, 16, 2, false);
    partial[128..640].copy_from_slice(&src[128..]);
    partial[640..704]
        .as_chunks_mut::<4>()
        .0
        .fill([30, 240, 50, 255]);
    partial[704..]
        .as_chunks_mut::<4>()
        .0
        .fill([255, 128, 128, 9]);
    let added = edit(&partial, None, &j).unwrap();
    assert_eq!(&added[128..partial.len()], &partial[128..]);
    assert_eq!(level(&added, 0, 3)[1], 240);
    let rebuild = Job {
        mips: Some(Mips {
            rebuild: true,
            ..ADD
        }),
        ..j
    };
    assert_eq!(
        edit(&partial, None, &rebuild).unwrap(),
        edit(&src, None, &j).unwrap()
    );
}

#[test]
fn only_special_jobs_get_new_keys() {
    let j = job(None, Some((8, 8)), false);
    assert_eq!(
        j.key(None),
        "fdecb5a11ae95d828b3cf9e5f9802c1e77abbd08 resize Some((8, 8))"
    );
    for layout in [Layout::Cube, Layout::Grass] {
        assert_ne!(Job { layout, ..j }.key(None), j.key(None));
    }
}

#[test]
fn optimise_converts_stored_red_and_checks_the_actual_resize_level() {
    let mut src = texture(Format::Rgba8, 32, 16, 2, false);
    src[128..].as_chunks_mut::<4>().0[..512].fill([83, 84, 91, 255]);
    src[128 + 512 * 4..]
        .as_chunks_mut::<4>()
        .0
        .fill([39, 40, 47, 255]);
    let mut j = Job {
        optimise: true,
        ..job(None, Some((16, 8)), false)
    };
    let h = head(&src, Probe::None).unwrap();
    let plain = job(None, j.to, false);
    assert_ne!(j.key(None), plain.key(None));
    assert!(memory(&h, src.len() as u64, None, &j) > memory(&h, src.len() as u64, None, &plain));
    for (mips, count, red) in [
        (None, 1, 47),
        (Some(ADD), 5, 47),
        (
            Some(Mips {
                rebuild: true,
                ..ADD
            }),
            5,
            91,
        ),
    ] {
        j.mips = mips;
        let out = edit(&src, None, &j).unwrap();
        let d = header(&out);
        assert_eq!(
            (d.format, d.width, d.height, d.mip_count),
            (Pixel::Bc4, 16, 8, count)
        );
        assert_eq!(result_bytes(&h, &j), out.len() as u64);
        check(&src, &out, &j).unwrap();
        for (i, &(w, h, _)) in d.levels.iter().enumerate() {
            let codes =
                texcore::decode::decode_level_rgba(Pixel::Bc4, w, h, level(&out, 0, i)).unwrap();
            assert!(codes.iter().all(|p| texcore::image::code8(p[0]) == red));
        }
        for (delta, ok) in [(8, true), (9, false)] {
            let mut changed = out.clone();
            changed[d.payload_offset()..][d.levels[0].2.clone()]
                .as_chunks_mut::<8>()
                .0
                .fill([red + delta, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(check(&src, &changed, &j).is_ok(), ok);
        }
    }
    let bc7 = mip_edit::compress(&src, Content::Linear, Effort::Fast).unwrap();
    j.to = Some((8, 4));
    let out = edit(&bc7, None, &j).unwrap();
    assert_eq!(header(&out).format, Pixel::Bc4);
    assert!(check(&bc7, &bc7, &j).is_err());
}
