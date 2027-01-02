mod decide;
mod plan;
mod report;
mod scan;

use crate::{
    files::Files,
    output::{self, Gone, Output, Put},
    settings::Settings,
    window::{Runner, Status},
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

struct Control {
    trial: Option<Arc<Trial>>,
    state: Mutex<(Status, Option<usize>)>,
    wake: Condvar,
    cancelled: AtomicBool,
}

impl Control {
    fn new(trial: Option<Arc<Trial>>) -> Self {
        Self {
            trial,
            state: Mutex::new((Status::Idle, None)),
            wake: Condvar::new(),
            cancelled: AtomicBool::new(false),
        }
    }
    fn phase(&self, phase: &str, done: usize, total: usize) {
        let mut state = self.state.lock().unwrap();
        match &mut state.0 {
            Status::Running {
                phase: p,
                done: d,
                total: t,
            } if p == phase => {
                *d = done;
                *t = total;
            }
            status => {
                if let Some(trial) = &self.trial {
                    (trial.phase)(phase);
                }
                *status = Status::Running {
                    phase: phase.into(),
                    done,
                    total,
                }
            }
        }
    }
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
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
        state.0 = Status::Ask {
            text,
            answers: answers.iter().map(|s| s.to_string()).collect(),
        };
        state = self
            .wake
            .wait_while(state, |s| s.1.is_none() && !self.stopped())
            .unwrap();
        self.check()?;
        let answer = state.1.take().unwrap();
        if answer == answers.len() - 1 {
            self.cancelled.store(true, Ordering::Relaxed);
            return Err("Cancelled.".into());
        }
        Ok(answer)
    }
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
impl Runner for Worker {
    fn start(&mut self, s: &Settings) -> Result<(), String> {
        if matches!(self.status(), Status::Running { .. } | Status::Ask { .. }) {
            return Err("MippRs is already working.".into());
        }
        self.join();
        let control = Arc::new(Control::new(self.control.trial.clone()));
        control.phase("Reading your mods", 0, 0);
        let host = self.host.clone();
        let mut settings = s.clone();
        let run = control.clone();
        let thread = std::thread::Builder::new()
            .spawn(move || {
                let result = guarded(
                    || execute(&host, &run, &mut settings),
                    "The run stopped unexpectedly. Please press Start again.",
                );
                let status = match result {
                    Ok(text) => Status::Done(text),
                    Err(text) if text == "Cancelled." => Status::Done(text),
                    Err(text) => Status::Failed(text),
                };
                run.state.lock().unwrap().0 = status;
            })
            .map_err(|e| e.to_string())?;
        self.thread = Some(thread);
        self.control = control;
        Ok(())
    }
    fn cancel(&mut self) {
        let mut state = self.control.state.lock().unwrap();
        self.control.cancelled.store(true, Ordering::Relaxed);
        if matches!(state.0, Status::Ask { .. }) {
            state.0 = Status::Running {
                phase: "Cancelling".into(),
                done: 0,
                total: 0,
            };
        }
        self.control.wake.notify_one();
    }
    fn answer(&mut self, index: usize) {
        let mut state = self.control.state.lock().unwrap();
        if matches!(&state.0, Status::Ask { answers, .. } if index < answers.len()) {
            state.1 = Some(index);
            state.0 = Status::Running {
                phase: "Looking at textures".into(),
                done: 0,
                total: 0,
            };
            self.control.wake.notify_one();
        }
    }
    fn status(&self) -> Status {
        self.control.state.lock().unwrap().0.clone()
    }
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>, message: &str) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| message.to_owned())?
}

fn execute(host: &Host, c: &Control, s: &mut Settings) -> Result<String, String> {
    let _lock = FileLock::take(&host.data.join("run.lock"), Duration::ZERO)
        .map_err(|e| e.to_string())?
        .ok_or("MippRs is already working in another window.")?;
    let mut inst = Instance::load(&s.instance, Some(&s.profile)).map_err(|e| e.to_string())?;
    output::check_folder(&s.output, &inst)?;
    let mut out = Output::open(&s.output, &inst)?;
    inst.leave_out = Some(s.output.clone());
    let threads = match s.advanced.threads {
        0 => std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1)),
        n => n,
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .map_err(|e| e.to_string())?;
    pool.install(|| {
        let scan = scan::collect(host, c, inst, s.advanced.include_bsa).map_err(|e| {
            if c.stopped() {
                "Cancelled.".to_owned()
            } else {
                e
            }
        })?;
        let mut report = Report::default();
        report.total = scan.found.len() + scan.excluded.len();
        for (path, reason) in out.interrupted() {
            report.moved(&path.to_string_lossy(), path, reason);
        }
        for (name, why) in &scan.gaps {
            report.line("Gaps", format_args!("{name} — {why}"));
        }
        let new: Vec<_> = scan
            .gaps
            .keys()
            .filter(|name| !out.accepted_gaps().contains(*name))
            .collect();
        if !new.is_empty() {
            let mut names = new
                .iter()
                .take(2)
                .map(|n| {
                    Path::new(n)
                        .file_name()
                        .and_then(|f| f.to_str())
                        .unwrap_or(n)
                })
                .collect::<Vec<_>>()
                .join(", ");
            if new.len() > 2 {
                names.push_str(&format!(" and {} more", new.len() - 2));
            }
            c.ask(
                format!("These could not be read: {names}. Results may be wrong without them."),
                &["Go on", "Stop"],
            )?;
        }
        if !new.is_empty() || scan.gaps.len() != out.accepted_gaps().len() {
            out.accept_gaps(scan.gaps.keys().cloned().collect());
            out.save()?;
        }
        let files = Files::new();
        let plan = plan::build(host, c, s, &files, &out, scan, &mut report)?;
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
            report.save(&host.report, s, Some(&plan), "Preview")?;
            c.ask(
                format!(
                    "{} would change and need {}. Details are in mippr-report.txt. Write them now?",
                    textures(plan.writes.len()),
                    size(plan.bytes)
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
                        report.changed(&w.path, w.bytes, len);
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
            Ok(Gone::Removed) => report.removed += 1,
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
