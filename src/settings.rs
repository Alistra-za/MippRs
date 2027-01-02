use std::collections::BTreeMap;
use std::path::PathBuf;

use engine::config::Effort;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Vanilla,
    Complex,
    CommunityShaders,
}

impl Family {
    pub const ALL: [Self; 3] = [Self::Vanilla, Self::Complex, Self::CommunityShaders];

    pub(crate) fn included(self, s: &Settings) -> bool {
        match self {
            Self::Vanilla => true,
            Self::Complex => s.complex,
            Self::CommunityShaders => s.pbr,
        }
    }

    pub(crate) fn in_sentence(self) -> &'static str {
        match self {
            Self::Complex => "complex material",
            _ => self.label(),
        }
    }

    pub(crate) fn heading(self) -> &'static str {
        match self {
            Self::Complex => "Complex",
            _ => self.label(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Complex => "Complex material",
            Self::CommunityShaders => "Community Shaders",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Colour,
    Normal,
    Shine,
    Parallax,
    Cubemap,
    Complex,
    PbrColour,
    PbrNormal,
    Rmaos,
    Feature1,
    Feature2,
}

impl Type {
    pub fn family(self) -> Family {
        match self {
            Self::Colour | Self::Normal | Self::Shine | Self::Parallax | Self::Cubemap => {
                Family::Vanilla
            }
            Self::Complex => Family::Complex,
            Self::PbrColour | Self::PbrNormal | Self::Rmaos | Self::Feature1 | Self::Feature2 => {
                Family::CommunityShaders
            }
        }
    }

    pub const ALL: [Type; 11] = {
        use Type::*;
        [
            Colour, Normal, Shine, Parallax, Cubemap, Complex, PbrColour, PbrNormal, Rmaos,
            Feature1, Feature2,
        ]
    };

    fn id_and_label(self) -> (&'static str, &'static str) {
        match self {
            Self::Colour => ("colour", "Colour"),
            Self::Normal => ("normal", "Normal maps"),
            Self::Shine => ("shine", "Shine and glow"),
            Self::Parallax => ("parallax", "Parallax"),
            Self::Cubemap => ("cubemap", "Cubemaps"),
            Self::Complex => ("complex", Family::Complex.label()),
            Self::PbrColour => ("pbr-colour", "PBR colour"),
            Self::PbrNormal => ("pbr-normal", "PBR normal"),
            Self::Rmaos => ("rmaos", "RMAOS"),
            Self::Feature1 => ("feature-1", "Feature 1"),
            Self::Feature2 => ("feature-2", "Feature 2"),
        }
    }

    pub fn id(self) -> &'static str {
        self.id_and_label().0
    }

    pub fn label(self) -> &'static str {
        self.id_and_label().1
    }

    pub fn is_colour(self) -> bool {
        matches!(self, Self::Colour | Self::PbrColour)
    }

    pub fn bakes(self) -> bool {
        matches!(self, Self::Rmaos | Self::Complex)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Mountains,
    Skin,
    Dragons,
    Armour,
    Weapons,
    Buildings,
    Clutter,
    Hair,
    Landscape,
    Grass,
    Untouched,
}

impl Kind {
    pub const ALL: [Kind; 11] = {
        use Kind::*;
        [
            Mountains, Skin, Dragons, Armour, Weapons, Buildings, Clutter, Hair, Landscape, Grass,
            Untouched,
        ]
    };

    fn id_and_label(self) -> (&'static str, &'static str) {
        match self {
            Self::Mountains => ("mountains", "Mountains"),
            Self::Skin => ("skin", "Skin"),
            Self::Dragons => ("dragons", "Dragons"),
            Self::Armour => ("armour", "Armour and clothes"),
            Self::Weapons => ("weapons", "Weapons"),
            Self::Buildings => ("buildings", "Buildings and dungeons"),
            Self::Clutter => ("clutter", "Clutter and furniture"),
            Self::Hair => ("hair", "Hair"),
            Self::Landscape => ("landscape", "Landscape"),
            Self::Grass => ("grass", "Grass"),
            Self::Untouched => ("untouched", "Menus, sky, LOD, gradients"),
        }
    }

    pub fn id(self) -> &'static str {
        self.id_and_label().0
    }

    pub fn label(self) -> &'static str {
        self.id_and_label().1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Max {
    NoLimit,
    Side(u32),
    HalfOwn,
    QuarterOwn,
    SameAsColour,
    HalfOfColour,
    QuarterOfColour,
}

