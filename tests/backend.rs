use mipprs::{cut, mips_to_append, mips_to_cut, read_dds_header, Refused};
use texcore::dds::{
    from_dxgi, full_chain_len, read_dds, DdsPixelFormat as P, DDSCAPS2_CUBE_ALLFACES,
};

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn formats() -> Vec<(P, bool)> {
    use P::*;
    let mut all = vec![
        Rgb8,
        La8,
        R16,
        R8,
        Rg8,
        Rgba16f,
        Rgba32f,
        Bgrx8,
        Bc4,
        Bc5,
        Bc1 { srgb: false },
        Bc2 { srgb: false },
        Bc3 { srgb: false },
        Bgra8 { srgb: false },
        Rgba8 { srgb: false },
    ]
    .into_iter()
    .map(|p| (p, false))
    .collect::<Vec<_>>();
    all.extend((1..=99).filter_map(from_dxgi).map(|p| (p, true)));
    all
}

fn fixture(p: P, dx: bool, cube: bool, w: u32, h: u32, n: usize) -> Vec<u8> {
    use P::*;
    let mut b = vec![0; if dx { 148 } else { 128 }];
    b[..4].copy_from_slice(b"DDS ");
    put(&mut b, 4, 124);
    let block = p.block_bytes().is_some();
    put(
        &mut b,
        8,
        0x1007 | if block { 0x80000 } else { 8 } | if n > 1 { 0x20000 } else { 0 },
    );
    put(&mut b, 12, h);
    put(&mut b, 16, w);
    put(
        &mut b,
        20,
        p.level_size(w, if block { h } else { 1 }) as u32,
    );
    put(&mut b, 28, n as u32);
    b[32..76].fill(0xad);
    put(&mut b, 76, 32);
    put(&mut b, 80, 4);
    put(&mut b, 108, 0x1000 | if n > 1 { 0x400008 } else { 0 });
    if cube {
        put(&mut b, 112, DDSCAPS2_CUBE_ALLFACES);
    }
    b[116..128].fill(0x79);
    if dx {
        b[84..88].copy_from_slice(b"DX10");
        for (i, v) in [p.dxgi(), 3, if cube { 4 } else { 0 }, 1, 2]
            .into_iter()
            .enumerate()
        {
            put(&mut b, 128 + 4 * i, v);
        }
    } else {
        let code = match p {
            Bc1 { .. } => *b"DXT1",
            Bc2 { .. } => *b"DXT3",
            Bc3 { .. } => *b"DXT5",
            Bc4 => *b"ATI1",
            Bc5 => *b"ATI2",
            Rgba16f => 113u32.to_le_bytes(),
            Rgba32f => 116u32.to_le_bytes(),
            _ => {
                let masks = match p {
                    R8 => [0xff, 0, 0, 0],
                    R16 => [0xffff, 0, 0, 0],
                    Rg8 => [0xff, 0xff00, 0, 0],
                    La8 => [0xff, 0, 0, 0xff00],
                    Rgba8 { .. } => [0xff, 0xff00, 0xff0000, 0xff000000],
                    Bgra8 { .. } => [0xff0000, 0xff00, 0xff, 0xff000000],
                    Bgrx8 | Rgb8 => [0xff0000, 0xff00, 0xff, 0],
                    _ => unreachable!(),
                };
                put(
                    &mut b,
                    80,
                    if matches!(p, R8 | R16 | La8) {
                        0x20000
                    } else {
                        0x40
                    } | u32::from(masks[3] != 0),
                );
                put(&mut b, 88, p.bytes_per_pixel() as u32 * 8);
                for (i, m) in masks.into_iter().enumerate() {
                    put(&mut b, 92 + 4 * i, m);
                }
                [0; 4]
            }
        };
        b[84..88].copy_from_slice(&code);
    }
    for face in 0..if cube { 6 } else { 1 } {
        for i in 0..n {
            let size = p.level_size((w >> i).max(1), (h >> i).max(1));
            b.extend((0..size).map(|j| (face * 37 + i * 11 + j) as u8));
        }
    }
    b
}

