use mipprs::rules::*;
use mipprs::settings::*;
use Max::*;
use Type::*;

fn rule(matches: Match) -> Rule {
    Rule {
        source: None,
        built_in: None,
        name: String::new(),
        note: String::new(),
        matches,
        lines: vec![Line::default()],
    }
}

fn pot() -> Fact {
    Fact {
        path: "textures/clutter/pot.dds".into(),
        meshes: vec![
            "meshes/clutter/pot.nif".into(),
            "meshes/armor/helm.nif".into(),
        ],
        kinds: [Kind::Clutter].into(),
        ..Fact::default()
    }
}

fn winner(rules: &[Rule], fact: &Fact) -> Option<usize> {
    Matcher::new(rules)
        .unwrap()
        .line(fact, Colour)
        .map(|(i, _)| i)
}

#[test]
fn clean_path_takes_what_people_paste() {
    let path = "textures/clutter/pot.dds";
    for (input, expected, actual) in [
        (r"D:\MO2\mods\Some Mod\Textures\Clutter\Pot.dds", path, path),
        (r"Clutter\Pot.dds", path, path),
        (r"\Clutter\Pot.dds", path, path),
        ("././clutter/pot.dds", path, path),
        (r"//.\./\clutter\pot.dds", path, path),
        ("./**/clutter/**", "**/clutter/**", path),
        (path, path, path),
        (" textures/mod/TEXTURES/clutter/pot.dds ", path, path),
        (r"**\Clutter\**", "**/clutter/**", path),
        ("*.dds", "textures/*.dds", "textures/a.dds"),
        ("**.dds", "textures/**.dds", "textures/a.dds"),
        (
            "mytextures/a.dds",
            "textures/mytextures/a.dds",
            "textures/mytextures/a.dds",
        ),
    ] {
        assert_eq!(clean_path(input, "textures"), expected);
        let fact = Fact {
            path: actual.into(),
            ..pot()
        };
        assert_eq!(
            winner(&[rule(Match::TexturePath(input.into()))], &fact),
            Some(0),
            "{input}"
        );
    }
    for mesh in [r"meshes\Armor\**", "/././armor/**"] {
        assert_eq!(clean_path(mesh, "meshes"), "meshes/armor/**");
        assert_eq!(
            winner(&[rule(Match::MeshPath(mesh.into()))], &pot()),
            Some(0)
        );
    }
}

#[test]
fn single_beats_path_beats_kind_whatever_the_list_order() {
    let kind = rule(Match::Kind(Kind::Clutter));
    let path = rule(Match::TexturePath("**".into()));
    let single = rule(Match::Texture(r"Clutter\Pot.dds".into()));
    let mut rules = [kind, path, single];
    assert_eq!(winner(&rules, &pot()), Some(2));
    assert_eq!(winner(&rules[..2], &pot()), Some(1));
    rules.reverse();
    assert_eq!(winner(&rules, &pot()), Some(0));
    assert_eq!(winner(&rules[1..], &pot()), Some(0));
    assert_eq!(winner(&rules[2..], &pot()), Some(0));
    let other = Fact {
        path: "textures/clutter/pan.dds".into(),
        ..pot()
    };
    assert_eq!(winner(&rules, &other), Some(1));
    assert_eq!(winner(&[rule(Match::Texture("**".into()))], &pot()), None);
}

#[test]
fn paths_of_both_sorts_go_by_list_order() {
    let mut rules = [
        rule(Match::TexturePath("sky/*".into())),
        rule(Match::TexturePath("clutter/*".into())),
        rule(Match::MeshPath("armor/**".into())),
    ];
    assert_eq!(winner(&rules, &pot()), Some(1));
    rules.swap(1, 2);
    assert_eq!(winner(&rules, &pot()), Some(1));
    let mut fact = pot();
    fact.meshes.clear();
    assert_eq!(winner(&rules, &fact), Some(2));
}

#[test]
fn a_star_stays_in_its_folder() {
    let rules = [
        rule(Match::TexturePath("textures/clutter/*".into())),
        rule(Match::TexturePath("**".into())),
    ];
    let mut fact = pot();
    fact.path = "textures/clutter/a.dds".into();
    assert_eq!(winner(&rules, &fact), Some(0));
    assert_eq!(winner(&rules[1..], &fact), Some(0));
    fact.path = "textures/clutter/b/a.dds".into();
    assert_eq!(winner(&rules, &fact), Some(1));
}

