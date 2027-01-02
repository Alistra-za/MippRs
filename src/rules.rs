use crate::settings::{Family, Kind, Line, Match, Max, MipMode, Rule, Settings, Type};
use globset::{Glob, GlobBuilder, GlobMatcher};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaUse {
    Data,
    Blend,
    Cutout(u8),
}

#[derive(Clone, Debug)]
pub struct Fact {
    pub path: String,
    pub primary: Option<Type>,
    pub types: BTreeSet<Type>,
    pub named: bool,
    pub pbr: bool,
    pub normal_flow: bool,
    pub kinds: BTreeSet<Kind>,
    pub meshes: Vec<Arc<str>>,
    pub one_way: bool,
    pub alpha: AlphaUse,
    pub levels: Vec<(u32, u32)>,
    pub block: bool,
    pub cube: bool,
    pub complex_grass: bool,
    pub compressible: bool,
    pub red_only: bool,
    pub grey: Option<bool>,
    pub gradient: bool,
    pub mips_possible: bool,
    pub colours: Vec<String>,
    pub has_normal: bool,
}

impl Default for Fact {
    fn default() -> Self {
        Self {
            levels: vec![(4, 4)],
            ..Self::unread()
        }
    }
}

impl Fact {
    pub fn family(&self) -> Family {
        if self.pbr || self.normal_flow {
            Family::CommunityShaders
        } else {
            self.types
                .iter()
                .map(|ty| ty.family())
                .max()
                .unwrap_or(Family::Vanilla)
        }
    }

    pub(crate) fn excluded(&self, s: &Settings) -> Option<Skip> {
        let family = self.family();
        if family.included(s) {
            return None;
        }
        Some(match family {
            Family::Complex => Skip::ComplexOff,
            Family::CommunityShaders => Skip::PbrOff,
            Family::Vanilla => unreachable!(),
        })
    }

    pub(crate) fn unread() -> Self {
        Self {
            path: String::new(),
            primary: None,
            types: BTreeSet::new(),
            named: true,
            pbr: false,
            normal_flow: false,
            kinds: BTreeSet::new(),
            meshes: Vec::new(),
            one_way: true,
            alpha: AlphaUse::Data,
            levels: Vec::new(),
            block: false,
            cube: false,
            complex_grass: false,
            compressible: false,
            red_only: false,
            grey: None,
            gradient: false,
            mips_possible: true,
            colours: Vec::new(),
            has_normal: false,
        }
    }
}

#[derive(Debug)]
pub struct BadRule {
    pub index: usize,
    pub message: String,
}

pub fn clean_path(text: &str, root: &str) -> String {
    let mut path = text.trim().replace('\\', "/");
    path.make_ascii_lowercase();
    if let Some(i) = path.rfind(&format!("/{root}/")) {
        return path[i + 1..].to_owned();
    }
    let mut path = path.trim_start_matches('/');
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches('/');
    }
    if !path.is_empty()
        && !path.starts_with(&format!("{root}/"))
        && path != "**"
        && !path.starts_with("**/")
    {
        return format!("{root}/{path}");
    }
    path.to_owned()
}

fn glob(text: &str, root: &str) -> Result<Glob, String> {
    GlobBuilder::new(&clean_path(text, root))
        .literal_separator(true)
        .build()
        .map_err(|err| err.to_string())
}

pub fn check_path(text: &str, root: &str) -> Result<(), String> {
    glob(text, root).map(|_| ())
}

#[derive(Debug)]
enum Pattern {
    Texture(String),
    TexturePath(GlobMatcher),
    MeshPath(GlobMatcher),
    Kind(Kind),
}

#[derive(Debug)]
pub struct Matcher<'a> {
    entries: Vec<(usize, Pattern, &'a Rule)>,
    all: Option<&'a Rule>,
}

