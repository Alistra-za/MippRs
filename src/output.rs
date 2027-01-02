use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use engine::policy::SourceStamp;
use engine::publish::{
    is_reparse_point, observe, publish, remove_if, sha256_hex, Claim, Observation, Outcome,
    Removed, Written,
};
use modscan::mo2::Instance;
use serde::{Deserialize, Serialize};

use crate::files::Stamp;

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Origin {
    pub root: PathBuf,
    pub in_archive: bool,
    pub mod_folder: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub sha256: String,
    pub size: u64,
    pub mtime: u64,
    pub source: Origin,
    pub source_stamp: Stamp,
    pub key: String,
    pub mips: bool,
    pub resized: bool,
    pub compressed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Put {
    Written,
    Same,
    Foreign(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gone {
    Removed,
    Foreign(String),
    Kept { at: PathBuf, why: String },
}

const RECORD: &str = "mippr-record.json";
const TEMP: &str = "mippr-record.json.tmp";
const JOURNAL: &str = "mippr-journal.jsonl";
const INTERRUPTED: &str = "MippRs was interrupted here. This may be a file of yours.";

type Files = HashMap<String, Entry>;

#[derive(Serialize, Deserialize)]
struct Record {
    version: u32,
    instance: PathBuf,
    profile: String,
    accepted_gaps: BTreeSet<String>,
    files: RwLock<Files>,
}

fn error(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn metadata(path: &Path) -> Result<Option<Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(path, e)),
    }
}

fn plain_file(path: &Path) -> Result<bool, String> {
    match metadata(path)? {
        None => Ok(false),
        Some(m) if m.is_file() && !is_reparse_point(&m) => Ok(true),
        _ => Err(error(path, "This must be a regular file, with no link.")),
    }
}

// Resolve the existing part even when the last folders have yet to be made.
fn resolved(path: &Path) -> Result<PathBuf, String> {
    let full = std::path::absolute(path).map_err(|e| error(path, e))?;
    for parent in full.ancestors() {
        if metadata(parent)?.is_some() {
            let dir = fs::canonicalize(parent).map_err(|e| error(parent, e))?;
            return Ok(dir.join(full.strip_prefix(parent).unwrap()));
        }
    }
    Err(error(path, "The drive could not be found."))
}

fn folder_key(path: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        resolved(path)?.to_string_lossy().to_lowercase(),
    ))
}

fn load(dir: &Path, inst: &Instance) -> Result<(PathBuf, Record), String> {
    if dir.as_os_str().to_string_lossy().trim().is_empty() {
        return Err("Choose an output folder.".into());
    }
    let dir = resolved(dir)?;
    let out = PathBuf::from(dir.to_string_lossy().to_lowercase());
    let mods = folder_key(&inst.mods)?;
    if mods.starts_with(&out) {
        return Err("Choose a folder other than the mods folder or one above it.".into());
    }
    let game = inst
        .game_data
        .parent()
        .ok_or("The game folder is missing.")?;
    if out.starts_with(folder_key(game)?) || out.starts_with(folder_key(&inst.game_data)?) {
        return Err("Choose an output folder outside the game folder.".into());
    }
    if out.starts_with(folder_key(&inst.overwrite)?) {
        return Err("Choose an output folder outside the overwrite folder.".into());
    }
    if out
        .strip_prefix(&mods)
        .is_ok_and(|p| p.components().count() > 1)
    {
        return Err("Choose a folder outside the other mod.".into());
    }
    let path = dir.join(RECORD);
    let instance = resolved(&inst.root)?;
    let record = if plain_file(&path)? {
        let bytes = fs::read(&path).map_err(|e| error(&path, e))?;
        let record: Record = serde_json::from_slice(&bytes).map_err(|e| error(&path, e))?;
        if record.version != 1 {
            return Err(error(&path, "This record has an unknown version."));
        }
        if record.instance != instance {
            return Err("This output belongs to another Mod Organizer instance.".into());
        }
        if record.profile != inst.profile {
            return Err("This output belongs to another profile.".into());
        }
        for name in record.files.read().unwrap().keys() {
            if !valid_path(name) {
                return Err(error(&path, format!("Invalid texture path: {name}")));
            }
        }
        record
    } else {
        if metadata(&dir)?.is_some() {
            for item in fs::read_dir(&dir).map_err(|e| error(&dir, e))? {
                let item = item.map_err(|e| error(&dir, e))?;
                let name = item.file_name();
                if !(name.eq_ignore_ascii_case("meta.ini") || name.eq_ignore_ascii_case(TEMP))
                    || !plain_file(&item.path())?
                {
                    return Err(
                        "This folder has files but no MippRs record. Choose an empty folder."
                            .into(),
                    );
                }
            }
        }
        Record {
            version: 1,
            instance,
            profile: inst.profile.clone(),
            accepted_gaps: BTreeSet::new(),
            files: RwLock::default(),
        }
    };
    Ok((dir, record))
}