#[test]
fn cut_keeps_every_face_level_and_header_byte() {
    for (p, dx) in formats() {
        for cube in [false, true] {
            let mut input = fixture(p, dx, cube, 32, 32, 6);
            let old = read_dds(&input).unwrap();
            assert_eq!(old.format, p);
            input.extend_from_slice(b"trailer");
            let header = old.payload_offset();
            let preview = read_dds_header(&input[..header], input.len() as u64).unwrap();
            assert_eq!(mips_to_cut(&preview, 9).unwrap(), 2);
            let output = cut(&input, 9).unwrap();
            let new = read_dds(&output).unwrap();
            let mut expected = input[..header].to_vec();
            put(&mut expected, 12, 8);
            put(&mut expected, 16, 8);
            put(
                &mut expected,
                20,
                p.level_size(8, if p.block_bytes().is_some() { 8 } else { 1 }) as u32,
            );
            put(&mut expected, 28, 4);
            for face in old.surfaces().chunks(6) {
                for (_, _, r) in &face[2..] {
                    expected.extend_from_slice(&old.data[r.clone()]);
                }
            }
            assert_eq!(new.levels.len(), 4);
            assert_eq!(output, expected, "{p:?}, dx10 {dx}, cube {cube}");
        }
    }
}

#[test]
fn patches_only_recognised_sizes_and_counts_real_levels() {
    for p in [P::Bc1 { srgb: false }, P::Rg8] {
        for (before, after) in [
            (0, 0),
            (1234567, 1234567),
            (p.level_size(16, 8), p.level_size(8, 4)),
            (p.level_size(16, 1), p.level_size(8, 1)),
        ] {
            let mut b = fixture(p, true, false, 16, 8, 5);
            put(&mut b, 28, u32::MAX);
            put(&mut b, 20, before as u32);
            let out = read_dds(&cut(&b, 8).unwrap()).unwrap();
            assert_eq!(out.mip_count, 4);
            assert_eq!(out.linear_size as usize, after);
        }
    }
}

#[test]
fn odd_and_thin_textures_clamp_short_side() {
    for (w, h, x, y) in [(17, 9, 8, 4), (1, 19, 1, 9), (19, 1, 9, 1), (23, 13, 5, 3)] {
        let b = fixture(P::R8, true, false, w, h, full_chain_len(w, h));
        let f = read_dds(&cut(&b, 9).unwrap()).unwrap();
        assert_eq!((f.width, f.height), (x, y));
    }
    let bc = P::Bc3 { srgb: false };
    assert!(cut(&fixture(bc, true, false, 17, 9, 4), 8).is_ok());
    for (w, h) in [(18, 8), (16, 10), (8, 4)] {
        assert!(matches!(
            cut(&fixture(bc, true, false, w, h, 3), w / 2),
            Err(Refused::BlockSize)
        ));
    }
}

#[test]
fn preview_and_no_op() {
    let b = fixture(P::R8, true, false, 9, 4, 1);
    let f = read_dds_header(&b[..148], b.len() as u64).unwrap();
    assert_eq!(mips_to_cut(&f, 9).unwrap(), 0);
    assert!(matches!(cut(&b, 9), Err(Refused::NothingToDo)));
    assert!(matches!(mips_to_cut(&f, 8), Err(Refused::TooFewMips)));
    assert!(matches!(cut(&b, 8), Err(Refused::TooFewMips)));
    assert!(matches!(cut(&b, 0), Err(Refused::ZeroLimit)));
    assert_eq!(mips_to_append(&f).unwrap(), 3);
    let full = fixture(P::R8, true, false, 9, 4, 4);
    assert_eq!(mips_to_append(&read_dds(&full).unwrap()).unwrap(), 0);
}

