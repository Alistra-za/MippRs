use crate::rules::{AlphaUse, Fact};
use crate::settings::{Kind, Type};
use modscan::facts::{
    MeshRecord, MeshTexture, RecordTexture, TextureUse, TxstLink, WinningTexture,
};
use modscan::pbr::{Named, PbrRead};
use modscan::plugin_store::TX_TO_NIF;
use modscan::store::ShapeView;
use pgpsim::{MatchIndex, ShapeKeys};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Make {
    Colour,
    ColourData,
    Normal,
    ModelSpace,
    Stored,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub root: PathBuf,
    pub in_archive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Probe {
    None,
    Complex,
    Grass,
}

#[derive(Debug)]
pub struct Found {
    pub fact: Fact,
    pub place: Place,
    pub make: Option<Make>,
    pub probe: Probe,
    pub normal: Option<String>,
}

pub struct Rows<'a> {
    pub textures: &'a [WinningTexture],
    pub mesh_textures: &'a [MeshTexture],
    pub mesh_records: &'a [MeshRecord],
    pub record_textures: &'a [RecordTexture],
    pub txst_links: &'a [TxstLink],
    pub patcher: &'a PbrRead,
    pub sets: &'a PbrRead,
    pub objects: &'a PbrRead,
    pub swapped: &'a HashMap<String, Vec<ShapeView>>,
    pub face_tints: &'a [(String, PathBuf)],
}

const PBR: &str = "textures/pbr/";
const TRUE_PBR: u32 = 1 << 23;
const MODEL: u32 = 1 << 12;

#[derive(Clone, Copy, Default)]
struct Shader {
    kind: Option<i32>,
    ty: Option<u32>,
    first: u32,
    second: u32,
    alpha: u16,
    threshold: u8,
    landscape: bool,
}

impl Shader {
    fn effect(self) -> bool {
        self.kind == Some(2)
    }

    fn hair(self) -> bool {
        self.kind == Some(1) && self.ty == Some(6)
    }

    fn pbr(self) -> bool {
        !self.effect() && self.second & TRUE_PBR != 0
    }

    fn slot(self, slot: u32, path: &str) -> Option<(Type, Option<Make>)> {
        use Make as M;
        use Type::*;
        if self.effect() {
            return (slot == 0).then_some((Colour, Some(M::Colour)));
        }
        let model = self.first & MODEL != 0;
        let suffix = |ending: &str| {
            path.get(path.len().saturating_sub(ending.len())..)
                .is_some_and(|s| s.eq_ignore_ascii_case(ending))
        };
        let (ty, make) = match (self.pbr(), slot) {
            (false, 0) => (Colour, M::Colour),
            (false, 1) => (Normal, if model { M::ModelSpace } else { M::Normal }),
            (_, 2) => (Shine, M::ColourData),
            (false, 3) if self.ty == Some(4) => (Shine, M::Stored),
            (false, 3) if self.kind.is_none() || matches!(self.ty, Some(3 | 7)) => {
                (Parallax, M::Stored)
            }
            (false, 4) => return Some((Cubemap, None)),
            (false, 5) if suffix("_rfaos.dds") => (Rmaos, M::Stored),
            (false, 5) => (Shine, M::Stored),
            (false, 6) if matches!(self.ty, None | Some(4 | 5)) && suffix("_wet.dds") => {
                (Feature1, M::Normal)
            }
            (false, 6) if self.kind.is_none() || matches!(self.ty, Some(4 | 11)) => {
                (Colour, M::ColourData)
            }
            (false, 7) if matches!(self.ty, None | Some(6)) && suffix("_flow.dds") => {
                (Feature2, M::Stored)
            }
            (false, 7) if !self.hair() && !model && self.second & (1 << 27) != 0 => {
                (Shine, M::ColourData)
            }
            (false, 7) => (Shine, M::Stored),
            (true, 0) => (PbrColour, M::Colour),
            (true, 1) => (PbrNormal, M::Normal),
            (true, 3) => (Parallax, M::Stored),
            (true, 5) => (Rmaos, M::Stored),
            (true, 6) if self.ty == Some(11) && self.second & (1 << 24) != 0 => {
                (Feature1, M::Normal)
            }
            (true, 6) if self.ty == Some(11) && self.second & (1 << 25) != 0 => {
                (Feature1, M::ColourData)
            }
            (true, 7) => (Feature2, M::ColourData),
            _ => return None,
        };
        Some((ty, Some(make)))
    }
}

