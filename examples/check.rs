mod common;
#[cfg(feature = "append")]
use common::content;
use mipprs::{cut, read_dds_header, Refused};
use std::{
    collections::BTreeMap,
    env,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use texcore::{
    dds::{full_chain_len, DdsPixelFormat},
    decode::decode_level_rgba,
    image::code8,
};

fn verify(input: &[u8], out: &[u8], limit: Option<u32>) -> Result<&'static str, &'static str> {
    let old = read_dds_header(input, input.len() as u64).map_err(|_| "unreadable input")?;
    let new = read_dds_header(out, out.len() as u64).map_err(|_| "unreadable output")?;
    let offset = old.payload_offset();
    let mut header = input[..offset].to_vec();
    let mut set = |at: usize, value: u32| header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    let mut outcome = "cut verified";
    let mut pos = offset;
    if let Some(max) = limit {
        let n = old
            .levels
            .iter()
            .take_while(|(w, h, _)| (*w).max(*h) > max)
            .count();
        let Some((w, h, top)) = old.levels.get(n) else {
            return Err("no fitting mip");
        };
        if n == 0 {
            return Err("no mips cut");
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
        let full = full_chain_len(old.width, old.height);
        if old.levels.len() >= full {
            return Err("already full chain");
        }
        set(8, old.flags | 0x20000);
        set(28, full as u32);
        set(108, old.caps | 0x400008);
        let end = offset + old.levels.last().unwrap().2.end;
        outcome = "append verified";
        let kept = out.get(offset..end).ok_or("short payload")?;
        if let DdsPixelFormat::Bc2 { srgb } = old.format {
            // Only BC2 append changes old mips. Check the format, colour halves,
            // alpha error and cut 128 (check never requests Cutout), including padding.
            outcome = "append BC2 to BC3 verified";
            if old.dx10.is_some() {
                set(128, if srgb { 78 } else { 77 });
            } else {
                header[84..88].copy_from_slice(if &input[84..88] == b"DXT2" {
                    b"DXT4"
                } else {
                    b"DXT5"
                });
            }
            for (a, b) in input[offset..end]
                .as_chunks::<16>()
                .0
                .iter()
                .zip(kept.as_chunks::<16>().0.iter())
            {
                if a[8..] != b[8..] {
                    return Err("changed BC2 colour");
                }
                let px = decode_level_rgba(new.format, 4, 4, b).map_err(|_| "bad BC3 block")?;
                for (i, p) in px.iter().enumerate() {
                    let before = ((a[i / 2] >> (4 * (i % 2))) & 15) * 17;
                    let after = code8(p[3]);
                    if before.abs_diff(after) > 26 {
                        return Err("BC2 alpha error above 26");
                    }
                    if (before < 128) != (after < 128) {
                        return Err("BC2 alpha crossed cut");
                    }
                }
            }
        } else if kept != &input[offset..end] {
            return Err("changed mip");
        }
        pos += new.levels.last().unwrap().2.end;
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
            .ok_or("check <folder> [--max 2048] [--seconds 55] [--append]")?,
    );
    let mut max = 2048;
    let mut seconds = 55;
    #[cfg(feature = "append")]
    let mut append = false;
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
            #[cfg(feature = "append")]
            Some("--append") => append = true,
            #[cfg(not(feature = "append"))]
            Some("--append") => return Err("rebuild with the append feature".into()),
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
            let check = |name: &str, result: Result<Vec<u8>, Refused>, limit| {
                let len = bytes.len();
                match result {
                    Ok(out) => match verify(bytes, &out, limit) {
                        Ok(label) => record(label.into(), len, out.len()),
                        Err(reason) => {
                            eprintln!("{}  {name} failed  {reason}", path.display());
                            record(format!("{name} failed"), len, out.len());
                        }
                    },
                    Err(e) => record(format!("{name}  {e}"), len, len),
                }
            };
            check("cut", cut(bytes, max), Some(max));
            #[cfg(feature = "append")]
            if append && !expired() {
                if let Some(kind) = content(path) {
                    check("append", mipprs::append(bytes, kind), None);
                } else {
                    record("append skipped interface".into(), bytes.len(), bytes.len());
                }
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
    #[cfg(feature = "append")]
    use std::path::Path;
    use texcore::dds::{dds_bytes_cube, DdsDesc, Format, ResolvedHeader};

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
        assert!(verify(&b, &b, Some(8)).is_err());
        let out = mipprs::cut(&b, 4).unwrap();
        verify(&b, &out, Some(4)).unwrap();
        for at in [20, 35, 144, out.len() - 1] {
            let mut bad = out.clone();
            bad[at] ^= 1;
            assert!(verify(&b, &bad, Some(4)).is_err());
        }
    }

    #[cfg(feature = "append")]
    #[test]
    fn verifies_converted_bc2_and_rejects_damage() {
        let desc = DdsDesc {
            width: 4,
            height: 4,
            format: Format::Bc3,
            srgb: true,
            header: ResolvedHeader::Dx10,
        };
        let mut b = texcore::dds::dds_bytes(&desc, &[vec![0; 16]]).unwrap();
        b[128] = 75;
        b[148..156].fill(0x77);
        let out = mipprs::append(&b, mipprs::Content::Linear).unwrap();
        verify(&b, &out, None).unwrap();
        assert!(verify(&out, &out, None).is_err());
        for (at, value) in [(128, 77), (156, 1), (148, 128), (148, 20)] {
            let mut bad = out.clone();
            bad[at] = value;
            assert!(verify(&b, &bad, None).is_err());
        }
    }

    #[cfg(feature = "append")]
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
