use crate::facts::{Place, Probe};
use engine::mip_edit::{is_complex_grass, levels_to_add};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, RwLock,
};
use texcore::dds::{
    read_dds_header, write_atomic, DdsError, DdsFile, DdsPixelFormat, DDS_HEADER_MAX,
};
use texcore::decode::{decode_level, decode_level_rgba, Decoded};
use texcore::image::code8;
use texcore::mip_edit::check_shape;
use vfs::bsa::Bsa;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub bytes: Vec<u8>,
    pub stamp: Stamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub levels: Vec<(u32, u32)>,
    pub format: String,
    pub block: bool,
    pub cube: bool,
    pub compressible: bool,
    pub mips_possible: bool,
    pub complex: bool,
    pub grass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grey: Option<bool>,
}

impl Head {
    pub fn can_optimise(&self) -> bool {
        !self.cube
            && !self.complex
            && matches!(
                self.format.as_str(),
                "Bc7 { srgb: false }"
                    | "Bc3 { srgb: false }"
                    | "Bc2 { srgb: false }"
                    | "Rgba8 { srgb: false }"
                    | "Bgra8 { srgb: false }"
                    | "Bgrx8"
                    | "Rgb8"
            )
    }
}

fn strip_rows(w: u32) -> u32 {
    (65536 / w).max(4).next_multiple_of(4)
}

pub(crate) fn strip_bytes((w, h): (u32, u32)) -> u64 {
    // The decoder can hold two RGBA buffers at once.
    u64::from(w) * u64::from(h.min(strip_rows(w))) * 8
}

pub(crate) fn strips<'a>(
    bytes: &'a [u8],
    dds: &DdsFile,
    level: usize,
) -> impl Iterator<Item = Result<Vec<[u8; 4]>, String>> + 'a {
    let (w, h, ref range) = dds.levels[level];
    let data = &bytes[dds.payload_offset()..][range.clone()];
    let format = dds.format;
    // Whole block rows keep BC decoding independent between strips.
    let rows = strip_rows(w);
    let size = format.level_size(w, rows.min(h));
    data.chunks(size)
        .zip((0..h).step_by(rows as usize))
        .map(move |(strip, y)| {
            match decode_level(format, w, rows.min(h - y), strip).map_err(|e| e.to_string())? {
                Decoded::Ldr(pixels) => Ok(pixels),
                Decoded::Hdr(_) => Err("Expected an 8-bit texture.".into()),
            }
        })
}

pub fn plain_grey(bytes: &[u8]) -> Result<bool, String> {
    let dds = read_dds_header(bytes, bytes.len() as u64).map_err(|e| e.to_string())?;
    let pixels = u64::from(dds.width) * u64::from(dds.height);
    let mut allowance = pixels / 1000;
    let max_alpha_loss = pixels * (255 - 251);
    let mut alpha_loss = 0;
    for strip in strips(bytes, &dds, 0) {
        for [r, g, b, a] in strip? {
            alpha_loss += u64::from(255 - a);
            if alpha_loss > max_alpha_loss {
                return Ok(false);
            }
            let range = r.max(g).max(b) - r.min(g).min(b);
            if range > 16 {
                if range > 40 || allowance == 0 {
                    return Ok(false);
                }
                allowance -= 1;
            }
        }
    }
    Ok(true)
}

pub(crate) fn source_path<'a>(place: &'a Place, path: &str) -> Cow<'a, Path> {
    if place.in_archive {
        Cow::Borrowed(&place.root)
    } else {
        Cow::Owned(place.root.join(path))
    }
}

fn stamp(file: &Path) -> Result<Stamp, String> {
    let meta = fs::metadata(file).map_err(|e| e.to_string())?;
    let modified = meta.modified().map_err(|e| e.to_string())?;
    let time = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    Ok(Stamp {
        size: meta.len(),
        mtime: time.as_nanos() as u64,
    })
}