#[test]
fn rejects_unsupported_shapes_and_encoders() {
    let mut array = fixture(P::R8, true, false, 8, 8, 2);
    put(&mut array, 140, 2);
    array.extend_from_within(148..);
    let f = read_dds(&array).unwrap();
    assert!(matches!(mips_to_cut(&f, 4), Err(Refused::Array)));
    assert!(matches!(mips_to_append(&f), Err(Refused::Array)));
    assert!(matches!(cut(&array, 4), Err(Refused::Array)));
    let cube = fixture(P::R8, true, true, 8, 8, 2);
    assert!(matches!(
        mips_to_append(&read_dds(&cube).unwrap()),
        Err(Refused::Cube)
    ));
    for (offset, value) in [
        (132, 4),
        (132, 0),
        (140, 0),
        (112, 0x200000),
        (128, 1234),
        (12, 0),
        (16, u32::MAX),
    ] {
        let mut b = fixture(P::R8, true, false, 8, 8, 2);
        put(&mut b, offset, value);
        let check = |error| match (offset, value) {
            (132 | 140, 0) => assert!(matches!(error, Refused::InvalidShape)),
            _ => assert!(matches!(error, Refused::Invalid(_))),
        };
        check(cut(&b, 4).unwrap_err());
        #[cfg(feature = "append")]
        check(mipprs::append(&b, mipprs::Content::Linear).unwrap_err());
    }
    for (p, name) in [
        (P::Bc6hSf16, "signed BC6H"),
        (P::La8, "A8L8"),
        (P::Rgba32f, "RGBA32F"),
    ] {
        let b = fixture(p, p.dxgi() != 0, false, 8, 8, 1);
        assert!(
            matches!(mips_to_append(&read_dds(&b).unwrap()), Err(Refused::Unsupported(n)) if n == name)
        );
        #[cfg(feature = "append")]
        assert!(
            matches!(mipprs::append(&b, mipprs::Content::Linear), Err(Refused::Unsupported(n)) if n == name)
        );
    }
}

#[test]
fn rejects_truncated_and_random_input() {
    let mut random = 123u32;
    for dx in [false, true] {
        let b = fixture(P::Bc1 { srgb: false }, dx, true, 8, 8, 4);
        for n in 0..b.len() {
            assert!(matches!(cut(&b[..n], 4), Err(Refused::Invalid(_))));
            let noise: Vec<_> = (0..n)
                .map(|_| {
                    random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                    (random >> 24) as u8
                })
                .collect();
            assert!(matches!(cut(&noise, 4), Err(Refused::Invalid(_))));
            #[cfg(feature = "append")]
            for data in [&b[..n], &noise] {
                assert!(matches!(
                    mipprs::append(data, mipprs::Content::Linear),
                    Err(Refused::Invalid(_))
                ));
            }
        }
    }
}

#[cfg(feature = "append")]
mod appending {
    use super::*;
    use mipprs::{append, Alpha::*, Content::*};
    use texcore::decode::decode_level_rgba;

    #[test]
    fn fills_only_missing_levels_in_every_encodable_layout() {
        for (p, dx) in formats() {
            if matches!(p, P::Bc2 { .. } | P::Bc6hSf16 | P::La8 | P::Rgba32f) {
                continue;
            }
            for (w, h, n) in [(9, 7, 1), (22, 10, 2)] {
                let mut b = fixture(p, dx, false, w, h, n);
                let mut prefix = b.clone();
                let count = full_chain_len(w, h);
                put(&mut prefix, 8, read_dds(&b).unwrap().flags | 0x20000);
                put(&mut prefix, 28, count as u32);
                put(&mut prefix, 108, 0x401008);
                b.extend_from_slice(b"not pixels");
                let out = append(&b, Linear).unwrap();
                assert_eq!(&out[..prefix.len()], prefix);
                let f = read_dds(&out).unwrap();
                assert_eq!(f.format, p);
                assert_eq!(f.levels.len(), count);
                let (x, y, last) = f.levels.last().unwrap();
                assert_eq!((*x, *y, last.end), (1, 1, f.data.len()), "{p:?}");
                assert!(matches!(append(&out, Linear), Err(Refused::NothingToDo)));
            }
        }
    }

    #[test]
    fn checkerboard_respects_content_regardless_of_tag() {
        for srgb in [true, false] {
            let mut b = fixture(P::Rgba8 { srgb }, true, false, 2, 2, 1);
            for (px, v) in b[148..]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([0, 255, 255, 0])
            {
                px.copy_from_slice(&[v, v, v, 255]);
            }
            for (content, grey) in [(Colour(Opaque), 188), (Linear, 128)] {
                let out = append(&b, content).unwrap();
                assert_eq!(&out[164..], &[grey, grey, grey, 255]);
            }
        }
    }