pub fn check_folder(out: &Path, inst: &Instance) -> Result<(), String> {
    load(out, inst).map(|_| ())
}

fn valid_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("textures/") else {
        return false;
    };
    rest.split('/').all(|part| {
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.chars().any(|c| c < ' ' || r#"\:<>"|?*"#.contains(c))
        {
            return false;
        }
        let stem = part.split('.').next().unwrap().trim_end_matches(' ');
        if ["con", "prn", "aux", "nul", "conin$", "conout$"]
            .iter()
            .any(|s| stem.eq_ignore_ascii_case(s))
        {
            return false;
        }
        !stem.split_at_checked(3).is_some_and(|(prefix, n)| {
            (prefix.eq_ignore_ascii_case("com") || prefix.eq_ignore_ascii_case("lpt"))
                && matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        })
    })
}

pub fn safe_path(path: &str) -> Option<PathBuf> {
    valid_path(path).then(|| path.split('/').collect())
}

enum Destination {
    File(PathBuf, Option<Metadata>),
    Foreign(&'static str),
}

fn destination(dir: &Path, path: &str) -> Result<Destination, String> {
    if !valid_path(path) {
        return Ok(Destination::Foreign("invalid texture path"));
    }
    let mut at = PathBuf::with_capacity(dir.as_os_str().len() + path.len() + 1);
    at.push(dir);
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let m = metadata(&at)?;
        if parts.peek().is_none() {
            if m.as_ref()
                .is_some_and(|m| is_reparse_point(m) || !m.is_file())
            {
                return Ok(Destination::Foreign("the file is a link or folder"));
            }
            return Ok(Destination::File(at, m));
        }
        if m.as_ref().is_some_and(is_reparse_point) {
            return Ok(Destination::Foreign("a folder on the way is a link"));
        }
    }
    unreachable!()
}

fn observed(at: &Path) -> Result<Option<String>, String> {
    match observe(at) {
        Observation::Present { sha256 } => Ok(Some(sha256)),
        Observation::Absent => Ok(None),
        Observation::Unreadable(e) => Err(error(at, e)),
    }
}

fn write_record(dir: &Path, record: &Record) -> Result<(), String> {
    let temp = dir.join(TEMP);
    let path = dir.join(RECORD);
    plain_file(&path)?;
    // A leftover name might be a hard link to somebody else's file.
    if plain_file(&temp)? {
        fs::remove_file(&temp).map_err(|e| error(&temp, e))?;
    }
    let file = File::create_new(&temp).map_err(|e| error(&temp, e))?;
    let mut writer = BufWriter::new(file);
    serde_json::to_writer(&mut writer, record).map_err(|e| error(&temp, e))?;
    writer
        .flush()
        .and_then(|_| writer.get_ref().sync_all())
        .map_err(|e| error(&temp, e))?;
    drop(writer);
    hook("before rename", &temp);
    fs::rename(&temp, &path).map_err(|e| error(&path, e))?;
    hook("renamed", &path);
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Line<P, E, H> {
    path: P,
    #[serde(flatten)]
    action: Action<E, H>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "lowercase")]
enum Action<E, H> {
    Start { entry: E, before: Option<H> },
    Done { mtime: u64 },
    Removing { hash: H },
    Removed,
    Void,
}

struct Journal {
    file: File,
    buffer: Vec<u8>,
    failed: bool,
    active: HashSet<String>,
}

