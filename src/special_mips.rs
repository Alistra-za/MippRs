use engine::config::{
    AlphaCompare, AlphaPolicy, Bc1Search, Effort, Profile, SearchRadius, Subtype, Target,
};
use engine::encode::{encode_level, EncodeCtx};
use engine::mip_edit::{self, Alpha, Content, Options, Refused};
use engine::ops::{Domain, Work};
use engine::presets::PresetRegistry;
use engine::quantize::to_encoder_input;
use std::sync::LazyLock;
use texcore::cube::{sample, Cube};
use texcore::dds::{
    full_chain_len, header_bytes, read_dds_header, DdsDesc, DdsFile, DdsPixelFormat, Format,
    ResolvedHeader, DDSCAPS_COMPLEX, DDSCAPS_MIPMAP, DDSD_MIPMAPCOUNT,
};
use texcore::decode::decode_input_level_rgba;
use texcore::image::Rgba32F;
use texcore::mip_edit::patch;
use texcore::transfer::{game_gamma_to_linear, linear_to_game_gamma};

pub fn format(dds: &DdsFile) -> Result<Format, Refused> {
    // Shape was checked on the whole file. Ask mip_edit about a single face.
    let mut face = dds.clone();
    face.is_cubemap = false;
    mip_edit::levels_to_add(&face)?;
    match dds.format {
        DdsPixelFormat::Rgba8 { .. } | DdsPixelFormat::Bgrx8 => Ok(Format::Rgba8),
        DdsPixelFormat::Bc2 { .. } => Err(Refused::Unsupported("BC2")),
        f => Ok(f.as_format().unwrap().0),
    }
}

// mip_edit's profile is private. Use its preset and search settings for stored values.
fn profile(format: Format, effort: Effort) -> Profile {
    static PRESETS: LazyLock<PresetRegistry> =
        LazyLock::new(|| PresetRegistry::builtin().expect("valid built-in presets"));
    let mut p = PRESETS.base_profile(Target::Cs, Subtype::GenericData);
    p.format = format;
    p.alpha.policy = AlphaPolicy::Data;
    p.alpha.compare = AlphaCompare::Gt;
    p.alpha.threshold = 127;
    p.encoder.effort = effort;
    (p.encoder.bc1_search, p.encoder.bc45_search_radius) = match effort {
        Effort::Fast | Effort::Ultrafast => (Bc1Search::Fast, SearchRadius::Fast),
        Effort::Default => (Bc1Search::Default, SearchRadius::Default),
        Effort::Max => (Bc1Search::Default, SearchRadius::Max),
    };
    p
}

fn bc1_mode(p: &mut Profile, transparent: bool) {
    p.encoder.bc1_alpha = transparent;
    if !transparent {
        // Tessalith uses BC3's colour block for four-colour BC1.
        p.format_requested = Some(Format::Bc3);
        p.alpha.policy = AlphaPolicy::Remove;
    }
}

fn encode(img: &mut Rgba32F, p: &Profile) -> Vec<u8> {
    let work = Work {
        img: Rgba32F::new(0, 0, [0.; 4]),
        alpha_present: true,
        domain: Domain::Stored,
        squared_roughness: None,
        nonfinite_samples: 0,
        source_coverage: None,
    };
    // The quantizer clamps negative halves. Restore their signs as mip_edit does.
    let mut negative = Vec::new();
    if p.format == Format::Rgba16f {
        for (i, v) in img.px.as_flattened_mut().iter_mut().enumerate() {
            if *v < 0. {
                negative.push(i);
                *v = -*v;
            }
        }
    }
    let input = to_encoder_input(img, &work, p);
    let mut data = encode_level(&input, img.width, img.height, p, &EncodeCtx::default())
        .expect("no cancellation token");
    for i in negative {
        data[i * 2 + 1] |= 0x80;
    }
    data
}

fn output(bytes: &[u8], dds: &DdsFile, kept: usize) -> Result<Vec<u8>, Refused> {
    let count = full_chain_len(dds.width, dds.width);
    if kept >= count {
        return Err(Refused::NothingToDo);
    }
    let mut out = bytes[..dds.payload_offset()].to_vec();
    patch(&mut out, 8, dds.flags | DDSD_MIPMAPCOUNT);
    patch(&mut out, 28, count as u32);
    patch(&mut out, 108, dds.caps | DDSCAPS_COMPLEX | DDSCAPS_MIPMAP);
    Ok(out)
}