struct Texture {
    found: Found,
    rank: (u32, bool),
    makes: [Option<Make>; Type::ALL.len()],
    colours: Vec<usize>,
    normals: Vec<usize>,
    slotted: bool,
    fallback: bool,
}

impl Texture {
    fn new(place: Place) -> Self {
        Self {
            found: Found {
                fact: Fact {
                    named: false,
                    red_only: true,
                    ..Fact::unread()
                },
                place,
                make: None,
                probe: Probe::None,
                normal: None,
            },
            rank: (u32::MAX, true),
            makes: [None; Type::ALL.len()],
            colours: vec![],
            normals: vec![],
            slotted: false,
            fallback: false,
        }
    }

    fn typed(&mut self, slot: u32, pbr: bool, ty: Type, make: Option<Make>) {
        let f = &mut self.found.fact;
        f.named = true;
        f.pbr |= pbr;
        let previous = &mut self.makes[ty as usize];
        if !f.types.insert(ty) && *previous != make {
            f.one_way = false;
            *previous = None;
            self.found.make = None;
        } else {
            *previous = make;
        }
        if (slot, !pbr) < self.rank {
            self.rank = (slot, !pbr);
            f.primary = Some(ty);
            if f.one_way {
                self.found.make = make;
            }
        }
    }

    fn resolve_makes(&mut self) {
        let f = &mut self.found.fact;
        let Some(primary) = f.primary else {
            return;
        };
        let content = |ty: Type| match self.makes[ty as usize] {
            Some(Make::Colour) if f.alpha == AlphaUse::Data => Some(Make::ColourData),
            // Colour can be both diffuse and an inner layer.
            None if ty == Type::Colour && f.alpha == AlphaUse::Data => Some(Make::ColourData),
            make => make,
        };
        let first = content(primary);
        f.one_way = if primary == Type::Cubemap {
            f.types.len() == 1
        } else {
            first.is_some() && f.types.iter().all(|&ty| content(ty) == first)
        };
    }

    fn on_mesh(&mut self, path: &Arc<str>, kinds: &BTreeSet<Kind>) {
        let f = &mut self.found.fact;
        f.meshes.push(path.clone());
        f.kinds.extend(kinds);
    }

    fn pbr_without_shape(&mut self, slot: u32, path: &str) {
        self.found.fact.red_only = false;
        if slot == 6 {
            let make = if path.strip_suffix(".dds").unwrap_or(path).ends_with("_f") {
                Make::ColourData
            } else {
                Make::Normal
            };
            self.typed(slot, true, Type::Feature1, Some(make));
        } else {
            self.slot(
                Shader {
                    second: TRUE_PBR,
                    ..Shader::default()
                },
                slot,
                path,
            );
        }
    }

    fn slot(&mut self, shader: Shader, slot: u32, path: &str) {
        self.slotted = true;
        let f = &mut self.found.fact;
        f.named = true;
        f.pbr |= shader.pbr();
        if shader.effect() {
            f.gradient |= slot == 1;
        } else {
            match shader.ty {
                Some(4 | 5) => {
                    f.kinds.insert(Kind::Skin);
                }
                Some(6) => {
                    f.kinds.insert(Kind::Hair);
                }
                _ => {}
            }
        }
        if slot == 0 {
            if shader.alpha & (1 << 9) != 0 {
                let old = if let AlphaUse::Cutout(t) = f.alpha {
                    t
                } else {
                    0
                };
                f.alpha = AlphaUse::Cutout(old.max(shader.threshold));
            } else if shader.alpha & 1 != 0 && f.alpha == AlphaUse::Data {
                f.alpha = AlphaUse::Blend;
            }
        }
        let usage = shader.slot(slot, path);
        f.red_only &= match (slot, usage) {
            (3, Some((Type::Parallax, _))) if shader.kind.is_none() => shader.landscape,
            (3, Some((Type::Parallax, _))) => !shader.pbr() || shader.second & (3 << 24) != 1 << 25,
            (5, Some((Type::Shine, _))) => shader.kind == Some(1),
            (7, Some((Type::Shine, _))) => {
                shader.kind == Some(1) && !shader.hair() && shader.first & MODEL != 0
            }
            _ => false,
        };
        if let Some((ty, make)) = usage {
            if slot == 5 && ty == Type::Shine {
                self.found.probe = Probe::Complex;
            }
            self.typed(slot, shader.pbr(), ty, make);
        }
    }
}

