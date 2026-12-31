use rayon::prelude::*;
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
};

#[cfg(feature = "append")]
pub fn content(path: &Path) -> Option<mipprs::Content> {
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

pub fn walk(
    root: PathBuf,
    expired: impl Fn() -> bool + Sync,
    error: impl Fn(&str) + Sync,
    visit: impl Fn(&Path, &[u8]) + Sync,
) -> io::Result<()> {
    let mut dirs = vec![root];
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
                error("directory error");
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
                        error("read error");
                        return;
                    }
                };
                visit(path, &bytes);
            });
    }
    Ok(())
}