#[test]
fn a_rule_without_the_type_is_passed_over() {
    let mut first = rule(Match::TexturePath("**".into()));
    first.lines[0].ty = Some(Normal);
    let rules = [first, rule(Match::TexturePath("**".into()))];
    assert_eq!(winner(&rules, &pot()), Some(1));
    assert_eq!(
        Matcher::new(&rules)
            .unwrap()
            .line(&pot(), Normal)
            .unwrap()
            .0,
        0
    );
}

#[test]
fn exact_type_beats_all_types_in_one_rule() {
    let mut r = rule(Match::Kind(Kind::Clutter));
    r.lines.push(Line {
        ty: Some(Colour),
        ..Line::default()
    });
    let rules = [r];
    let matcher = Matcher::new(&rules).unwrap();
    assert_eq!(matcher.line(&pot(), Colour), Some((0, &rules[0].lines[1])));
    assert_eq!(matcher.line(&pot(), Normal), Some((0, &rules[0].lines[0])));
}

#[test]
fn mesh_path_fits_any_of_the_meshes() {
    let rules = [rule(Match::MeshPath(r"Armor\*.nif".into()))];
    let mut fact = pot();
    assert_eq!(winner(&rules, &fact), Some(0));
    fact.meshes.pop();
    assert_eq!(winner(&rules, &fact), None);
}

#[test]
fn empty_matches_nothing_and_a_broken_glob_is_named() {
    let mut rules = [
        rule(Match::TexturePath(String::new())),
        rule(Match::MeshPath("  ".into())),
    ];
    assert_eq!(winner(&rules, &pot()), None);
    check_path("", "textures").unwrap();
    rules[1].matches = Match::MeshPath("[".into());
    let bad = Matcher::new(&rules).unwrap_err();
    assert_eq!(bad.index, 1);
    assert!(!bad.message.is_empty());
    assert_eq!(check_path("[", "meshes"), Err(bad.message));
}

fn texture(ty: Type, side: u32) -> Fact {
    Fact {
        path: format!("textures/{}.dds", ty.id()),
        primary: Some(ty),
        types: [ty].into(),
        levels: vec![(side, side)],
        ..Fact::default()
    }
}

fn chain((mut w, mut h): (u32, u32)) -> Vec<(u32, u32)> {
    let mut levels = vec![(w, h)];
    while w > 1 || h > 1 {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        levels.push((w, h));
    }
    levels
}

fn edit(settings: &Settings, fact: &Fact) -> Edit {
    plan(settings, std::slice::from_ref(fact))
        .unwrap()
        .pop()
        .unwrap()
}

fn size(top: (u32, u32), block: bool, max: Max, min: u32) -> Option<(u32, u32)> {
    let mut s = Settings {
        resize: true,
        mips: false,
        ..Settings::default()
    };
    s.sizes.insert(Colour, Sizes { max, min });
    let fact = Fact {
        levels: chain(top),
        block,
        ..texture(Colour, top.0)
    };
    let result = edit(&s, &fact);
    assert!(result.skips.is_empty());
    assert_eq!(result.changes(), result.to.is_some());
    result.to
}

#[test]
fn sizes_follow_max_and_min() {
    for (top, max, min, expected) in [
        ((4096, 4096), Side(2048), 256, Some((2048, 2048))),
        ((4096, 256), Side(1024), 256, None),
        ((4096, 1024), Side(1024), 256, Some((1024, 256))),
        ((4096, 512), Side(1024), 256, Some((2048, 256))),
        ((513, 4097), Side(1024), 256, Some((256, 2048))),
        ((8192, 8192), HalfOwn, 256, Some((4096, 4096))),
        ((2048, 2048), QuarterOwn, 256, Some((512, 512))),
        ((512, 512), QuarterOwn, 256, Some((256, 256))),
        ((4096, 4096), HalfOwn, 4096, None),
        ((1024, 1024), Side(2048), 256, None),
        ((12, 12), HalfOwn, 1, Some((6, 6))),
        ((1, 9), QuarterOwn, 1, Some((1, 2))),
    ] {
        assert_eq!(size(top, false, max, min), expected, "{top:?} {max:?}");
    }
    assert_eq!(size((24, 24), true, HalfOwn, 1), Some((12, 12)));
    for top in [(12, 12), (12, 24), (24, 12)] {
        assert_eq!(size(top, true, HalfOwn, 1), None);
    }
}

