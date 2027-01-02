use crate::facts::{Make, Place};
use crate::files::{strips, Head, Stamp};
use crate::rules::{AlphaUse, Edit, Layout, Mips};
use crate::settings::{Quality, Type};
use crate::special_mips;
use engine::config::Effort;
use engine::mip_edit::{self, Alpha, Bake, Content, Options, Refused};
use std::borrow::Cow;
use texcore::dds::{
    full_chain_len, header_bytes, read_dds_header, resolve_header, DdsDesc, DdsFile,
    DdsPixelFormat, Format, HeaderForm, DDPF_FOURCC, DDS_HEADER_MAX,
};
use texcore::mip_edit::check_shape;

#[derive(Clone, Copy, Debug)]
pub struct Job {
    pub layout: Layout,
    pub mips: Option<Mips>,
    pub content: Option<Content>,
    pub to: Option<(u32, u32)>,
    pub compress: bool,
    pub optimise: bool,
    pub effort: Effort,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct NormalId {
    pub path: String,
    pub place: Place,
    pub stamp: Stamp,
}

const TESSALITH: &str = "fdecb5a11ae95d828b3cf9e5f9802c1e77abbd08";

impl Job {
    pub fn new(
        edit: &Edit,
        ty: Type,
        make: Option<Make>,
        alpha: AlphaUse,
        quality: Quality,
    ) -> Result<Job, String> {
        let make = match edit.layout {
            Layout::Cube => Some(Make::Stored),
            Layout::Grass => Some(Make::Colour),
            Layout::Flat => make,
        };
        let content = make.map(|make| match make {
            Make::Colour => Content::Colour(match alpha {
                AlphaUse::Data => Alpha::Data,
                AlphaUse::Blend => Alpha::Blend,
                AlphaUse::Cutout(threshold) => Alpha::Cutout { threshold },
            }),
            Make::ColourData => Content::Colour(Alpha::Data),
            Make::Normal => Content::Normal,
            Make::ModelSpace => Content::ModelSpaceNormal,
            Make::Stored => Content::Linear,
        });
        if edit.mips.is_some() && content.is_none() {
            return Err("Cannot tell how to make mipmaps for this texture.".into());
        }
        Ok(Job {
            layout: edit.layout,
            mips: edit.mips,
            content,
            to: edit.to,
            compress: edit.compress,
            optimise: edit.optimise,
            effort: quality.effort(),
            ty,
        })
    }

    pub fn key(&self, normal: Option<&NormalId>) -> String {
        let layout = match self.layout {
            Layout::Flat => "",
            Layout::Cube => " cube",
            Layout::Grass => " grass",
        };
        if self.mips.is_none() && !self.compress && !self.optimise {
            return format!("{TESSALITH}{layout} resize {:?}", self.to);
        }
        let target = if self.optimise { " BC4" } else { "" };
        let bake = self.mips.filter(|m| m.bake).map(|_| (self.ty, normal));
        format!(
            "{TESSALITH}{layout} {:?} {:?} {:?} {:?} {} {bake:?}{target}",
            self.mips, self.content, self.effort, self.to, self.compress
        )
    }

