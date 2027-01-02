use super::{
    batch,
    decide::{decide, Decision, Now, Source, Sources},
    guarded,
    scan::Scan,
    Control, Report,
};
use crate::{
    facts::{Found, Make, Place, Probe},
    files::{Files, Head, Heads, Stamp, NOT_ORDINARY},
    output::{Entry, Origin, Output},
    rules::{self, Edit, Fact},
    settings::{Family, Settings, Type},
    work::{self, Job, NormalId},
};
use engine::policy::SourceStamp;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) struct Write {
    pub family: Family,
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

pub(super) struct Header {
    stamp: Stamp,
    bytes: u64,
    head: Result<Head, String>,
}

fn archive_stamps(
    found: &[Found],
    mut stat: impl FnMut(&Path) -> Option<SourceStamp>,
) -> HashMap<&Path, Option<SourceStamp>> {
    let mut stamps = HashMap::new();
    for t in found.iter().filter(|t| t.place.in_archive && t.fact.named) {
        stamps
            .entry(t.place.root.as_path())
            .or_insert_with(|| stat(&t.place.root));
    }
    stamps
}

pub(super) fn read_headers(
    cache: &Heads,
    c: &Control,
    s: &Settings,
    files: &Files,
    scan: &Scan,
) -> Result<Vec<Option<Header>>, String> {
    let found = &scan.found;
    let total = found.len();
    let progress = |done| {
        c.phase(
            "Reading texture headers",
            scan.checked + done,
            scan.checked + total,
        )
    };
    progress(0);
    let stamps = archive_stamps(found, |path| {
        if c.stopped() {
            None
        } else {
            SourceStamp::of(path)
        }
    });
    c.check()?;
    let mut headers: Vec<_> = (0..total).map(|_| None).collect();
    let mut whole = Vec::new();
    let mut results = Vec::new();
    let mut done = 0;
    for chunk in found.chunks(2048) {
        c.check()?;
        chunk
            .par_iter()
            .with_min_len(16)
            .map_init(PathBuf::new, |file, t| {
                if c.stopped() || !t.fact.named || t.fact.excluded(s).is_some() {
                    return None;
                }
                let path = &t.fact.path;
                let (source, bytes) = if t.place.in_archive {
                    (stamps[t.place.root.as_path()]?, *scan.archived.get(path)?)
                } else {
                    file.clear();
                    file.push(&t.place.root);
                    file.push(path);
                    let stamp = SourceStamp::of(file)?;
                    (stamp, stamp.size)
                };
                let stamp = Stamp {
                    size: source.size,
                    mtime: source.mtime_ns,
                };
                let head = match cache.lookup(&t.place, path, t.probe, stamp) {
                    Some(hit) => Some(Ok(hit)),
                    None if t.place.in_archive || t.probe == Probe::Grass => None,
                    None => Some(guarded(
                        || cache.read_at(files, &t.place, path, t.probe, file, stamp),
                        "Could not read this texture.",
                    )),
                };
                Some((stamp, bytes, head))
            })
            .collect_into_vec(&mut results);
        c.check()?;
        for result in results.drain(..) {
            if let Some((stamp, bytes, head)) = result {
                if let Some(head) = head {
                    headers[done] = Some(Header { stamp, bytes, head });
                } else {
                    whole.push((done, stamp, bytes));
                }
            }
            done += 1;
        }
        progress(done - whole.len());
    }
    let mut pending = whole.as_slice();
    let mut reads = Vec::new();
    while !pending.is_empty() {
        c.check()?;
        let n = batch(pending, |&(i, _, bytes)| {
            // Even BC1 takes at least half a byte per pixel. A grass probe adds 20 per pixel.
            if found[i].probe == Probe::Grass {
                bytes.saturating_mul(41)
            } else {
                bytes
            }
        });
        let (group, rest) = pending.split_at(n);
        group
            .par_iter()
            .map(|&(i, stamp, bytes)| {
                let t = &found[i];
                let path = &t.fact.path;
                let file = crate::files::source_path(&t.place, path);
                let head = guarded(
                    || cache.read_at(files, &t.place, path, t.probe, &file, stamp),
                    "Could not read this texture.",
                );
                Header { stamp, bytes, head }
            })
            .collect_into_vec(&mut reads);
        for (&(i, _, _), header) in group.iter().zip(reads.drain(..)) {
            headers[i] = Some(header);
        }
        pending = rest;
        progress(total - pending.len());
    }
    c.check()?;
    cache
        .save()
        .map_err(|e| format!("Could not save the texture headers. {e}"))?;
    Ok(headers)
}

fn fill_facts(
    scan: &mut Scan,
    headers: &mut [Option<Header>],
    s: &Settings,
    report: &mut Report,
    previous: &HashMap<String, Entry>,
) {
    for (t, header) in scan.found.iter_mut().zip(headers) {
        let f = &mut t.fact;
        if !f.named || f.excluded(s).is_some() {
            *header = None;
            continue;
        }
        if !f.normal_flow {
            if let Some(reason) = scan.unread_json.get(&f.path) {
                *header = None;
                report.error(&f.path, reason);
                continue;
            }
        }
        let Some(h) = header else {
            let reason = if t.place.in_archive && !scan.archived.contains_key(&f.path) {
                "Could not read the texture size in the archive."
            } else {
                "Could not read the file size or date."
            };
            report.error(&f.path, reason);
            continue;
        };
        if let Ok(head) = &h.head {
            if head.complex {
                f.types.remove(&Type::Shine);
                f.types.insert(Type::Complex);
                if f.primary == Some(Type::Shine) {
                    f.primary = Some(Type::Complex);
                }
            }
            if f.excluded(s).is_none() {
                f.levels = head.levels.clone();
                f.cube = head.cube;
                f.block = head.block;
                f.compressible = head.compressible;
                f.red_only &= !head.complex;
                if f.red_only {
                    f.grey = head.grey;
                    // The output record can still answer the Keep question after a cache reset.
                    if !s.optimise
                        && f.grey.is_none()
                        && previous.get(&f.path).is_some_and(|e| {
                            e.optimised
                                && e.source_stamp == h.stamp
                                && e.source.root == t.place.root
                                && e.source.in_archive == t.place.in_archive
                        })
                    {
                        f.grey = Some(true);
                    }
                }
                f.mips_possible = head.mips_possible;
                f.complex_grass = head.grass;
                if head.grass && (f.types.len() > 1 || t.make.is_none()) {
                    f.one_way = false;
                }
            }
        }
    }
}

fn read_grey(
    c: &Control,
    s: &Settings,
    (files, cache): (&Files, &Heads),
    previous: &HashMap<String, Entry>,
    found: &[Found],
    headers: &mut [Option<Header>],
    facts: &mut [Fact],
) -> Result<(), String> {
    if !s.optimise
        && !previous.values().any(|e| e.optimised)
        && !s
            .rules
            .iter()
            .flat_map(|r| &r.lines)
            .any(|l| l.optimise == Some(true))
    {
        return Ok(());
    }
    let matcher = rules::Matcher::new(&s.rules).map_err(|bad| bad.message)?;
    let mut pending = Vec::new();
    for (i, f) in facts.iter().enumerate() {
        if f.red_only && f.grey.is_none() && !f.levels.is_empty() {
            let header = headers[i].as_ref().unwrap();
            let enabled = s.optimise || previous.get(&f.path).is_some_and(|e| e.optimised);
            if header.head.as_ref().unwrap().can_optimise() && matcher.optimise(f, enabled) {
                let memory = header
                    .bytes
                    .saturating_add(crate::files::strip_bytes(f.levels[0]));
                pending.push((i, header.stamp, memory));
            }
        }
    }
    let total = pending.len();
    if total == 0 {
        return Ok(());
    }
    let mut remaining = pending.as_slice();
    let mut results = Vec::new();
    c.phase("Checking grey maps", 0, total);
    while !remaining.is_empty() {
        c.check()?;
        let n = batch(remaining, |&(_, _, memory)| memory);
        let (group, rest) = remaining.split_at(n);
        group
            .par_iter()
            .map(|&(i, stamp, _)| {
                guarded(
                    || {
                        let source = files.read(&found[i].place, &facts[i].path)?;
                        if source.stamp != stamp {
                            return Err("The texture changed during the run.".into());
                        }
                        crate::files::plain_grey(&source.bytes)
                    },
                    "Could not check the grey map.",
                )
            })
            .collect_into_vec(&mut results);
        for (&(i, _, _), result) in group.iter().zip(results.drain(..)) {
            let f = &mut facts[i];
            match result {
                Ok(grey) => {
                    f.grey = Some(grey);
                    cache.remember_grey(&found[i].place, &f.path, found[i].probe, grey);
                }
                Err(reason) => {
                    f.levels.clear();
                    headers[i].as_mut().unwrap().head = Err(reason);
                }
            }
        }
        remaining = rest;
        c.phase("Checking grey maps", total - remaining.len(), total);
    }
    c.check()?;
    cache
        .save()
        .map_err(|e| format!("Could not save the texture headers. {e}"))
}

fn parts(
    s: &mut Settings,
    c: &Control,
    previous: &HashMap<String, Entry>,
    facts: &mut [Fact],
    mut check_grey: impl FnMut(&Settings, &mut [Fact]) -> Result<(), String>,
) -> Result<Vec<Edit>, String> {
    let plan = |settings: &Settings, facts: &[Fact]| {
        rules::plan(settings, facts).map_err(|bad| bad.message)
    };
    check_grey(s, facts)?;
    let mut edits = plan(s, facts)?;
    if previous.is_empty() {
        return Ok(edits);
    }
    let mut consider = |name: &str,
                        switch: fn(&mut Settings) -> &mut bool,
                        had: fn(&Entry) -> bool,
                        has: fn(&Edit) -> bool|
     -> Result<(), String> {
        if *switch(s) {
            return Ok(());
        }
        let mut lost = facts
            .iter()
            .enumerate()
            .filter(|&(i, fact)| {
                fact.named
                    && fact.excluded(s).is_none()
                    && !fact.levels.is_empty()
                    && !has(&edits[i])
                    && previous.get(&fact.path).is_some_and(had)
            })
            .peekable();
        if lost.peek().is_none() {
            return Ok(());
        }
        let mut trial = s.clone();
        *switch(&mut trial) = true;
        let mut next = plan(&trial, facts)?;
        if lost.any(|(i, _)| has(&next[i]))
            && c.ask(
                format!("This removes the {name} from your last run. Keep them too?"),
                &["Keep", "Remove", "Cancel"],
            )? == 0
        {
            if !s.optimise && trial.optimise {
                // Keep enables Optimise for new candidates too, which can change the next questions.
                check_grey(&trial, facts)?;
                next = plan(&trial, facts)?;
            }
            *s = trial;
            edits = next;
        }
        Ok(())
    };
    consider(
        "optimised grey maps",
        |s| &mut s.optimise,
        |e| e.optimised,
        |e| e.optimise,
    )?;
    consider("mipmaps", |s| &mut s.mips, |e| e.mips, |e| e.mips.is_some())?;
    consider(
        "smaller textures",
        |s| &mut s.resize,
        |e| e.resized,
        |e| e.to.is_some(),
    )?;
    consider(
        "compressed textures",
        |s| &mut s.compress,
        |e| e.compressed,
        |e| e.compress,
    )?;
    Ok(edits)
}

fn make_for(t: &Found, f: &Fact, edit: &Edit) -> Option<Make> {
    // Diffuse and inner layer can share data mips. Keep the old key for compression alone.
    if edit.mips.is_some() && t.make.is_none() && f.types.contains(&Type::Colour) {
        Some(Make::ColourData)
    } else {
        t.make
    }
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
        let head = h.head.as_ref().map_err(String::as_str)?;
        let job = Job::new(
            edit,
            f.primary.unwrap_or(Type::Colour),
            make_for(t, f, edit),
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
            normal_size = info.head.as_ref().ok().map(|head| (head, info.bytes));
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
            optimised: job.optimise,
        };
        // Let the editor handle a readable but invalid normal map. Its size in memory is unknown.
        let memory = if normal.is_some() && normal_size.is_none() {
            u64::MAX
        } else {
            work::memory(head, h.bytes, normal_size, &job)
        };
        Ok(Write {
            family: f.family(),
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
    c: &Control,
    s: &mut Settings,
    mut headers: Vec<Option<Header>>,
    out: &Output,
    mut scan: Scan,
    report: &mut Report,
    (files, cache): (&Files, Heads),
) -> Result<Plan, String> {
    let mut previous: HashMap<_, _> = out.entries().into_iter().collect();
    fill_facts(&mut scan, &mut headers, s, report, &previous);
    let mut facts: Vec<_> = scan
        .found
        .iter_mut()
        .map(|t| std::mem::replace(&mut t.fact, Fact::unread()))
        .collect();
    let mut edits = parts(s, c, &previous, &mut facts, |s, facts| {
        read_grey(
            c,
            s,
            (files, &cache),
            &previous,
            &scan.found,
            &mut headers,
            facts,
        )?;
        c.phase("Planning edits", 0, 0);
        Ok(())
    })?;
    drop(cache);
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
    let total = facts.len()
        + previous
            .keys()
            .filter(|path| !inputs.by_name.contains_key(path.as_str()))
            .count();
    let progress = |done: usize| {
        if done.is_multiple_of(1000) {
            c.phase("Planning edits", done, total);
        }
        c.check()
    };
    for (i, (f, edit)) in facts.iter().zip(&mut edits).enumerate() {
        progress(i)?;
        let path = &f.path;
        let before = previous.remove(path);
        let read = match headers[i].as_ref().map(|h| &h.head) {
            Some(Ok(_)) => true,
            Some(Err(reason)) if reason == NOT_ORDINARY => {
                report.skipped(NOT_ORDINARY, f.family(), path);
                edit.skips.clear();
                true
            }
            Some(Err(reason)) => {
                report.error(path, reason);
                false
            }
            None => false,
        };
        for skip in &edit.skips {
            report.skipped(skip.text(), f.family(), path);
        }
        let excluded = f.excluded(s).is_some();
        let place = &scan.found[i].place;
        let same = before.as_ref().is_some_and(|e| {
            place.root == e.source.root && place.in_archive == e.source.in_archive
        });
        let directly_excluded = excluded
            && (same
                || !s.advanced.include_bsa && before.as_ref().is_some_and(|e| e.source.in_archive));
        let source = before.as_ref().map(|e| {
            if read && same {
                Source::Here
            } else {
                old(&mut scan.sources, e, path, directly_excluded)
            }
        });
        let mut unread = f.named && !excluded && !read;
        let mut current = false;
        let mut write = None;
        if let Some(mips) = edit.mips.as_mut().filter(|m| m.bake) {
            if let Some(n) = scan.found[i]
                .normal
                .as_deref()
                .and_then(|p| inputs.by_name.get(p))
            {
                mips.bake = facts[*n].excluded(s).is_none();
            }
        }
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
            excluded: directly_excluded || excluded && source != Some(Source::Unknown),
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
    for (path, family) in &scan.excluded {
        report.skipped("Archives are switched off", *family, path);
    }
    for (i, (path, e)) in previous.into_iter().enumerate() {
        progress(facts.len() + i)?;
        let now = Now {
            excluded: !s.advanced.include_bsa && e.source.in_archive,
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
    c.phase("Planning edits", total, total);
    plan.writes
        .sort_unstable_by_key(|w| std::cmp::Reverse(w.memory));
    if let Some(trial) = &c.trial {
        c.phase("Summarising the plan", 0, 0);
        let mut writing = vec![false; facts.len()];
        for w in &plan.writes {
            writing[inputs.by_name[w.path.as_str()]] = true;
        }
        let mut rows = facts.iter().enumerate().map(|(i, fact)| super::Planned {
            fact,
            edit: &edits[i],
            make: make_for(&scan.found[i], fact, &edits[i]),
            in_archive: scan.found[i].place.in_archive,
            format: headers[i]
                .as_ref()
                .and_then(|h| h.head.as_ref().ok())
                .map(|h| h.format.as_str()),
            write: writing[i],
        });
        if let Some(selected) = (trial.inspect)(&mut rows, &scan.gaps, plan.bytes) {
            plan.writes.retain(|w| selected.contains(&w.path));
            plan.bytes = plan.writes.iter().map(|w| w.result).sum();
            plan.remove.clear();
        }
    }
    Ok(plan)
}

#[test]
fn archive_stamps_include_failed_lookups_once_per_archive() {
    let found: Vec<_> = ["one.bsa", "two.bsa", "one.bsa", "two.bsa", "loose"]
        .into_iter()
        .map(|root| Found {
            place: Place {
                root: root.into(),
                in_archive: root != "loose",
            },
            fact: Fact::unread(),
            make: None,
            probe: Probe::None,
            normal: None,
        })
        .collect();
    let mut calls = 0;
    let stamps = archive_stamps(&found, |file| {
        calls += 1;
        file.ends_with("one.bsa").then_some(SourceStamp {
            size: 123,
            mtime_ns: 42,
        })
    });
    assert_eq!(calls, 2);
    assert_eq!(stamps[Path::new("one.bsa")].unwrap().size, 123);
    assert!(stamps[Path::new("two.bsa")].is_none());
}
