mod decide;
mod plan;
mod report;
mod scan;

use crate::{
    files::{Files, Heads},
    output::{self, Gone, Output, Put},
    settings::Settings,
    window::{List, Runner, Status},
    work,
};
use engine::publish::FileLock;
use modscan::mo2::Instance;
use plan::{Plan, Write};
use rayon::prelude::*;
use report::{size, textures, Report};
use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Host {
    pub data: PathBuf,
    pub report: PathBuf,
    pub free_space: fn(&Path) -> Option<u64>,
    pub processes: fn() -> Vec<String>,
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Planned<'a> {
    pub fact: &'a crate::rules::Fact,
    pub edit: &'a crate::rules::Edit,
    pub make: Option<crate::facts::Make>,
    pub in_archive: bool,
    pub format: Option<&'a str>,
    pub write: bool,
}

type Inspect = dyn Fn(
        &mut dyn Iterator<Item = Planned<'_>>,
        &BTreeMap<String, String>,
        u64,
    ) -> Option<HashSet<String>>
    + Send
    + Sync;

struct Trial {
    phase: Box<dyn Fn(&str) + Send + Sync>,
    inspect: Box<Inspect>,
}

struct State {
    status: Status,
    answer: Option<usize>,
    preparing: Option<List>,
    start: Option<Settings>,
}

struct Control {
    trial: Option<Arc<Trial>>,
    state: Mutex<State>,
    wake: Condvar,
    cancelled: AtomicBool,
}

impl Control {
    fn new(trial: Option<Arc<Trial>>) -> Self {
        Self {
            trial,
            state: Mutex::new(State {
                status: Status::Idle,
                answer: None,
                preparing: None,
                start: None,
            }),
            wake: Condvar::new(),
            cancelled: AtomicBool::new(false),
        }
    }
    fn finish_preparing(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let finished = state.preparing.take().is_some();
        self.wake.notify_all();
        finished
    }

    fn phase(&self, phase: &str, done: usize, total: usize) {
        let mut state = self.state.lock().unwrap();
        match &mut state.status {
            Status::Preparing {
                phase: p,
                done: d,
                total: t,
            }
            | Status::Running {
                phase: p,
                done: d,
                total: t,
            } if p == phase => {
                *d = done;
                *t = total;
                return;
            }
            _ => {}
        }
        state.status = if state.preparing.is_some() {
            Status::Preparing {
                phase: phase.into(),
                done,
                total,
            }
        } else {
            Status::Running {
                phase: phase.into(),
                done,
                total,
            }
        };
        drop(state);
        if let Some(trial) = &self.trial {
            (trial.phase)(phase);
        }
    }
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        self.cancelled.store(true, Ordering::Relaxed);
        if matches!(state.status, Status::Ask { .. }) {
            state.status = Status::Running {
                phase: "Cancelling".into(),
                done: 0,
                total: 0,
            };
        }
        self.wake.notify_all();
    }
    fn check(&self) -> Result<(), String> {
        if self.stopped() {
            Err("Cancelled.".into())
        } else {
            Ok(())
        }
    }
    fn wait(&self, delay: Duration) {
        drop(
            self.wake
                .wait_timeout_while(self.state.lock().unwrap(), delay, |_| !self.stopped())
                .unwrap(),
        );
    }
    fn ask(&self, text: String, answers: &[&str]) -> Result<usize, String> {
        let mut state = self.state.lock().unwrap();
        state.status = Status::Ask {
            text,
            answers: answers.iter().map(|s| s.to_string()).collect(),
        };
        state = self
            .wake
            .wait_while(state, |s| s.answer.is_none() && !self.stopped())
            .unwrap();
        self.check()?;
        let answer = state.answer.take().unwrap();
        if answer == answers.len() - 1 {
            self.cancelled.store(true, Ordering::Relaxed);
            return Err("Cancelled.".into());
        }
        Ok(answer)
    }
}

#[test]
fn cancellation_waits_for_the_reader_to_release_the_state_lock() {
    let c = Control::new(None);
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let state = c.state.lock().unwrap();
        assert!(!c.stopped());
        scope.spawn(|| {
            send.send(()).unwrap();
            c.cancel();
            send.send(()).unwrap();
        });
        recv.recv().unwrap();
        let early = recv.recv_timeout(Duration::from_millis(100)).is_ok() || c.stopped();
        let (state, timeout) = c
            .wake
            .wait_timeout_while(state, Duration::from_secs(1), |_| !c.stopped())
            .unwrap();
        drop(state);
        assert!(!early, "The reader still held the state lock");
        assert!(!timeout.timed_out());
    });
}

