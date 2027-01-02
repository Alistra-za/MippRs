use super::{
    batch,
    decide::{decide, Decision, Now, Source, Sources},
    guarded,
    scan::Scan,
    Control, Host, Report,
};
use crate::{
    facts::{Found, Place, Probe},
    files::{Files, Head, Heads, Stamp},
    output::{Entry, Origin, Output},
    rules::{self, Edit, Fact},
    settings::{Settings, Type},
    work::{self, Job, NormalId},
};
use engine::policy::SourceStamp;
use rayon::prelude::*;
use std::collections::HashMap;

pub(super) struct Write {
    pub path: String,
    pub place: Place,
    pub bytes: u64,
    pub memory: u64,
    pub result: u64,
    pub entry: Entry,
    pub normal: Option<NormalId>,
    pub job: Job,
    pub previous: bool,
}
#[derive(Default)]
pub(super) struct Plan {
    pub writes: Vec<Write>,
    pub remove: Vec<String>,
    pub bytes: u64,
}

struct Header {
    stamp: Stamp,
    bytes: u64,
    head: Option<Head>,
}
fn excluded(f: &Fact, s: &Settings) -> bool {
    f.pbr && !s.pbr || !s.complex && f.types.contains(&Type::Complex)
}

fn read_headers(
    host: &Host,
    c: &Control,
    s: &Settings,
    files: &Files,
    scan: &mut Scan,
    report: &mut Report,
) -> Result<Vec<Option<Header>>, String> {
    let cache = Heads::open(&host.data.join("heads.json"));
    let count = scan.found.len();
    let mut headers: Vec<_> = (0..count).map(|_| None).collect();
    let mut queue = Vec::new();
    c.phase("Reading texture headers", 0, count);
    let mut file = std::path::PathBuf::new();
    for (i, t) in scan.found.iter().enumerate() {
        c.check()?;
        if !t.fact.named || excluded(&t.fact, s) {
            continue;
        }
        let path = &t.fact.path;
        let stamp = if t.place.in_archive {
            SourceStamp::of(&t.place.root)
        } else {
            file.clear();
            file.push(&t.place.root);
            file.push(path);
            SourceStamp::of(&file)
        };
        let Some(stamp) = stamp else {
            report.error(path, "Could not read the file size or date.");
            continue;
        };
        let stamp = Stamp {
            size: stamp.size,
            mtime: stamp.mtime_ns,
        };
        let bytes = if t.place.in_archive {
            let Some(&bytes) = scan.archived.get(path) else {
                report.error(path, "Could not read the texture size in the archive.");
                continue;
            };
            bytes
        } else {
            stamp.size
        };
        // Even BC1 takes at least half a byte per pixel. A grass probe adds 20 per pixel.
        let cost = if t.probe == Probe::Grass {
            bytes.saturating_mul(41)
        } else {
            bytes
        };
        queue.push((i, stamp, bytes, cost));
    }
    let mut pending = queue.as_slice();
    let mut results = Vec::new();
    while !pending.is_empty() {
        c.check()?;
        c.phase(
            "Reading texture headers",
            queue.len() - pending.len(),
            queue.len(),
        );
        let (group, rest) = pending.split_at(batch(pending, |t| t.3));
        group
            .par_iter()
            .map(|&(i, ..)| {
                let t = &scan.found[i];
                guarded(
                    || cache.get(files, &t.place, &t.fact.path, t.probe),
                    "Could not read this texture.",
                )
            })
            .collect_into_vec(&mut results);
        for (&(i, stamp, bytes, _), result) in group.iter().zip(results.drain(..)) {
            let f = &mut scan.found[i].fact;
            let head = match result {
                Ok(head) => {
                    if head.complex {
                        f.types.remove(&Type::Shine);
                        f.types.insert(Type::Complex);
                        if f.primary == Some(Type::Shine) {
                            f.primary = Some(Type::Complex);
                        }
                    }
                    if !excluded(f, s) {
                        f.levels = head.levels.clone();
                        f.cube = head.cube;
                        f.block = head.block;
                        f.compressible = head.compressible;
                        f.mips_possible = head.mips_possible;
                        f.complex_grass = head.grass;
                    }
                    Some(head)
                }
                Err(e) => {
                    report.error(&f.path, &e);
                    None
                }
            };
            headers[i] = Some(Header { stamp, bytes, head });
        }
        pending = rest;
    }
    c.phase("Reading texture headers", queue.len(), queue.len());
    cache
        .save()
        .map_err(|e| format!("Could not save the texture headers. {e}"))?;
    Ok(headers)
}

fn parts(s: &mut Settings, c: &Control, entries: &[(String, Entry)]) -> Result<(), String> {
    for (switch, name, used) in [
        (&mut s.mips, "mipmaps", entries.iter().any(|(_, e)| e.mips)),
        (
            &mut s.resize,
            "smaller textures",
            entries.iter().any(|(_, e)| e.resized),
        ),
        (
            &mut s.compress,
            "compressed textures",
            entries.iter().any(|(_, e)| e.compressed),
        ),
    ] {
        if !*switch && used {
            *switch = c.ask(
                format!("This removes the {name} from your last run. Keep them too?"),
                &["Keep", "Remove", "Cancel"],
            )? == 0;
        }
    }
    Ok(())
}

