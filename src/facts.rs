use crate::rules::{AlphaUse, Fact};
use crate::settings::{Kind, Type};
use modscan::facts::{
    MeshRecord, MeshTexture, RecordTexture, TextureUse, TxstLink, WinningTexture,
};
use modscan::pbr::{Named, PbrRead};
use modscan::plugin_store::TX_TO_NIF;
use modscan::store::ShapeView;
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
    effect: bool,
    ty: Option<u32>,
    first: u32,
    second: u32,
    alpha: u16,
    threshold: u8,
}

impl Shader {
    fn pbr(self) -> bool {
        !self.effect && self.second & TRUE_PBR != 0
    }

    fn slot(self, slot: u32) -> Option<(Type, Option<Make>)> {
        use Make as M;
        use Type::*;
        if self.effect {
            return (slot == 0).then_some((Colour, Some(M::Colour)));
        }
        let model = self.first & MODEL != 0;
        let (ty, make) = match (self.pbr(), slot) {
            (false, 0) => (Colour, M::Colour),
            (false, 1) => (Normal, if model { M::ModelSpace } else { M::Normal }),
            (_, 2) => (Shine, M::ColourData),
            (false, 3) if self.ty == Some(4) => (Shine, M::Stored),
            (false, 3) if matches!(self.ty, None | Some(3 | 7)) => (Parallax, M::Stored),
            (false, 4) => return Some((Cubemap, None)),
            (false, 5) => (Shine, M::Stored),
            (false, 6) if matches!(self.ty, None | Some(4 | 11)) => (Colour, M::ColourData),
            (false, 7) if !model && self.second & (1 << 27) != 0 => (Shine, M::ColourData),
            (false, 7) => (Shine, M::Stored),
            (true, 0) => (PbrColour, M::Colour),
            (true, 1) => (PbrNormal, M::Normal),
            (true, 3) => (Parallax, M::Stored),
            (true, 5) => (Rmaos, M::Stored),
            (true, 6) if self.ty == Some(11) && self.second & (3 << 24) == 1 << 25 => {
                (Feature1, M::ColourData)
            }
            (true, 6) => (Feature1, M::Normal),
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
            self.found.make = None;
        }
        *previous = make;
        if (slot, !pbr) < self.rank {
            self.rank = (slot, !pbr);
            f.primary = Some(ty);
            if f.one_way {
                self.found.make = make;
            }
        }
    }

    fn on_mesh(&mut self, path: &Arc<str>, kinds: &BTreeSet<Kind>) {
        let f = &mut self.found.fact;
        f.meshes.push(path.clone());
        f.kinds.extend(kinds);
    }