pub fn cube(
    bytes: &[u8],
    dds: &DdsFile,
    rebuild: bool,
    options: Options<'_>,
) -> Result<Vec<u8>, Refused> {
    if !dds.is_cubemap {
        return Err(Refused::InvalidShape);
    }
    let mut p = profile(format(dds)?, options.effort);
    let kept = if rebuild { 1 } else { dds.levels.len() };
    let mut out = output(bytes, dds, kept)?;
    let (size, _, ref base) = dds.levels[kept - 1];
    let stride = dds.levels.last().unwrap().2.end;
    let faces = bytes[dds.payload_offset()..].chunks_exact(stride).take(6);
    let mut cube = Cube {
        size,
        faces: std::array::from_fn(|_| Rgba32F::new(0, 0, [0.; 4])),
    };
    for (img, face) in cube.faces.iter_mut().zip(faces.clone()) {
        let mut px = decode_input_level_rgba(dds.format, size, size, &face[base.clone()])?;
        if p.format.is_hdr() {
            for v in px.as_flattened_mut() {
                *v = if v.is_nan() {
                    0.
                } else {
                    v.clamp(-65504., 65504.)
                };
            }
        } else {
            for q in &mut px {
                for v in &mut q[..3] {
                    *v = game_gamma_to_linear(*v);
                }
            }
        }
        *img = Rgba32F {
            width: size,
            height: size,
            px,
        };
    }
    if p.format == Format::Bc1 {
        let transparent = cube
            .faces
            .iter()
            .any(|img| img.px.iter().any(|q| q[3] == 0.));
        bc1_mode(&mut p, transparent);
    }
    let mut chain = sample::mip_chain(cube, full_chain_len(size, size));
    for (i, face) in faces.enumerate() {
        out.extend_from_slice(&face[..base.end]);
        for level in &mut chain[1..] {
            let img = &mut level.faces[i];
            if !p.format.is_hdr() {
                for q in &mut img.px {
                    for v in &mut q[..3] {
                        *v = linear_to_game_gamma(*v);
                    }
                }
            }
            let mut data = encode(img, &p);
            if matches!(dds.format, DdsPixelFormat::Rgba8 { .. }) {
                for q in data.as_chunks_mut::<4>().0 {
                    q.swap(0, 2);
                }
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

pub fn grass(
    bytes: &[u8],
    dds: &DdsFile,
    rebuild: bool,
    content: Content,
    options: Options<'_>,
) -> Result<Vec<u8>, Refused> {
    let w = dds.width;
    if !w.is_power_of_two() || w.checked_mul(2) != Some(dds.height) {
        return Err(Refused::InvalidShape);
    }
    let kept = if rebuild { 1 } else { dds.levels.len() };
    let mut out = output(bytes, dds, kept)?;
    let data = &bytes[dds.payload_offset()..];
    out.extend_from_slice(&data[..dds.levels[kept - 1].2.end]);
    let mut p = profile(format(dds)?, options.effort);
    if let Content::Colour(Alpha::Cutout { threshold }) = content {
        p.alpha.threshold = threshold;
    }
    let block = p.format.is_block();
    // In the last two levels a block spans both halves. Keep codes uncompressed
    // until the rows are stacked, so each new block is encoded just once.
    let mut raw = p.clone();
    let mut top = if block {
        raw.format = if p.format.is_hdr() {
            Format::Rgba16f
        } else {
            Format::Rgba8
        };
        header_bytes(
            &DdsDesc {
                width: w,
                height: w,
                format: raw.format,
                srgb: false,
                header: ResolvedHeader::Dx10,
            },
            kept as u32,
        )?
    } else {
        let mut header = bytes[..dds.payload_offset()].to_vec();
        patch(&mut header, 12, w);
        patch(&mut header, 28, kept as u32);
        header
    };
    let mut bottom = top.clone();
    let mut transparent = false;
    for &(width, height, ref range) in &dds.levels[..kept] {
        let stored = &data[range.clone()];
        let decoded;
        let rows = if block {
            let px = decode_input_level_rgba(dds.format, width, height, stored)?;
            if p.format == Format::Bc1 && !transparent {
                transparent = px.iter().any(|q| q[3] == 0.);
            }
            decoded = encode(&mut Rgba32F { width, height, px }, &raw);
            &decoded[..]
        } else {
            stored
        };
        let (a, b) = rows.split_at(rows.len() / 2);
        top.extend_from_slice(a);
        bottom.extend_from_slice(b);
    }
    if p.format == Format::Bc1 {
        bc1_mode(&mut p, transparent);
    }
    let make = if rebuild {
        mip_edit::replace
    } else {
        mip_edit::add
    };
    let top = make(&top, content, options)?;
    let bottom = make(&bottom, Content::Normal, options)?;
    let half = read_dds_header(&top, top.len() as u64)?;
    let top = &top[half.payload_offset()..];
    let bottom = &bottom[half.payload_offset()..];
    for &(width, _, ref r) in &half.levels[kept..] {
        let a = &top[r.clone()];
        let b = &bottom[r.clone()];
        if block {
            let height = 2 * width;
            let px = decode_input_level_rgba(half.format, width, height, &[a, b].concat())?;
            out.extend(encode(&mut Rgba32F { width, height, px }, &p));
        } else {
            out.extend_from_slice(a);
            out.extend_from_slice(b);
        }
    }
    Ok(out)
}