struct Inputs<'a> {
    found: &'a [Found],
    headers: &'a [Option<Header>],
    by_name: HashMap<&'a str, usize>,
    settings: &'a Settings,
}
impl Inputs<'_> {
    fn prepare(
        &self,
        i: usize,
        f: &Fact,
        edit: &Edit,
        sources: &Sources,
        previous: bool,
    ) -> Result<Write, String> {
        let t = &self.found[i];
        let h = self.headers[i]
            .as_ref()
            .ok_or("Could not read the texture.")?;
        let head = h.head.as_ref().ok_or("Could not read the texture.")?;
        let job = Job::new(
            edit,
            f.primary.unwrap_or(Type::Colour),
            t.make,
            f.alpha,
            self.settings.quality,
        )?;
        let mut normal = None;
        let mut normal_size = None;
        if job.mips.is_some_and(|m| m.bake) {
            let path = t.normal.as_ref().ok_or("Could not find the normal map.")?;
            let &n = self
                .by_name
                .get(path.as_str())
                .ok_or("Could not find the normal map.")?;
            let info = self.headers[n]
                .as_ref()
                .ok_or_else(|| format!("Could not read {path}."))?;
            normal = Some(NormalId {
                path: path.clone(),
                place: self.found[n].place.clone(),
                stamp: info.stamp,
            });
            normal_size = info.head.as_ref().map(|head| (head, info.bytes));
        }
        let place = &t.place;
        let folder = if place.in_archive {
            place.root.parent()
        } else {
            Some(place.root.as_path())
        };
        let source = Origin {
            root: place.root.clone(),
            in_archive: place.in_archive,
            mod_folder: folder
                .filter(|dir| sources.enabled.contains(*dir))
                .map(|dir| dir.to_owned()),
        };
        let entry = Entry {
            sha256: String::new(),
            size: 0,
            mtime: 0,
            source,
            source_stamp: h.stamp,
            key: job.key(normal.as_ref()),
            mips: job.mips.is_some(),
            resized: job.to.is_some(),
            compressed: job.compress,
        };
        // Let the editor handle a readable but invalid normal map. Its size in memory is unknown.
        let memory = if normal.is_some() && normal_size.is_none() {
            u64::MAX
        } else {
            work::memory(head, h.bytes, normal_size, &job)
        };
        Ok(Write {
            path: f.path.clone(),
            place: place.clone(),
            bytes: h.bytes,
            memory,
            result: work::result_bytes(head, &job),
            entry,
            normal,
            job,
            previous,
        })
    }
}

fn old(sources: &mut Sources, e: &Entry, path: &str, excluded: bool) -> Source {
    if excluded {
        return Source::Unknown;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sources.old_source(&e.source, path)
    }))
    .unwrap_or(Source::Unknown)
}

pub(super) fn build(
    host: &Host,
    c: &Control,
    s: &mut Settings,
    files: &Files,
    out: &Output,
    mut scan: Scan,
    report: &mut Report,
) -> Result<Plan, String> {
    let headers = read_headers(host, c, s, files, &mut scan, report)?;
    let entries = out.entries();
    parts(s, c, &entries)?;
    let facts: Vec<_> = scan
        .found
        .iter_mut()
        .map(|t| std::mem::replace(&mut t.fact, Fact::unread()))
        .collect();
    let edits = rules::plan(s, &facts).map_err(|bad| bad.message)?;
    let mut previous: HashMap<_, _> = entries.into_iter().collect();
    let inputs = Inputs {
        found: &scan.found,
        headers: &headers,
        by_name: facts
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.as_str(), i))
            .collect(),
        settings: s,
    };
    let mut plan = Plan::default();
    for (i, (f, edit)) in facts.iter().zip(&edits).enumerate() {
        c.check()?;
        let path = &f.path;
        for skip in &edit.skips {
            report.line(skip.text(), path);
        }
        let before = previous.remove(path);
        let excluded = excluded(f, s);
        let source = before
            .as_ref()
            .map(|e| old(&mut scan.sources, e, path, excluded));
        let mut unread =
            f.named && !excluded && headers[i].as_ref().is_none_or(|h| h.head.is_none());
        let mut current = false;
        let mut write = None;
        if edit.changes() {
            match guarded(
                || inputs.prepare(i, f, edit, &scan.sources, before.is_some()),
                "Could not plan this texture.",
            ) {
                Ok(w) => {
                    let e = &w.entry;
                    current = out.current(path, &e.source, &e.source_stamp, &e.key);
                    write = Some(w);
                }
                Err(e) => {
                    report.error(path, &e);
                    unread = true;
                }
            }
        }
        let now = Now {
            excluded,
            unread,
            winner: true,
            uncertain: !scan.gaps.is_empty() && (!f.named || f.primary.is_none()),
            wanted: edit.changes(),
            current,
        };
        match decide(source, now) {
            Decision::Keep(reason) => report.kept(path, &s.output.join(path), reason),
            Decision::Remove => plan.remove.push(path.clone()),
            Decision::Write => {
                let w = write.unwrap();
                plan.bytes = plan.bytes.saturating_add(w.result);
                plan.writes.push(w);
            }
            Decision::Nothing if current => report.current += 1,
            Decision::Nothing => {}
        }
    }
    for path in &scan.excluded {
        report.line("Archives are switched off", path);
    }
    for (path, e) in previous {
        c.check()?;
        let now = Now {
            excluded: scan.excluded.contains(&path)
                || (!s.advanced.include_bsa && e.source.in_archive),
            unread: false,
            winner: false,
            uncertain: false,
            wanted: false,
            current: false,
        };
        match decide(Some(old(&mut scan.sources, &e, &path, now.excluded)), now) {
            Decision::Keep(reason) => report.kept(&path, &s.output.join(&path), reason),
            Decision::Remove => plan.remove.push(path),
            _ => unreachable!(),
        }
    }
    plan.writes
        .sort_unstable_by_key(|w| std::cmp::Reverse(w.memory));
    Ok(plan)
}