fn folder(path: &str) -> &str {
    let path = path.split_once('/').map_or(path, |(_, p)| p);
    match path.split_once('/') {
        Some(("dlc01" | "dlc02" | "_byoh", rest)) => rest,
        _ => path,
    }
}

fn mesh_kind(path: &str) -> Option<Kind> {
    let path = folder(path);
    if path.starts_with("landscape/mountains/") {
        return Some(Kind::Mountains);
    }
    let mut parts = path.split('/');
    match parts.next()? {
        "architecture" | "dungeons" => Some(Kind::Buildings),
        "clutter" | "furniture" => Some(Kind::Clutter),
        "actors"
            if matches!(
                parts.next(),
                Some(
                    "dragon"
                        | "dragons"
                        | "alduin"
                        | "paarthurnax"
                        | "odahviing"
                        | "durnehviir"
                        | "undeaddragon"
                        | "dragonundead"
                )
            ) =>
        {
            Some(Kind::Dragons)
        }
        _ => None,
    }
}

fn record_kind(sig: &str, part: Option<u32>) -> Option<Kind> {
    Some(match sig {
        "ARMO" | "ARMA" => Kind::Armour,
        "WEAP" | "AMMO" => Kind::Weapons,
        "MISC" | "CONT" | "FURN" => Kind::Clutter,
        "HDPT" if part == Some(3) => Kind::Hair,
        "GRAS" => Kind::Grass,
        _ => return None,
    })
}

fn mesh<'a>(
    meshes: &'a mut HashMap<Arc<str>, BTreeSet<Kind>>,
    path: &str,
) -> (&'a Arc<str>, &'a BTreeSet<Kind>) {
    if !meshes.contains_key(path) {
        meshes.insert(Arc::from(path), mesh_kind(path).into_iter().collect());
    }
    meshes.get_key_value(path).unwrap()
}

const EMPTY: usize = usize::MAX;

struct Shape {
    slots: [usize; 9],
    shader: Shader,
    patched: bool,
}

pub struct Collector {
    pub(crate) hair: HashMap<Arc<str>, Vec<usize>>,
    paths: HashMap<String, usize>,
    textures: Vec<Texture>,
    meshes: HashMap<Arc<str>, BTreeSet<Kind>>,
    shapes: HashMap<(Arc<str>, u32), Shape>,
    patcher: Patcher,
    faces: Vec<Found>,
}

impl Collector {
    pub fn new(rows: &Rows<'_>) -> Self {
        let mut c = Self {
            hair: HashMap::new(),
            paths: HashMap::with_capacity(rows.textures.len()),
            textures: Vec::with_capacity(rows.textures.len()),
            meshes: HashMap::new(),
            shapes: HashMap::new(),
            patcher: Patcher::default(),
            faces: vec![],
        };
        for t in rows.textures {
            c.paths.insert(t.path.clone(), c.textures.len());
            c.textures.push(Texture::new(Place {
                root: PathBuf::from(&t.root),
                in_archive: t.in_archive,
            }));
        }
        for r in rows.mesh_records {
            let path = mesh(&mut c.meshes, &r.mesh).0.clone();
            if let Some(k) = record_kind(&r.sig, r.part_type) {
                c.meshes.get_mut(&path).unwrap().insert(k);
            }
        }
        for r in rows.mesh_textures {
            if let Some(&id) = c.paths.get(&r.texture) {
                let (path, kinds) = mesh(&mut c.meshes, &r.mesh);
                let t = &mut c.textures[id];
                t.on_mesh(path, kinds);
                t.fallback = true;
                t.found.fact.named = true;
            }
        }
        c.records(rows);
        c.patcher = Patcher::new(rows.patcher, &c.paths, &mut c.textures);
        for (path, root) in rows.face_tints {
            let mut t = Texture::new(Place {
                root: root.clone(),
                in_archive: root
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bsa")),
            });
            t.found.fact.red_only = false;
            t.typed(0, false, Type::Colour, Some(Make::ColourData));
            t.found.fact.path = path.clone();
            c.faces.push(t.found);
        }
        c
    }

