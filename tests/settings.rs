use mipprs::settings::*;
use Max::{HalfOfColour, QuarterOfColour, Side};
use Preset::{Balanced, Custom, MakeMipmaps, MipmapsCompress, Performance};
use Type::*;

#[test]
fn presets_match_the_table() {
    let defaults = Settings::default();
    assert_eq!(defaults.preset, MakeMipmaps);
    assert_eq!(defaults.quality, Quality::Fast);
    assert!(defaults.pbr && defaults.complex && defaults.bake && defaults.fill);
    assert!(defaults.mips && !defaults.resize && !defaults.compress && !defaults.optimise);
    assert_eq!(defaults.mip_mode, MipMode::Add);
    assert!(defaults.instance.as_os_str().is_empty() && defaults.output.as_os_str().is_empty());
    assert!(defaults.profile.is_empty());
    assert_eq!(
        defaults.advanced,
        Advanced {
            summary_first: false,
            complete_at: 4,
            compress_min_side: 64,
            include_bsa: true,
            threads: 0,
        }
    );

    let mut s = Settings {
        pbr: false,
        complex: false,
        output: "out".into(),
        ..defaults.clone()
    };
    for (preset, flags, quality) in [
        (MipmapsCompress, (true, true, false), Quality::Default),
        (Preset::Quality, (false, false, true), Quality::Max),
        (Balanced, (false, false, true), Quality::Max),
        (Performance, (false, false, true), Quality::Max),
        (MakeMipmaps, (true, false, false), Quality::Fast),
    ] {
        s.quality = Quality::Max;
        s.optimise = true;
        s.apply(preset);
        assert!(!s.optimise);
        assert_eq!(s.preset, preset);
        assert_eq!(s.quality, quality);
        assert_eq!((s.mips, s.compress, s.resize), flags);
        assert!(!s.pbr && !s.complex && !s.bakes_shown());
        assert_eq!(s.output.to_str(), Some("out"));
        let (colour, detail, cube, pbr) = match preset {
            Preset::Quality => (4096, 2048, 1024, Side(2048)),
            Balanced => (2048, 1024, 512, HalfOfColour),
            Performance => (1024, 512, 256, HalfOfColour),
            _ => continue,
        };
        assert_eq!(s.sizes.len(), 11);
        for ty in Type::ALL {
            let max = match ty {
                Colour | Normal | PbrColour | PbrNormal => Side(colour),
                Shine | Complex => Side(detail),
                Parallax => QuarterOfColour,
                Cubemap => Side(cube),
                Rmaos | Feature1 | Feature2 => pbr,
            };
            let min = if ty == Cubemap { 128 } else { 256 };
            assert_eq!(s.sizes[&ty], Sizes { max, min }, "{preset:?} {ty:?}");
        }
        if preset == Balanced {
            assert_eq!(s.sizes, defaults.sizes);
        }
    }
    s.resize = true;
    s.compress = true;
    s.quality = Quality::Max;
    s.mip_mode = MipMode::Rebuild;
    let before = s.clone();
    s.apply(Custom);
    assert_eq!(
        s,
        Settings {
            preset: Custom,
            ..before
        }
    );
}

#[test]
fn quality_makes_only_mipmap_presets_custom() {
    for preset in [
        MakeMipmaps,
        MipmapsCompress,
        Preset::Quality,
        Balanced,
        Performance,
    ] {
        let mut s = Settings::default();
        s.apply(preset);
        let before = s.clone();
        s.quality = Quality::Max;
        s.edited(&before);
        assert_eq!(s.preset, if before.mips { Custom } else { preset });
    }
}

#[test]
fn quality_selects_the_matching_effort() {
    use engine::config::Effort;
    assert_eq!(Quality::Fast.effort(), Effort::Fast);
    assert_eq!(Quality::Default.effort(), Effort::Default);
    assert_eq!(Quality::Max.effort(), Effort::Max);
}