#[test]
fn relative_sizes_follow_the_resized_colour() {
    let mut s = Settings {
        resize: true,
        ..Settings::default()
    };
    let colour = texture(Colour, 4096);
    let mut map = texture(Rmaos, 4096);
    map.colours = vec![colour.path.clone()];
    let targets = |s: &Settings, facts: &[Fact]| {
        plan(s, facts)
            .unwrap()
            .into_iter()
            .map(|e| e.to)
            .collect::<Vec<_>>()
    };
    let large = Some((2048, 2048));
    let small = Some((1024, 1024));
    assert_eq!(targets(&s, &[colour.clone(), map.clone()]), [large, small]);
    assert_eq!(targets(&s, &[map.clone(), colour.clone()]), [small, large]);
    assert_eq!(edit(&s, &map).to, None);
    let blocked = Fact {
        mips_possible: false,
        ..colour.clone()
    };
    assert_eq!(targets(&s, &[map.clone(), blocked]), [large, None]);

    s.sizes.get_mut(&Rmaos).unwrap().max = SameAsColour;
    let tiny = Fact {
        levels: vec![(512, 512)],
        ..map.clone()
    };
    assert_eq!(targets(&s, &[tiny, colour.clone()]), [None, large]);
    let second = texture(PbrColour, 2048);
    s.sizes.get_mut(&PbrColour).unwrap().max = HalfOwn;
    map.colours.insert(0, second.path.clone());
    assert_eq!(
        targets(&s, &[second, map, colour.clone()]),
        [small, large, large]
    );

    let mut a = colour;
    let mut b = texture(Colour, 8192);
    b.path = "textures/other.dds".into();
    a.types.insert(Rmaos);
    b.types.insert(Rmaos);
    a.levels = chain((4096, 4096));
    b.levels = chain((8192, 8192));
    a.colours = vec![b.path.clone()];
    b.colours = vec![a.path.clone()];
    s.sizes.get_mut(&Colour).unwrap().max = QuarterOwn;
    let mut r = rule(Match::TexturePath("**".into()));
    r.lines[0].ty = Some(Colour);
    r.lines[0].max = Some(HalfOfColour);
    s.rules = vec![r];
    assert_eq!(targets(&s, &[a.clone(), b.clone()]), [small, large]);
    assert_eq!(targets(&s, &[b, a.clone()]), [large, small]);
    s.sizes.get_mut(&Colour).unwrap().max = SameAsColour;
    assert_eq!(edit(&s, &a).to, None);
}

#[test]
fn parallax_can_be_a_quarter_of_the_resized_colour() {
    let mut s = Settings {
        resize: true,
        ..Settings::default()
    };
    s.sizes.get_mut(&Parallax).unwrap().max = QuarterOfColour;
    let colour = texture(Colour, 4096);
    let mut map = texture(Parallax, 4096);
    map.colours = vec![colour.path.clone()];
    let edits = plan(&s, &[map.clone(), colour]).unwrap();
    assert_eq!(edits[0].to, Some((512, 512)));
    assert_eq!(edits[1].to, Some((2048, 2048)));
    assert_eq!(edit(&s, &map).to, None);
}

#[test]
fn each_switch_uses_the_first_explicit_value() {
    let mut s = Settings {
        rules: vec![rule(Match::Kind(Kind::Clutter)), rule(Match::All)],
        ..Settings::default()
    };
    let fact = Fact {
        kinds: [Kind::Clutter].into(),
        levels: vec![(4096, 4096), (2048, 2048)],
        compressible: true,
        ..texture(Colour, 4096)
    };
    for (specific, all, main, expected) in [
        (None, None, false, false),
        (None, None, true, true),
        (None, Some(true), false, true),
        (None, Some(false), true, false),
        (Some(true), Some(false), false, true),
        (Some(false), Some(true), true, false),
        (Some(true), None, false, true),
        (Some(false), None, true, false),
    ] {
        s.resize = main;
        s.mips = main;
        s.compress = main;
        for (r, value) in s.rules.iter_mut().zip([specific, all]) {
            r.lines[0] = Line {
                resize: value,
                mips: value,
                compress: value,
                ..Line::default()
            };
        }
        let e = edit(&s, &fact);
        assert_eq!(
            (e.to, e.mips.is_some(), e.compress),
            (expected.then_some((2048, 2048)), expected, expected),
            "{specific:?}, {all:?}, {main}"
        );
    }
}

#[test]
fn skin_inherits_normal_compression_and_the_exact_line_replaces_all_types() {
    let mut s = Settings::default();
    let all = s.rules.last_mut().unwrap();
    all.lines[0].mips = Some(false);
    all.lines.push(Line {
        ty: Some(Normal),
        compress: Some(true),
        ..Line::default()
    });
    for ty in [Colour, Normal, Shine] {
        let fact = Fact {
            kinds: [Kind::Skin].into(),
            compressible: true,
            ..texture(ty, 512)
        };
        let e = edit(&s, &fact);
        assert_eq!((e.compress, e.mips.is_some()), (ty == Normal, ty == Normal));
    }
}

