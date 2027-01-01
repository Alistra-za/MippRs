use crate::facts::{Place, Probe};
use engine::mip_edit::{is_complex_grass, levels_to_add};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use texcore::dds::{read_dds_header, write_atomic, DdsError, DdsFile, DdsPixelFormat};
use texcore::decode::decode_level_rgba;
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
}

fn source_path<'a>(place: &'a Place, path: &str) -> Cow<'a, Path> {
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

fn complex_material(dds: &DdsFile, bytes: &[u8]) -> Result<bool, DdsError> {
    if !engine::dds_report::carries_alpha(dds.format) && dds.format != DdsPixelFormat::La8 {
        return Ok(false);
    }
    let (w, h, ref range) = *dds.levels.last().unwrap();
    let data = &bytes[dds.payload_offset()..][range.clone()];
    // With no stored mips this can be the whole texture. Decode in strips aligned to blocks.
    let mut sums = [0u64; 4];
    let rows = (65536 / w).max(4).next_multiple_of(4);
    for (i, strip) in data.chunks(dds.format.level_size(w, rows)).enumerate() {
        let height = rows.min(h - i as u32 * rows);
        for px in decode_level_rgba(dds.format, w, height, strip)? {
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

pub fn head(bytes: &[u8], probe: Probe) -> Result<Head, String> {
    catch_unwind(|| {
        use DdsPixelFormat::*;
        let dds = read_dds_header(bytes, bytes.len() as u64).map_err(|e| match e {
            DdsError::Unsupported(reason) if reason == "volume texture" => {
                "not an ordinary texture".to_owned()
            }
            _ => e.to_string(),
        })?;
        check_shape(&dds).map_err(|_| "not an ordinary texture")?;
        if dds.levels.len() != dds.mip_count as usize {
            return Err("Too many mip levels.".to_owned());
        }
        Ok(Head {
            levels: dds.levels.iter().map(|&(w, h, _)| (w, h)).collect(),
            format: format!("{:?}", dds.format),
            block: dds.format.block_bytes().is_some(),
            cube: dds.is_cubemap,
            compressible: matches!(
                dds.format,
                Rgba8 { .. } | Bgra8 { .. } | Bgrx8 | Rgb8 | Rg8 | R8
            ),
            mips_possible: levels_to_add(&dds).is_ok(),
            complex: probe == Probe::Complex
                && complex_material(&dds, bytes).map_err(|e| e.to_string())?,
            grass: probe == Probe::Grass
                && dds.width.checked_mul(2) == Some(dds.height)
                && is_complex_grass(bytes).map_err(|e| e.to_string())?,
        })
    })
    .map_err(|_| "Could not read the texture.")?
}

#[derive(Serialize, Deserialize)]
struct Cached {
    stamp: Stamp,
    head: Head,
    #[serde(skip)]
    used: bool,
}

type ByPath = HashMap<String, Cached>;
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    roots: HashMap<PathBuf, [ByPath; 3]>,
}

impl Cache {
    fn paths(&mut self, root: &Path, probe: Probe) -> &mut ByPath {
        if !self.roots.contains_key(root) {
            self.roots.insert(root.to_owned(), Default::default());
        }
        let [none, complex, grass] = self.roots.get_mut(root).unwrap();
        match probe {
            Probe::None => none,
            Probe::Complex => complex,
            Probe::Grass => grass,
        }
    }
}

pub struct Heads {
    file: PathBuf,
    cache: Mutex<Cache>,
}

impl Heads {
    pub fn open(file: &Path) -> Heads {
        let cache = fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
            .filter(|cache| cache.version == VERSION)
            .unwrap_or_else(|| Cache {
                version: VERSION,
                roots: HashMap::new(),
            });
        Heads {
            file: file.to_owned(),
            cache: Mutex::new(cache),
        }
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
        if let Some(hit) = self
            .cache
            .lock()
            .unwrap()
            .paths(&place.root, probe)
            .get_mut(path)
            .filter(|entry| entry.stamp == stamp)
        {
            hit.used = true;
            return Ok(hit.head.clone());
        }
        let bytes = files.bytes(&file, place.in_archive, path, stamp)?;
        let head = head(&bytes, probe)?;
        let mut cache = self.cache.lock().unwrap();
        let paths = cache.paths(&place.root, probe);
        let entry = Cached {
            stamp,
            head: head.clone(),
            used: true,
        };
        if let Some(old) = paths.get_mut(path) {
            *old = entry;
        } else {
            paths.insert(path.to_owned(), entry);
        }
        Ok(head)
    }

    pub fn save(&self) -> io::Result<()> {
        let mut cache = self.cache.lock().unwrap();
        cache.roots.retain(|_, probes| {
            for paths in probes.iter_mut() {
                paths.retain(|_, entry| entry.used);
            }
            probes.iter().any(|paths| !paths.is_empty())
        });
        write_atomic(&self.file, &serde_json::to_vec(&*cache)?)
    }
}