#[test]
fn a_mipmap_preset_keeps_sizes() {
    for preset in [MakeMipmaps, MipmapsCompress] {
        let mut s = Settings {
            resize: true,
            mips: false,
            mip_mode: MipMode::Rebuild,
            bake: false,
            fill: false,
            ..Settings::default()
        };
        s.sizes.get_mut(&Colour).unwrap().max = Side(512);
        s.sizes.get_mut(&Shine).unwrap().min = 128;
        let sizes = s.sizes.clone();
        s.apply(preset);
        assert_eq!(s.sizes, sizes);
        assert!(s.mips && !s.resize);
        assert_eq!(s.mip_mode, MipMode::Add);
        assert!(s.bake && s.fill);
    }
}

#[test]
fn only_mips_compress_and_resize_make_it_custom() {
    let before = Settings::default();
    let mut s = before.clone();
    s.pbr = false;
    assert!(s.bakes_shown());
    s.pbr = true;
    s.complex = false;
    assert!(s.bakes_shown());
    s.pbr = false;
    s.output = "elsewhere".into();
    s.rules.clear();
    s.advanced.threads = 2;
    s.edited(&before);
    assert_eq!(s.preset, MakeMipmaps);

    let changes: [fn(&mut Settings); 8] = [
        |s| s.fill = false,
        |s| s.bake = false,
        |s| s.mips = false,
        |s| s.mip_mode = MipMode::Rebuild,
        |s| s.compress = true,
        |s| s.optimise = true,
        |s| s.resize = true,
        |s| s.sizes.get_mut(&Normal).unwrap().min = 512,
    ];
    for change in changes {
        let mut s = before.clone();
        change(&mut s);
        s.edited(&before);
        assert_eq!(s.preset, Custom);
    }
}

#[test]
fn restore_defaults_keeps_folders_rules_and_technical_settings() {
    let expected = Settings {
        instance: "instance".into(),
        profile: "profile".into(),
        output: "output".into(),
        rules: vec![own(Match::Kind(Kind::Grass))],
        advanced: Advanced {
            summary_first: true,
            complete_at: 1,
            compress_min_side: 128,
            include_bsa: false,
            threads: 3,
        },
        ..Settings::default()
    };
    let mut s = expected.clone();
    s.apply(Performance);
    s.quality = Quality::Max;
    s.pbr = false;
    s.complex = false;
    s.mip_mode = MipMode::Rebuild;
    s.bake = false;
    s.fill = false;
    s.compress = true;
    s.restore_defaults();
    assert_eq!(s, expected);
}

fn own(matches: Match) -> Rule {
    Rule {
        source: None,
        built_in: None,
        name: String::new(),
        note: String::new(),
        matches,
        lines: vec![Line::default()],
    }
}