#[test]
fn only_parallax_resizes_against_the_unchanged_colour() {
    let mut s = Settings::default();
    s.rules.last_mut().unwrap().lines.push(Line {
        ty: Some(Parallax),
        resize: Some(true),
        max: Some(HalfOfColour),
        ..Line::default()
    });
    let colour = texture(Colour, 4096);
    let mut map = texture(Parallax, 8192);
    map.colours.push(colour.path.clone());
    let edits = plan(&s, &[map, colour]).unwrap();
    assert_eq!(edits[0].to, Some((2048, 2048)));
    assert_eq!(edits[1].to, None);
}

#[test]
fn all_textures_supplies_individual_fields_but_cannot_override_protection() {
    let mut s = Settings {
        mips: false,
        ..Settings::default()
    };
    s.rules.last_mut().unwrap().lines[0] = Line {
        resize: Some(true),
        max: Some(Side(512)),
        min: Some(1024),
        mips: Some(true),
        build: Some(MipMode::Rebuild),
        compress: Some(true),
        bake_off: true,
        ..Line::default()
    };
    let mut f = Fact {
        kinds: [Kind::Untouched].into(),
        levels: chain((4096, 4096)),
        compressible: true,
        alpha: AlphaUse::Blend,
        ..texture(Colour, 4096)
    };
    assert!(!edit(&s, &f).changes());
    f.kinds.clear();
    let mut specific = rule(Match::Texture(f.path.clone()));
    specific.lines[0].fill_off = true;
    s.rules.insert(0, specific);
    let e = edit(&s, &f);
    assert_eq!(e.to, Some((1024, 1024)));
    assert!(e.compress);
    assert_eq!(
        e.mips,
        Some(Mips {
            rebuild: true,
            bake: false,
            fill: false
        })
    );
    let mut map = texture(Rmaos, 4096);
    map.has_normal = true;
    map.pbr = true;
    assert!(!edit(&s, &map).mips.unwrap().bake);
    s.pbr = false;
    assert!(!edit(&s, &map).changes());
}

#[test]
fn a_rule_line_overrides_only_what_it_sets() {
    let mut r = rule(Match::TexturePath("**".into()));
    r.lines[0].max = Some(Side(512));
    let mut s = Settings {
        resize: true,
        mip_mode: MipMode::Rebuild,
        rules: vec![r],
        ..Settings::default()
    };
    s.sizes.get_mut(&Colour).unwrap().min = 1024;
    let fact = texture(Colour, 4096);
    let e = edit(&s, &fact);
    assert_eq!(e.to, Some((1024, 1024)));
    assert!(e.mips.unwrap().rebuild);
    s.rules[0].lines[0].min = Some(256);
    s.rules[0].lines[0].build = Some(MipMode::Add);
    let e = edit(&s, &fact);
    assert_eq!(e.to, Some((512, 512)));
    assert!(!e.mips.unwrap().rebuild);
    s.mip_mode = MipMode::Add;
    s.rules[0].lines[0].build = Some(MipMode::Rebuild);
    assert!(edit(&s, &fact).mips.unwrap().rebuild);
}

#[test]
fn mountains_stay_at_4096_when_everything_halves() {
    let mut s = Settings {
        resize: true,
        ..Settings::default()
    };
    s.sizes.get_mut(&Colour).unwrap().max = HalfOwn;
    let mut mountain = texture(Colour, 4096);
    mountain.kinds.insert(Kind::Mountains);
    assert_eq!(edit(&s, &mountain).to, None);
    mountain.levels = vec![(8192, 8192)];
    assert_eq!(edit(&s, &mountain).to, Some((4096, 4096)));
}

#[test]
fn sizes_and_build_do_not_turn_parts_on() {
    let mut r = rule(Match::TexturePath("**".into()));
    r.lines[0].build = Some(MipMode::Rebuild);
    r.lines[0].max = Some(HalfOwn);
    let s = Settings {
        mips: false,
        resize: false,
        compress: false,
        rules: vec![r],
        ..Settings::default()
    };
    let fact = Fact {
        compressible: true,
        levels: chain((4096, 4096)),
        ..texture(Colour, 4096)
    };
    let e = edit(&s, &fact);
    assert!(!e.changes() && e.skips.is_empty());
    let mut bad = s;
    bad.rules[0].matches = Match::TexturePath("[".into());
    assert_eq!(plan(&bad, &[]).unwrap_err().index, 0);
}