    pub fn mesh_use(&mut self, u: &TextureUse<'_>) {
        if u.slot >= 9 {
            return;
        }
        let id = self.id(u.texture);
        let (source, kinds) = mesh(&mut self.meshes, u.source_mesh.unwrap_or(u.mesh));
        let shader = Shader {
            kind: Some(u.shader_kind.into()),
            ty: u.shader_type,
            first: u.slsf1.unwrap_or_default(),
            second: u.slsf2.unwrap_or_default(),
            alpha: u.alpha_flags.unwrap_or_default(),
            threshold: u.alpha_threshold.unwrap_or_default(),
            landscape: false,
        };
        if let Some(t) = self.textures.get_mut(id) {
            t.on_mesh(source, kinds);
            t.slot(shader, u.slot, u.texture);
        }
        let path = if u.source_mesh.is_some() {
            mesh(&mut self.meshes, u.mesh).0
        } else {
            source
        };
        if u.slot == 1 && shader.hair() && id < self.textures.len() {
            self.hair.entry(path.clone()).or_default().push(id);
        }
        let shape = self
            .shapes
            .entry((path.clone(), u.shape_block))
            .or_insert(Shape {
                slots: [EMPTY; 9],
                shader,
                patched: u.patched,
            });
        shape.slots[u.slot as usize] = id;
    }

    fn id(&mut self, path: &str) -> usize {
        if let Some(&id) = self.paths.get(path) {
            return id;
        }
        // A missing input can still name a winning PBR file.
        let id = self.paths.len();
        self.paths.insert(path.to_owned(), id);
        id
    }

