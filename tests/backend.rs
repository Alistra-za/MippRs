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
        assert!(cut(&fixture(bc, true, false, w, h, 3), w / 2).is_err());
    }
}

#[test]
fn preview_and_no_op() {
    let b = fixture(P::R8, true, false, 9, 4, 1);
    let f = read_dds_header(&b[..148], b.len() as u64).unwrap();
    assert_eq!(mips_to_cut(&f, 9).unwrap(), 0);
    assert!(matches!(cut(&b, 9), Err(Refused::NothingToDo)));
    assert!(mips_to_cut(&f, 8).is_err());
    assert!(cut(&b, 8).is_err());
    assert!(cut(&b, 0).is_err());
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
    assert!(mips_to_cut(&f, 4).is_err());
    assert!(mips_to_append(&f).is_err());
    assert!(cut(&array, 4).is_err());
    let cube = fixture(P::R8, true, true, 8, 8, 2);
    assert!(mips_to_append(&read_dds(&cube).unwrap()).is_err());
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
        assert!(cut(&b, 4).is_err());
        #[cfg(feature = "append")]
        assert!(mipprs::append(&b, mipprs::Content::Linear).is_err());
    }
    for (p, name) in [
        (P::Bc2 { srgb: false }, "BC2"),
        (P::Bc6hSf16, "signed BC6H"),
        (P::La8, "A8L8"),
        (P::Rgba32f, "RGBA32F"),
    ] {
        let b = fixture(p, p.dxgi() != 0, false, 8, 8, 1);
        assert!(mips_to_append(&read_dds(&b).unwrap())
            .unwrap_err()
            .to_string()
            .contains(name));
        #[cfg(feature = "append")]
        assert!(mipprs::append(&b, mipprs::Content::Linear)
            .unwrap_err()
            .to_string()
            .contains(name));
    }
}

#[test]
fn rejects_truncated_and_random_input() {
    let mut random = 123u32;
    for dx in [false, true] {
        let b = fixture(P::Bc1 { srgb: false }, dx, true, 8, 8, 4);
        for n in 0..b.len() {
            assert!(cut(&b[..n], 4).is_err());
            let noise: Vec<_> = (0..n)
                .map(|_| {
                    random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                    (random >> 24) as u8
                })
                .collect();
            assert!(cut(&noise, 4).is_err());
            #[cfg(feature = "append")]
            for data in [&b[..n], &noise] {
                assert!(mipprs::append(data, mipprs::Content::Linear).is_err());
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
    fn cutout_uses_top_coverage_even_when_smallest_is_below_threshold() {
        let mut b = fixture(P::Rgba8 { srgb: false }, true, false, 16, 16, 2);
        for (i, px) in b[148..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[3] = if i >= 256 {
                150
            } else if i % 4 == 0 {
                0
            } else {
                255
            };
        }
        let f = read_dds(&append(&b, Colour(Cutout { threshold: 170 })).unwrap()).unwrap();
        for (_, _, range) in &f.levels[2..] {
            let pass = f.data[range.clone()]
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] > 170)
                .count();
            assert_eq!(pass, (range.len() * 3 + 8) / 16);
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
            b[164..168].fill(255);
            for content in [
                Linear,
                Normal,
                ModelSpaceNormal,
                Colour(Opaque),
                Colour(Blend),
                Colour(Cutout { threshold: 127 }),
            ] {
                let f = read_dds(&append(&b, content).unwrap()).unwrap();
                let allow = transparent && matches!(content, Colour(Blend | Cutout { .. }));
                for (w, h, r) in &f.levels[2..] {
                    let px = decode_level_rgba(f.format, *w, *h, &f.data[r.clone()]).unwrap();
                    let expected = if allow { px.len() / 4 } else { 0 };
                    assert_eq!(
                        px.iter().filter(|c| c[3] == 0.).count(),
                        expected,
                        "{content:?}"
                    );
                }
            }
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