#[test]
fn missing_mips() {
    let mut s = Settings::default();
    let mut fact = texture(Colour, 256);
    let e = edit(&s, &fact);
    assert!(e.changes() && !e.mips.unwrap().rebuild);
    fact.levels.push((4, 4));
    assert!(edit(&s, &fact).mips.is_none());
    fact.levels = vec![(256, 64), (8, 2)];
    assert!(edit(&s, &fact).mips.is_some());
    s.advanced.complete_at = 8;
    assert!(edit(&s, &fact).mips.is_none());
    s.mip_mode = MipMode::Rebuild;
    fact.levels = chain((256, 256));
    assert!(edit(&s, &fact).mips.unwrap().rebuild);
    assert!(edit(&s, &texture(Colour, 1)).mips.is_none());
    s.rules = vec![rule(Match::TexturePath("**".into()))];
    s.rules[0].lines[0].mips = Some(false);
    assert!(edit(&s, &texture(Colour, 256)).mips.is_none());
}

#[test]
fn real_cubes_and_grass_can_make_the_size_they_need() {
    let mut s = Settings {
        resize: true,
        ..Settings::default()
    };
    s.advanced.complete_at = 1;
    let mut cube = texture(Cubemap, 4096);
    cube.cube = true;
    let mut grass = texture(Colour, 2048);
    grass.complex_grass = true;
    grass.levels = vec![(2048, 4096)];
    for f in [&cube, &grass] {
        let e = edit(&s, f);
        assert!(
            e.mips.is_some() && e.to.is_some() && e.skips.is_empty(),
            "{e:?}"
        );
    }
    cube.primary = Some(Rmaos);
    cube.types = [Rmaos].into();
    cube.has_normal = true;
    assert!(!edit(&s, &cube).mips.unwrap().bake);
    assert_eq!(
        edit(&s, &texture(Cubemap, 8)).skips[0].text(),
        "it is in a cubemap slot but is no cubemap"
    );
    s.resize = false;
    grass.levels = vec![(6, 12)];
    assert!(edit(&s, &grass).skips[0].text().contains("power"));
    grass.levels = vec![(8, 16), (4, 8), (2, 4)];
    assert!(edit(&s, &grass).mips.is_some());
    for size in [(1, 2), (1, 1)] {
        grass.levels.push(size);
        assert!(!edit(&s, &grass).changes());
    }
    s.mip_mode = MipMode::Rebuild;
    assert!(edit(&s, &grass).mips.unwrap().rebuild);
    grass.levels = vec![(1, 2)];
    assert!(!edit(&s, &grass).changes());
}

#[test]
fn non_power_of_two_grass_can_use_stored_levels() {
    let mut s = Settings {
        mips: false,
        resize: true,
        compress: true,
        ..Settings::default()
    };
    s.sizes.insert(
        Colour,
        Sizes {
            max: HalfOwn,
            min: 1,
        },
    );
    let mut grass = Fact {
        complex_grass: true,
        compressible: true,
        levels: vec![(192, 384), (96, 192)],
        ..texture(Colour, 192)
    };
    for (mips, complete, skips) in [
        (false, false, &[][..]),
        (true, false, &[Skip::GrassSize][..]),
        (true, true, &[][..]),
    ] {
        s.mips = mips;
        if complete {
            grass.levels = chain((192, 384));
        }
        let e = edit(&s, &grass);
        assert_eq!(e.skips, skips);
        assert_eq!(e.layout, Layout::Grass);
        assert_eq!(e.to, Some((96, 192)));
        assert!(e.compress && e.mips.is_none());
    }
}

#[test]
fn grass_resize_stops_before_halving_an_odd_width() {
    let mut s = Settings {
        mips: false,
        resize: true,
        ..Settings::default()
    };
    s.sizes.insert(
        Colour,
        Sizes {
            max: Side(3),
            min: 1,
        },
    );
    let grass = Fact {
        complex_grass: true,
        levels: chain((6, 12)),
        ..texture(Colour, 6)
    };
    assert_eq!(edit(&s, &grass).to, Some((3, 6)));
}

#[test]
fn blocked_mips_say_why_only_when_they_were_needed() {
    let s = Settings::default();
    let fact = texture(Colour, 256);
    for (mut f, reason) in [
        (
            Fact {
                levels: vec![(256, 256)],
                ..Fact::default()
            },
            Skip::Unclear,
        ),
        (
            Fact {
                types: [Colour, Normal].into(),
                one_way: false,
                ..fact.clone()
            },
            Skip::SeveralTypes,
        ),
        (texture(Cubemap, 256), Skip::CubeSlot),
        (
            Fact {
                mips_possible: false,
                ..fact
            },
            Skip::Format,
        ),
    ] {
        let e = edit(&s, &f);
        assert_eq!(e.skips, [reason]);
        assert!(!e.changes());
        f.levels = chain((256, 256));
        let e = edit(&s, &f);
        assert!(e.skips.is_empty() && !e.changes());
    }
}