    fn records(&mut self, rows: &Rows<'_>) {
        let edids = |read: &PbrRead| {
            read.files
                .iter()
                .map(|f| f.edid().to_ascii_lowercase())
                .collect::<HashSet<_>>()
        };
        let sets = edids(rows.sets);
        let objects = edids(rows.objects);
        let mut links = HashMap::<u32, BTreeSet<Kind>>::new();
        for link in rows.txst_links {
            let kind = match (link.sig.as_str(), link.subrecord.as_str()) {
                ("ARMA", "NAM0" | "NAM1") | ("NPC_", "FTST") => Kind::Skin,
                ("LTEX", _) => Kind::Landscape,
                ("HDPT", _) if link.part_type == Some(3) => Kind::Hair,
                _ => continue,
            };
            links.entry(link.txst_formid).or_default().insert(kind);
        }
        let mut swaps = HashMap::<u32, Vec<(&str, Option<&ShapeView>)>>::new();
        for r in rows.mesh_records.iter().filter(|r| !r.swaps.is_empty()) {
            let mut by_index = HashMap::new();
            let mut skin = vec![];
            for shape in rows.swapped.get(&r.mesh).into_iter().flatten() {
                if let Some(i) = shape.index3d {
                    by_index.insert(i, shape);
                }
                if shape.shader_kind == 1 && shape.shader_type == Some(5) {
                    skin.push(shape);
                }
            }
            for swap in &r.swaps {
                let targets = swaps.entry(swap.txst_formid).or_default();
                if swap.is_skin() && !skin.is_empty() {
                    targets.extend(skin.iter().map(|&s| (r.mesh.as_str(), Some(s))));
                } else {
                    let shape = swap
                        .index
                        .and_then(|i| u32::try_from(i).ok())
                        .and_then(|i| by_index.get(&i).copied());
                    targets.push((&r.mesh, shape));
                }
            }
        }
        let mut txsts = HashMap::new();
        for r in rows.record_textures {
            if r.sig == "TXST" {
                let Some(index) = r
                    .subrecord
                    .strip_prefix("TX0")
                    .and_then(|s| s.parse::<usize>().ok())
                else {
                    continue;
                };
                let Some(&slot) = TX_TO_NIF.get(index) else {
                    continue;
                };
                let (slots, pbr, flags) = txsts.entry(r.formid).or_insert(([EMPTY; 9], false, 0));
                slots[slot as usize] = self.id(&r.texture);
                *pbr |= r.texture.starts_with(PBR)
                    || r.edid
                        .as_ref()
                        .is_some_and(|e| sets.contains(&e.to_ascii_lowercase()));
                *flags |= r.txst_flags.unwrap_or_default();
                continue;
            }
            let Some(t) = self
                .paths
                .get(&r.texture)
                .and_then(|&i| self.textures.get_mut(i))
            else {
                continue;
            };
            let f = &mut t.found.fact;
            f.named = true;
            t.fallback = true;
            match (r.sig.as_str(), r.subrecord.as_str()) {
                ("EFSH", "ICON" | "ICO2") | ("SPGD" | "EYES", "ICON") => {
                    t.typed(0, false, Type::Colour, Some(Make::Colour))
                }
                ("EFSH", "NAM8" | "NAM9") => f.gradient = true,
                ("CELL" | "WRLD", "XWEM") => t.typed(4, false, Type::Cubemap, None),
                ("RACE", "TINT") => t.typed(7, false, Type::Shine, Some(Make::Stored)),
                ("RACE", "ANAM" | "MODL") => {
                    f.kinds.insert(Kind::Skin);
                }
                ("WTHR" | "CLMT", _) => {
                    f.kinds.insert(Kind::Untouched);
                    t.typed(0, false, Type::Colour, Some(Make::Colour));
                }
                ("MATO", _) => {
                    f.pbr |= r
                        .edid
                        .as_ref()
                        .is_some_and(|e| objects.contains(&e.to_ascii_lowercase()))
                }
                _ => {}
            }
        }
        for (id, (slots, pbr, flags)) in txsts {
            let kinds = links.get(&id);
            let landscape = kinds.is_some_and(|k| k.contains(&Kind::Landscape));
            let mut apply = |path: Option<&str>, shape: Option<&ShapeView>| {
                let mut shader = match shape {
                    Some(s) => Shader {
                        kind: Some(s.shader_kind),
                        ty: s.shader_type,
                        first: s.slsf1.unwrap_or_default(),
                        second: s.slsf2.unwrap_or_default(),
                        alpha: s.alpha_flags.unwrap_or_default(),
                        threshold: s.alpha_threshold.unwrap_or_default(),
                        landscape: false,
                    },
                    None => Shader {
                        landscape,
                        first: if flags & 4 != 0 { MODEL } else { 0 },
                        ..Shader::default()
                    },
                };
                let pbr_from_set = pbr && !shader.pbr();
                if pbr {
                    shader.second |= TRUE_PBR;
                }
                for (slot, &i) in slots.iter().enumerate() {
                    let Some(t) = self.textures.get_mut(i) else {
                        continue;
                    };
                    if let Some(path) = path {
                        let (path, kinds) = self.meshes.get_key_value(path).unwrap();
                        if slot == 1 && shader.hair() {
                            self.hair.entry(path.clone()).or_default().push(i);
                        }
                        t.on_mesh(path, kinds);
                    }
                    if let Some(kinds) = kinds {
                        t.found.fact.kinds.extend(kinds);
                    }
                    let name = &rows.textures[i].path;
                    if shape.is_none()
                        && slot == 3
                        && !pbr
                        && !landscape
                        && !name.ends_with("_p.dds")
                    {
                        t.found.fact.red_only = false;
                        t.typed(3, pbr, Type::Shine, Some(Make::Stored));
                    } else if shape.is_none() && pbr {
                        t.pbr_without_shape(slot as u32, name);
                    } else {
                        // The original shape cannot tell us whether the set enables fuzz.
                        if slot == 3 && pbr_from_set {
                            t.found.fact.red_only = false;
                        }
                        t.slot(shader, slot as u32, name);
                    }
                    t.link(&slots, shader, rows.textures.len());
                }
            };
            if let Some(targets) = swaps.get(&id) {
                for &(path, shape) in targets {
                    apply(Some(path), shape);
                }
            } else {
                apply(None, None);
            }
        }
    }

    pub(crate) fn texture_count(&self) -> usize {
        self.textures.len() + self.faces.len()
    }