#[test]
fn restore_built_in_keeps_own_rules() {
    let mut s = Settings::default();
    let stock = built_in_rules();
    assert_eq!(s.rules, stock);
    assert_eq!(
        stock
            .iter()
            .map(|r| r.built_in.as_deref().unwrap())
            .collect::<Vec<_>>(),
        [
            "face-tints",
            "mountains",
            "skin",
            "dragons",
            "untouched",
            "all"
        ]
    );
    assert_eq!(
        stock[0].matches,
        Match::TexturePath("textures/actors/character/facegendata/**".into())
    );
    assert_eq!(stock[0].name, "Face tints");
    assert_eq!(stock[0].note, "Soft colour only, 1024 is plenty.");
    assert_eq!(
        stock[0].lines,
        [Line {
            max: Some(Side(1024)),
            min: Some(256),
            ..Line::default()
        }]
    );
    for (i, kind) in [(1, Kind::Mountains), (3, Kind::Dragons)] {
        assert_eq!(stock[i].matches, Match::Kind(kind));
        assert_eq!(
            stock[i].lines,
            [Line {
                max: Some(Side(4096)),
                min: Some(4096),
                ..Line::default()
            }]
        );
    }
    assert_eq!(stock[2].matches, Match::Kind(Kind::Skin));
    assert_eq!(stock[2].lines.len(), 8);
    for (i, ty) in [
        Colour, Normal, PbrColour, PbrNormal, Shine, Rmaos, Feature1, Feature2,
    ]
    .into_iter()
    .enumerate()
    {
        let (max, min) = if i < 4 {
            (Side(4096), 4096)
        } else {
            (HalfOfColour, 1024)
        };
        assert_eq!(
            stock[2].lines[i],
            Line {
                ty: Some(ty),
                max: Some(max),
                min: Some(min),
                ..Line::default()
            }
        );
    }
    assert_eq!(stock[4].matches, Match::Kind(Kind::Untouched));
    assert_eq!(
        stock[4].lines,
        [Line {
            max: Some(Max::NoLimit),
            mips: Some(false),
            compress: Some(false),
            optimise: Some(false),
            ..Line::default()
        }]
    );
    assert_eq!(stock[5].matches, Match::All);
    assert_eq!(stock[5].shown(), "All textures");
    assert_eq!(stock[5].lines, [Line::default()]);
    s.rules[5].lines[0].resize = Some(true);
    s.rules[2].matches = Match::Kind(Kind::Hair);
    s.rules[2].lines.clear();
    s.rules.remove(3);
    let path = own(Match::TexturePath("**/clutter/**".into()));
    let mut skin = own(Match::Kind(Kind::Skin));
    skin.source = Some(5);
    assert_eq!(skin, own(Match::Kind(Kind::Skin)));
    s.rules.extend([skin.clone(), path.clone()]);
    s.restore_built_in();
    assert_eq!(s.rules[2].source, Some(5));
    let mut expected = stock;
    expected.insert(1, skin);
    expected.insert(0, path);
    assert_eq!(s.rules, expected);
}

#[test]
fn groups_sort_single_paths_kinds_and_stay_stable() {
    let mut s = Settings {
        rules: vec![
            own(Match::Kind(Kind::Skin)),
            own(Match::MeshPath("z".into())),
            own(Match::Texture("b".into())),
            own(Match::Kind(Kind::Mountains)),
            own(Match::TexturePath("a".into())),
            own(Match::Texture("a".into())),
            own(Match::MeshPath("b".into())),
        ],
        ..Settings::default()
    };
    let expected = [2, 5, 1, 4, 6, 0, 3].map(|i| s.rules[i].clone());
    s.sort_rules();
    assert_eq!(s.rules, expected);
}

#[test]
fn shown_falls_back() {
    let mut r = own(Match::TexturePath("**/clutter/**".into()));
    r.name = "Small things".into();
    assert_eq!(r.shown(), "Small things");
    r.name.clear();
    assert_eq!(r.shown(), "**/clutter/**");
    r.matches = Match::Kind(Kind::Skin);
    assert_eq!(r.shown(), "Skin");
    r.matches = Match::MeshPath(String::new());
    assert_eq!(r.shown(), "New rule");
}

#[test]
fn ids_are_unique() {
    assert_eq!(
        Type::ALL.map(Type::id),
        [
            "colour",
            "normal",
            "shine",
            "parallax",
            "cubemap",
            "complex",
            "pbr-colour",
            "pbr-normal",
            "rmaos",
            "feature-1",
            "feature-2",
        ]
    );
    assert_eq!(
        Kind::ALL.map(Kind::id),
        [
            "mountains",
            "skin",
            "dragons",
            "armour",
            "weapons",
            "buildings",
            "clutter",
            "hair",
            "landscape",
            "grass",
            "untouched",
        ]
    );
    for ty in Type::ALL {
        let label = match ty {
            Colour | Normal | Shine | Parallax | Cubemap => "Vanilla",
            Complex => "Complex material",
            _ => "Community Shaders",
        };
        assert_eq!(ty.family().label(), label);
        assert_eq!(ty.is_colour(), matches!(ty, Colour | PbrColour));
        assert_eq!(ty.bakes(), matches!(ty, Complex | Rmaos));
    }
}