#[test]
fn resize_without_a_stored_mip() {
    let mut s = Settings {
        resize: true,
        mips: false,
        ..Settings::default()
    };
    let fact = texture(Colour, 4096);
    let e = edit(&s, &fact);
    assert_eq!(e.skips, [Skip::NoStoredMip]);
    assert!(!e.changes());
    s.mips = true;
    let e = edit(&s, &fact);
    assert_eq!(e.to, Some((2048, 2048)));
    assert!(e.mips.is_some() && e.skips.is_empty());
    for (mut f, reason) in [
        (
            Fact {
                mips_possible: false,
                ..fact.clone()
            },
            Skip::Format,
        ),
        (
            Fact {
                primary: None,
                types: Default::default(),
                ..fact
            },
            Skip::Unclear,
        ),
    ] {
        let e = edit(&s, &f);
        assert_eq!(e.skips, [reason, Skip::NoStoredMip]);
        assert!(!e.changes());
        f.levels.push((2048, 2048));
        let e = edit(&s, &f);
        assert_eq!(e.skips, [reason]);
        assert_eq!(e.to, Some((2048, 2048)));
        assert!(e.changes() && e.mips.is_none());
    }
}

#[test]
fn bake_and_fill_only_where_they_mean_something() {
    fn check(s: &Settings, bake: bool, fill: bool) {
        for ty in [Rmaos, Complex, Normal, Colour, PbrColour] {
            for alpha in [AlphaUse::Data, AlphaUse::Blend, AlphaUse::Cutout(90)] {
                for has_normal in [false, true] {
                    let f = Fact {
                        alpha,
                        has_normal,
                        ..texture(ty, 256)
                    };
                    let m = edit(s, &f).mips.unwrap();
                    assert_eq!(m.bake, bake && matches!(ty, Rmaos | Complex) && has_normal);
                    assert_eq!(
                        m.fill,
                        fill && matches!(ty, Colour | PbrColour) && alpha != AlphaUse::Data
                    );
                }
            }
        }
    }

    let s = Settings::default();
    check(&s, true, true);
    for (bake, fill) in [(false, true), (true, false), (false, false)] {
        let switches = Settings {
            bake,
            fill,
            ..s.clone()
        };
        let mut r = rule(Match::TexturePath("**".into()));
        r.lines[0].bake_off = !bake;
        r.lines[0].fill_off = !fill;
        let by_rule = Settings {
            rules: vec![r],
            ..s.clone()
        };
        check(&switches, bake, fill);
        check(&by_rule, bake, fill);
    }
}

#[test]
fn compression_limits() {
    let mut s = Settings {
        compress: true,
        mips: false,
        ..Settings::default()
    };
    let f = Fact {
        compressible: true,
        ..texture(Colour, 128)
    };
    let e = edit(&s, &f);
    assert!(e.compress && e.changes() && e.skips.is_empty());
    for (fact, reason) in [
        (
            Fact {
                levels: vec![(64, 64)],
                ..f.clone()
            },
            Skip::CompressTooSmall,
        ),
        (
            Fact {
                levels: vec![(130, 128)],
                ..f.clone()
            },
            Skip::CompressSides,
        ),
        (
            Fact {
                levels: vec![(128, 130)],
                ..f.clone()
            },
            Skip::CompressSides,
        ),
        (
            Fact {
                gradient: true,
                ..f.clone()
            },
            Skip::Gradient,
        ),
    ] {
        let e = edit(&s, &fact);
        assert_eq!(e.skips, [reason]);
        assert!(!e.changes());
    }
    assert!(!edit(&s, &texture(Colour, 128)).compress);
    let unclear = Fact {
        primary: None,
        types: Default::default(),
        ..f.clone()
    };
    assert!(!edit(&s, &unclear).compress);
    let sky = Fact {
        kinds: [Kind::Untouched].into(),
        ..f.clone()
    };
    assert!(!edit(&s, &sky).compress);
    s.rules.clear();
    assert!(edit(&s, &sky).compress);
    s.advanced.compress_min_side = 128;
    assert_eq!(edit(&s, &f).skips, [Skip::CompressTooSmall]);
    s.advanced.compress_min_side = 64;
    s.resize = true;
    s.sizes.insert(
        Colour,
        Sizes {
            max: HalfOwn,
            min: 64,
        },
    );
    let e = edit(
        &s,
        &Fact {
            levels: chain((128, 128)),
            ..f
        },
    );
    assert_eq!(e.to, Some((64, 64)));
    assert!(!e.compress);
    assert_eq!(e.skips, [Skip::CompressTooSmall]);
}

