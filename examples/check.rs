mod common;
use common::content;
use engine::{config::Effort, mip_edit::Options};
use mipprs::{read_dds_header, resize, Refused};
use std::{
    collections::BTreeMap,
    env,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use texcore::dds::{full_chain_len, DdsPixelFormat, DDPF_FOURCC};

const OPTIONS: Options<'static> = Options::new(Effort::Max);

#[derive(Clone, Copy)]
enum Edit {
    Resize(u32),
    Add,
    Replace,
}

fn verify(input: &[u8], out: &[u8], edit: Edit) -> Result<&'static str, &'static str> {
    let old = read_dds_header(input, input.len() as u64).map_err(|_| "unreadable input")?;
    if old
        .dx10
        .is_some_and(|d| d.array_size != 1 || d.dimension != 3)
    {
        return Err("invalid texture shape");
    }
    let new = read_dds_header(out, out.len() as u64).map_err(|_| "unreadable output")?;
    let offset = old.payload_offset();
    let mut header = input[..offset].to_vec();
    let mut set = |at: usize, value: u32| header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    let outcome;
    let mut pos = offset;
    if let Edit::Resize(max) = edit {
        outcome = "resize verified";
        let n = old
            .levels
            .iter()
            .take_while(|(w, h, _)| (*w).max(*h) > max)
            .count();
        let Some((w, h, top)) = old.levels.get(n) else {
            return Err("no fitting mip");
        };
        if n == 0 {
            return Err("already fits");
        }
        if old.format.block_bytes().is_some() && (*w % 4 != 0 || *h % 4 != 0) {
            return Err("invalid block dimensions");
        }
        if old.is_cubemap && old.width != old.height {
            return Err("non-square cube");
        }
        set(12, *h);
        set(16, *w);
        set(28, (old.levels.len() - n) as u32);
        let size = old.linear_size as usize;
        if size == old.format.level_size(old.width, old.height) {
            set(20, top.len() as u32);
        } else if size == old.format.level_size(old.width, 1) {
            set(20, old.format.level_size(*w, 1) as u32);
        }
        for face in old.surfaces().chunks(old.levels.len()) {
            for (_, _, r) in &face[n..] {
                if out.get(pos..pos + r.len()) != Some(&input[offset + r.start..offset + r.end]) {
                    return Err("changed mip");
                }
                pos += r.len();
            }
        }
    } else {
        if old.dx10.is_some_and(|d| d.misc2 & 7 == 2)
            && engine::dds_report::carries_alpha(old.format)
        {
            return Err("premultiplied alpha");
        }
        if old.is_cubemap {
            return Err("cube map");
        }
        if matches!(
            old.format,
            DdsPixelFormat::Bc6hSf16 | DdsPixelFormat::La8 | DdsPixelFormat::Rgba32f
        ) {
            return Err("unsupported format");
        }
        if old.pf_flags & DDPF_FOURCC != 0 && matches!(&old.fourcc, b"DXT2" | b"DXT4") {
            return Err("premultiplied alpha");
        }
        let full = full_chain_len(old.width, old.height);
        let adding = matches!(edit, Edit::Add);
        let keep = if adding { old.levels.len() } else { 1 };
        if keep == full {
            return Err("no levels to build");
        }
        outcome = match (adding, old.format) {
            (true, DdsPixelFormat::Bc2 { .. }) => "add BC2 verified",
            (false, DdsPixelFormat::Bc2 { .. }) => "replace BC2 verified",
            (true, _) => "add verified",
            (false, _) => "replace verified",
        };
        set(8, old.flags | 0x20000);
        set(28, full as u32);
        set(108, old.caps | 0x400008);
        let end = offset + old.levels[keep - 1].2.end;
        if out.get(offset..end) != Some(&input[offset..end]) {
            return Err("changed mip");
        }
        let (w, h, tail) = new.levels.last().unwrap();
        if new.levels.len() != full || (*w, *h) != (1, 1) {
            return Err("incomplete chain");
        }
        pos += tail.end;
    }
    if !out.starts_with(&header) {
        return Err("changed header");
    }
    if out.len() != pos {
        return Err("wrong payload length");
    }
    Ok(outcome)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(
        args.next()
            .ok_or("check <folder> [--max 2048] [--seconds 55] [--add] [--replace]")?,
    );
    let mut max = 2048;
    let mut seconds = 55;
    let mut add = false;
    let mut replace = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--max") => {
                max = args
                    .next()
                    .ok_or("missing maximum side")?
                    .to_string_lossy()
                    .parse()?
            }
            Some("--seconds") => {
                seconds = args
                    .next()
                    .ok_or("missing seconds")?
                    .to_string_lossy()
                    .parse()?
            }
            Some("--add") => add = true,
            Some("--replace") => replace = true,
            _ => return Err(format!("unknown option {arg:?}").into()),
        }
    }
    let start = Instant::now();
    let expired = || start.elapsed() >= Duration::from_secs(seconds);
    let totals = Mutex::new(BTreeMap::new());
    let record = |label: String, before: usize, after: usize| {
        let mut totals = totals.lock().unwrap();
        let row = totals.entry(label).or_insert((0u64, 0u64, 0u64));
        row.0 += 1;
        row.1 += before as u64;
        row.2 += after as u64;
    };
    common::walk(
        root,
        expired,
        |label| record(label.into(), 0, 0),
        |path, bytes| {
            let check = |name: &str, result: Result<Vec<u8>, Refused>, edit| {
                let len = bytes.len();
                match result {
                    Ok(out) => match verify(bytes, &out, edit) {
                        Ok(label) => record(label.into(), len, out.len()),
                        Err(reason) => {
                            eprintln!("{}  {name} failed  {reason}", path.display());
                            record(format!("{name} failed"), len, out.len());
                        }
                    },
                    Err(e) => record(format!("{name}  {e}"), len, len),
                }
            };
            check("resize", resize(bytes, max), Edit::Resize(max));
            for (enabled, name, edit) in
                [(add, "add", Edit::Add), (replace, "replace", Edit::Replace)]
            {
                if !enabled || expired() {
                    continue;
                }
                let Some(kind) = content(path) else {
                    record(
                        format!("{name} skipped interface"),
                        bytes.len(),
                        bytes.len(),
                    );
                    continue;
                };
                let build = if matches!(edit, Edit::Add) {
                    mipprs::add
                } else {
                    mipprs::replace
                };
                check(name, build(bytes, kind, OPTIONS), edit);
            }
        },
    )?;
    println!("   count     bytes before      bytes after   outcome");
    for (label, (count, before, after)) in totals.into_inner().unwrap() {
        println!("{count:8} {before:16} {after:16}   {label}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mipprs::{add, replace, Alpha, Content};
    use std::path::Path;
    use texcore::dds::{dds_bytes, dds_bytes_cube, DdsDesc, Format, ResolvedHeader};

    const R8: DdsDesc = DdsDesc {
        width: 2,
        height: 2,
        format: Format::R8,
        srgb: false,
        header: ResolvedHeader::Dx10,
    };

    #[test]
    fn rejects_invalid_shapes_and_unsupported_formats() {
        let b = dds_bytes(&R8, &[vec![0; 4]]).unwrap();
        for (at, value) in [(132, 0), (140, 0), (140, 2)] {
            let mut bad = b.clone();
            bad[at] = value;
            if value == 2 {
                bad.extend_from_slice(&[0; 4]);
            }
            for edit in [Edit::Resize(1), Edit::Add, Edit::Replace] {
                assert_eq!(verify(&bad, &bad, edit), Err("invalid texture shape"));
            }
        }

        let dx10 = |format: DdsPixelFormat| {
            let mut bytes = b.clone();
            bytes[128..132].copy_from_slice(&format.dxgi().to_le_bytes());
            bytes.resize(148 + format.level_size(2, 2), 0);
            bytes
        };
        let desc = DdsDesc {
            format: Format::L16,
            header: ResolvedHeader::Legacy,
            ..R8
        };
        let mut la8 = dds_bytes(&desc, &[vec![0; 8]]).unwrap();
        la8[93] = 0; // Move the high byte from luminance to alpha.
        la8[105] = 0xff;
        for bad in [
            dx10(DdsPixelFormat::Bc6hSf16),
            dx10(DdsPixelFormat::Rgba32f),
            la8,
        ] {
            for edit in [Edit::Add, Edit::Replace] {
                assert_eq!(verify(&bad, &bad, edit), Err("unsupported format"));
            }
        }
    }

    fn rejects_damage(b: &[u8], out: &[u8], edit: Edit, header: &[usize], mip: &[usize]) {
        let mut bad = out.to_vec();
        for (offsets, reason) in [(header, "changed header"), (mip, "changed mip")] {
            for &at in offsets {
                bad[at] ^= 1;
                assert_eq!(verify(b, &bad, edit), Err(reason), "byte {at}");
                bad[at] ^= 1;
            }
        }
        assert_eq!(
            verify(b, &out[..out.len() - 1], edit),
            Err("unreadable output")
        );
        bad.push(0);
        assert_eq!(verify(b, &bad, edit), Err("wrong payload length"));
    }

    #[test]
    fn detects_changed_header_and_last_face() {
        let desc = DdsDesc {
            width: 8,
            height: 8,
            format: Format::Bc1,
            srgb: true,
            header: ResolvedHeader::Dx10,
        };
        let levels: Vec<_> = (0..6).flat_map(|i| [vec![i; 32], vec![i + 1; 8]]).collect();
        let b = dds_bytes_cube(&desc, &levels).unwrap();
        for edit in [Edit::Add, Edit::Replace] {
            assert_eq!(verify(&b, &b, edit), Err("cube map"));
        }
        assert_eq!(verify(&b, &b, Edit::Resize(8)), Err("already fits"));
        let out = resize(&b, 4).unwrap();
        assert_eq!(verify(&b, &out, Edit::Resize(4)), Ok("resize verified"));
        rejects_damage(&b, &out, Edit::Resize(4), &[20, 35, 144], &[out.len() - 1]);
    }

    #[test]
    fn verifies_single_level_and_full_chain() {
        let mut b = dds_bytes(&R8, &[vec![0; 4]]).unwrap();
        b[144] = 0x82; // R8 has no alpha, so the premultiplied mark is ignored.
        let full = add(&b, Content::Linear, OPTIONS).unwrap();
        assert_eq!(verify(&b, &full, Edit::Add), Ok("add verified"));
        for input in [&b, &full] {
            let out = replace(input, Content::Linear, OPTIONS).unwrap();
            assert_eq!(verify(input, &out, Edit::Replace), Ok("replace verified"));
        }
        let pixel = resize(&full, 1).unwrap();
        assert_eq!(
            verify(&pixel, &pixel, Edit::Replace),
            Err("no levels to build")
        );
    }

    #[test]
    fn rejects_premultiplied_dx10_except_for_resize() {
        let desc = DdsDesc {
            width: 4,
            height: 4,
            format: Format::Rgba8,
            ..R8
        };
        let mut b = dds_bytes(&desc, &[vec![0; 64], vec![0; 16]]).unwrap();
        let mut full = add(&b, Content::Linear, OPTIONS).unwrap();
        b[144] = 0x82; // Alpha mode 2 with an unrelated high bit set.
        full[144] = b[144];
        for build in [add, replace] {
            assert!(matches!(
                build(&b, Content::Linear, OPTIONS),
                Err(Refused::Premultiplied("DX10"))
            ));
        }
        for edit in [Edit::Add, Edit::Replace] {
            assert_eq!(verify(&b, &full, edit), Err("premultiplied alpha"));
        }
        let smaller = resize(&b, 2).unwrap();
        assert_eq!(verify(&b, &smaller, Edit::Resize(2)), Ok("resize verified"));
    }

    #[test]
    fn data_averages_colour_even_at_zero_alpha() {
        let desc = DdsDesc {
            height: 1,
            format: Format::Rgba8,
            ..R8
        };
        let mut b = dds_bytes(&desc, &[vec![255, 0, 0, 0, 0, 255, 0, 200]]).unwrap();
        b[128] = 28; // DXGI R8G8B8A8_UNORM. The writer defaults to BGRA.
        let out = add(&b, Content::Colour(Alpha::Data), OPTIONS).unwrap();
        // Half intensity in linear light is 188 in sRGB. Alpha is the plain mean.
        assert_eq!(&out[b.len()..], &[188, 188, 0, 100]);
    }

    #[test]
    fn verifies_dxt3_and_rejects_damage() {
        let desc = DdsDesc {
            width: 8,
            height: 8,
            format: Format::Bc3,
            srgb: false,
            header: ResolvedHeader::Legacy,
        };
        let mut b = dds_bytes(&desc, &[vec![0x77; 64], vec![0x33; 16]]).unwrap();
        b[84..88].copy_from_slice(b"DXT3");
        let mut added = add(&b, Content::Linear, OPTIONS).unwrap();
        let replaced = replace(&b, Content::Linear, OPTIONS).unwrap();
        assert_eq!(verify(&added, &added, Edit::Add), Err("no levels to build"));
        for tag in [b'2', b'4'] {
            b[87] = tag;
            added[87] = tag;
            for edit in [Edit::Add, Edit::Replace] {
                assert_eq!(verify(&b, &added, edit), Err("premultiplied alpha"));
            }
        }
        b[87] = b'3';
        added[87] = b'3';
        for (edit, out, label) in [
            (Edit::Replace, &replaced, "replace BC2 verified"),
            (Edit::Add, &added, "add BC2 verified"),
        ] {
            assert_eq!(verify(&b, out, edit), Ok(label));
            rejects_damage(&b, out, edit, &[87], &[128, 136, 128 + 63]);
        }
        assert_eq!(verify(&b, &replaced, Edit::Add), Err("changed mip"));

        b[87] = b'2';
        for build in [add, replace] {
            assert!(matches!(
                build(&b, Content::Linear, OPTIONS),
                Err(Refused::Premultiplied("DXT2"))
            ));
        }
        let smaller = resize(&b, 4).unwrap();
        assert_eq!(verify(&b, &smaller, Edit::Resize(4)), Ok("resize verified"));
    }

    #[test]
    fn recognises_names_and_skips_interface() {
        use mipprs::Content::*;
        assert!(matches!(content(Path::new("a_N.DDS")), Some(Normal)));
        assert!(matches!(
            content(Path::new("b_msn.dds")),
            Some(ModelSpaceNormal)
        ));
        assert!(matches!(content(Path::new("c_rmaos.dds")), Some(Linear)));
        assert!(matches!(content(Path::new("d.dds")), Some(Colour(_))));
        assert!(content(Path::new("textures/Interface/sub/a.dds")).is_none());
    }
}
