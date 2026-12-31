//! Cuts or adds DDS mips. Only appending to BC2 changes existing mips, converting them to BC3.

#![forbid(unsafe_code)]

#[cfg(feature = "append")]
mod append;
mod cut;
#[cfg(feature = "append")]
pub use append::append;
pub use cut::{cut, mips_to_cut};
use texcore::dds::{full_chain_len, DdsError, DdsPixelFormat, Format};
pub use texcore::dds::{read_dds_header, DdsFile};

#[derive(Clone, Copy, Debug)]
pub enum Content {
    Colour(Alpha),
    Normal,
    ModelSpaceNormal,
    Linear,
}

#[derive(Clone, Copy, Debug)]
pub enum Alpha {
    Opaque,
    Blend,
    Cutout { threshold: u8 },
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("The texture already meets the request.")]
    NothingToDo,
    #[error("Cannot read this texture: {0}")]
    Invalid(#[from] DdsError),
    #[error("Texture arrays are not supported.")]
    Array,
    #[error("Expected a 2D texture or a cube map with six square faces.")]
    InvalidShape,
    #[error("Cannot add mips to a cube map.")]
    Cube,
    #[error("The maximum side must be at least one pixel.")]
    ZeroLimit,
    #[error("The file has no mip small enough to fit.")]
    TooFewMips,
    #[error("Both sides of the new top mip must be multiples of four for block compression.")]
    BlockSize,
    #[error("Cannot add mips to textures in {0} format.")]
    Unsupported(&'static str),
}

fn check_shape(dds: &DdsFile) -> Result<(), Refused> {
    if dds.dx10.is_some_and(|d| d.array_size > 1) {
        return Err(Refused::Array);
    }
    if dds
        .dx10
        .is_some_and(|d| d.dimension != 3 || d.array_size == 0)
        || (dds.is_cubemap && dds.width != dds.height)
    {
        return Err(Refused::InvalidShape);
    }
    Ok(())
}

fn encoder(format: DdsPixelFormat) -> Result<Format, Refused> {
    use DdsPixelFormat::*;
    match format {
        Rgba8 { .. } | Bgrx8 => Ok(Format::Rgba8),
        Bc2 { .. } => Ok(Format::Bc3),
        Bc6hSf16 => Err(Refused::Unsupported("signed BC6H")),
        La8 => Err(Refused::Unsupported("A8L8")),
        Rgba32f => Err(Refused::Unsupported("RGBA32F")),
        _ => Ok(format.as_format().unwrap().0),
    }
}

/// How many mips are missing down to 1x1. Header only.
/// A nonzero result for BC2 means appending will convert the file to BC3.
pub fn mips_to_append(dds: &DdsFile) -> Result<usize, Refused> {
    check_shape(dds)?;
    if dds.is_cubemap {
        return Err(Refused::Cube);
    }
    encoder(dds.format)?;
    Ok(full_chain_len(dds.width, dds.height) - dds.levels.len())
}

fn patch(header: &mut [u8], at: usize, value: u32) {
    header[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
