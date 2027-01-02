use super::{decide::Sources, Control, Host};
use crate::facts::{Collector, Found, Rows};
use modscan::{
    archives,
    facts::{MissingKind, ScanOutcome},
    mo2::{self, Instance, OriginKind},
    pbr, scan,
    store::Store,
    ScanError,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use vfs::archive::Archive;

#[derive(Default)]
pub(super) struct Scan {
    pub found: Vec<Found>,
    pub sources: Sources,
    pub gaps: BTreeMap<String, String>,
    pub archived: HashMap<String, u64>,
    pub excluded: HashSet<String>,
    loose: HashSet<PathBuf>,
}

impl Scan {
    fn gap(&mut self, name: String, detail: String) {
        self.gaps.entry(name).or_insert(detail);
    }

    fn folder_gap(&mut self, path: &Path, detail: String) {
        if let Some(root) = path.ancestors().find(|p| self.loose.contains(*p)) {
            self.sources.mark_missing(root);
        }
        self.sources.mark_missing(path);
        self.gap(path.display().to_string(), detail);
    }

    fn archive_gap(&mut self, path: PathBuf, detail: String) {
        self.gap(path.display().to_string(), detail);
        self.sources.mark_missing(&path);
    }

    fn read(
        &mut self,
        store: &Store,
        inst: &Instance,
        r: scan::Report,
        include_bsa: bool,
        control: &Control,
    ) -> Result<(), ScanError> {
        let check = || control.check().map_err(|_| ScanError::Cancelled);
        check()?;
        let missing = match store.scan_outcome()? {
            ScanOutcome::Never | ScanOutcome::Unfinished => {
                return Err(ScanError::Io(std::io::Error::other(
                    "The scan did not finish. Try again.",
                )))
            }
            ScanOutcome::Incomplete(m) | ScanOutcome::Folder(m) => m,
            ScanOutcome::Finished => vec![],
        };
        let (loose, unlisted) = mo2::loose_origins(inst)?;
        for origin in &loose {
            self.loose.insert(origin.root.clone());
            if origin.kind == OriginKind::Mod {
                self.sources.enable(&origin.root);
                if let Err(e) = std::fs::read_dir(&origin.root) {
                    self.folder_gap(&origin.root, e.to_string());
                }
            }
        }
        for name in r.missing_mods.into_iter().chain(unlisted) {
            self.folder_gap(
                &inst.mods.join(name),
                "The mod folder could not be found.".into(),
            );
        }
        for m in missing {
            match m.kind {
                MissingKind::Folder => self.folder_gap(Path::new(&m.name), m.detail),
                MissingKind::Archive => self.archive_gap(m.name.into(), m.detail),
                _ => self.gap(m.name, m.detail),
            }
        }
        let bsas = if include_bsa {
            archives::active_bsas(inst, &loose)?.0
        } else {
            Vec::new()
        };
        for (name, detail) in r.problems {
            // An archive failure names the BSA itself. A mesh failure names the mesh (origin).
            let path = Path::new(&name);
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("bsa"))
            {
                self.sources.mark_missing(path);
            }
            self.gap(name, detail);
        }
        for (name, detail) in r
            .plugins
            .into_iter()
            .flat_map(|p| p.problems)
            .chain(store.plugin_errors()?)
        {
            self.gap(name, detail);
        }
        if store.plugins_unread()? {
            self.gap("Plugins".into(), "No plugins could be read.".into());
        }
        for m in store.unread_meshes()? {
            self.gap(format!("{} ({})", m.mesh, m.origin), m.problem);
        }

        check()?;
        let mut textures = store.winning_textures()?;
        if !include_bsa {
            textures.retain(|t| {
                if t.in_archive {
                    self.excluded.insert(t.path.clone());
                }
                !t.in_archive
            });
        }
        let records = store.mesh_records()?;
        let swaps: HashSet<_> = records
            .iter()
            .filter(|r| !r.swaps.is_empty())
            .map(|r| r.mesh.as_str())
            .collect();
        let mut swapped = HashMap::new();
        if !swaps.is_empty() {
            for (row, _) in store.winners()? {
                if swaps.contains(row.path.as_str()) {
                    swapped.insert(row.path, store.shapes_of(row.copy_id)?);
                }
            }
        }
        check()?;
        let patcher = pbr::patcher_files(inst)?;
        let sets = pbr::texture_set_files(inst)?;
        let objects = pbr::material_object_files(inst)?;
        for read in [&patcher, &sets, &objects] {
            for problem in &read.problems {
                let path = &problem.path;
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    && !path.is_dir()
                {
                    self.gap(path.display().to_string(), problem.reason.clone());
                } else {
                    self.folder_gap(path, problem.reason.clone());
                }
            }
        }
        check()?;
        let faces = self.faces(&loose, bsas, &textures);
        check()?;
        let rows = Rows {
            textures: &textures,
            mesh_textures: &store.mesh_textures()?,
            mesh_records: &records,
            record_textures: &store.record_textures()?,
            txst_links: &store.txst_links()?,
            patcher: &patcher,
            sets: &sets,
            objects: &objects,
            swapped: &swapped,
            face_tints: &faces,
        };
        check()?;
        let mut collector = Collector::new(&rows);
        store.texture_uses(|u| collector.mesh_use(&u))?;
        check()?;
        self.found = collector.finish();
        Ok(())
    }

    fn faces(
        &mut self,
        loose: &[mo2::LooseOrigin],
        mut bsas: Vec<archives::ActiveBsa>,
        textures: &[modscan::facts::WinningTexture],
    ) -> Vec<(String, PathBuf)> {
        let mut faces = HashMap::new();
        for o in loose.iter().rev() {
            let (files, errors) = vfs::loose::walk(
                &o.root.join("textures/actors/character"),
                &["facegendata"],
                &["dds"],
            );
            for (name, detail) in errors {
                self.folder_gap(Path::new(&name), detail);
            }
            for f in files {
                faces
                    .entry(format!("textures/actors/character/{}", f.norm))
                    .or_insert_with(|| o.root.clone());
            }
        }
        if !bsas.is_empty() {
            let winners: HashMap<_, _> = textures
                .iter()
                .filter(|t| t.in_archive)
                .map(|t| (t.path.as_str(), Path::new(&t.root)))
                .collect();

            bsas.sort_unstable_by_key(|b| std::cmp::Reverse(b.rank));
            let mut path = String::new();
            for b in bsas {
                let archive = match Archive::open(&b.path) {
                    Ok(a) => a,
                    Err(e) => {
                        self.archive_gap(b.path, e.to_string());
                        continue;
                    }
                };
                for (i, item) in archive.items().iter().enumerate() {
                    if !item
                        .name
                        .as_bytes()
                        .last_chunk::<4>()
                        .is_some_and(|s| s.eq_ignore_ascii_case(b".dds"))
                    {
                        continue;
                    }
                    path.clear();
                    let folder = &archive.folders()[item.folder as usize];
                    path.extend(folder.trim_start_matches(['\\', '/']).chars().map(|c| {
                        if c == '\\' {
                            '/'
                        } else {
                            c
                        }
                    }));
                    if !path.is_empty() {
                        path.push('/');
                    }
                    path.push_str(&item.name);
                    path.make_ascii_lowercase();
                    if path.starts_with("textures/actors/character/facegendata/") {
                        if faces.contains_key(&path) {
                            continue;
                        }
                        faces.insert(path.clone(), b.path.clone());
                    } else if winners.get(path.as_str()) != Some(&b.path.as_path()) {
                        continue;
                    }
                    if let Ok(size) = archive.sizes(i) {
                        self.archived.insert(path.clone(), size.decoded);
                    }
                }
            }
        }
        faces.into_iter().collect()
    }
}

