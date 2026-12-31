use crate::{check_shape, patch, read_dds_header, DdsFile, Refused};

/// How many top mips must go so the longer side is at most `max_side`. Header only.
pub fn mips_to_cut(dds: &DdsFile, max_side: u32) -> Result<usize, Refused> {
    if max_side == 0 {
        return Err(Refused::ZeroLimit);
    }
    check_shape(dds)?;
    let n = dds
        .levels
        .iter()
        .position(|(w, h, _)| *w <= max_side && *h <= max_side)
        .ok_or(Refused::TooFewMips)?;
    let (w, h, _) = dds.levels[n];
    if n != 0 && dds.format.block_bytes().is_some() && (w % 4 != 0 || h % 4 != 0) {
        return Err(Refused::BlockSize);
    }
    Ok(n)
}

/// Remove the top mips, returning [`Refused::NothingToDo`] if the texture already fits.
pub fn cut(bytes: &[u8], max_side: u32) -> Result<Vec<u8>, Refused> {
    let dds = read_dds_header(bytes, bytes.len() as u64)?;
    let n = mips_to_cut(&dds, max_side)?;
    if n == 0 {
        return Err(Refused::NothingToDo);
    }
    let (w, h, ref top) = dds.levels[n];
    let offset = dds.payload_offset();
    let stride = dds.levels.last().unwrap().2.end;
    let faces = if dds.is_cubemap { 6 } else { 1 };
    let mut out = Vec::with_capacity(offset + faces * (stride - top.start));
    out.extend_from_slice(&bytes[..offset]);
    patch(&mut out, 12, h);
    patch(&mut out, 16, w);
    patch(&mut out, 28, (dds.levels.len() - n) as u32);
    // Writers disagree on pitch versus size even when the flags are set.
    let size = dds.linear_size as usize;
    if size == dds.levels[0].2.len() {
        patch(&mut out, 20, top.len() as u32);
    } else if size == dds.format.level_size(dds.width, 1) {
        patch(&mut out, 20, dds.format.level_size(w, 1) as u32);
    }
    for face in bytes[offset..].chunks_exact(stride).take(faces) {
        out.extend_from_slice(&face[top.start..]);
    }
    Ok(out)
}
