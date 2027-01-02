use crate::output::Origin;
use engine::publish::{fold_key, is_reparse_point};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use vfs::bsa::Bsa;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    Here,
    Gone,
    Unknown,
}
#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Keep(&'static str),
    Write,
    Remove,
    Nothing,
}

#[derive(Debug)]
pub(super) struct Now {
    pub excluded: bool,
    pub unread: bool,
    pub winner: bool,
    pub uncertain: bool,
    pub wanted: bool,
    pub current: bool,
}
pub(super) fn decide(old: Option<Source>, n: Now) -> Decision {
    use Decision::*;
    use Source::*;
    match old {
        None if n.winner && n.wanted && !n.excluded && !n.unread => Write,
        None => Nothing,
        _ if n.excluded => Remove,
        _ if n.unread => Keep("The texture could not be read."),
        Some(Unknown) => Keep("The earlier source could not be checked."),
        Some(Here) if !n.winner => Keep("The earlier source is still there."),
        Some(Gone) if !n.winner => Remove,
        _ if n.uncertain => Keep("The scan may have missed a use."),
        _ if !n.wanted => Remove,
        _ if n.current => Nothing,
        _ => Write,
    }
}

#[derive(Default)]
pub(super) struct Sources {
    pub enabled: HashSet<PathBuf>,
    enabled_keys: HashSet<String>,
    missing: HashSet<String>,
    roots: HashMap<PathBuf, Option<Source>>,
    folders: HashMap<PathBuf, Option<HashSet<String>>>,
    archives: HashMap<PathBuf, (Bsa, HashMap<String, usize>)>,
}

impl Sources {
    pub fn enable(&mut self, path: &Path) {
        self.enabled.insert(path.to_owned());
        self.enabled_keys.insert(fold_key(&path.to_string_lossy()));
    }

    pub fn mark_missing(&mut self, path: &Path) {
        self.missing.insert(fold_key(&path.to_string_lossy()));
    }

    fn unavailable(&mut self, origin: &Origin, base: &Path) -> Option<Source> {
        if let Some(&status) = self.roots.get(&origin.root) {
            return status;
        }
        let missing = |path: &Path| self.missing.contains(&fold_key(&path.to_string_lossy()));
        let status = if missing(&origin.root) || missing(base) {
            Some(Source::Unknown)
        } else if let Some(folder) = &origin.mod_folder {
            (!self
                .enabled_keys
                .contains(&fold_key(&folder.to_string_lossy())))
            .then_some(Source::Gone)
        } else {
            None
        };
        self.roots.insert(origin.root.clone(), status);
        status
    }

    pub fn old_source(&mut self, origin: &Origin, path: &str) -> Source {
        use Source::*;
        let root = &origin.root;
        let base = if origin.in_archive {
            root.parent().unwrap_or(root)
        } else {
            root
        };
        if let Some(status) = self.unavailable(origin, base) {
            return status;
        }
        let relative = if origin.in_archive {
            let Ok(name) = root.strip_prefix(base) else {
                return Unknown;
            };
            name
        } else {
            Path::new(path)
        };
        let mut at = base.to_owned();
        let mut components = relative.iter().peekable();
        while let Some(part) = components.next() {
            let Some(names) = self.listing(&at) else {
                return Unknown;
            };
            if at == base && names.is_empty() {
                return Unknown;
            }
            at.push(part);
            match fs::symlink_metadata(&at) {
                Ok(m) if is_reparse_point(&m) => return Unknown,
                Ok(m) if components.peek().is_some() && m.is_dir() => continue,
                Ok(m) if components.peek().is_none() && m.is_file() => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return if !names.contains(&fold_key(&part.to_string_lossy())) {
                        Gone
                    } else {
                        Unknown
                    };
                }
                _ => return Unknown,
            }
            if !origin.in_archive {
                return if File::open(&at).is_ok() {
                    Here
                } else {
                    Unknown
                };
            }
            if !self.archives.contains_key(root) {
                let Ok(mut bsa) = Bsa::open(root) else {
                    return Unknown;
                };
                let index = bsa
                    .entries
                    .iter_mut()
                    .enumerate()
                    .map(|(i, e)| (std::mem::take(&mut e.norm), i))
                    .collect();
                self.archives.insert(root.clone(), (bsa, index));
            }
            let (bsa, index) = &self.archives[root];
            return match index.get(path) {
                None => Gone,
                Some(&i) if bsa.read(&bsa.entries[i]).is_ok() => Here,
                _ => Unknown,
            };
        }
        Unknown
    }

    // Read through the last entry before treating an absent name as proof.
    fn listing(&mut self, path: &Path) -> Option<&HashSet<String>> {
        if !self.folders.contains_key(path) {
            let list = || {
                let m = fs::symlink_metadata(path).ok()?;
                if !m.is_dir() || is_reparse_point(&m) {
                    return None;
                }
                fs::read_dir(path)
                    .ok()?
                    .map(|item| Some(fold_key(&item.ok()?.file_name().to_string_lossy())))
                    .collect()
            };
            self.folders.insert(path.to_owned(), list());
        }
        self.folders[path].as_ref()
    }
}

#[test]
fn decide_takes_the_first_row() {
    use Decision::*;
    use Source::*;
    for old in [None, Some(Here), Some(Gone), Some(Unknown)] {
        for bits in 0..64 {
            let n = Now {
                excluded: bits & 1 != 0,
                unread: bits & 2 != 0,
                winner: bits & 4 != 0,
                uncertain: bits & 8 != 0,
                wanted: bits & 16 != 0,
                current: bits & 32 != 0,
            };
            let write = if n.wanted && !n.current {
                Write
            } else {
                Nothing
            };
            let expected = [
                (
                    old.is_none(),
                    if n.excluded || n.unread || !n.winner || !n.wanted {
                        Nothing
                    } else {
                        Write
                    },
                ),
                (n.excluded, Remove),
                (n.unread, Keep("The texture could not be read.")),
                (
                    old == Some(Unknown),
                    Keep("The earlier source could not be checked."),
                ),
                (
                    !n.winner && old == Some(Here),
                    Keep("The earlier source is still there."),
                ),
                (!n.winner && old == Some(Gone), Remove),
                (n.uncertain, Keep("The scan may have missed a use.")),
                (!n.wanted, Remove),
                (true, write),
            ]
            .into_iter()
            .find(|r| r.0)
            .unwrap()
            .1;
            assert_eq!(decide(old, n), expected, "{old:?} {bits}");
        }
    }
}