pub struct Worker {
    host: Host,
    control: Arc<Control>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            control: Arc::new(Control::new(None)),
            thread: None,
        }
    }
    fn join(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
    #[doc(hidden)]
    pub fn trial(
        host: Host,
        phase: impl Fn(&str) + Send + Sync + 'static,
        inspect: Box<Inspect>,
    ) -> Self {
        let trial = Trial {
            phase: Box::new(phase),
            inspect,
        };
        Self {
            host,
            control: Arc::new(Control::new(Some(Arc::new(trial)))),
            thread: None,
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
        self.join();
    }
}
impl Worker {
    fn launch(&mut self, s: &Settings, prepare: bool) -> Result<(), String> {
        self.cancel();
        let control = Arc::new(Control::new(self.control.trial.clone()));
        if prepare {
            control.state.lock().unwrap().preparing = Some(List::new(s));
        }
        control.phase("Reading your mods", 0, 0);
        let mut settings = s.clone();
        let run = control.clone();
        // Join a cancelled read off the UI thread before taking its lock.
        let mut previous = std::mem::replace(
            self,
            Worker {
                host: self.host.clone(),
                control,
                thread: None,
            },
        );
        let thread = std::thread::Builder::new()
            .spawn(move || {
                previous.join();
                let result = guarded(
                    || execute(&previous.host, &run, &mut settings, prepare),
                    "The run stopped unexpectedly. Please press Start again.",
                );
                let mut state = run.state.lock().unwrap();
                state.status = match result {
                    _ if matches!(state.status, Status::Preparing { .. }) => Status::Idle,
                    Ok(text) => Status::Done(text),
                    Err(text) if text == "Cancelled." => Status::Done(text),
                    Err(text) => Status::Failed(text),
                };
            })
            .map_err(|e| {
                self.control.state.lock().unwrap().status = Status::Idle;
                e.to_string()
            })?;
        self.thread = Some(thread);
        Ok(())
    }
}

impl Runner for Worker {
    fn prepare(&mut self, s: &Settings) {
        if !matches!(self.status(), Status::Running { .. } | Status::Ask { .. }) {
            let _ = self.launch(s, true);
        }
    }

    fn start(&mut self, s: &Settings) -> Result<(), String> {
        let mut state = self.control.state.lock().unwrap();
        match &state.status {
            Status::Running { .. } | Status::Ask { .. } => {
                return Err("MippRs is already working.".into())
            }
            Status::Preparing { phase, done, total }
                if !self.control.stopped()
                    && state.preparing.as_ref().is_some_and(|list| list.matches(s)) =>
            {
                state.status = Status::Running {
                    phase: phase.clone(),
                    done: *done,
                    total: *total,
                };
                state.start = Some(s.clone());
                state.preparing = None;
                self.control.wake.notify_all();
                return Ok(());
            }
            _ => {}
        }
        drop(state);
        self.launch(s, false)
    }
    fn cancel(&mut self) {
        self.control.cancel();
    }
    fn answer(&mut self, index: usize) {
        let mut state = self.control.state.lock().unwrap();
        if matches!(&state.status, Status::Ask { answers, .. } if index < answers.len()) {
            state.answer = Some(index);
            state.status = Status::Running {
                phase: "Looking at textures".into(),
                done: 0,
                total: 0,
            };
            self.control.wake.notify_all();
        }
    }
    fn status(&self) -> Status {
        self.control.state.lock().unwrap().status.clone()
    }
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>, message: &str) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| message.to_owned())?
}

fn open_output(s: &Settings, inst: &Instance) -> Result<Output, String> {
    output::check_folder(&s.output, inst)?;
    Output::open(&s.output, inst)
}

fn in_pool<T: Send>(
    threads: usize,
    f: impl FnOnce() -> Result<T, String> + Send,
) -> Result<T, String> {
    let threads = match threads {
        0 => std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1)),
        n => n,
    };
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_scoped(|thread| thread.run(), |pool| pool.install(f))
        .map_err(|e| e.to_string())?
}