impl Max {
    pub fn follows_colour(self) -> bool {
        matches!(
            self,
            Self::SameAsColour | Self::HalfOfColour | Self::QuarterOfColour
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sizes {
    pub max: Max,
    pub min: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MipMode {
    Add,
    Rebuild,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Quality {
    Fast,
    Default,
    Max,
}

impl Quality {
    pub fn effort(self) -> Effort {
        match self {
            Self::Fast => Effort::Fast,
            Self::Default => Effort::Default,
            Self::Max => Effort::Max,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Preset {
    MakeMipmaps,
    MipmapsCompress,
    Quality,
    Balanced,
    Performance,
    Custom,
}

impl Preset {
    pub(crate) fn quality(self) -> Option<Quality> {
        match self {
            Self::MakeMipmaps => Some(Quality::Fast),
            Self::MipmapsCompress => Some(Quality::Default),
            Self::Quality | Self::Balanced | Self::Performance | Self::Custom => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Match {
    Texture(String),
    TexturePath(String),
    MeshPath(String),
    Kind(Kind),
    All,
}

impl Match {
    pub fn group(&self) -> u8 {
        match self {
            Self::Texture(_) => 0,
            Self::TexturePath(_) | Self::MeshPath(_) => 1,
            Self::Kind(_) => 2,
            Self::All => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Line {
    pub ty: Option<Type>,
    pub resize: Option<bool>,
    pub max: Option<Max>,
    pub min: Option<u32>,
    pub mips: Option<bool>,
    pub build: Option<MipMode>,
    pub bake_off: bool,
    pub fill_off: bool,
    pub compress: Option<bool>,
    pub optimise: Option<bool>,
}

impl Line {
    fn has_settings(&self) -> bool {
        *self
            != Self {
                ty: self.ty,
                ..Self::default()
            }
    }

    pub(crate) fn with_defaults(self, all: Option<&Rule>, ty: Option<Type>) -> Self {
        let Some(d) = all.and_then(|rule| rule.line(ty)) else {
            return self;
        };
        Self {
            ty: self.ty,
            resize: self.resize.or(d.resize),
            max: self.max.or(d.max),
            min: self.min.or(d.min),
            mips: self.mips.or(d.mips),
            build: self.build.or(d.build),
            bake_off: self.bake_off || d.bake_off,
            fill_off: self.fill_off || d.fill_off,
            compress: self.compress.or(d.compress),
            optimise: self.optimise.or(d.optimise),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub source: Option<usize>,
    pub built_in: Option<String>,
    pub name: String,
    pub note: String,
    pub matches: Match,
    pub lines: Vec<Line>,
}

impl PartialEq for Rule {
    fn eq(&self, other: &Self) -> bool {
        self.built_in == other.built_in
            && self.name == other.name
            && self.note == other.note
            && self.matches == other.matches
            && self.lines == other.lines
    }
}

impl Rule {
    pub(crate) fn line(&self, ty: Option<Type>) -> Option<&Line> {
        self.lines
            .iter()
            .find(|l| l.ty == ty)
            .or_else(|| self.lines.iter().find(|l| l.ty.is_none()))
    }

    pub fn shown(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match &self.matches {
            Match::Kind(kind) => kind.label().into(),
            Match::All => "All textures".into(),
            Match::Texture(path) | Match::TexturePath(path) | Match::MeshPath(path) => {
                if path.is_empty() {
                    "New rule".into()
                } else {
                    path.clone()
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Advanced {
    pub summary_first: bool,
    pub complete_at: u32,
    pub compress_min_side: u32,
    pub include_bsa: bool,
    pub threads: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub preset: Preset,
    pub instance: PathBuf,
    pub profile: String,
    pub output: PathBuf,
    pub pbr: bool,
    pub complex: bool,
    pub resize: bool,
    pub sizes: BTreeMap<Type, Sizes>,
    pub mips: bool,
    pub mip_mode: MipMode,
    pub quality: Quality,
    pub bake: bool,
    pub fill: bool,
    pub compress: bool,
    pub optimise: bool,
    pub rules: Vec<Rule>,
    pub advanced: Advanced,
}

fn preset_sizes(preset: Preset) -> BTreeMap<Type, Sizes> {
    use Type::*;
    let colour = match preset {
        Preset::Quality => 4096,
        Preset::Performance => 1024,
        _ => 2048,
    };
    Type::ALL
        .into_iter()
        .map(|ty| {
            let max = match ty {
                Colour | Normal | PbrColour | PbrNormal => Max::Side(colour),
                Shine | Complex => Max::Side(colour / 2),
                Parallax => Max::QuarterOfColour,
                Cubemap => Max::Side(colour / 4),
                Rmaos | Feature1 | Feature2 if preset == Preset::Quality => Max::Side(2048),
                Rmaos | Feature1 | Feature2 => Max::HalfOfColour,
            };
            let min = if ty == Cubemap { 128 } else { 256 };
            (ty, Sizes { max, min })
        })
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: Preset::MakeMipmaps,
            instance: PathBuf::new(),
            profile: String::new(),
            output: PathBuf::new(),
            pbr: true,
            complex: true,
            resize: false,
            sizes: preset_sizes(Preset::Balanced),
            mips: true,
            mip_mode: MipMode::Add,
            quality: Quality::Fast,
            bake: true,
            fill: true,
            compress: false,
            optimise: false,
            rules: built_in_rules(),
            advanced: Advanced {
                summary_first: false,
                complete_at: 4,
                compress_min_side: 64,
                include_bsa: true,
                threads: 0,
            },
        }
    }
}

impl Settings {
    pub fn apply(&mut self, p: Preset) {
        self.preset = p;
        if p != Preset::Custom {
            self.optimise = false;
        }
        if let Some(quality) = p.quality() {
            self.quality = quality;
        }
        match p {
            Preset::Custom => {}
            Preset::MakeMipmaps | Preset::MipmapsCompress => {
                self.resize = false;
                self.mips = true;
                self.mip_mode = MipMode::Add;
                self.bake = true;
                self.fill = true;
                self.compress = p == Preset::MipmapsCompress;
            }
            Preset::Quality | Preset::Balanced | Preset::Performance => {
                self.resize = true;
                self.sizes = preset_sizes(p);
                self.mips = false;
                self.compress = false;
            }
        }
    }

    pub fn edited(&mut self, before: &Settings) {
        if self.resize != before.resize
            || self.sizes != before.sizes
            || self.mips != before.mips
            || self.mip_mode != before.mip_mode
            || (self.quality != before.quality && self.preset.quality().is_some())
            || self.bake != before.bake
            || self.fill != before.fill
            || self.compress != before.compress
            || self.optimise != before.optimise
        {
            self.preset = Preset::Custom;
        }
    }

    pub fn restore_defaults(&mut self) {
        self.pbr = true;
        self.complex = true;
        self.sizes = preset_sizes(Preset::Balanced);
        self.apply(Preset::MakeMipmaps);
    }

    pub fn restore_built_in(&mut self) {
        self.rules.retain(|rule| rule.built_in.is_none());
        self.rules.extend(built_in_rules());
        self.sort_rules();
    }

    pub fn sort_rules(&mut self) {
        self.rules.sort_by_key(|rule| rule.matches.group());
    }

    pub(crate) fn rule_count(&self) -> usize {
        self.rules
            .iter()
            .filter(|rule| rule.matches != Match::All || rule.lines.iter().any(Line::has_settings))
            .count()
    }

    pub fn bakes_shown(&self) -> bool {
        self.pbr || self.complex
    }
}

pub fn built_in_rules() -> Vec<Rule> {
    use Type::*;
    let sized = |ty, max, min| Line {
        ty,
        max: Some(max),
        min: Some(min),
        ..Line::default()
    };
    let by_kind = |kind: Kind, lines| Rule {
        source: None,
        built_in: Some(kind.id().into()),
        name: String::new(),
        note: String::new(),
        matches: Match::Kind(kind),
        lines,
    };
    let large = |ty| sized(ty, Max::Side(4096), 4096);
    let mut skin = vec![];
    for ty in [Colour, Normal, PbrColour, PbrNormal] {
        skin.push(large(Some(ty)));
    }
    for ty in [Shine, Rmaos, Feature1, Feature2] {
        skin.push(sized(Some(ty), Max::HalfOfColour, 1024));
    }

    vec![
        Rule {
            source: None,
            built_in: Some("face-tints".into()),
            name: "Face tints".into(),
            note: "Soft colour only, 1024 is plenty.".into(),
            matches: Match::TexturePath("textures/actors/character/facegendata/**".into()),
            lines: vec![sized(None, Max::Side(1024), 256)],
        },
        by_kind(Kind::Mountains, vec![large(None)]),
        by_kind(Kind::Skin, skin),
        by_kind(Kind::Dragons, vec![large(None)]),
        by_kind(
            Kind::Untouched,
            vec![Line {
                max: Some(Max::NoLimit),
                mips: Some(false),
                compress: Some(false),
                optimise: Some(false),
                ..Line::default()
            }],
        ),
        Rule {
            source: None,
            built_in: Some("all".into()),
            name: String::new(),
            note: String::new(),
            matches: Match::All,
            lines: vec![Line::default()],
        },
    ]
}