    fn slot(&mut self, shader: Shader, slot: u32) {
        self.slotted = true;
        let f = &mut self.found.fact;
        f.named = true;
        f.pbr |= shader.pbr();
        if shader.effect {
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
        if slot == 5 && !shader.pbr() && !shader.effect {
            self.found.probe = Probe::Complex;
        }
        if let Some((ty, make)) = shader.slot(slot) {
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
            effect: u.shader_kind == 2,
            ty: Some(u.shader_type.unwrap_or_default()),
            first: u.slsf1.unwrap_or_default(),
            second: u.slsf2.unwrap_or_default(),
            alpha: u.alpha_flags.unwrap_or_default(),
            threshold: u.alpha_threshold.unwrap_or_default(),
        };
        if let Some(t) = self.textures.get_mut(id) {
            t.on_mesh(source, kinds);
            t.slot(shader, u.slot);
        }
        let path = if u.source_mesh.is_some() {
            mesh(&mut self.meshes, u.mesh).0
        } else {
            source
        };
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
            let mut apply = |path: Option<&str>, shape: Option<&ShapeView>| {
                let mut shader = match shape {
                    Some(s) => Shader {
                        effect: s.shader_kind == 2,
                        ty: Some(s.shader_type.unwrap_or_default()),
                        first: s.slsf1.unwrap_or_default(),
                        second: s.slsf2.unwrap_or_default(),
                        alpha: s.alpha_flags.unwrap_or_default(),
                        threshold: s.alpha_threshold.unwrap_or_default(),
                    },
                    None => Shader {
                        first: if flags & 4 != 0 { MODEL } else { 0 },
                        ..Shader::default()
                    },
                };
                if pbr {
                    shader.second |= TRUE_PBR;
                }
                for (slot, &i) in slots.iter().enumerate() {
                    let Some(t) = self.textures.get_mut(i) else {
                        continue;
                    };
                    if let Some(path) = path {
                        let (path, kinds) = self.meshes.get_key_value(path).unwrap();
                        t.on_mesh(path, kinds);
                    }
                    if let Some(kinds) = links.get(&id) {
                        t.found.fact.kinds.extend(kinds);
                    }
                    t.slot(shader, slot as u32);
                    t.link(&slots, shader);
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

    pub fn finish(mut self) -> Vec<Found> {
        let mut paths = vec![String::new(); self.paths.len()];
        for (path, id) in self.paths {
            paths[id] = path;
        }
        for ((mesh, _), shape) in self.shapes {
            for &id in &shape.slots {
                if let Some(t) = self.textures.get_mut(id) {
                    t.link(&shape.slots, shape.shader);
                }
            }
            if !shape.patched && !shape.shader.effect {
                self.patcher.match_shape(&mesh, &shape.slots, &paths);
            }
        }
        let mut out = Vec::with_capacity(self.textures.len() + self.faces.len());
        for (id, mut t) in self.textures.into_iter().enumerate() {
            let path = &paths[id];
            t.by_name(path, &self.patcher);
            let f = &mut t.found.fact;
            f.meshes.sort_unstable();
            f.meshes.dedup();
            t.colours.sort_unstable_by_key(|&i| &paths[i]);
            t.colours.dedup();
            f.colours = t.colours.into_iter().map(|i| paths[i].clone()).collect();
            t.found.normal = t.normals.iter().map(|&i| &paths[i]).min().cloned();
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
    fn link(&mut self, slots: &[usize; 9], shader: Shader) {
        if slots[0] != EMPTY {
            self.colours.push(slots[0]);
        }
        if slots[1] != EMPTY && !shader.effect && (shader.pbr() || shader.first & MODEL == 0) {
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
        if let Some(rest) = base.strip_prefix(PBR) {
            f.pbr = true;
            let (stem, slot) = match rest.rsplit_once('_') {
                Some((s, "n")) => (s, 1),
                Some((s, "g")) => (s, 2),
                Some((s, "p")) => (s, 3),
                Some((s, "rmaos")) => (s, 5),
                Some((s, "cnr" | "f")) => (s, 6),
                Some((s, "s")) => (s, 7),
                _ => (rest, 0),
            };
            if patcher.names(stem) {
                f.named = true;
                if !self.slotted && f.primary.is_none() {
                    if rest.ends_with("_f") {
                        self.typed(6, true, Type::Feature1, Some(Make::ColourData));
                    } else {
                        self.slot(
                            Shader {
                                second: TRUE_PBR,
                                ..Shader::default()
                            },
                            slot,
                        );
                    }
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
        self.slot(shader, slot);
    }
}

// modscan exposes pgpsim's names but not its matcher. The scan has canonical paths.
#[derive(Default)]
struct Patcher {
    stems: HashSet<String>,
    exact: HashSet<String>,
    matches: HashMap<String, Vec<(usize, usize)>>,
    fragments: globset::GlobSet,
    fragment_entries: Vec<usize>,
    filters: Vec<String>,
    diffuse: String,
    hits: Vec<usize>,
    seen: HashSet<usize>,
}

fn stem(path: &str, slot: usize) -> &str {
    let base = path.strip_suffix(".dds").unwrap_or(path);
    if slot == 0 {
        return base
            .strip_suffix("_d")
            .or_else(|| base.strip_suffix("mask"))
            .unwrap_or(base);
    }
    let Some((prefix, suffix)) = base.rsplit_once('_') else {
        return base;
    };
    match (slot, suffix) {
        (1, "msn" | "n")
        | (2, "g" | "sk")
        | (3, "p")
        | (4, "e")
        | (5, "em" | "envmask" | "m" | "rmaos")
        | (6, "cnr" | "f" | "i" | "s")
        | (7, "b" | "bl" | "flow") => prefix,
        _ => base,
    }
}

impl Patcher {
    fn new(read: &PbrRead, paths: &HashMap<String, usize>, textures: &mut [Texture]) -> Self {
        let mut p = Self::default();
        let mut fragments = globset::GlobSetBuilder::new();
        for file in &read.files {
            let (entries, default) = file.entries();
            let mut names = file.named().into_iter().peekable();
            while let Some(&(i, _)) = names.peek() {
                let field = |key: &str| {
                    entries[i]
                        .get(key)
                        .or_else(|| default.get(key))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_ascii_lowercase().replace('\\', "/"))
                };
                let rename = field("rename");
                let mut index = None;
                // A stem already names every possible output tail of this entry.
                let mut has_stem = false;
                while let Some((_, name)) = names.next_if(|(j, _)| *j == i) {
                    match name {
                        Named::Put { slot, path } => {
                            if let Some(t) = paths.get(&path).and_then(|&id| textures.get_mut(id)) {
                                t.slot(
                                    Shader {
                                        second: TRUE_PBR,
                                        ..Shader::default()
                                    },
                                    slot,
                                );
                            }
                        }
                        Named::Stem { stem, .. } => {
                            has_stem = true;
                            p.stems.insert(stem);
                            if let Some(rename) = &rename {
                                p.stems.insert(
                                    rename
                                        .trim_start_matches('/')
                                        .trim_end_matches(".dds")
                                        .to_owned(),
                                );
                            }
                        }
                        Named::Match { .. } | Named::Fragment(_)
                            if has_stem || rename.is_some() => {}
                        Named::Match { slot, path } => {
                            let index = *index.get_or_insert(p.filters.len());
                            p.matches
                                .entry(path)
                                .or_default()
                                .push((slot as usize, index));
                        }
                        Named::Fragment(fragment) => {
                            let index = *index.get_or_insert(p.filters.len());
                            fragments.add(
                                globset::Glob::new(&format!("*{}*", globset::escape(&fragment)))
                                    .unwrap(),
                            );
                            p.fragment_entries.push(index);
                        }
                    }
                }
                if index.is_some() {
                    p.filters.push(field("nif_filter").unwrap_or_default());
                }
            }
        }
        p.fragments = fragments.build().unwrap();
        p
    }

    fn names(&self, stem: &str) -> bool {
        self.exact.contains(stem)
            || self.stems.contains(stem)
            || stem
                .match_indices('/')
                .any(|(i, _)| self.stems.contains(&stem[i + 1..]))
    }

    fn match_shape(&mut self, mesh: &str, slots: &[usize; 9], paths: &[String]) {
        if self.filters.is_empty() {
            return;
        }
        let path = |slot: usize| paths.get(slots[slot]).map_or("", String::as_str);
        let diffuse = path(0).strip_suffix(".dds").unwrap_or(path(0));
        let diffuse = if let Some(rest) = diffuse.strip_prefix(PBR) {
            self.diffuse.clear();
            self.diffuse.push_str("textures/");
            self.diffuse.push_str(rest);
            self.diffuse.as_str()
        } else {
            diffuse
        };
        self.seen.clear();
        let mut matched = |index: usize, base: &str| {
            if !self.seen.insert(index) {
                return;
            }

            if !mesh.starts_with("meshes/actors/character/facegendata/facegeom/")
                && !mesh.starts_with("calientetools/bodyslide/shapedata/")
                && !mesh.contains(&self.filters[index])
            {
                return;
            }
            let Some(rest) = base
                .strip_prefix(PBR)
                .or_else(|| base.strip_prefix("textures/"))
            else {
                return;
            };
            if !self.exact.contains(rest) {
                self.exact.insert(rest.to_owned());
            }
        };
        if !self.fragments.is_empty() && !diffuse.is_empty() {
            self.fragments.matches_into(diffuse, &mut self.hits);
            for &i in &self.hits {
                matched(self.fragment_entries[i], diffuse);
            }
        }
        for slot in 0..8 {
            let value = path(slot);
            if let Some(entries) = self.matches.get(value) {
                for &(want, index) in entries {
                    if want == slot {
                        matched(index, stem(value, slot));
                    }
                }
            }
        }
    }
}