    pub(crate) fn normal_id(&self, path: &str) -> Option<usize> {
        let &id = self.paths.get(path)?;
        let types = &self.textures.get(id)?.found.fact.types;
        (types.contains(&Type::Normal) || types.contains(&Type::PbrNormal)).then_some(id)
    }

    pub(crate) fn mark_flow(&mut self, id: usize) {
        let t = &mut self.textures[id];
        t.makes[Type::Normal as usize] = Some(Make::Stored);
        let found = &mut t.found;
        let f = &mut found.fact;
        f.normal_flow = true;
        if f.types.remove(&Type::PbrNormal) {
            f.types.insert(Type::Normal);
        }
        if matches!(f.primary, Some(Type::Normal | Type::PbrNormal)) {
            f.primary = Some(Type::Normal);
            found.make = Some(Make::Stored);
        }
    }

    pub fn finish(self) -> Vec<Found> {
        self.finish_with_archives(true)
    }

    pub(crate) fn finish_with_archives(mut self, include_bsa: bool) -> Vec<Found> {
        let mut paths = vec![String::new(); self.paths.len()];
        for (path, id) in self.paths {
            paths[id] = path;
        }
        let mut candidates = HashSet::new();
        let count = self.textures.len();
        for ((mesh, _), shape) in self.shapes {
            for &id in &shape.slots {
                if let Some(t) = self.textures.get_mut(id) {
                    t.link(&shape.slots, shape.shader, count);
                }
            }
            if !self.patcher.entries.is_empty() && !shape.patched && !shape.shader.effect() {
                candidates.insert((mesh, shape.slots));
            }
        }
        if !candidates.is_empty() {
            self.patcher.exact = candidates
                .into_par_iter()
                .flat_map_iter(|(mesh, ids)| self.patcher.match_shape(&mesh, &ids, &paths))
                .collect();
        }
        let can_bake: Vec<_> = self
            .textures
            .iter()
            .map(|t| !t.found.fact.normal_flow && (include_bsa || !t.found.place.in_archive))
            .collect();
        let mut out = Vec::with_capacity(self.textures.len() + self.faces.len());
        for (id, mut t) in self.textures.into_iter().enumerate() {
            let path = &paths[id];
            t.by_name(path, &self.patcher);
            t.resolve_makes();
            let f = &mut t.found.fact;
            f.red_only &= t.slotted && !t.fallback;
            f.meshes.sort_unstable();
            f.meshes.dedup();
            t.colours.sort_unstable_by_key(|&i| &paths[i]);
            t.colours.dedup();
            f.colours = t.colours.into_iter().map(|i| paths[i].clone()).collect();
            t.found.normal = t
                .normals
                .iter()
                .filter(|&&i| can_bake[i])
                .map(|&i| &paths[i])
                .min()
                .cloned();
            f.has_normal = t.found.normal.is_some();
            if f.kinds.contains(&Kind::Grass) && f.types.contains(&Type::Colour) {
                t.found.probe = Probe::Grass;
            }
            out.push(t.found);
        }
        for (t, path) in out.iter_mut().zip(paths) {
            t.fact.path = path;
        }
        if !self.faces.is_empty() {
            let faces: HashSet<_> = self.faces.iter().map(|t| t.fact.path.as_str()).collect();
            out.retain(|t| !faces.contains(t.fact.path.as_str()));
            out.extend(self.faces);
        }
        out.sort_unstable_by(|a, b| a.fact.path.cmp(&b.fact.path));
        out
    }
}

impl Texture {
    fn link(&mut self, slots: &[usize; 9], shader: Shader, count: usize) {
        if slots[0] != EMPTY {
            self.colours.push(slots[0]);
        }
        if slots[1] < count && !shader.effect() && (shader.pbr() || shader.first & MODEL == 0) {
            self.normals.push(slots[1]);
        }
    }