#[test]
fn whole_sets_are_ignored() {
    let s = Settings {
        pbr: false,
        complex: false,
        resize: true,
        compress: true,
        ..Settings::default()
    };
    let f = Fact {
        compressible: true,
        ..texture(Shine, 4096)
    };
    for (fact, reason) in [
        (texture(Feature2, 4096), Skip::PbrOff),
        (
            Fact {
                types: [Complex, Rmaos].into(),
                ..f.clone()
            },
            Skip::PbrOff,
        ),
        (
            Fact {
                pbr: true,
                ..f.clone()
            },
            Skip::PbrOff,
        ),
        (
            Fact {
                types: [Shine, Complex].into(),
                ..f.clone()
            },
            Skip::ComplexOff,
        ),
        (Fact { named: false, ..f }, Skip::NotNamed),
    ] {
        let e = edit(&s, &fact);
        assert_eq!(e.skips, [reason]);
        assert!(!e.changes());
    }
}

#[test]
fn several_types_take_the_larger_size() {
    let mut r = rule(Match::TexturePath("**".into()));
    r.lines = vec![
        Line {
            ty: Some(Parallax),
            max: Some(Side(512)),
            compress: Some(false),
            ..Line::default()
        },
        Line {
            ty: Some(Colour),
            max: Some(Side(1024)),
            ..Line::default()
        },
    ];
    let mut s = Settings {
        resize: true,
        compress: true,
        rules: vec![r],
        ..Settings::default()
    };
    let f = Fact {
        types: [Colour, Parallax].into(),
        levels: chain((4096, 4096)),
        compressible: true,
        ..texture(Colour, 4096)
    };
    let e = edit(&s, &f);
    assert_eq!(e.to, Some((1024, 1024)));
    assert!(e.compress);
    s.rules[0].lines[0].max = Some(Side(2048));
    assert_eq!(edit(&s, &f).to, Some((2048, 2048)));
}

#[test]
fn shared_mips_need_every_type_but_build_comes_from_the_lowest_slot() {
    let mut r = rule(Match::All);
    r.lines = vec![
        Line {
            ty: Some(Parallax),
            build: Some(MipMode::Rebuild),
            ..Line::default()
        },
        Line {
            ty: Some(Shine),
            build: Some(MipMode::Add),
            ..Line::default()
        },
    ];
    let mut s = Settings {
        rules: vec![r],
        ..Settings::default()
    };
    let f = Fact {
        types: [Shine, Parallax].into(),
        ..texture(Parallax, 256)
    };
    assert!(edit(&s, &f).mips.unwrap().rebuild);
    s.rules[0].lines[1].mips = Some(false);
    let e = edit(&s, &f);
    assert!(e.mips.is_none() && e.skips.is_empty());
    s.mips = false;
    for line in &mut s.rules[0].lines {
        line.mips = Some(true);
    }
    assert!(edit(&s, &f).mips.unwrap().rebuild);
}

#[test]
fn shared_rmaos_gets_plain_mips_even_with_a_normal() {
    let s = Settings::default();
    let mut f = texture(Rmaos, 256);
    f.has_normal = true;
    assert!(edit(&s, &f).mips.unwrap().bake);
    f.types.insert(Shine);
    assert!(!edit(&s, &f).mips.unwrap().bake);
}

#[test]
fn the_primary_type_is_the_slots_not_the_enums() {
    let mut r = rule(Match::TexturePath("**".into()));
    r.lines[0].ty = Some(PbrColour);
    r.lines[0].compress = Some(false);
    r.lines[0].mips = Some(false);
    let mut s = Settings {
        compress: true,
        rules: vec![r],
        ..Settings::default()
    };
    let mut f = Fact {
        types: [Parallax, PbrColour].into(),
        one_way: false,
        compressible: true,
        ..texture(PbrColour, 256)
    };
    let e = edit(&s, &f);
    assert!(!e.changes() && e.skips.is_empty());
    f.primary = Some(Parallax);
    let e = edit(&s, &f);
    assert!(e.compress);
    assert!(e.mips.is_none() && e.skips.is_empty());
    s.rules[0].lines[0].mips = Some(true);
    let e = edit(&s, &f);
    assert_eq!(e.skips, [Skip::SeveralTypes]);
    s.mips = false;
    f.primary = Some(PbrColour);
    let e = edit(&s, &f);
    assert!(e.mips.is_none() && e.skips.is_empty());
}