    #[test]
    fn starts_at_smallest_and_keeps_channel_order() {
        for (p, last) in [
            (P::Rgba8 { srgb: false }, 41),
            (P::Bgra8 { srgb: false }, 41),
            (P::Bgrx8, 255),
        ] {
            let mut b = fixture(p, true, false, 2, 10, 2);
            b[148..228].fill(0);
            for px in b[228..].as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[17, 23, 95, 41]);
            }
            let out = append(&b, Linear).unwrap();
            assert_eq!(&out[b.len()..], [17, 23, 95, last].repeat(3));
        }
    }

    #[test]
    fn linear_half_floats_average_signed_values_and_keep_hdr_range() {
        let mut b = fixture(P::Rgba16f, true, false, 2, 1, 1);
        let halves = [
            0xc400u16, 0x4000, 0x4400, 0xc000, 0x4000, 0xc000, 0x4000, 0x3c00,
        ];
        for (dst, value) in b[148..].as_chunks_mut::<2>().0.iter_mut().zip(halves) {
            *dst = value.to_le_bytes();
        }
        let out = append(&b, Linear).unwrap();
        let px = decode_level_rgba(P::Rgba16f, 1, 1, &out[b.len()..]).unwrap();
        assert_eq!(px[0], [-1., 0., 3., -0.5]);
    }

    #[test]
    fn model_space_keeps_negative_z_and_two_channel_normals_rebuild_z() {
        let mut b = fixture(P::Rgba8 { srgb: false }, true, false, 2, 1, 1);
        b[148..].copy_from_slice(&[128, 128, 0, 17, 128, 128, 0, 17]);
        let out = append(&b, ModelSpaceNormal).unwrap();
        assert_eq!(&out[b.len()..], &[128, 128, 0, 17]);
        let mut b = fixture(P::Rg8, true, false, 2, 1, 1);
        b[148..].copy_from_slice(&[128, 128, 255, 128]);
        let out = append(&b, Normal).unwrap();
        assert!(out[b.len()].abs_diff(218) <= 1);
    }

    #[test]
    fn vectors_are_unit_length_and_keep_data_alpha() {
        for content in [Normal, ModelSpaceNormal] {
            let mut b = fixture(P::Rgba8 { srgb: false }, true, false, 4, 4, 1);
            for (i, px) in b[148..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px.copy_from_slice(if i % 2 == 0 {
                    &[255, 128, 128, 20]
                } else {
                    &[128, 255, 128, 80]
                });
            }
            let out = append(&b, content).unwrap();
            for px in decode_level_rgba(P::Rgba8 { srgb: false }, 5, 1, &out[b.len()..]).unwrap() {
                let len = px[..3]
                    .iter()
                    .map(|c| (c * 2. - 1.).powi(2))
                    .sum::<f32>()
                    .sqrt();
                assert!((len - 1.).abs() < 0.01);
                assert!((px[3] * 255. - 50.).abs() < 0.01);
            }
        }
    }

    #[test]
    fn hdr_colour_and_linear_keep_highlights() {
        let mut b = fixture(P::Rgba16f, true, false, 2, 1, 1);
        b[148..].copy_from_slice(&[0, 64, 0, 68, 0, 60, 0, 60].repeat(2));
        let out = append(&b, Colour(Opaque)).unwrap();
        assert_eq!(&out[b.len()..], &b[148..156]);
        let px = encoded_mip(P::Bc6hUf16, [0x4000, 0x4400, 0x3c00, 0x3c00], Linear);
        assert!(
            (px[0] - 2.).abs() < 0.1 && (px[1] - 4.).abs() < 0.1,
            "{px:?}"
        );
    }

    fn encoded_mip(p: P, pixel: [u16; 4], content: mipprs::Content) -> [f32; 4] {
        use engine::{
            config::{Subtype, Target},
            encode::{encode_level, EncodeCtx},
            presets::PresetRegistry,
            quantize::EncoderInput,
        };
        let mut profile = PresetRegistry::builtin()
            .unwrap()
            .base_profile(Target::Cs, Subtype::GenericData);
        profile.format = p.as_format().unwrap().0;
        let input = if profile.format.is_hdr() {
            EncoderInput::Hdr(vec![pixel; 16])
        } else {
            EncoderInput::Ldr(vec![pixel.map(|v| v as u8); 16])
        };
        let mut b = fixture(p, true, false, 4, 4, 1);
        b[148..]
            .copy_from_slice(&encode_level(&input, 4, 4, &profile, &EncodeCtx::default()).unwrap());
        let out = append(&b, content).unwrap();
        decode_level_rgba(p, 2, 2, &out[b.len()..]).unwrap()[0]
    }

    #[test]
    fn float_and_block_normals_renormalize_and_keep_alpha() {
        for content in [Normal, ModelSpaceNormal] {
            for p in [P::Rgba16f, P::Bc3 { srgb: false }, P::Bc7 { srgb: false }] {
                let src = if p == P::Rgba16f {
                    [0x3a00, 0x3800, 0x3800, 0x3400]
                } else {
                    [191, 128, 128, 64]
                };
                let px = encoded_mip(p, src, content);
                assert!(
                    (px[0] - 1.).abs() < 0.02 && (px[3] - 0.25).abs() < 0.01,
                    "{p:?} {content:?} {px:?}"
                );
            }
        }
    }

    #[test]
    fn block_cutout_clears_the_margin() {
        for p in [P::Bc3 { srgb: false }, P::Bc7 { srgb: false }] {
            for a in [127, 128] {
                let px = encoded_mip(p, [64, 64, 64, a], Colour(Cutout { threshold: 127 }));
                let code = texcore::image::code8(px[3]);
                assert!(
                    if a == 127 { code <= 125 } else { code >= 130 },
                    "{p:?} {a} -> {code}"
                );
            }
        }
    }

    #[test]
    fn cutout_ranks_positive_alpha_and_keeps_the_margin() {
        let mut b = fixture(P::Rgba8 { srgb: false }, true, false, 8, 8, 2);
        for (n, values, expected) in [
            (32, [0, 127, 100, 126], [0, 130, 100, 130]),
            (48, [0, 60, 0, 200], [0, 130, 0, 200]),
            (64, [0; 4], [0; 4]),
            (32, [20, 127, 128, 220], [20, 125, 130, 220]),
            (0, [20, 127, 128, 220], [20, 125, 130, 220]),
        ] {
            for (i, px) in b[148..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[3] = if i < 64 {
                    if i < n {
                        255
                    } else {
                        0
                    }
                } else {
                    values[(i - 64) / 8 * 2 + i % 4 / 2]
                };
            }
            let out = append(&b, Colour(Cutout { threshold: 127 })).unwrap();
            assert_eq!(
                out[b.len()..][..16]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[3])
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn cutout_leaves_half_floats_already_two_codes_clear() {
        let mut b = fixture(P::Rgba16f, true, false, 2, 1, 1);
        for a in [0x3812u16, 0x37db] {
            for pixel in b[148..].as_chunks_mut::<8>().0 {
                pixel[6..].copy_from_slice(&a.to_le_bytes());
            }
            let out = append(&b, Colour(Cutout { threshold: 127 })).unwrap();
            assert_eq!(&out[b.len() + 6..], &a.to_le_bytes());
        }
    }

    #[test]
    fn tiny_cutout_keeps_box_alpha_when_target_rounds_to_zero() {
        let mut b = fixture(P::Rgba8 { srgb: false }, true, false, 4, 4, 1);
        for (i, px) in b[148..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[3] = if i < 7 { 255 } else { 0 };
        }
        let out = append(&b, Colour(Cutout { threshold: 64 })).unwrap();
        assert_eq!(out.last(), Some(&112));
    }

    #[test]
    fn threshold_255_leaves_opaque_alpha_alone() {
        for p in [P::Rgba8 { srgb: false }, P::Bc1 { srgb: false }] {
            let mut b = fixture(p, true, false, 2, 2, 1);
            b[148..].fill(if matches!(p, P::Bc1 { .. }) { 0 } else { 255 });
            let out = append(&b, Colour(Cutout { threshold: 255 })).unwrap();
            assert_eq!(
                decode_level_rgba(p, 1, 1, &out[b.len()..]).unwrap()[0][3],
                1.
            );
        }
    }

    #[test]
    fn bc1_transparency_requires_both_content_and_top_alpha() {
        for transparent in [true, false] {
            let mut b = fixture(P::Bc1 { srgb: false }, false, false, 8, 8, 2);
            b[128..].fill(0);
            if transparent {
                b[132..136].fill(255);
            }
            // Only the upper left 2x2 has three transparent texels, below the blend cut.
            b[160..].copy_from_slice(&[0, 0, 255, 255, 0x3f, 0x57, 0xbb, 0xaa]);
            for content in [
                Linear,
                Normal,
                ModelSpaceNormal,
                Colour(Opaque),
                Colour(Blend),
                Colour(Cutout { threshold: 127 }),
            ] {
                let f = read_dds(&append(&b, content).unwrap()).unwrap();
                for (w, h, r) in &f.levels[2..] {
                    let block = &f.data[r.clone()];
                    let px = decode_level_rgba(f.format, *w, *h, block).unwrap();
                    let holes = if transparent && matches!(content, Colour(Blend | Cutout { .. })) {
                        px.len() / 4
                    } else {
                        0
                    };
                    assert_eq!(
                        px.iter().filter(|c| c[3] == 0.).count(),
                        holes,
                        "{content:?}"
                    );
                    if !transparent || !matches!(content, Colour(Blend | Cutout { .. })) {
                        assert!(
                            u16::from_le_bytes([block[0], block[1]])
                                > u16::from_le_bytes([block[2], block[3]])
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn signed_half_nonfinite_samples_are_sanitized_before_filtering() {
        let mut b = fixture(P::Rgba16f, true, false, 2, 1, 1);
        b[148..].copy_from_slice(&[0, 124, 0, 252, 0, 126, 0, 124, 0, 0, 0, 0, 0, 64, 0, 124]);
        let out = append(&b, Linear).unwrap();
        assert_eq!(
            decode_level_rgba(P::Rgba16f, 1, 1, &out[b.len()..]).unwrap()[0],
            [32752., -32752., 1., 65504.]
        );
    }

    #[test]
    fn bc2_converts_only_old_alpha_and_format_when_adding_mips() {
        for (fourcc, new_code, dxgi) in [
            (*b"DXT2", *b"DXT4", 0),
            (*b"DXT3", *b"DXT5", 0),
            (*b"DX10", *b"DX10", 74),
            (*b"DX10", *b"DX10", 75),
        ] {
            let p = P::Bc2 { srgb: dxgi == 75 };
            let mut b = fixture(p, dxgi != 0, false, 23, 11, 2);
            b[84..88].copy_from_slice(&fourcc);
            let old = read_dds(&b).unwrap();
            let off = old.payload_offset();
            assert_eq!(mips_to_append(&old).unwrap(), 3);
            b[off..off + 8].fill(0);
            b[off + 16..off + 24].fill(255);
            let mut expected = b[..off].to_vec();
            put(&mut expected, 28, 5);
            expected[84..88].copy_from_slice(&new_code);
            if dxgi != 0 {
                put(&mut expected, 128, dxgi + 3);
            }
            let out = append(&b, Linear).unwrap();
            assert_eq!(&out[..off], expected);
            let new = read_dds(&out).unwrap();
            assert_eq!(new.format, P::Bc3 { srgb: dxgi == 75 });
            assert_eq!(new.levels[..2], old.levels);
            assert_eq!(new.levels.len(), 5);
            for (i, (a, c)) in b[off..]
                .as_chunks::<16>()
                .0
                .iter()
                .zip(new.data.as_chunks::<16>().0.iter())
                .enumerate()
            {
                assert_eq!(&a[8..], &c[8..]);
                let px = decode_level_rgba(new.format, 4, 4, c).unwrap();
                if i < 2 {
                    assert!(px.iter().all(|v| v[3] == i as f32));
                }
            }
            let mut full = fixture(p, dxgi != 0, false, 23, 11, 5);
            full[84..88].copy_from_slice(&fourcc);
            assert!(matches!(append(&full, Linear), Err(Refused::NothingToDo)));
        }
    }

    #[test]
    fn bc2_filters_original_alpha_and_fits_to_the_top() {
        let p = P::Bc2 { srgb: false };
        let mut b = fixture(p, false, false, 2, 1, 1);
        b[128..136].copy_from_slice(&[0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe]);
        let bc3 = P::Bc3 { srgb: false };
        for content in [Linear, Colour(Cutout { threshold: 255 })] {
            let out = append(&b, content).unwrap();
            let last = decode_level_rgba(bc3, 1, 1, &out[b.len()..]).unwrap();
            assert_eq!(texcore::image::code8(last[0][3]), 9);
        }
        let mut b = fixture(p, false, false, 8, 8, 2);
        b[128..176].fill(255);
        b[176..192].fill(0);
        b[192..].fill(0x44);
        let out = append(&b, Colour(Cutout { threshold: 100 })).unwrap();
        let px = decode_level_rgba(bc3, 2, 2, &out[b.len()..]).unwrap();
        assert_eq!(
            px.iter()
                .filter(|v| texcore::image::code8(v[3]) > 100)
                .count(),
            3
        );
    }

    #[test]
    fn bc2_default_cut_and_disabled_cut() {
        let mut b = fixture(P::Bc2 { srgb: false }, false, false, 4, 4, 1);
        let unpack =
            |a: &[u8]| std::array::from_fn::<_, 16, _>(|i| ((a[i / 2] >> (4 * (i % 2))) & 15) * 17);
        // Raw encoding crosses 128 on this block.
        b[128..136].copy_from_slice(&[119, 109, 216, 148, 130, 115, 244, 198]);
        for content in [Colour(Blend), Linear] {
            let out = append(&b, content).unwrap();
            let px = decode_level_rgba(P::Bc3 { srgb: false }, 4, 4, &out[128..144]).unwrap();
            for (before, p) in unpack(&b[128..]).into_iter().zip(px) {
                let after = texcore::image::code8(p[3]);
                assert_eq!(before < 128, after < 128, "{content:?} {before} -> {after}");
                assert!(before.abs_diff(after) <= 17);
            }
        }
        // A cut at 255 would trigger fallback, but threshold 255 disables the guard.
        b[128..136].copy_from_slice(&[240, 254, 240, 254, 160, 45, 217, 8]);
        let out = append(&b, Colour(Cutout { threshold: 255 })).unwrap();
        assert_eq!(
            &out[128..136],
            bcenc::bc4_encode_alpha_max(&unpack(&b[128..]), 128)
        );
    }

    #[test]
    fn bc2_old_alpha_stays_on_its_side_of_every_cut() {
        let mut seed = 42u32;
        let mut rand = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 28) as u8
        };
        for hard in [false, true] {
            let (mut bad_blocks, mut flips, mut peak) = (0, 0, 0);
            for cut in 1..=255u8 {
                let mut b = fixture(P::Bc2 { srgb: false }, false, false, 32, 32, 4);
                b[128..].fill(0);
                for block in b[128..].as_chunks_mut::<16>().0.iter_mut().take(64) {
                    for byte in &mut block[..8] {
                        *byte = rand() | rand() << 4;
                    }
                    if hard {
                        let lo = (cut - 1) / 17;
                        block[..4].copy_from_slice(&[
                            240,
                            lo | ((lo + 1) << 4),
                            240,
                            lo | ((lo + 1) << 4),
                        ]);
                    }
                }
                let out = append(&b, Colour(Cutout { threshold: cut - 1 })).unwrap();
                for (a, c) in b[128..]
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .zip(out[128..].as_chunks::<16>().0.iter())
                    .take(64)
                {
                    let alpha = std::array::from_fn(|i| ((a[i / 2] >> (4 * (i % 2))) & 15) * 17);
                    let mut raw = *a;
                    raw[..8].copy_from_slice(&bcenc::bc4_encode_alpha_max(&alpha, cut));
                    let decode = |block: &[u8]| {
                        decode_level_rgba(P::Bc3 { srgb: false }, 4, 4, block).unwrap()
                    };
                    let count = alpha
                        .iter()
                        .zip(decode(&raw))
                        .filter(|(x, p)| (**x < cut) != (texcore::image::code8(p[3]) < cut))
                        .count();
                    if count == 0 {
                        assert_eq!(c, &raw);
                    } else {
                        bad_blocks += 1;
                        flips += count;
                    }
                    for (before, p) in alpha.into_iter().zip(decode(c)) {
                        let after = texcore::image::code8(p[3]);
                        assert_eq!(before < cut, after < cut, "{cut} {before} -> {after}");
                        let error = before.abs_diff(after);
                        assert!(error <= if count == 0 { 26 } else { 17 });
                        peak = peak.max(error);
                    }
                }
            }
            println!(
                "hard={hard} raw bad blocks={bad_blocks}/16320 raw flips={flips} final peak={peak}"
            );
        }
    }

    #[test]
    fn cut_and_append_commute_on_shared_mips() {
        for p in [P::Bc3 { srgb: false }, P::R8] {
            let b = fixture(p, true, false, 32, 16, 3);
            let a = cut(&append(&b, Linear).unwrap(), 16).unwrap();
            let c = cut(&b, 16).unwrap();
            let d = append(&c, Linear).unwrap();
            assert_eq!(a, d);
            assert_eq!(&a[148..c.len()], &c[148..]);
        }
    }
}