fn execute(host: &Host, c: &Control, s: &mut Settings, prepare: bool) -> Result<String, String> {
    c.check()?;
    let _lock = FileLock::take(&host.data.join("run.lock"), Duration::ZERO)
        .map_err(|e| e.to_string())?
        .ok_or("MippRs is already working in another window.")?;
    if prepare && modscan::pgp::running(&(host.processes)()) && c.finish_preparing() {
        return Ok(String::new());
    }
    let mut inst = Instance::load(&s.instance, Some(&s.profile)).map_err(|e| e.to_string())?;
    inst.leave_out = Some(s.output.clone());
    let files = Files::new();
    let read = |settings: &Settings| {
        let cache = Heads::open(&host.data.join("heads.json"));
        let scan = scan::collect(
            host,
            c,
            inst.clone(),
            settings.advanced.include_bsa,
            &files,
            &cache,
        )
        .map_err(|e| {
            if c.stopped() {
                "Cancelled.".to_owned()
            } else {
                e
            }
        })?;
        c.check()?;
        let headers = plan::read_headers(&cache, c, settings, &files, &scan)?;
        Ok::<_, String>((scan, headers, cache))
    };
    let (out, prepared) = if prepare {
        // These switches can still change before Start. Apply them when planning.
        s.pbr = true;
        s.complex = true;
        let handoff = std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let result = guarded(
                    || in_pool(s.advanced.threads, || read(s)),
                    "Could not read your mods.",
                );
                c.finish_preparing();
                result
            });
            let mut state = c
                .wake
                .wait_while(c.state.lock().unwrap(), |state| {
                    state.preparing.is_some() && !c.stopped()
                })
                .unwrap();
            let Some(start) = state.start.take() else {
                return Ok::<_, String>(None);
            };
            drop(state);
            c.check()?;
            let out = open_output(&start, &inst).inspect_err(|_| c.cancel())?;
            let result = reader.join().map_err(|_| "Could not read your mods.")??;
            Ok(Some((start, out, result)))
        })?;
        let Some((start, out, result)) = handoff else {
            return Ok(String::new());
        };
        *s = start;
        (out, Some(result))
    } else {
        (open_output(s, &inst)?, None)
    };
    c.check()?;
    in_pool(s.advanced.threads, || {
        let (scan, headers, cache) = match prepared {
            Some(result) => result,
            None => read(s)?,
        };
        c.check()?;
        let mut report = Report::default();
        report.total = scan.found.len() + scan.excluded.len();
        for (path, reason) in out.interrupted() {
            report.moved(&path.to_string_lossy(), path, reason);
        }
        for (name, why) in &scan.gaps {
            report.line("Gaps", format_args!("{name} — {why}"));
        }
        let plan = plan::build(c, s, headers, &out, scan, &mut report, (&files, cache))?;
        c.check()?;
        if c.trial.is_some() {
            c.phase("Checking space", 0, 0);
        }
        let free = (host.free_space)(&s.output)
            .ok_or("Could not check the free space on the output drive.")?;
        let need = plan.bytes.saturating_add(2_000_000_000);
        if free < need {
            let drive = s
                .output
                .components()
                .next()
                .unwrap()
                .as_os_str()
                .to_string_lossy();
            return Err(format!(
                "MippRs needs {} on {drive}, {} are free.",
                size(need),
                size(free)
            ));
        }
        if s.advanced.summary_first {
            let summary = report.save(&host.report, s, Some(&plan), "Preview")?;
            c.ask(
                format!(
                    "{} would change and need {}. {summary}. {} Write them now?",
                    textures(plan.writes.len()),
                    size(plan.bytes),
                    report
                        .notice()
                        .unwrap_or_else(|| "Details are in mippr-report.txt.".into())
                ),
                &["Write", "Cancel"],
            )?;
        }
        let total = plan.writes.len();
        let result = apply(host, c, s, &files, &out, plan, &mut report);
        let status = match &result {
            Err(reason) => format!(
                "{reason} {} of {total} textures are written. Start goes on from there.",
                report.written()
            ),
            Ok(()) => report.done(&s.output),
        };
        let saved = report.save(&host.report, s, None, &status);
        if let Err(e) = out.save().and(saved) {
            return Err(format!("{status} {e}"));
        }
        match result {
            Err(reason) if reason != "Cancelled." => Err(status),
            _ => Ok(status),
        }
    })
}

