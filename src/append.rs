use std::sync::LazyLock;

use engine::{
    config::{
        stores_two_channels, AlphaCompare, AlphaPolicy, Bc1Search, ColorContent, Effort, MipFilter,
        MipKeyword, MipLevels, NormalBase, Profile, SearchRadius, Subtype, Target,
    },
    encode::{encode_level, EncodeCtx},
    mips,
    ops::{preprocess, Domain},
    presets::PresetRegistry,
    quantize::to_encoder_input,
};
use texcore::{
    dds::{DdsPixelFormat, Format, DDSCAPS_COMPLEX, DDSCAPS_MIPMAP, DDSD_MIPMAPCOUNT},
    decode::decode_input_level_rgba,
    image::{code8, Rgba32F},
};

use crate::{encoder, mips_to_append, patch, read_dds_header, Alpha, Content, Refused};

fn profile(content: Content, format: Format) -> Profile {
    static PRESETS: LazyLock<PresetRegistry> =
        LazyLock::new(|| PresetRegistry::builtin().expect("valid built-in presets"));
    let subtype = match content {
        Content::Colour(_) => Subtype::Diffuse,
        Content::Normal => Subtype::Normal,
        Content::ModelSpaceNormal => Subtype::Msn,
        Content::Linear => Subtype::GenericData,
    };
    let mut p = PRESETS.base_profile(Target::Cs, subtype);
    p.color.content = if matches!(content, Content::Colour(_)) {
        ColorContent::Srgb
    } else {
        ColorContent::Linear
    };
    p.channels.reconstruct_z = stores_two_channels(format);
    p.mips.normal_base = NormalBase::Renormalize;
    p.mips.filter = MipFilter::Box;
    p.alpha.compare = AlphaCompare::Gt;
    p.alpha.policy = match content {
        Content::Colour(Alpha::Opaque) => AlphaPolicy::Remove,
        Content::Colour(Alpha::Blend) => AlphaPolicy::Blend,
        Content::Colour(Alpha::Cutout { threshold }) => {
            p.alpha.threshold = threshold;
            AlphaPolicy::Cutout
        }
        _ => AlphaPolicy::Data,
    };
    p.encoder.effort = Effort::Max;
    p.encoder.bc45_search_radius = SearchRadius::Max;
    p.encoder.bc1_search = Bc1Search::Default;
    p
}

// The engine applies coverage in its private pipeline, after build_chain.
fn preserve_coverage(level: &mut Rgba32F, target: f64, threshold: u8) {
    let count = (level.px.len() as f64 * target).round() as usize;
    let mut indices: Vec<_> = (0..level.px.len()).collect();
    if count > 0 && count < indices.len() {
        // Scatter ties across flat areas instead of filling from the top left.
        let scatter = |i: usize| (i as u32).wrapping_mul(0x9e37_79b9);
        indices.select_nth_unstable_by(count, |&a, &b| {
            level.px[b][3]
                .total_cmp(&level.px[a][3])
                .then_with(|| scatter(a).cmp(&scatter(b)))
        });
    }
    // Leave two codes of room for block compression error.
    let pass = f32::from(threshold.saturating_add(3)) / 255.;
    let fail = f32::from(threshold.saturating_sub(2)) / 255.;
    for (rank, i) in indices.into_iter().enumerate() {
        let alpha = &mut level.px[i][3];
        *alpha = if rank < count {
            alpha.max(pass)
        } else {
            alpha.min(fail)
        };
    }
}

/// Add mips down to 1x1, returning [`Refused::NothingToDo`] for a full chain.
pub fn append(bytes: &[u8], content: Content) -> Result<Vec<u8>, Refused> {
    let dds = read_dds_header(bytes, bytes.len() as u64)?;
    let missing = mips_to_append(&dds)?;
    if missing == 0 {
        return Err(Refused::NothingToDo);
    }
    let format = encoder(dds.format)?;
    let mut p = profile(content, format);
    let offset = dds.payload_offset();
    let decode = |i: usize| {
        let (width, height, ref range) = dds.levels[i];
        let px =
            decode_input_level_rgba(dds.format, width, height, &bytes[offset..][range.clone()])?;
        Ok::<_, Refused>(Rgba32F { width, height, px })
    };
    let last = dds.levels.len() - 1;
    let base = decode(last)?;
    let mut coverage = None;
    if p.alpha.policy == AlphaPolicy::Cutout
        || (format == Format::Bc1 && p.alpha.policy == AlphaPolicy::Blend)
    {
        let top = if last == 0 { &base } else { &decode(0)? };
        let passing = top
            .px
            .iter()
            .filter(|px| code8(px[3]) > p.alpha.threshold)
            .count();
        coverage = Some(passing as f64 / top.px.len() as f64);
        p.encoder.bc1_alpha = format == Format::Bc1 && top.px.iter().any(|px| px[3] == 0.);
    }
    if format == Format::Bc1 && !p.encoder.bc1_alpha {
        // The engine's BC3 colour-only route guarantees four-colour BC1 blocks.
        p.format_requested = Some(Format::Bc3);
        p.alpha.policy = AlphaPolicy::Remove;
        coverage = None;
    }

    // Preprocess otherwise rounds the base to powers of two or whole blocks.
    // Float output formats also override the vector domain for normals.
    p.mips.levels = MipLevels::Keyword(MipKeyword::None);
    let signed = format == Format::Rgba16f && matches!(content, Content::Linear);
    p.format = if format.is_hdr()
        && !signed
        && !matches!(content, Content::Normal | Content::ModelSpaceNormal)
    {
        Format::Rgba16f
    } else {
        Format::Rgba8
    };
    let mut work = preprocess(base, &p);
    p.format = format;
    p.mips.levels = MipLevels::Keyword(MipKeyword::Full);
    // SignedRg is the engine's unclamped box average. Its quantizer would drop B.
    if signed {
        work.domain = Domain::SignedRg;
    }
    let chain = mips::build_chain(&work, &p);
    if signed {
        work.domain = Domain::Stored;
    }
    let end = offset + dds.levels[last].2.end;
    let added: usize = chain[1..]
        .iter()
        .map(|m| dds.format.level_size(m.width, m.height))
        .sum();
    let mut out = Vec::with_capacity(end + added);
    out.extend_from_slice(&bytes[..end]);
    patch(&mut out, 8, dds.flags | DDSD_MIPMAPCOUNT);
    patch(&mut out, 28, (dds.levels.len() + missing) as u32);
    patch(&mut out, 108, dds.caps | DDSCAPS_COMPLEX | DDSCAPS_MIPMAP);
    for mut level in chain.into_iter().skip(1) {
        if let Some(target) = coverage {
            preserve_coverage(&mut level, target, p.alpha.threshold);
        }
        // The engine quantizes half-float magnitudes but clamps negatives to zero.
        let mut negative = Vec::new();
        if signed {
            for (i, v) in level.px.as_flattened_mut().iter_mut().enumerate() {
                if *v < 0.0 {
                    negative.push(i);
                    *v = -*v;
                }
            }
        }
        let input = to_encoder_input(&level, &work, &p);
        let mut data = encode_level(&input, level.width, level.height, &p, &EncodeCtx::default())
            .expect("no cancellation token");
        for i in negative {
            data[2 * i + 1] |= 0x80;
        }
        if matches!(dds.format, DdsPixelFormat::Rgba8 { .. }) {
            for px in data.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        out.extend_from_slice(&data);
    }
    Ok(out)
}