    fn levels_before_resize(&self, full: usize, stored: usize) -> usize {
        match self.mips {
            None => stored,
            Some(m) if self.layout == Layout::Grass && (m.rebuild || stored < full) => full - 1,
            Some(_) => full,
        }
    }
}

pub fn edit(bytes: &[u8], normal: Option<&[u8]>, job: &Job) -> Result<Vec<u8>, String> {
    edit_with_report(bytes, normal, job).map(|(out, _)| out)
}

/// The report needs to know when a normal was read but could not be used.
pub fn edit_with_report(
    bytes: &[u8],
    normal: Option<&[u8]>,
    job: &Job,
) -> Result<(Vec<u8>, Option<String>), String> {
    let (source, warning) = prepare(bytes, normal, job)?;
    let out = if job.compress || job.optimise {
        let content = job.content.unwrap_or(Content::Linear);
        let encoded =
            mip_edit::compress(&source, content, job.effort).map_err(|e| e.to_string())?;
        if job.optimise {
            check_red(&source, &encoded)?;
        }
        encoded
    } else {
        source.into_owned()
    };
    check_layout(bytes, &out, job)?;
    Ok((out, warning))
}

fn red_levels(bytes: &[u8], job: &Job) -> Result<Vec<u8>, String> {
    let dds = header(bytes)?;
    let desc = DdsDesc {
        format: Format::R8,
        width: dds.width,
        height: dds.height,
        srgb: false,
        header: resolve_header(Format::R8, false, HeaderForm::Auto),
    };
    let count = if job.mips.is_some_and(|m| m.rebuild) {
        1
    } else {
        dds.levels.len()
    };
    let mut red = header_bytes(&desc, count as u32).map_err(|e| e.to_string())?;
    red.reserve(
        dds.levels[..count]
            .iter()
            .map(|(w, h, _)| *w as usize * *h as usize)
            .sum(),
    );
    for (i, &(w, h, _)) in dds.levels[..count].iter().enumerate() {
        // Add needs only the last stored level. Leave space for levels Resize will drop.
        if i + 1 < count && job.to.is_some_and(|(x, y)| w > x || h > y) {
            red.resize(red.len() + w as usize * h as usize, 0);
        } else {
            for strip in strips(bytes, &dds, i) {
                red.extend(strip?.into_iter().map(|p| p[0]));
            }
        }
    }
    Ok(red)
}

fn prepare<'a>(
    bytes: &'a [u8],
    normal: Option<&[u8]>,
    job: &Job,
) -> Result<(Cow<'a, [u8]>, Option<String>), String> {
    let mut out = if job.optimise {
        Cow::Owned(red_levels(bytes, job)?)
    } else {
        Cow::Borrowed(bytes)
    };
    let bytes = &out;
    let mut warning = None;
    if let Some(mips) = job.mips {
        let content = job
            .content
            .ok_or("Cannot tell how to make mipmaps for this texture.")?;
        let mut options = Options::new(job.effort);
        options.keep_hidden_colour = !mips.fill;
        if mips.bake {
            let normal = normal.ok_or("Could not read the normal map.")?;
            options.bake = Some(match job.ty {
                Type::Rmaos => Bake::Roughness(normal),
                Type::Complex => Bake::Gloss(normal),
                _ => return Err("This texture cannot use a normal map.".into()),
            });
        }
        let make = if mips.rebuild {
            mip_edit::replace
        } else {
            mip_edit::add
        };
        let mut result = match job.layout {
            Layout::Flat => make(bytes, content, options),
            Layout::Cube => special_mips::cube(bytes, &header(bytes)?, mips.rebuild, options),
            Layout::Grass => {
                special_mips::grass(bytes, &header(bytes)?, mips.rebuild, content, options)
            }
        };
        if let Err(Refused::Normal(reason)) = result {
            warning = Some(format!("Made mipmaps without the normal map. {reason}"));
            options.bake = None;
            result = make(bytes, content, options);
        }
        match result {
            Ok(data) => out = Cow::Owned(data),
            Err(Refused::NothingToDo) if !mips.rebuild && job.to.is_some() => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if let Some((w, h)) = job.to {
        out = Cow::Owned(mip_edit::resize(&out, w.max(h)).map_err(|e| e.to_string())?);
    }
    Ok((out, warning))
}

fn header(bytes: &[u8]) -> Result<DdsFile, String> {
    let dds = read_dds_header(bytes, bytes.len() as u64).map_err(|e| e.to_string())?;
    check_shape(&dds).map_err(|e| e.to_string())?;
    if dds.mip_count as usize != dds.levels.len() {
        return Err("Too many mip levels.".into());
    }
    Ok(dds)
}

fn alpha_mode(dds: &DdsFile) -> u32 {
    if let Some(dx) = dds.dx10 {
        dx.misc2 & 7
    } else if dds.pf_flags & DDPF_FOURCC != 0 && matches!(&dds.fourcc, b"DXT2" | b"DXT4") {
        2
    } else {
        0
    }
}

pub fn check(bytes: &[u8], result: &[u8], job: &Job) -> Result<(), String> {
    check_layout(bytes, result, job)?;
    if job.optimise {
        check_red(&prepare(bytes, None, job)?.0, result)?;
    }
    Ok(())
}

fn check_red(source: &[u8], result: &[u8]) -> Result<(), String> {
    let src = header(source)?;
    let red = &source[src.payload_offset()..][src.levels[0].2.clone()];
    let mut reference = red.iter();
    let mut error = 0u64;
    for strip in strips(result, &header(result)?, 0) {
        for (p, &r) in strip?.into_iter().zip(&mut reference) {
            error += u64::from(p[0].abs_diff(r)).pow(2);
        }
    }
    // At 30 dB the mean squared error is 255 squared divided by 1000.
    if reference.next().is_some() || error * 1000 > 255 * 255 * red.len() as u64 {
        return Err("BC4 changed the red channel too much (below 30 dB).".into());
    }
    Ok(())
}

fn check_layout(bytes: &[u8], result: &[u8], job: &Job) -> Result<(), String> {
    use DdsPixelFormat::*;
    let src = header(bytes)?;
    let dst = header(result)?;
    let expected = if job.optimise {
        Bc4
    } else if job.compress {
        match src.format {
            Rgba8 { srgb } | Bgra8 { srgb } => Bc7 { srgb },
            Bgrx8 | Rgb8 => Bc7 { srgb: false },
            Rg8 => Bc5,
            R8 => Bc4,
            _ => return Err("This format cannot be compressed.".into()),
        }
    } else {
        src.format
    };
    if dst.format != expected
        || (!job.compress && !job.optimise && dst.header_kind != src.header_kind)
        || dst.is_cubemap != src.is_cubemap
        || (!job.optimise && alpha_mode(&src) != alpha_mode(&dst))
    {
        return Err("The edited texture has the wrong format or alpha mode.".into());
    }

    let top = job.to.unwrap_or((src.width, src.height));
    let full = full_chain_len(src.width, src.height);
    let remaining = full_chain_len(dst.width, dst.height);
    let dropped = full.saturating_sub(remaining);
    let count = job.levels_before_resize(full, src.levels.len());
    if (dst.width, dst.height) != top
        || (
            (src.width >> dropped).max(1),
            (src.height >> dropped).max(1),
        ) != top
        || dropped + dst.levels.len() != count
    {
        return Err("The edited texture has the wrong size or mip count.".into());
    }

    let kept = if job.mips.is_some_and(|m| m.rebuild) {
        1
    } else {
        src.levels.len()
    };
    if !job.compress && !job.optimise && dropped < kept {
        // The kept levels are contiguous within each face, even after a resize.
        let range = src.levels[dropped].2.start..src.levels[kept - 1].2.end;
        let old_stride = src.levels.last().unwrap().2.end;
        let new_stride = dst.levels.last().unwrap().2.end;
        for face in 0..if src.is_cubemap { 6 } else { 1 } {
            let old = src.payload_offset() + face * old_stride;
            let new = dst.payload_offset() + face * new_stride;
            if bytes[old..][range.clone()] != result[new..][..range.len()] {
                return Err("A mip level that should have stayed the same changed.".into());
            }
        }
    }
    if job.layout == Layout::Grass
        && !mip_edit::is_complex_grass(result).map_err(|e| e.to_string())?
    {
        return Err("Community Shaders would no longer recognise this as complex grass.".into());
    }
    Ok(())
}

fn output_levels(head: &Head, job: &Job) -> impl Iterator<Item = (u32, u32)> {
    let (w, h) = job.to.unwrap_or(head.levels[0]);
    let full = full_chain_len(head.levels[0].0, head.levels[0].1);
    let dropped = full.saturating_sub(full_chain_len(w, h));
    let count = job
        .levels_before_resize(full, head.levels.len())
        .saturating_sub(dropped);
    (0..count).map(move |i| ((w >> i).max(1), (h >> i).max(1)))
}

fn pixels((w, h): (u32, u32)) -> u64 {
    u64::from(w) * u64::from(h)
}

pub fn memory(head: &Head, file_bytes: u64, normal: Option<(&Head, u64)>, job: &Job) -> u64 {
    let mut total = file_bytes.saturating_mul(2);
    if head.grass && job.mips.is_none() {
        // The final grass test decodes the entire new top level.
        total = total.saturating_add(pixels(job.to.unwrap_or(head.levels[0])).saturating_mul(20));
    }
    if let Some(mips) = job.mips {
        // Both grass halves include the stored levels, even for Add.
        let (w, h) = if mips.rebuild || head.grass {
            head.levels[0]
        } else {
            *head.levels.last().unwrap()
        };
        let fill = matches!(
            job.content,
            Some(Content::Colour(Alpha::Blend | Alpha::Cutout { .. }))
        );
        let rate = if head.cube {
            // All six float faces and their smaller levels stay live together.
            6 * 32
        } else if head.grass || fill || !w.is_multiple_of(2) || !h.is_multiple_of(2) || h <= 16 {
            40
        } else {
            10
        };
        total = total.saturating_add(pixels((w, h)).saturating_mul(rate));
        if let Some((normal, size)) = normal.filter(|_| mips.bake) {
            let top = normal.levels[0];
            // BC6H expands from three floats to four while both buffers are live.
            let rate = if normal.format.starts_with("Bc6h") {
                28
            } else {
                24
            };
            total = total
                .saturating_add(size)
                .saturating_add(pixels(top).saturating_mul(rate));
            // Fitting can keep the decoded normal and a second float image at the mask size.
            if top != (w, h) {
                total = total.saturating_add(pixels((w, h)).saturating_mul(24));
            }
        }
    }
    if job.optimise {
        // Keep the red levels and room for a second chain during resize.
        total = total
            .saturating_add(pixels(head.levels[0]).saturating_mul(4))
            .saturating_add(crate::files::strip_bytes(head.levels[0]));
    }
    if job.compress || job.optimise {
        let faces = if head.cube { 6 } else { 1 };
        for (w, h) in output_levels(head, job) {
            // RGBA codes, padded RGBA blocks, encoded blocks and the output DDS.
            let blocks = pixels((w.div_ceil(4), h.div_ceil(4)));
            total = total
                .saturating_add(pixels((w, h)).saturating_mul(4 * faces))
                .saturating_add(blocks.saturating_mul((64 + 16 + 16) * faces));
        }
    }
    total
}

pub fn result_bytes(head: &Head, job: &Job) -> u64 {
    let name = head.format.split(' ').next().unwrap();
    let (block, size) = if job.optimise {
        (true, 8)
    } else if job.compress {
        (true, if name == "R8" { 8 } else { 16 })
    } else {
        match name {
            "Bc1" | "Bc4" => (true, 8),
            "Bc2" | "Bc3" | "Bc5" | "Bc6hUf16" | "Bc6hSf16" | "Bc7" => (true, 16),
            "R8" => (false, 1),
            "Rg8" | "La8" | "R16" => (false, 2),
            "Rgb8" => (false, 3),
            "Bgra8" | "Rgba8" | "Bgrx8" => (false, 4),
            "Rgba16f" => (false, 8),
            "Rgba32f" => (false, 16),
            _ => return u64::MAX,
        }
    };
    let faces = if head.cube { 6 } else { 1 };
    output_levels(head, job).fold(DDS_HEADER_MAX as u64, |total, (w, h)| {
        let units = if block {
            pixels((w.div_ceil(4), h.div_ceil(4)))
        } else {
            pixels((w, h))
        };
        total.saturating_add(units.saturating_mul(size * faces))
    })
}