const BUDGET: u64 = 1 << 30;
fn batch<T>(items: &[T], cost: impl Fn(&T) -> u64) -> usize {
    let mut used = 0u64;
    for (i, item) in items.iter().take(4).enumerate() {
        used = used.saturating_add(cost(item));
        if used > BUDGET {
            return i.max(1);
        }
    }
    items.len().min(4)
}

fn write_texture(
    w: &Write,
    files: &Files,
    out: &Output,
) -> Result<(Put, u64, Option<String>), String> {
    let src = files.read(&w.place, &w.path)?;
    if src.stamp != w.entry.source_stamp {
        return Err("The texture changed during the run.".into());
    }
    let normal = w
        .normal
        .as_ref()
        .map(|n| {
            let source = files.read(&n.place, &n.path)?;
            if source.stamp != n.stamp {
                return Err("The normal map changed during the run.".to_owned());
            }
            Ok(source.bytes)
        })
        .transpose()?;
    let (bytes, note) = work::edit_with_report(&src.bytes, normal.as_deref(), &w.job)?;
    let put = out.put(&w.path, &bytes, w.entry.clone())?;
    Ok((put, bytes.len() as u64, note))
}

// Output returns the Windows I/O error as text. The message itself is localised.
fn disk_full(message: &str) -> bool {
    message.contains("(os error 112)") || message.contains("(os error 39)")
}

fn apply(
    host: &Host,
    c: &Control,
    s: &Settings,
    files: &Files,
    out: &Output,
    plan: Plan,
    report: &mut Report,
) -> Result<(), String> {
    let mut saved = Instant::now();
    let mut writes = plan.writes.as_slice();
    let total = writes.len();
    let mut remaining = plan.bytes;
    let mut completed = 0;
    let mut results = Vec::new();
    while !writes.is_empty() {
        c.check()?;
        c.phase("Writing textures", total - writes.len(), total);
        let (group, rest) = writes.split_at(batch(writes, |w| w.memory));
        group
            .par_iter()
            .map(|w| {
                if c.stopped() {
                    return None;
                }
                Some(guarded(
                    || write_texture(w, files, out),
                    "Could not edit this texture.",
                ))
            })
            .collect_into_vec(&mut results);
        let mut full = false;
        for (w, result) in group.iter().zip(results.drain(..)) {
            let Some(result) = result else { continue };
            remaining = remaining.saturating_sub(w.result);
            let at = || s.output.join(&w.path);
            match result {
                Ok((Put::Foreign(why), _, _)) => {
                    full |= disk_full(&why);
                    report.kept(&w.path, &at(), &why);
                }
                Ok((put, len, note)) => {
                    completed += 1;
                    if put == Put::Written {
                        report.changed(w.family, &w.path, w.bytes, len);
                    }
                    if let Some(note) = note {
                        report.line("Normal maps", format_args!("{} — {note}", w.path));
                    }
                }
                Err(e) => {
                    full |= disk_full(&e);
                    report.error(&w.path, &e);
                    if w.previous {
                        report.kept(&w.path, &at(), &e);
                    }
                }
            }
        }
        writes = rest;
        c.phase("Writing textures", total - writes.len(), total);
        c.check()?;
        if full || (host.free_space)(&s.output).is_some_and(|free| free < remaining.max(1)) {
            return Err("The disk is full.".into());
        }
        if saved.elapsed() >= Duration::from_secs(30) {
            out.save()?;
            saved = Instant::now();
        }
    }
    c.check()?;
    if c.trial.is_some() && completed != total {
        return Err(format!(
            "Only {completed} of {total} textures are ready. See mippr-report.txt."
        ));
    }
    c.phase("Cleaning up", 0, plan.remove.len());
    for (i, path) in plan.remove.iter().enumerate() {
        c.check()?;
        match out.remove(path) {
            Ok(Gone::Removed) => report.removed(path),
            Ok(Gone::Foreign(why)) => report.kept(path, &s.output.join(path), &why),
            Ok(Gone::Kept { at, why }) => report.moved(path, &at, &why),
            Err(e) => {
                report.kept(path, &s.output.join(path), &e);
                if disk_full(&e) {
                    return Err("The disk is full.".into());
                }
            }
        }
        c.phase("Cleaning up", i + 1, plan.remove.len());
        if saved.elapsed() >= Duration::from_secs(30) {
            out.save()?;
            saved = Instant::now();
        }
    }
    c.check()
}