pub(super) fn collect(
    host: &Host,
    control: &Control,
    inst: Instance,
    include_bsa: bool,
) -> Result<Scan, String> {
    let mut store = Store::open_to_scan(&host.data.join("scan.db")).map_err(|e| e.to_string())?;
    let src = scan::Source::Mo2(inst);
    let progress = |p: scan::Progress| control.phase("Reading your mods", p.done, p.total);
    let report = loop {
        control.check()?;
        control.phase("Reading your mods", 0, 0);
        match scan::run(
            &src,
            &mut store,
            &control.cancelled,
            &progress,
            &host.processes,
        ) {
            Ok(r) if !r.tainted => break r,
            Err(ScanError::PgpRunning) | Ok(_) => {
                if control.finish_preparing() {
                    return Err(ScanError::PgpRunning.to_string());
                }
                control.phase("Waiting for PGPatcher to finish", 0, 0);
                control.wait(Duration::from_secs(2));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    control.check()?;
    control.phase("Looking at textures", 0, 0);
    let scan::Source::Mo2(inst) = src else {
        unreachable!()
    };
    let mut scan = Scan::default();
    store
        .snapshot(|db| scan.read(db, &inst, report, include_bsa, control))
        .map_err(|e| e.to_string())?;
    Ok(scan)
}