    fn by_name(&mut self, path: &str, patcher: &Patcher) {
        let relative = folder(path);
        let f = &mut self.found.fact;
        f.gradient |= relative.starts_with("effects/gradients/");
        if f.gradient
            || matches!(
                relative.split('/').next(),
                Some("interface" | "sky" | "terrain" | "dyndolod")
            )
            || relative.split('/').any(|s| s == "lod")
        {
            f.kinds.insert(Kind::Untouched);
            f.named = true;
        }
        let base = path.strip_suffix(".dds").unwrap_or(path);
        let under_pbr = base.strip_prefix(PBR);
        f.pbr |= under_pbr.is_some();
        if f.pbr {
            let rest = under_pbr.unwrap_or(base);
            let (stem, slot) = match rest.rsplit_once('_') {
                Some((s, "n")) => (s, 1),
                Some((s, "g")) => (s, 2),
                Some((s, "p")) => (s, 3),
                Some((s, "rmaos")) => (s, 5),
                Some((s, "cnr" | "f")) => (s, 6),
                Some((s, "s")) => (s, 7),
                _ => (rest, 0),
            };
            if self.fallback || (under_pbr.is_some() && patcher.names(stem)) {
                f.named = true;
                if !self.slotted && f.primary.is_none() {
                    self.pbr_without_shape(slot, path);
                }
                return;
            }
        }
        if !self.fallback || self.slotted || f.primary.is_some() {
            return;
        }
        let Some((_, suffix)) = base.rsplit_once('_') else {
            return;
        };
        let mut shader = Shader::default();
        let slot = match suffix {
            "n" => 1,
            "msn" => {
                shader.first = MODEL;
                1
            }
            "g" | "sk" => 2,
            "p" => 3,
            "e" => 4,
            "m" | "em" => 5,
            "i" => 6,
            "s" => 7,
            _ => return,
        };
        self.slot(shader, slot, path);
    }
}

#[derive(Default)]
struct Patcher {
    stems: HashSet<String>,
    exact: HashSet<String>,
    entries: Vec<serde_json::Value>,
    index: MatchIndex,
}

fn strip_pbr(path: &str) -> Option<&str> {
    path.strip_prefix(PBR).or_else(|| path.strip_prefix("pbr/"))
}

impl Patcher {
    fn new(read: &PbrRead, paths: &HashMap<String, usize>, textures: &mut [Texture]) -> Self {
        let mut p = Self::default();
        for file in &read.files {
            let (entries, default) = file.entries();
            for entry in entries {
                let entry = pgpsim::prepare(entry, default);
                let mut needs_shape = false;
                for name in pgpsim::named_textures(&entry) {
                    match name {
                        Named::Put { slot, path } => {
                            if let Some(t) = paths.get(&path).and_then(|&id| textures.get_mut(id)) {
                                t.pbr_without_shape(slot, &path);
                            }
                        }
                        Named::Stem { stem, .. } => {
                            p.stems.insert(stem);
                            if let Some(rename) = entry["rename"].as_str() {
                                let rename = rename.to_ascii_lowercase().replace('\\', "/");
                                let rename =
                                    rename.trim_start_matches('/').trim_end_matches(".dds");
                                let stem = strip_pbr(rename).unwrap_or(rename);
                                p.stems.insert(stem.to_owned());
                            }
                        }
                        Named::Match { .. } | Named::Fragment(_) => needs_shape = true,
                    }
                }
                if needs_shape {
                    p.entries.push(entry);
                }
            }
        }
        p.index = MatchIndex::new(&p.entries);
        p
    }

    fn names(&self, stem: &str) -> bool {
        self.exact.contains(stem)
            || self.stems.contains(stem)
            || stem
                .match_indices('/')
                .any(|(i, _)| self.stems.contains(&stem[i + 1..]))
    }

    fn match_shape(
        &self,
        mesh: &str,
        ids: &[usize; 9],
        paths: &[String],
    ) -> impl Iterator<Item = String> + '_ {
        let mut slots = pgpsim::MaterialState::builtin_default().slots;
        for (slot, &id) in slots.iter_mut().zip(ids) {
            if let Some(path) = paths.get(id) {
                slot.raw = path.replace('/', "\\");
            }
        }
        let mesh = mesh.replace('/', "\\");
        self.index
            .candidates(&ShapeKeys::of(&slots))
            .into_iter()
            .filter_map(move |i| {
                let entry = &self.entries[i];
                if !pgpsim::shape_matches(entry, &mesh, &slots) {
                    return None;
                }
                let path = pgpsim::matched_path(entry, &slots)?.replace('\\', "/");
                Some(strip_pbr(path.trim_start_matches('/'))?.to_owned())
            })
    }
}
