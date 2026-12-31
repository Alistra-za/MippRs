#[cfg(feature = "append")]
use std::path::Path;
use std::{
    collections::BTreeMap,
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use mipprs::{cut, read_dds_header, Refused};
use rayon::prelude::*;
use texcore::dds::full_chain_len;

fn verify(input: &[u8], out: &[u8], limit: Option<u32>) -> Result<(), &'static str> {
    let old = read_dds_header(input, input.len() as u64).map_err(|_| "unreadable input")?;
    let new = read_dds_header(out, out.len() as u64).map_err(|_| "unreadable output")?;
    let offset = old.payload_offset();
    let mut header = input[..offset].to_vec();
    let mut set = |at: usize, value: u32| header[at..at + 4].copy_from_slice(&value.to_le_bytes());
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
        set(8, old.flags | 0x20000);
        set(28, full_chain_len(old.width, old.height) as u32);
        set(108, old.caps | 0x400008);
        let end = offset + old.levels.last().unwrap().2.end;
        if out.get(offset..end) != Some(&input[offset..end]) {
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
    Ok(())
}

#[cfg(feature = "append")]
fn content(path: &Path) -> Option<mipprs::Content> {
    use mipprs::{Alpha, Content::*};
    if path
        .iter()
        .any(|part| part.eq_ignore_ascii_case("interface"))
    {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().to_ascii_lowercase();
    Some(match stem.rsplit_once('_').map(|(_, suffix)| suffix) {
        Some("n") => Normal,
        Some("msn") => ModelSpaceNormal,
        Some(
            "m" | "s" | "p" | "g" | "rmaos" | "rfaos" | "ao" | "h" | "sk" | "mask" | "roughness"
            | "metallic" | "height" | "specular",
        ) => Linear,
        _ => Colour(Alpha::Blend),
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let mut dirs = vec![PathBuf::from(
        args.next()
            .ok_or("check <folder> [--max 2048] [--seconds 55] [--append]")?,
    )];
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
    while let Some(dir) = dirs.pop() {
        if expired() {
            break;
        }
        let mut files = Vec::new();
        let first = dirs.len();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("{}  {e}", dir.display());
                record("directory error".into(), 0, 0);
                continue;
            }
        };
        for entry in entries {
            if expired() {
                break;
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("dds"))
            {
                files.push(path);
            }
        }
        // A fixed seed gives repeatable sampling regardless of directory enumeration order.
        dirs[first..].sort_by_cached_key(|path| {
            let mut hash = DefaultHasher::new();
            (0x4d495050u32, path).hash(&mut hash);
            hash.finish()
        });
        files
            .par_iter()
            .take_any_while(|_| !expired())
            .for_each(|path| {
                let bytes = match fs::read(path) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        eprintln!("{}  {e}", path.display());
                        record("read error".into(), 0, 0);
                        return;
                    }
                };
                let check = |name: &str, result: Result<Vec<u8>, Refused>, limit| {
                    let len = bytes.len();
                    match result {
                        Ok(out) => match verify(&bytes, &out, limit) {
                            Ok(()) => record(format!("{name} verified"), len, out.len()),
                            Err(reason) => {
                                eprintln!("{}  {name} failed  {reason}", path.display());
                                record(format!("{name} failed"), len, out.len());
                            }
                        },
                        Err(e) => record(format!("{name}  {e}"), len, len),
                    }
                };
                check("cut", cut(&bytes, max), Some(max));
                #[cfg(feature = "append")]
                if append && !expired() {
                    if let Some(kind) = content(path) {
                        check("append", mipprs::append(&bytes, kind), None);
                    } else {
                        record("append skipped interface".into(), bytes.len(), bytes.len());
                    }
                }
            });
    }
    println!("   count     bytes before      bytes after   outcome");
    for (label, (count, before, after)) in totals.into_inner().unwrap() {
        println!("{count:8} {before:16} {after:16}   {label}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