#[test]
fn unread_colours_have_no_size_and_switches_still_apply() {
    let s = Settings {
        resize: true,
        pbr: false,
        complex: false,
        ..Settings::default()
    };
    let mut colour = texture(Colour, 4096);
    colour.levels.clear();
    let mut map = texture(Rmaos, 4096);
    map.colours.push(colour.path.clone());
    let edits = plan(&s, &[map, colour.clone()]).unwrap();
    assert_eq!(edits[0].to, None);
    assert_eq!(edits[1].skips, [Skip::Unread]);
    assert!(!edits[1].changes());
    assert_eq!(Skip::Unread.text(), "it could not be read");
    colour.types.insert(Complex);
    assert_eq!(edit(&s, &colour).skips, [Skip::ComplexOff]);
    colour.pbr = true;
    assert_eq!(edit(&s, &colour).skips, [Skip::PbrOff]);
    colour.named = false;
    assert_eq!(edit(&s, &colour).skips, [Skip::NotNamed]);
}

#[test]
fn conflicting_uses_of_one_type_allow_only_stored_sizes() {
    let mut s = Settings {
        resize: true,
        ..Settings::default()
    };
    s.sizes.get_mut(&Normal).unwrap().max = HalfOwn;
    let mut f = texture(Normal, 4096);
    assert!(edit(&s, &f).mips.is_some());
    f.one_way = false;
    let e = edit(&s, &f);
    assert!(!e.changes());
    assert_eq!(e.skips, [Skip::SeveralTypes, Skip::NoStoredMip]);
    f.levels.push((2048, 2048));
    let e = edit(&s, &f);
    assert_eq!(e.to, Some((2048, 2048)));
    assert_eq!(e.mips, None);
    assert_eq!(e.skips, [Skip::SeveralTypes]);
}

#[test]
fn optimise_needs_every_type_and_uses_the_final_size() {
    let mut s = Settings {
        mips: false,
        compress: true,
        ..Settings::default()
    };
    let mut f = Fact {
        types: [Shine, Parallax].into(),
        red_only: true,
        grey: Some(true),
        compressible: true,
        ..texture(Parallax, 128)
    };
    let all = s.rules.last_mut().unwrap();
    all.lines[0].optimise = Some(true);
    let mut r = rule(Match::Texture(f.path.clone()));
    r.lines[0].ty = Some(Shine);
    r.lines[0].optimise = Some(false);
    s.rules.insert(0, r);
    let e = edit(&s, &f);
    assert!(e.compress && !e.optimise);
    s.rules[0].lines[0].optimise = None;
    let e = edit(&s, &f);
    assert!(e.optimise && !e.compress && e.changes());
    s.compress = false;
    f.red_only = false;
    assert!(!edit(&s, &f).changes());
    f.red_only = true;
    f.grey = Some(false);
    assert_eq!(edit(&s, &f).skips, [Skip::NotGrey]);
    f.grey = Some(true);
    f.levels = chain((128, 128));
    s.resize = true;
    for ty in [Parallax, Shine] {
        s.sizes.insert(
            ty,
            Sizes {
                max: HalfOwn,
                min: 64,
            },
        );
    }
    let e = edit(&s, &f);
    assert_eq!(e.to, Some((64, 64)));
    assert!(!e.optimise && e.skips == [Skip::CompressTooSmall]);
    f.levels = chain((136, 132));
    assert_eq!(edit(&s, &f).skips, [Skip::CompressSides]);
}

#[test]
fn optimise_makes_mips_on_r8_even_when_the_source_cannot_make_them() {
    let s = Settings {
        optimise: true,
        ..Settings::default()
    };
    let mut f = Fact {
        red_only: true,
        grey: Some(true),
        mips_possible: false,
        ..texture(Parallax, 128)
    };
    let e = edit(&s, &f);
    assert!(e.optimise && e.mips.is_some() && e.skips.is_empty());
    f.levels = vec![(64, 64)];
    assert!(!edit(&s, &f).changes());
}

#[test]
fn a_missing_resize_level_too_small_for_bc4_keeps_the_top_and_adds_mips() {
    let mut s = Settings {
        optimise: true,
        resize: true,
        ..Settings::default()
    };
    s.sizes.insert(
        Parallax,
        Sizes {
            max: HalfOwn,
            min: 64,
        },
    );
    let mut f = Fact {
        red_only: true,
        grey: Some(true),
        mips_possible: false,
        block: true,
        ..texture(Parallax, 128)
    };
    let e = edit(&s, &f);
    assert_eq!(e.to, None);
    assert!(
        e.optimise && e.mips.is_some() && e.skips.is_empty(),
        "{e:?}"
    );

    f.levels.push((64, 64));
    let e = edit(&s, &f);
    assert_eq!(e.to, Some((64, 64)));
    assert!(!e.optimise && e.mips.is_none());
    assert!(e.skips.contains(&Skip::CompressTooSmall));
}