struct Archive {
    stamp: Stamp,
    bsa: Bsa,
    index: HashMap<String, usize>,
}

impl Archive {
    fn open(file: &Path, stamp: Stamp) -> Result<Self, String> {
        let mut bsa = Bsa::open(file).map_err(|e| e.to_string())?;
        let index = bsa
            .entries
            .iter_mut()
            .enumerate()
            .map(|(i, entry)| (std::mem::take(&mut entry.norm), i))
            .collect();
        Ok(Self { stamp, bsa, index })
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let &i = self
            .index
            .get(path)
            .or_else(|| {
                let mut name = path.replace('\\', "/");
                name.make_ascii_lowercase();
                self.index.get(&name)
            })
            .ok_or_else(|| format!("The archive has no {path}."))?;
        self.bsa
            .read(&self.bsa.entries[i])
            .map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct Files {
    archives: Mutex<HashMap<PathBuf, Arc<Archive>>>,
}

impl Files {
    pub fn new() -> Files {
        Self::default()
    }

    pub fn read(&self, place: &Place, path: &str) -> Result<Source, String> {
        let file = source_path(place, path);
        let stamp = stamp(&file)?;
        let bytes = self.bytes(&file, place.in_archive, path, stamp)?;
        Ok(Source { bytes, stamp })
    }

    fn bytes(
        &self,
        file: &Path,
        in_archive: bool,
        path: &str,
        stamp: Stamp,
    ) -> Result<Vec<u8>, String> {
        if !in_archive {
            return fs::read(file).map_err(|e| e.to_string());
        }
        let mut archives = self.archives.lock().unwrap();
        let archive = match archives.get(file) {
            Some(a) if a.stamp == stamp => Arc::clone(a),
            _ => {
                let a = Arc::new(
                    catch_unwind(|| Archive::open(file, stamp))
                        .map_err(|_| "Could not open the archive.")??,
                );
                archives.insert(file.to_owned(), Arc::clone(&a));
                a
            }
        };
        drop(archives);
        catch_unwind(|| archive.read(path))
            .map_err(|_| "Could not read the texture from the archive.")?
    }
}

fn complex_material(
    dds: &DdsFile,
    bytes: &[u8],
    mut file: Option<&fs::File>,
) -> Result<bool, String> {
    if !engine::dds_report::carries_alpha(dds.format) && dds.format != DdsPixelFormat::La8 {
        return Ok(false);
    }
    let (w, h, ref range) = *dds.levels.last().unwrap();
    let mut offset = dds.payload_offset() + range.start;
    if let Some(ref mut f) = file {
        f.seek(SeekFrom::Start(offset as u64))
            .map_err(|e| e.to_string())?;
    }
    // With no stored mips this can be the whole texture. Decode in strips aligned to blocks.
    let mut sums = [0u64; 4];
    let rows = strip_rows(w);
    let mut buffer = Vec::new();
    for y in (0..h).step_by(rows as usize) {
        let height = rows.min(h - y);
        let size = dds.format.level_size(w, height);
        let strip = if let Some(ref mut f) = file {
            buffer.resize(size, 0);
            f.read_exact(&mut buffer).map_err(|e| e.to_string())?;
            &buffer[..]
        } else {
            &bytes[offset..offset + size]
        };
        offset += size;
        for px in decode_level_rgba(dds.format, w, height, strip).map_err(|e| e.to_string())? {
            for (sum, code) in sums.iter_mut().zip(px.map(code8)) {
                *sum += u64::from(code);
            }
        }
    }
    // Community Shaders samples the smallest level. Black can carry height in alpha.
    let [r, g, b, alpha] = sums.map(|s| s as f64 / (f64::from(w) * f64::from(h)));
    let grey = (r - g).abs() < 4.0 && (g - b).abs() < 4.0 && (r - b).abs() < 4.0;
    let black = r < 4.0 && g < 4.0 && b < 4.0 && alpha > 4.0;
    Ok(alpha < 251.0 && (!grey || black))
}

pub(crate) const NOT_ORDINARY: &str = "not an ordinary texture";

pub fn head(bytes: &[u8], probe: Probe) -> Result<Head, String> {
    inspect(bytes, bytes.len() as u64, probe, None)
}

fn inspect(bytes: &[u8], len: u64, probe: Probe, file: Option<fs::File>) -> Result<Head, String> {
    catch_unwind(|| {
        use DdsPixelFormat::*;
        let dds = read_dds_header(bytes, len).map_err(|e| match e {
            DdsError::Unsupported(reason) if reason == "volume texture" => NOT_ORDINARY.to_owned(),
            _ => e.to_string(),
        })?;
        check_shape(&dds).map_err(|_| NOT_ORDINARY)?;
        if dds.levels.len() != dds.mip_count as usize {
            return Err("Too many mip levels.".to_owned());
        }
        let complex = probe == Probe::Complex && complex_material(&dds, bytes, file.as_ref())?;
        let grass = if probe == Probe::Grass && dds.width.checked_mul(2) == Some(dds.height) {
            let mut whole;
            let data = if let Some(mut file) = file {
                whole = Vec::with_capacity(len as usize);
                whole.extend_from_slice(bytes);
                file.read_to_end(&mut whole).map_err(|e| e.to_string())?;
                &whole[..]
            } else {
                bytes
            };
            is_complex_grass(data).map_err(|e| e.to_string())?
        } else {
            false
        };
        Ok(Head {
            levels: dds.levels.iter().map(|&(w, h, _)| (w, h)).collect(),
            format: format!("{:?}", dds.format),
            block: dds.format.block_bytes().is_some(),
            cube: dds.is_cubemap,
            compressible: matches!(
                dds.format,
                Rgba8 { .. } | Bgra8 { .. } | Bgrx8 | Rgb8 | Rg8 | R8
            ),
            mips_possible: if dds.is_cubemap || grass {
                crate::special_mips::format(&dds).is_ok()
            } else {
                levels_to_add(&dds).is_ok()
            },
            complex,
            grass,
            grey: None,
        })
    })
    .map_err(|_| "Could not read the texture.")?
}

#[derive(Serialize, Deserialize)]
struct Cached {
    stamp: Stamp,
    head: Head,
    #[serde(skip)]
    used: AtomicBool,
}

type ByPath = HashMap<String, Cached>;
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct CachedHair(Stamp, bool, #[serde(skip)] AtomicBool);

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    #[serde(default)]
    hair: HashMap<PathBuf, HashMap<String, CachedHair>>,
    roots: HashMap<PathBuf, [ByPath; 3]>,
}

impl Cache {
    fn probe_index(probe: Probe) -> usize {
        match probe {
            Probe::None => 0,
            Probe::Complex => 1,
            Probe::Grass => 2,
        }
    }
}

pub struct Heads {
    file: PathBuf,
    cache: RwLock<Cache>,
}

impl Heads {
    pub fn open(file: &Path) -> Heads {
        let mut cache = fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
            .filter(|cache| matches!(cache.version, 1 | VERSION))
            .unwrap_or_else(|| Cache {
                version: VERSION,
                hair: HashMap::new(),
                roots: HashMap::new(),
            });
        if cache.version == 1 {
            // Only cubes and complex grass changed how mips_possible is decided.
            for paths in cache.roots.values_mut().flatten() {
                paths.retain(|_, entry| !entry.head.cube && !entry.head.grass);
            }
            cache.version = VERSION;
        }
        Heads {
            file: file.to_owned(),
            cache: RwLock::new(cache),
        }
    }

    pub(crate) fn hair_flow(&self, files: &Files, place: &Place, path: &str) -> Option<bool> {
        let file = source_path(place, path);
        let stamp = stamp(&file).ok()?;
        if let Some(CachedHair(saved, marked, used)) = self
            .cache
            .read()
            .unwrap()
            .hair
            .get(&place.root)
            .and_then(|m| m.get(path))
        {
            if stamp == *saved {
                used.store(true, Ordering::Relaxed);
                return Some(*marked);
            }
        }
        let bytes = if place.in_archive {
            files.bytes(&file, true, path, stamp).ok()?
        } else {
            let mut bytes = vec![0; stamp.size.min(65536) as usize];
            fs::File::open(&file).ok()?.read_exact(&mut bytes).ok()?;
            bytes
        };
        let marker = b"CSHairNormalFlow";
        let marked = bytes.windows(marker.len()).any(|w| w == marker);
        self.cache
            .write()
            .unwrap()
            .hair
            .entry(place.root.clone())
            .or_default()
            .insert(
                path.to_owned(),
                CachedHair(stamp, marked, AtomicBool::new(true)),
            );
        Some(marked)
    }

    pub fn get(
        &self,
        files: &Files,
        place: &Place,
        path: &str,
        probe: Probe,
    ) -> Result<Head, String> {
        let file = source_path(place, path);
        let stamp = stamp(&file)?;
        if let Some(head) = self.lookup(place, path, probe, stamp) {
            return Ok(head);
        }
        self.read_at(files, place, path, probe, &file, stamp)
    }

    pub(crate) fn lookup(
        &self,
        place: &Place,
        path: &str,
        probe: Probe,
        stamp: Stamp,
    ) -> Option<Head> {
        let cache = self.cache.read().unwrap();
        let paths = &cache.roots.get(&place.root)?[Cache::probe_index(probe)];
        let hit = paths.get(path).filter(|entry| entry.stamp == stamp)?;
        hit.used.store(true, Ordering::Relaxed);
        Some(hit.head.clone())
    }

    pub(crate) fn read_at(
        &self,
        files: &Files,
        place: &Place,
        path: &str,
        probe: Probe,
        file: &Path,
        stamp: Stamp,
    ) -> Result<Head, String> {
        let head = if place.in_archive {
            head(&files.bytes(file, true, path, stamp)?, probe)?
        } else {
            let mut file = fs::File::open(file).map_err(|e| e.to_string())?;
            let mut buf = [0; DDS_HEADER_MAX];
            let prefix = &mut buf[..DDS_HEADER_MAX.min(stamp.size as usize)];
            file.read_exact(prefix).map_err(|e| e.to_string())?;
            inspect(prefix, stamp.size, probe, Some(file))?
        };
        let mut cache = self.cache.write().unwrap();
        if !cache.roots.contains_key(&place.root) {
            cache.roots.insert(place.root.clone(), Default::default());
        }
        let paths = &mut cache.roots.get_mut(&place.root).unwrap()[Cache::probe_index(probe)];
        let entry = Cached {
            stamp,
            head: head.clone(),
            used: AtomicBool::new(true),
        };
        if let Some(old) = paths.get_mut(path) {
            *old = entry;
        } else {
            paths.insert(path.to_owned(), entry);
        }
        Ok(head)
    }

    pub(crate) fn remember_grey(&self, place: &Place, path: &str, probe: Probe, grey: bool) {
        let mut cache = self.cache.write().unwrap();
        let paths = &mut cache.roots.get_mut(&place.root).unwrap()[Cache::probe_index(probe)];
        paths.get_mut(path).unwrap().head.grey = Some(grey);
    }

    pub fn save(&self) -> io::Result<()> {
        let mut cache = self.cache.write().unwrap();
        cache.hair.retain(|_, paths| {
            paths.retain(|_, CachedHair(_, _, used)| used.load(Ordering::Relaxed));
            !paths.is_empty()
        });
        cache.roots.retain(|_, probes| {
            for paths in probes.iter_mut() {
                paths.retain(|_, entry| entry.used.load(Ordering::Relaxed));
            }
            probes.iter().any(|paths| !paths.is_empty())
        });
        write_atomic(&self.file, &serde_json::to_vec(&*cache)?)
    }
}