impl Journal {
    fn append(&mut self, path: &str, action: Action<&Entry, &str>) -> Result<(), String> {
        if self.failed {
            return Err("The MippRs journal could not be written.".into());
        }
        self.buffer.clear();
        serde_json::to_writer(&mut self.buffer, &Line { path, action })
            .map_err(|e| e.to_string())?;
        self.buffer.push(b'\n');
        // An incomplete line must stay last, and a failed journal must survive save.
        self.failed = true;
        self.file
            .write_all(&self.buffer)
            .and_then(|_| self.file.sync_data())
            .map_err(|e| format!("{JOURNAL}: {e}"))?;
        self.failed = false;
        Ok(())
    }
}

type Notices = Vec<(PathBuf, &'static str)>;

fn list_leftovers(dir: &Path, notices: &mut Notices) -> Result<(), String> {
    if metadata(dir)?.is_none() {
        return Ok(());
    }
    for item in fs::read_dir(dir).map_err(|e| error(dir, e))? {
        let item = item.map_err(|e| error(dir, e))?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with(".sdc-") && name.ends_with(".tmp")) || name.contains(".kept-") {
            notices.push((item.path(), INTERRUPTED));
        }
    }
    Ok(())
}

fn replay(dir: &Path, journal: &Path, files: &mut Files) -> Result<Notices, String> {
    let mut pending = HashMap::new();
    let mut reader = BufReader::new(File::open(journal).map_err(|e| error(journal, e))?);
    let mut buf = Vec::new();
    let invalid = || error(journal, "The journal has a broken step.");
    loop {
        buf.clear();
        reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| error(journal, e))?;
        if !buf.ends_with(b"\n") {
            break;
        }
        let Line { path, action }: Line<String, Box<Entry>, String> =
            serde_json::from_slice(&buf).map_err(|e| error(journal, e))?;
        if !valid_path(&path) {
            return Err(error(journal, format!("Invalid texture path: {path}")));
        }
        match action {
            Action::Start { .. } | Action::Removing { .. } => {
                if pending.insert(path, action).is_some() {
                    return Err(invalid());
                }
            }
            Action::Done { mtime } => {
                let Some(Action::Start { mut entry, .. }) = pending.remove(&path) else {
                    return Err(invalid());
                };
                entry.mtime = mtime;
                files.insert(path, *entry);
            }
            Action::Removed => {
                if !matches!(pending.remove(&path), Some(Action::Removing { .. })) {
                    return Err(invalid());
                }
                files.remove(&path);
            }
            Action::Void => {
                pending.remove(&path).ok_or_else(invalid)?;
            }
        }
    }
    let mut notices = Vec::new();
    let mut listed = HashSet::new();
    for (path, action) in pending {
        let file = match destination(dir, &path)? {
            Destination::Foreign(why) => return Err(format!("{path}: {why}")),
            Destination::File(at, _) => at,
        };
        let parent = file.parent().unwrap();
        if listed.insert(parent.to_owned()) {
            list_leftovers(parent, &mut notices)?;
        }
        let now = observed(&file)?;
        match action {
            Action::Start { entry, .. } if now.as_ref() == Some(&entry.sha256) => {
                files.insert(path, *entry);
            }
            Action::Start {
                before: Some(old), ..
            }
            | Action::Removing { hash: old }
                if now.as_ref() == Some(&old) => {}
            _ => {
                files.remove(&path);
            }
        }
    }
    Ok(notices)
}

pub struct Output {
    dir: PathBuf,
    record: Record,
    journal: Mutex<Journal>,
    steps: RwLock<()>,
    interrupted: Notices,
}

impl Output {
    pub fn open(dir: &Path, inst: &Instance) -> Result<Output, String> {
        let (dir, mut record) = load(dir, inst)?;
        let path = dir.join(JOURNAL);
        let existing = plain_file(&path)?;
        let interrupted = if existing {
            replay(&dir, &path, record.files.get_mut().unwrap())?
        } else {
            Vec::new()
        };
        fs::create_dir_all(&dir).map_err(|e| error(&dir, e))?;
        write_record(&dir, &record)?;
        if existing {
            fs::remove_file(&path).map_err(|e| error(&path, e))?;
        }
        let file = File::options()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(&path)
            .map_err(|e| error(&path, e))?;
        Ok(Self {
            dir,
            record,
            journal: Mutex::new(Journal {
                file,
                buffer: Vec::new(),
                failed: false,
                active: HashSet::new(),
            }),
            steps: RwLock::new(()),
            interrupted,
        })
    }