impl<'a> Matcher<'a> {
    pub fn new(rules: &'a [Rule]) -> Result<Matcher<'a>, BadRule> {
        let mut entries = Vec::with_capacity(rules.len());
        let mut all = None;
        for (index, rule) in rules.iter().enumerate() {
            let compile = |text, root| {
                glob(text, root)
                    .map(|g| g.compile_matcher())
                    .map_err(|message| BadRule { index, message })
            };
            let pattern = match &rule.matches {
                Match::Texture(s) | Match::TexturePath(s) | Match::MeshPath(s)
                    if s.trim().is_empty() =>
                {
                    continue
                }
                Match::Texture(s) => Pattern::Texture(clean_path(s, "textures")),
                Match::TexturePath(s) => Pattern::TexturePath(compile(s, "textures")?),
                Match::MeshPath(s) => Pattern::MeshPath(compile(s, "meshes")?),
                Match::Kind(kind) => Pattern::Kind(*kind),
                Match::All => {
                    all = Some(rule);
                    continue;
                }
            };
            entries.push((index, pattern, rule));
        }
        entries.sort_by_key(|&(index, _, _)| rules[index].matches.group());
        Ok(Self { entries, all })
    }

    pub fn line(&self, fact: &Fact, ty: Type) -> Option<(usize, &'a Line)> {
        for (index, pattern, rule) in &self.entries {
            let fits = match pattern {
                Pattern::Texture(path) => path == &fact.path,
                Pattern::TexturePath(glob) => glob.is_match(&fact.path),
                Pattern::MeshPath(glob) => {
                    fact.meshes.iter().any(|mesh| glob.is_match(mesh.as_ref()))
                }
                Pattern::Kind(kind) => fact.kinds.contains(kind),
            };
            if !fits {
                continue;
            }
            if let Some(line) = rule.line(Some(ty)) {
                return Some((*index, line));
            }
        }
        None
    }

    pub(crate) fn optimise(&self, fact: &Fact, main: bool) -> bool {
        fact.red_only
            && fact
                .types
                .iter()
                .all(|&ty| self.effective(fact, ty).optimise.unwrap_or(main))
    }

    pub(crate) fn effective(&self, fact: &Fact, ty: Type) -> Line {
        self.line(fact, ty)
            .map(|(_, line)| *line)
            .unwrap_or_default()
            .with_defaults(self.all, Some(ty))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mips {
    pub rebuild: bool,
    pub bake: bool,
    pub fill: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    NotNamed,
    PbrOff,
    ComplexOff,
    Unread,
    Unclear,
    SeveralTypes,
    CubeSlot,
    GrassSize,
    Format,
    NoStoredMip,
    Gradient,
    CompressTooSmall,
    CompressSides,
    NotGrey,
}

impl Skip {
    pub fn text(self) -> &'static str {
        match self {
            Self::NotNamed => "Nothing uses these files, so their mips were not checked",
            Self::PbrOff | Self::ComplexOff => "switched off under Textures",
            Self::Unread => "it could not be read",
            Self::Unclear => "its use is unclear, so its mips were left alone",
            Self::SeveralTypes => "it is used in several ways, so its mips were left alone",
            Self::CubeSlot => "it is in a cubemap slot but is no cubemap",
            Self::GrassSize => "complex grass needs sides that are powers of two",
            Self::Format => "new mips are not possible for its format",
            Self::NoStoredMip => "it holds no small enough mip, and making mips is off for it",
            Self::Gradient => "a colour gradient, compression would show as bands",
            Self::CompressTooSmall => "too small to compress",
            Self::NotGrey => "not plain grey, so not stored as BC4",
            Self::CompressSides => "its sides are not multiples of 4, so it cannot be compressed",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Flat,
    Cube,
    Grass,
}

#[derive(Debug, Default)]
pub struct Edit {
    pub layout: Layout,
    pub mips: Option<Mips>,
    pub to: Option<(u32, u32)>,
    pub compress: bool,
    pub optimise: bool,
    pub skips: Vec<Skip>,
}

impl Edit {
    pub fn changes(&self) -> bool {
        self.mips.is_some() || self.to.is_some() || self.compress || self.optimise
    }
}

fn long((w, h): (u32, u32)) -> u32 {
    w.max(h)
}

fn whole_blocks((w, h): (u32, u32)) -> bool {
    w.is_multiple_of(4) && h.is_multiple_of(4)
}

fn size(fact: &Fact, max: Max, min: u32, colour: Option<u32>) -> (u32, u32) {
    let mut current = fact.levels[0];
    let limit = match (max, colour) {
        (Max::Side(n), _) => n,
        (Max::HalfOwn, _) => long(current) / 2,
        (Max::QuarterOwn, _) => long(current) / 4,
        (Max::SameAsColour, Some(n)) => n,
        (Max::HalfOfColour, Some(n)) => n / 2,
        (Max::QuarterOfColour, Some(n)) => n / 4,
        _ => return current,
    };
    while long(current) > limit.max(1) {
        let next = ((current.0 / 2).max(1), (current.1 / 2).max(1));
        if next.0.min(next.1) < min
            || (fact.block && !whole_blocks(next))
            || (fact.complex_grass && next.0 * 2 != next.1)
        {
            break;
        }
        current = next;
    }
    current
}

fn mips(
    s: &Settings,
    fact: &Fact,
    line: &Line,
    matcher: &Matcher<'_>,
) -> Result<Option<Mips>, Skip> {
    if !line.mips.unwrap_or(s.mips) {
        return Ok(None);
    }
    let mode = line.build.unwrap_or(s.mip_mode);
    let end = if fact.complex_grass { 2 } else { 1 };
    let needed = match mode {
        MipMode::Add => long(*fact.levels.last().unwrap()) > s.advanced.complete_at.max(end),
        MipMode::Rebuild => long(fact.levels[0]) > end,
    };
    if !needed {
        return Ok(None);
    }
    let ty = fact.primary.ok_or(Skip::Unclear)?;
    for &other in &fact.types {
        if other != ty && !matcher.effective(fact, other).mips.unwrap_or(s.mips) {
            return Ok(None);
        }
    }
    if !fact.one_way {
        return Err(Skip::SeveralTypes);
    }
    if ty == Type::Cubemap && !fact.cube {
        return Err(Skip::CubeSlot);
    }
    if fact.complex_grass && !fact.levels[0].0.is_power_of_two() {
        return Err(Skip::GrassSize);
    }
    Ok(Some(Mips {
        rebuild: mode == MipMode::Rebuild,
        bake: !fact.cube
            && !fact.complex_grass
            && fact.types.len() == 1
            && s.bake
            && !line.bake_off
            && ty.bakes()
            && fact.has_normal,
        fill: !fact.cube
            && s.fill
            && !line.fill_off
            && ty.is_colour()
            && fact.alpha != AlphaUse::Data,
    }))
}

fn compression(s: &Settings, fact: &Fact, result: (u32, u32)) -> Result<(), Skip> {
    if fact.gradient {
        Err(Skip::Gradient)
    } else if long(result) <= s.advanced.compress_min_side {
        Err(Skip::CompressTooSmall)
    } else if !whole_blocks(result) {
        Err(Skip::CompressSides)
    } else {
        Ok(())
    }
}

fn plan_one(
    s: &Settings,
    matcher: &Matcher<'_>,
    fact: &Fact,
    is_colour: bool,
    colour: Option<u32>,
) -> Edit {
    let mut edit = Edit::default();
    if !fact.named {
        edit.skips.push(Skip::NotNamed);
    } else if let Some(reason) = fact.excluded(s) {
        edit.skips.push(reason);
    } else if fact.levels.is_empty() {
        edit.skips.push(Skip::Unread);
    }
    if !edit.skips.is_empty() {
        return edit;
    }

    edit.layout = if fact.cube {
        Layout::Cube
    } else if fact.complex_grass {
        Layout::Grass
    } else {
        Layout::Flat
    };
    let primary = fact.primary.unwrap_or(Type::Colour);
    let line = matcher.effective(fact, primary);
    match mips(s, fact, &line, matcher) {
        Ok(mips) => edit.mips = mips,
        Err(reason) => edit.skips.push(reason),
    }
    let top = fact.levels[0];
    let mut target = top;
    if line.resize.unwrap_or(s.resize) {
        target = (1, 1);
        let others = fact
            .types
            .iter()
            .copied()
            .filter(|&ty| ty != primary)
            .map(|ty| (ty, matcher.effective(fact, ty)));
        for (ty, row) in std::iter::once((primary, line)).chain(others) {
            if !row.resize.unwrap_or(s.resize) {
                target = top;
                break;
            }
            let main = &s.sizes[&ty];
            let mut max = row.max.unwrap_or(main.max);
            if max.follows_colour() {
                if ty.is_colour() {
                    max = main.max;
                } else if is_colour {
                    // A colour shared with another type must not depend on another colour.
                    continue;
                }
            }
            let reference = if ty.is_colour() { None } else { colour };
            target = target.max(size(fact, max, row.min.unwrap_or(main.min), reference));
        }
    }
    let grey = fact.grey.filter(|_| matcher.optimise(fact, s.optimise));
    if target != top {
        let can_make_target = edit.mips.is_some()
            && (fact.mips_possible || grey == Some(true) && compression(s, fact, target).is_ok());
        if can_make_target || fact.levels.contains(&target) {
            edit.to = Some(target);
        }
    }
    let result = compression(s, fact, edit.to.unwrap_or(top));
    edit.optimise = grey == Some(true) && result.is_ok();
    if edit.mips.is_some() && !fact.mips_possible && !edit.optimise {
        edit.mips = None;
        edit.skips.push(Skip::Format);
    }
    if target != top && edit.to.is_none() && edit.mips.is_none() {
        edit.skips.push(Skip::NoStoredMip);
    }
    if grey == Some(false) {
        edit.skips.push(Skip::NotGrey);
    }
    if grey == Some(true)
        || line.compress.unwrap_or(s.compress) && fact.compressible && fact.primary.is_some()
    {
        if let Err(reason) = result {
            edit.skips.push(reason);
        } else {
            edit.compress = !edit.optimise;
        }
    }
    edit
}

pub fn plan(settings: &Settings, facts: &[Fact]) -> Result<Vec<Edit>, BadRule> {
    let matcher = Matcher::new(&settings.rules)?;
    let mut edits: Vec<_> = facts.iter().map(|_| Edit::default()).collect();
    let mut colours = HashMap::new();
    for colour_pass in [true, false] {
        for (fact, edit) in facts.iter().zip(&mut edits) {
            let is_colour = fact.types.iter().any(|ty| ty.is_colour());
            if is_colour != colour_pass {
                continue;
            }
            let colour = if !is_colour {
                fact.colours
                    .iter()
                    .filter_map(|path| colours.get(path.as_str()))
                    .copied()
                    .max()
            } else {
                None
            };
            *edit = plan_one(settings, &matcher, fact, is_colour, colour);
            if is_colour && !fact.levels.is_empty() {
                colours.insert(fact.path.as_str(), long(edit.to.unwrap_or(fact.levels[0])));
            }
        }
    }
    Ok(edits)
}
