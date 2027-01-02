#![forbid(unsafe_code)]

use engine::profile::Recorder;
use engine::publish::path_key;
use mipprs::run::{Host, Planned, Worker};
use mipprs::settings::{Kind, Preset, Settings, Type};
use mipprs::window::{Runner, Status};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use texcore::dds::{full_chain_len, read_dds, write_atomic};
use texcore::decode::decode_level;

const USAGE: &str = "trial <MO2 folder> <profile> <work folder> [--preset make-mipmaps|balanced|mipmaps-compress] [--optimise] [--write N]";

fn free_space(path: &Path) -> Option<u64> {
    let result = Command::new("powershell.exe")
        .current_dir(path)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[IO.DriveInfo]::new([Environment]::CurrentDirectory).AvailableFreeSpace",
        ])
        .output()
        .ok()?;
    String::from_utf8(result.stdout).ok()?.trim().parse().ok()
}

fn work_folder(instance: &Path, work: &Path) -> Result<PathBuf, String> {
    let message = "Choose a work folder outside the MO2 folder.";
    let absolute = std::path::absolute(work).map_err(|e| e.to_string())?;
    if Path::new(&path_key(&absolute)).starts_with(path_key(instance)) {
        return Err(message.into());
    }
    let root = fs::canonicalize(instance).map_err(|e| e.to_string())?;
    for dir in absolute.ancestors() {
        match fs::symlink_metadata(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        let existing = fs::canonicalize(dir).map_err(|e| e.to_string())?;
        if Path::new(&path_key(&existing)).starts_with(path_key(&root)) {
            return Err(message.into());
        }
        break;
    }
    for name in [
        "output",
        "data",
        "data/scan.db",
        "data/scan.db-wal",
        "data/scan.db-shm",
        "data/scan.db-journal",
        "data/run.lock",
    ] {
        match fs::symlink_metadata(absolute.join(name)) {
            Ok(m) if engine::publish::is_reparse_point(&m) => {
                return Err(format!("Link in the work folder at {name}."))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(absolute)
}

struct Expected {
    path: String,
    size: (u32, u32),
    count: usize,
    cube: bool,
}

impl Expected {
    fn new(row: Planned<'_>) -> Self {
        let levels = &row.fact.levels;
        let size = row.edit.to.unwrap_or(levels[0]);
        let count = if row.edit.mips.is_some() {
            full_chain_len(size.0, size.1) - usize::from(row.fact.complex_grass)
        } else {
            levels.len() - levels.iter().position(|&level| level == size).unwrap()
        };
        Self {
            path: row.fact.path.clone(),
            size,
            count,
            cube: row.fact.cube,
        }
    }

    fn check(&self, output: &Path) -> Result<u64, String> {
        let bytes = fs::read(output.join(&self.path)).map_err(|e| e.to_string())?;
        let dds = read_dds(&bytes).map_err(|e| e.to_string())?;
        if (dds.width, dds.height) != self.size
            || dds.mip_count as usize != self.count
            || dds.levels.len() != self.count
            || dds.is_cubemap != self.cube
        {
            return Err("Wrong dimensions, face count or mip count.".into());
        }
        for (w, h, range) in dds.surfaces() {
            decode_level(dds.format, w, h, &dds.data[range]).map_err(|e| e.to_string())?;
        }
        Ok(bytes.len() as u64)
    }
}

#[derive(Default)]
struct Log {
    text: String,
    phase: Option<(String, Instant)>,
    sample: Vec<Expected>,
}

impl Log {
    fn phase(&mut self, name: &str) {
        if let Some((old, start)) = self.phase.take() {
            let seconds = start.elapsed().as_secs_f64();
            let peak = Recorder::new()
                .report("trial", vec![])
                .process
                .peak_working_set;
            writeln!(
                self.text,
                "{old} {seconds:.3} s, process peak {:.2} MB",
                peak as f64 / 1e6
            )
            .unwrap();
        }
        self.phase = Some((name.into(), Instant::now()));
    }

    fn plan(
        &mut self,
        rows: &mut dyn Iterator<Item = Planned<'_>>,
        gaps: &BTreeMap<String, String>,
        bytes: u64,
        limit: usize,
    ) -> Option<HashSet<String>> {
        let log = &mut self.text;
        writeln!(log, "\nGaps {}", gaps.len()).unwrap();
        for (name, reason) in gaps {
            writeln!(log, "{name} — {reason}").unwrap();
        }
        let mut types = BTreeMap::<_, usize>::new();
        let mut optimised = BTreeMap::<_, usize>::new();
        let mut kinds = BTreeMap::<_, usize>::new();
        let mut reasons = BTreeMap::new();
        let mut examples = BTreeMap::<_, Vec<_>>::new();
        let mut groups = BTreeMap::<_, VecDeque<_>>::new();
        let mut planned = 0;
        let mut loose = 0;
        let mut named = 0;
        let mut faces = 0;
        let mut normal_flow = 0;
        for row in rows {
            let f = row.fact;
            let edit = row.edit;
            if !row.in_archive {
                loose += 1;
                named += usize::from(f.named);
                faces += usize::from(f.path.starts_with("textures/actors/character/facegendata/"));
            }
            *types.entry(f.primary).or_default() += 1;
            if f.normal_flow {
                normal_flow += 1;
                if normal_flow <= 30 {
                    examples.entry("Hair normal + flow").or_default().push(row);
                }
            }
            for kind in &f.kinds {
                *kinds.entry(*kind).or_default() += 1;
            }
            for &skip in &edit.skips {
                let (_, n) = reasons.entry(skip.text()).or_insert((skip, 0usize));
                *n += 1;
            }
            let mut example = |group| {
                let items = examples.entry(group).or_default();
                if items.len() < 20 {
                    items.push(row);
                }
            };
            if let Some(ty) = f.primary {
                if edit.optimise {
                    *optimised.entry((ty, row.format.unwrap())).or_default() += 1;
                }
                example(ty.label());
            } else if f.named {
                example("Unclear");
            }
            if !f.one_way || f.types.len() > 1 {
                example("SeveralTypes");
            }
            if f.primary != Some(Type::Complex) && f.types.contains(&Type::Complex) {
                example(Type::Complex.label());
            }
            if f.complex_grass {
                example("Complex grass");
            }
            if row.write {
                planned += 1;
                if limit > 0 {
                    let edits = (
                        edit.mips.map(|m| (m.bake, m.fill)),
                        edit.to.is_some(),
                        edit.compress,
                        edit.optimise,
                    );
                    let group = groups.entry((f.primary, row.format, edits)).or_default();
                    if group.len() < limit {
                        group.push_back(row);
                    }
                }
            }
        }
        writeln!(log, "\nLoose {loose}, named {named}, face tints {faces}").unwrap();
        writeln!(log, "Planned {planned}, about {bytes} bytes\n\nTypes").unwrap();
        for ty in Type::ALL {
            writeln!(log, "{ty:?} {}", types.get(&Some(ty)).unwrap_or(&0)).unwrap();
        }
        for ((ty, format), count) in optimised {
            writeln!(log, "Optimise {ty:?} {format} {count}").unwrap();
        }
        writeln!(log, "No type {}", types.get(&None).unwrap_or(&0)).unwrap();
        writeln!(log, "Hair normal + flow {normal_flow}\n\nKinds").unwrap();
        for kind in Kind::ALL {
            writeln!(log, "{kind:?} {}", kinds.get(&kind).unwrap_or(&0)).unwrap();
        }
        writeln!(log, "\nReasons").unwrap();
        for (reason, (skip, n)) in reasons {
            writeln!(log, "{skip:?} {n} — {reason}").unwrap();
        }
        for (group, items) in examples {
            writeln!(log, "\n{group} examples").unwrap();
            for row in items {
                let f = row.fact;
                writeln!(
                    log,
                    "{} type={:?} types={:?} kinds={:?} make={:?} alpha={:?} levels={:?} format={} edit={:?}",
                    f.path, f.primary, f.types, f.kinds, row.make, f.alpha, f.levels,
                    row.format.unwrap_or("unread"), row.edit
                ).unwrap();
            }
        }

        if limit == 0 {
            return None;
        }
        // Order the groups once so even a small sample covers different work.
        let mut seen_types = HashSet::new();
        let mut formats = HashSet::new();
        let mut edits = HashSet::new();
        let mut queues = VecDeque::new();
        while let Some(&key) = groups.keys().max_by_key(|(ty, format, edit)| {
            (
                !seen_types.contains(ty),
                !formats.contains(format),
                !edits.contains(edit),
            )
        }) {
            seen_types.insert(key.0);
            formats.insert(key.1);
            edits.insert(key.2);
            queues.push_back(groups.remove(&key).unwrap());
        }
        while self.sample.len() < limit {
            let Some(mut group) = queues.pop_front() else {
                break;
            };
            self.sample.push(Expected::new(group.pop_front().unwrap()));
            if !group.is_empty() {
                queues.push_back(group);
            }
        }
        Some(self.sample.iter().map(|item| item.path.clone()).collect())
    }
}

fn run(s: &Settings, work: &Path, limit: usize, log: &Arc<Mutex<Log>>) -> Result<(), String> {
    let host = Host {
        data: work.join("data"),
        report: work.join("mippr-report.txt"),
        free_space,
        processes: modscan::win::process_names,
    };
    let phases = log.clone();
    let plan = log.clone();
    let mut worker = Worker::trial(
        host,
        move |name| phases.lock().unwrap().phase(name),
        Box::new(move |rows, gaps, bytes| plan.lock().unwrap().plan(rows, gaps, bytes, limit)),
    );
    worker.start(s)?;
    let mut start = None;
    loop {
        match worker.status() {
            Status::Preparing { .. } | Status::Running { .. } => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Status::Ask { text, answers } => {
                let answer = match answers[0].as_str() {
                    "Keep" => 1,
                    "Write" if limit == 0 => 1,
                    "Write" => {
                        start = Some(Instant::now());
                        0
                    }
                    _ => return Err(text),
                };
                writeln!(log.lock().unwrap().text, "{text} {}", answers[answer]).unwrap();
                worker.answer(answer);
            }
            Status::Done(_) => break,
            Status::Failed(e) => return Err(e),
            Status::Idle => return Err("The worker did not start.".into()),
        }
    }
    if let Some(start) = start {
        let mut log = log.lock().unwrap();
        log.phase("Reading back textures");
        let mut bytes = 0;
        for item in &log.sample {
            bytes += item
                .check(&s.output)
                .map_err(|e| format!("{} — {e}", item.path))?;
        }
        let n = log.sample.len();
        writeln!(
            log.text,
            "Checked {n} textures, {:.3} MB in {:.3} s including writes",
            bytes as f64 / 1e6,
            start.elapsed().as_secs_f64()
        )
        .unwrap();
    }
    Ok(())
}

fn verdict(result: &Result<(), String>) -> String {
    format!(
        "VERDICT: {}",
        result
            .as_ref()
            .err()
            .map_or("ok", String::as_str)
            .replace(['\r', '\n'], " ")
    )
}

fn trial(args: &[String]) -> Result<(), String> {
    let [instance, profile, folder, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let mut preset = Preset::MakeMipmaps;
    let mut limit = 0;
    let mut optimise = false;
    let mut options = options.iter().map(String::as_str);
    while let Some(name) = options.next() {
        match name {
            "--optimise" => optimise = true,
            "--write" => limit = options.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?,
            "--preset" => {
                preset = match options.next().ok_or(USAGE)? {
                    "make-mipmaps" => Preset::MakeMipmaps,
                    "balanced" => Preset::Balanced,
                    "mipmaps-compress" => Preset::MipmapsCompress,
                    _ => return Err(USAGE.into()),
                }
            }
            _ => return Err(USAGE.into()),
        }
    }
    let work = work_folder(Path::new(instance), Path::new(folder))?;
    let mut s = Settings {
        instance: instance.into(),
        profile: profile.clone(),
        output: work.join("output"),
        ..Default::default()
    };
    s.apply(preset);
    s.optimise = optimise;
    s.advanced.summary_first = true;
    let log = Arc::new(Mutex::new(Log::default()));
    writeln!(
        log.lock().unwrap().text,
        "{instance} | {profile} | {preset:?}"
    )
    .unwrap();
    let result = run(&s, &work, limit, &log);
    let mut log = log.lock().unwrap();
    log.phase("");
    writeln!(log.text, "{}", verdict(&result)).unwrap();
    write_atomic(&work.join("trial.txt"), log.text.as_bytes()).map_err(|e| e.to_string())?;
    result
}

fn main() -> ExitCode {
    let result = trial(&std::env::args().skip(1).collect::<Vec<_>>());
    println!("{}", verdict(&result));
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/kit/mod.rs"]
mod kit;

#[cfg(test)]
mod tests {
    use super::{kit::*, trial};
    use std::fs;

    #[test]
    fn counts_grey_maps_by_type_and_format() {
        let g = Game::new();
        let mut grey = dds(128);
        grey[128..].as_chunks_mut::<4>().0.fill([90, 90, 90, 255]);
        write(g.high().join(A), grey);
        write(g.low().join("meshes/a.nif"), mesh(&["", "", "", "", "", A]));
        let work = g.dir.path().join("trial");
        fs::create_dir(&work).unwrap();
        trial(&[
            g.s.instance.display().to_string(),
            g.s.profile,
            work.display().to_string(),
            "--optimise".into(),
        ])
        .unwrap();
        let text = fs::read_to_string(work.join("trial.txt")).unwrap();
        assert!(
            text.contains("Optimise Shine Bgra8 { srgb: false } 1"),
            "{text}"
        );
    }

    #[test]
    fn grass_sample_ends_at_one_by_two_after_resize() {
        let fact = mipprs::rules::Fact {
            complex_grass: true,
            levels: vec![(16, 32)],
            ..Default::default()
        };
        let edit = mipprs::rules::Edit {
            to: Some((8, 16)),
            mips: Some(mipprs::rules::Mips {
                rebuild: false,
                bake: false,
                fill: false,
            }),
            ..Default::default()
        };
        let expected = super::Expected::new(super::Planned {
            fact: &fact,
            edit: &edit,
            make: None,
            in_archive: false,
            format: None,
            write: true,
        });
        assert_eq!(expected.count, 4);
    }

    #[test]
    fn refuses_a_new_folder_inside_the_instance_before_writing() {
        let g = Game::new();
        let work = g.s.instance.join("mods/../trial");
        let result = trial(&[
            g.s.instance.display().to_string(),
            g.s.profile.clone(),
            work.display().to_string(),
        ]);
        assert!(result.unwrap_err().contains("outside"));
        assert!(!work.try_exists().unwrap());
        let link = g.s.instance.join("linked");
        let outside = g.dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        assert!(std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success());
        assert!(super::work_folder(&g.s.instance, &link).is_err());
    }

    #[test]
    fn counts_all_packed_normals_and_shows_thirty_examples() {
        let g = Game::new();
        write(g.low().join("meshes/b.nif"), mesh(&["", B]));
        for i in 0..31 {
            let path = format!("textures/hair{i}_n.dds");
            write(g.low().join(&path), dds(16));
            write(
                g.low().join(format!("meshes/hair{i}.nif")),
                lighting_mesh(&["", &path], 6, 0, &["CSHairNormalFlow"]),
            );
        }
        let work = g.dir.path().join("trial");
        trial(&[
            g.s.instance.display().to_string(),
            g.s.profile.clone(),
            work.display().to_string(),
        ])
        .unwrap();
        let log = fs::read_to_string(work.join("trial.txt")).unwrap();
        assert!(log.lines().any(|line| line == "Hair normal + flow 31"));
        let (_, examples) = log.split_once("Hair normal + flow examples\n").unwrap();
        let mut rows = examples.lines().take_while(|line| !line.is_empty());
        assert_eq!(rows.clone().count(), 30);
        assert!(rows.all(|row| row.starts_with("textures/hair")));
    }

    #[test]
    fn previews_everything_then_checks_a_sample_across_types() {
        let g = Game::new();
        write(g.low().join("meshes/b.nif"), mesh(&["", B]));
        write(g.low().join("meshes/bad.nif"), b"broken");
        write(g.high().join(A), dds(128));
        let work = g.dir.path().join("trial");
        let mut args = vec![
            g.s.instance.display().to_string(),
            g.s.profile.clone(),
            work.display().to_string(),
        ];
        let log = || fs::read_to_string(work.join("trial.txt")).unwrap();
        let output = work.join("output");
        trial(&args).unwrap();
        assert!(!output.join("textures").try_exists().unwrap());
        let preview = log();
        for part in [
            "1 file could not be read, see mippr-report.txt.",
            "bad.nif",
            "Colour 2",
            "Normal 1",
            "Planned 3",
            "3 textures would change",
            C,
        ] {
            assert!(preview.contains(part), "{preview}");
        }
        args.extend(["--preset", "mipmaps-compress", "--write", "2"].map(String::from));
        trial(&args).unwrap();
        assert_eq!(dimensions(output.join(B)), (16, 5));
        let done = fs::read(output.join(A)).unwrap();
        let compressed = texcore::dds::read_dds(&done).unwrap();
        assert!(matches!(
            compressed.format,
            texcore::dds::DdsPixelFormat::Bc7 { .. }
        ));
        assert!(!output.join(C).try_exists().unwrap());
        assert_eq!(dimensions(g.high().join(A)), (128, 1));
        let result = log();
        for part in ["bad.nif", "CompressTooSmall 2", "Checked 2", "VERDICT: ok"] {
            assert!(result.contains(part), "{result}");
        }
        write(g.low().join(B), dds(16));
        trial(&args).unwrap();
        assert!(log().contains("Checked 2"));
        args[4] = "balanced".into();
        trial(&args).unwrap();
        assert!(log().contains("Planned 0"));
        assert_eq!(done, fs::read(output.join(A)).unwrap());
    }
}