    pub fn interrupted(&self) -> &[(PathBuf, &'static str)] {
        &self.interrupted
    }

    pub fn accepted_gaps(&self) -> &BTreeSet<String> {
        &self.record.accepted_gaps
    }

    pub fn accept_gaps(&mut self, gaps: BTreeSet<String>) {
        self.record.accepted_gaps = gaps;
    }

    pub fn entries(&self) -> Vec<(String, Entry)> {
        self.record
            .files
            .read()
            .unwrap()
            .iter()
            .map(|(p, e)| (p.clone(), e.clone()))
            .collect()
    }

    pub fn current(&self, path: &str, source: &Origin, stamp: &Stamp, key: &str) -> bool {
        let files = self.record.files.read().unwrap();
        let Some(entry) = files.get(path) else {
            return false;
        };
        if &entry.source != source || &entry.source_stamp != stamp || entry.key != key {
            return false;
        }
        let Ok(Destination::File(at, Some(meta))) = destination(&self.dir, path) else {
            return false;
        };
        meta.len() == entry.size
            && ((entry.mtime != 0
                && SourceStamp::of_metadata(&meta).is_some_and(|s| s.mtime_ns == entry.mtime))
                || matches!(observe(&at),Observation::Present{sha256} if sha256 == entry.sha256))
    }

    pub fn save(&self) -> Result<(), String> {
        let _save = self.steps.write().unwrap();
        let mut journal = self.journal.lock().unwrap();
        // With all steps stopped, an unfinished one needs replay on the next open.
        if !journal.active.is_empty() {
            return Err("A file operation was interrupted. Please press Start again.".into());
        }
        if journal.failed {
            return Err("The MippRs journal could not be written.".into());
        }
        write_record(&self.dir, &self.record)?;
        hook("before truncate", &self.dir);
        journal
            .file
            .set_len(0)
            .and_then(|_| journal.file.rewind())
            .and_then(|_| journal.file.sync_all())
            .map_err(|e| error(&self.dir.join(JOURNAL), e))
    }

    fn begin(
        &self,
        path: &str,
        at: &Path,
        action: Action<&Entry, &str>,
    ) -> Result<Option<&'static str>, String> {
        let point = if matches!(action, Action::Start { .. }) {
            "start"
        } else {
            "removing"
        };
        {
            let mut journal = self.journal.lock().unwrap();
            // The journal pairs each finish with the last start at this path.
            if !journal.active.insert(path.to_owned()) {
                return Err(format!("{path}: MippRs is already working on this file."));
            }
            journal.append(path, action)?;
        }
        hook(point, at);
        let checked = destination(&self.dir, path);
        if !matches!(checked, Ok(Destination::File(..))) {
            self.void(path)?;
        }
        match checked? {
            Destination::File(..) => Ok(None),
            Destination::Foreign(why) => Ok(Some(why)),
        }
    }

    fn void(&self, path: &str) -> Result<(), String> {
        let mut journal = self.journal.lock().unwrap();
        journal.active.remove(path);
        journal.append(path, Action::Void)
    }

    fn commit(&self, path: &str, entry: Option<Entry>) -> Result<(), String> {
        let mut journal = self.journal.lock().unwrap();
        let key = journal.active.take(path).unwrap();
        if let Some(entry) = entry {
            journal.append(path, Action::Done { mtime: entry.mtime })?;
            self.record.files.write().unwrap().insert(key, entry);
        } else {
            journal.append(path, Action::Removed)?;
            self.record.files.write().unwrap().remove(path);
        }
        Ok(())
    }

    fn ours(&self, path: &str, hash: &str) -> bool {
        self.record
            .files
            .read()
            .unwrap()
            .get(path)
            .is_some_and(|e| e.sha256 == hash)
    }

    pub fn put(&self, path: &str, bytes: &[u8], mut entry: Entry) -> Result<Put, String> {
        let _step = self.steps.read().unwrap();
        let at = match destination(&self.dir, path)? {
            Destination::Foreign(why) => return Ok(Put::Foreign(why.into())),
            Destination::File(at, _) => at,
        };
        let before = observed(&at)?;
        if let Some(hash) = &before {
            if !self.ours(path, hash) {
                return Ok(Put::Foreign(
                    "MippRs did not write this file or it has changed.".into(),
                ));
            }
        }
        entry.sha256 = sha256_hex(bytes);
        entry.size = bytes.len() as u64;
        entry.mtime = 0;
        hook("before start", &at);
        let start = Action::Start {
            entry: &entry,
            before: before.as_deref(),
        };
        if let Some(why) = self.begin(path, &at, start)? {
            return Ok(Put::Foreign(why.into()));
        }
        let claim = Claim {
            recorded_sha256: before.as_deref(),
            no_clobber: before.is_none(),
            ..Claim::default()
        };
        let first = match &before {
            Some(hash) => Observation::Present {
                sha256: hash.clone(),
            },
            None => Observation::Absent,
        };
        let result = publish(&at, bytes, &claim, Some(first));
        hook("published", &at);
        match result {
            Ok(Outcome::Done { kind, stamp, .. })
                if kind != Written::Adopted || before.is_some() =>
            {
                entry.mtime = stamp.map_or(0, |s| s.mtime_ns);
                self.commit(path, Some(entry))?;
                hook("done", &at);
                Ok(if kind == Written::Adopted {
                    Put::Same
                } else {
                    Put::Written
                })
            }
            other => {
                self.void(path)?;
                match other {
                    Ok(Outcome::NotWritten(n)) => Ok(Put::Foreign(n.to_string())),
                    Ok(Outcome::Done { .. }) => Ok(Put::Foreign("A file appeared here.".into())),
                    Err(e) => Err(e.to_string()),
                }
            }
        }
    }

    pub fn remove(&self, path: &str) -> Result<Gone, String> {
        let _step = self.steps.read().unwrap();
        let at = match destination(&self.dir, path)? {
            Destination::Foreign(why) => return Ok(Gone::Foreign(why.into())),
            Destination::File(at, _) => at,
        };
        let seen = observed(&at)?;
        let present = seen.is_some();
        let hash = match seen {
            Some(hash) if !self.ours(path, &hash) => {
                return Ok(Gone::Foreign(
                    "MippRs did not write this file or it has changed.".into(),
                ))
            }
            Some(hash) => hash,
            None => {
                let files = self.record.files.read().unwrap();
                let Some(old) = files.get(path) else {
                    return Ok(Gone::Removed);
                };
                old.sha256.clone()
            }
        };
        hook("before removing", &at);
        if let Some(why) = self.begin(path, &at, Action::Removing { hash: &hash })? {
            return Ok(Gone::Foreign(why.into()));
        }
        let result = if present {
            remove_if(&at, &hash)
        } else {
            Ok(Removed::Absent)
        };
        hook("deleted", &at);
        if matches!(result, Ok(Removed::Removed | Removed::Absent)) {
            self.commit(path, None)?;
            hook("removed", &at);
            if matches!(result, Ok(Removed::Removed)) {
                self.clean(path)?;
            }
            return Ok(Gone::Removed);
        }
        self.void(path)?;
        let removed = result.map_err(|e| e.to_string())?;
        if let Some(at) = removed.retained() {
            let why = match &removed {
                Removed::Unreadable { error, .. } => error.clone(),
                _ => "The file changed and another file took its place.".into(),
            };
            return Ok(Gone::Kept {
                at: at.to_owned(),
                why,
            });
        }
        Ok(Gone::Foreign("The file changed during removal.".into()))
    }

    fn clean(&self, mut path: &str) -> Result<(), String> {
        while let Some((parent, _)) = path.rsplit_once('/') {
            if parent == "textures" {
                break;
            }
            let Destination::File(at, _) = destination(&self.dir, path)? else {
                break;
            };
            let folder = at.parent().unwrap();
            match fs::remove_dir(folder) {
                Ok(()) => path = parent,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
                    ) =>
                {
                    break
                }
                Err(e) => return Err(error(folder, e)),
            }
        }
        Ok(())
    }
}

type Hook = (&'static str, Box<dyn FnOnce(&Path)>);
thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

#[doc(hidden)]
pub fn on_step(point: &'static str, action: impl FnOnce(&Path) + 'static) {
    HOOK.set(Some((point, Box::new(action))));
}

fn hook(point: &str, path: &Path) {
    if HOOK.with_borrow(|h| h.as_ref().is_some_and(|(name, _)| *name == point)) {
        let (_, action) = HOOK.take().unwrap();
        action(path);
    }
}
