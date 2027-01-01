use std::fs;

use mipprs::config::{Config, ConfigError};
use mipprs::settings::*;

fn assert_fast_encoding(text: &str) {
    let encoding = text
        .find("[encoding]\nquality = \"fast\" # fast, default or max")
        .unwrap();
    assert!(text.find("[mipmaps]").unwrap() < encoding);
    assert!(encoding < text.find("[compress]").unwrap());
}

#[test]
fn no_file_gives_defaults_and_first_save_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let mut config = Config::load(&path).unwrap();
    assert_eq!(config.settings, Settings::default());
    assert!(!path.exists());
    config.save().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    for part in [
        "# MippRs settings. The window writes this file and keeps your comments.",
        "preset = \"make-mipmaps\" # make-mipmaps, make-mipmaps-compress, quality, balanced, performance, custom",
        "# max: a size, \"none\", \"half\", \"quarter\", \"colour\", \"half-colour\" or \"quarter-colour\"",
        "colour = { max = 2048, min = 256 }",
        "mode = \"add\" # add or rebuild",
        "summary_first = false # show what would change before writing",
        "complete_at = 4 # a chain that ends at this size or smaller needs no more mips",
        "threads = 0 # 0 uses all cores but one",
        "line = [{ type = \"all\", max = 1024, min = 256 }]",
    ] {
        assert!(text.contains(part), "{part} missing from {text}");
    }
    assert_fast_encoding(&text);
    assert_eq!(text.matches("[[rule]]").count(), 5);
    assert_eq!(Config::load(&path).unwrap().settings, Settings::default());
    config.save().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[test]
fn a_stage_1_file_keeps_its_preset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    for (text, preset, quality) in [
        (
            "preset = 'make-mipmaps'",
            Preset::MakeMipmaps,
            Quality::Fast,
        ),
        (
            "preset = 'make-mipmaps-compress'\n[compress]\nenabled = true",
            Preset::MipmapsCompress,
            Quality::Default,
        ),
        (
            "preset = 'balanced'\n[resize]\nenabled = true\n[mipmaps]\nenabled = false",
            Preset::Balanced,
            Quality::Default,
        ),
        ("preset = 'custom'", Preset::Custom, Quality::Default),
    ] {
        fs::write(&path, text).unwrap();
        let s = Config::load(&path).unwrap().settings;
        assert_eq!((s.preset, s.quality), (preset, quality));
    }
}

#[test]
fn a_stage_1_file_keeps_fast_when_the_preset_becomes_custom() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(
        &path,
        "preset = 'make-mipmaps'\n[mipmaps]\nmode = 'add'\n[compress]\nenabled = false\n",
    )
    .unwrap();
    let mut config = Config::load(&path).unwrap();
    config.settings.apply(Preset::Custom);
    config.save().unwrap();
    assert_fast_encoding(&fs::read_to_string(&path).unwrap());
    assert_eq!(Config::load(&path).unwrap().settings.quality, Quality::Fast);
}

#[test]
fn an_explicit_quality_overrides_the_preset_and_survives_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(
        &path,
        "preset = 'make-mipmaps'\n[encoding]\nquality = 'max' # mine\n",
    )
    .unwrap();
    let mut config = Config::load(&path).unwrap();
    assert_eq!(config.settings.quality, Quality::Max);
    assert_eq!(config.settings.preset, Preset::Custom);
    config.settings.quality = Quality::Fast;
    config.save().unwrap();
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("quality = \"fast\" # mine"));
    assert_eq!(Config::load(&path).unwrap().settings, config.settings);
}

fn rule(matches: Match) -> Rule {
    Rule {
        source: None,
        built_in: None,
        name: String::new(),
        note: String::new(),
        matches,
        lines: vec![],
    }
}

#[test]
fn every_value_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let mut config = Config::load(&path).unwrap();
    let mut settings = Settings {
        preset: Preset::Custom,
        instance: r"C:\Games\MO2".into(),
        profile: "Snow \"A\"".into(),
        output: "réduit".into(),
        pbr: false,
        complex: false,
        resize: true,
        sizes: Default::default(),
        mips: false,
        mip_mode: MipMode::Rebuild,
        quality: Quality::Max,
        bake: false,
        fill: false,
        compress: true,
        rules: vec![],
        advanced: Advanced {
            summary_first: true,
            complete_at: 8,
            compress_min_side: 128,
            include_bsa: false,
            threads: 6,
        },
    };
    for ty in Type::ALL {
        let max = match ty {
            Type::Colour => Max::HalfOwn,
            Type::Normal => Max::SameAsColour,
            Type::Shine => Max::QuarterOwn,
            Type::Parallax => Max::NoLimit,
            Type::Complex => Max::HalfOfColour,
            Type::Rmaos => Max::QuarterOfColour,
            _ => Max::Side(16384),
        };
        settings.sizes.insert(ty, Sizes { max, min: 64 });
    }
    for (matches, mips) in [
        (Match::Texture("a.dds".into()), RuleMips::Add),
        (Match::TexturePath("a/**".into()), RuleMips::Leave),
        (Match::MeshPath("b/**".into()), RuleMips::Rebuild),
        (Match::Kind(Kind::Weapons), RuleMips::Add),
    ] {
        settings.rules.push(Rule {
            name: "Name".into(),
            note: "One\nTwo".into(),
            lines: vec![Line {
                ty: Some(Type::Feature1),
                max: Some(Max::SameAsColour),
                min: Some(512),
                mips: Some(mips),
                bake_off: true,
                fill_off: true,
                compress_off: true,
            }],
            ..rule(matches)
        });
    }
    config.settings = settings.clone();
    config.save().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("type = \"feature-1\", max = \"colour\", min = 512, mips = \"rebuild\", bake = false, fill = false, compress = false"));
    assert_eq!(Config::load(&path).unwrap().settings, settings);

    settings = config.settings.clone();
    settings.rules[1].matches = Match::MeshPath("other/**".into());
    settings.rules[1].lines[0] = Line {
        ty: Some(Type::Feature1),
        ..Line::default()
    };
    settings.rules[1].name.clear();
    for preset in [
        Preset::Quality,
        Preset::Balanced,
        Preset::Performance,
        Preset::MipmapsCompress,
        Preset::MakeMipmaps,
    ] {
        settings.apply(preset);
        config.settings = settings.clone();
        config.save().unwrap();
        assert_eq!(Config::load(&path).unwrap().settings, settings);
    }
}

#[test]
fn edits_survive_different_table_spellings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let rules = "[[rule]]\nkind='skin'\nline=[{max=512}] # cap\n[[rule]]\nkind='hair'";
    for (resize, rules) in [
        ("resize = { enabled = true }", rules),
        ("resize = { sizes = { colour = { min = 64 } } }", rules),
        ("resize.enabled = true", rules),
        (
            "resize.enabled = true\n[resize.sizes]\ncolour.max = 512",
            rules,
        ),
        ("resize.sizes.colour.max = 512", rules),
        ("resize = { sizes.colour.max = 512 }", rules),
        ("[resize]\nsizes.colour = { max = 512 }", rules),
        ("[resize.sizes.colour]\nmax = 512", rules),
        (
            "resize = { sizes = {} }",
            "rule = [\n { kind='skin',\n # cap\n line=[{max=512}] },\n { kind='hair' }\n]",
        ),
        (
            "resize.enabled = true",
            "[[rule]]\nkind='skin'\n[[rule.line]]\nmax=512 # cap\n[[rule]]\nkind='hair'",
        ),
    ] {
        let text = format!("{resize} # sizes\n{rules}\n");
        fs::write(&path, &text).unwrap();
        let mut config = Config::load(&path).unwrap();
        let s = &mut config.settings;
        s.apply(Preset::Quality);
        s.profile = "Winter".into();
        s.complex = false;
        s.advanced.complete_at = 1;
        assert_eq!(s.rules[0].lines[0].max, Some(Max::Side(512)));
        s.rules[0].lines[0].max = Some(Max::Side(1024));
        s.rules[0].lines.push(Line {
            ty: Some(Type::Normal),
            ..Line::default()
        });
        s.rules.swap(0, 1);
        s.rules[0].matches = Match::TexturePath("one.dds".into());
        s.rules[1].matches = Match::MeshPath("armor/**".into());
        s.rules.push(rule(Match::Kind(Kind::Grass)));
        let expected = s.clone();
        config.save().unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains("# sizes") && saved.contains("# cap"),
            "{saved}"
        );
        assert_eq!(
            Config::load(&path).unwrap().settings,
            expected,
            "{text} became {saved}"
        );
        let s = &mut config.settings;
        s.preset = Preset::Custom;
        s.sizes.get_mut(&Type::Colour).unwrap().min = 128;
        s.rules[1].lines.reverse();
        config.save().unwrap();
        assert_eq!(Config::load(&path).unwrap().settings, config.settings);
    }
}

#[test]
fn save_refuses_to_write_settings_that_would_load_differently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let original = "# keep me\n";
    fs::write(&path, original).unwrap();
    let mut config = Config::load(&path).unwrap();
    config.settings.preset = Preset::Quality;
    let error = config.save().unwrap_err();
    assert!(error.to_string().contains("mippr.toml"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    config.settings.apply(Preset::Quality);
    config.settings.sizes.get_mut(&Type::Colour).unwrap().min = 7;
    assert!(config.save_anyway().is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn comments_and_order_survive_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let original = r#"preset = 'custom'
[mipmaps]
fill=false
enabled = true # keep this

# mine
[resize]
enabled = false
[resize.sizes]
colour = { min = 256, max = 2_048 } # colour cap

# my rule
[[rule]]
kind = 'skin' # keep the match
line = [{type='all', mips = "leave"}] # unchanged
"#;
    let original = original.trim_end().replace('\n', "\r\n");
    fs::write(&path, &original).unwrap();
    let mut config = Config::load(&path).unwrap();
    config.settings.mips = false;
    config.save().unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original.replace("enabled = true", "enabled = false")
    );
    config.settings.rules[0].lines[0].mips = Some(RuleMips::Rebuild);
    config.save().unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original
            .replace("enabled = true", "enabled = false")
            .replace("leave", "rebuild")
    );
    config.settings.rules[0].matches = Match::Texture("one.dds".into());
    config.save().unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(
        text.contains("texture = \"one.dds\" # keep the match\r\nline ="),
        "{text}"
    );
}

#[test]
fn comments_in_rules_survive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let empty = "rule = [] # no exceptions\n";
    fs::write(&path, empty).unwrap();
    let mut config = Config::load(&path).unwrap();
    config.settings.profile = "Winter".into();
    config.save().unwrap();
    assert!(fs::read_to_string(&path).unwrap().contains(empty));

    let block = |id: &str, kind: &str| {
        format!("# {id}\n[[rule]]\nkind = '{kind}'\nline = [\n  {{ type = 'normal', max = 512, min = 128 }}, # {id} cap\n]\n")
    };
    let a = block("first", "skin");
    let b = block("second", "mountains");
    let c = block("third", "grass");
    fs::write(&path, format!("{a}{b}{c}")).unwrap();
    config.reload().unwrap();
    config.settings.rules[0].lines[0].min = Some(256);
    config.settings.rules.rotate_right(1);
    config.settings.rules.push(rule(Match::Kind(Kind::Hair)));
    config.save().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let a = a.replace("128", "256");
    assert!(text.starts_with(&format!("{c}{a}{b}")), "{text}");
    assert_eq!(Config::load(&path).unwrap().settings, config.settings);
    for (i, r) in config.settings.rules.iter().enumerate() {
        assert_eq!(r.source, Some(i));
    }

    let twin = block("twin", "skin");
    let a = block("first", "skin");
    fs::write(&path, format!("{a}{twin}")).unwrap();
    config.reload().unwrap();
    config.settings.rules[1].lines[0].min = Some(64);
    config.settings.rules.swap(0, 1);
    config.save().unwrap();
    let twin = twin.replace("128", "64");
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("{twin}{a}"));
    config.settings.rules.pop();
    config.save().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), twin);
    config.settings.rules.clear();
    config.save().unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("twin"));
    assert!(Config::load(&path).unwrap().settings.rules.is_empty());

    let lines = "[[rule]]\nkind='skin'\nline = [\n # A\n {type='normal', max=256},\n # B\n {type='colour', max=512},\n]\n";
    fs::write(&path, lines).unwrap();
    config.reload().unwrap();
    config.settings.rules[0].lines.swap(0, 1);
    config.save().unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(
        text.contains("# B\n {type='colour', max=512},\n # A\n {type='normal', max=256}"),
        "{text}"
    );
}

#[test]
fn a_moved_rule_keeps_its_place_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(
        &path,
        r#"[[rule]]
kind = "dragons"
[[rule]]
texture_path = "textures/**"
line = [{type="all", max=512}]
[[rule]]
texture = "other.dds"
[[rule]]
texture_path = "textures/sky/**"
line = [{type="all", max=1024}]
"#,
    )
    .unwrap();
    let mut config = Config::load(&path).unwrap();
    assert_eq!(
        config
            .settings
            .rules
            .iter()
            .map(|r| r.source.unwrap())
            .collect::<Vec<_>>(),
        [2, 1, 3, 0]
    );
    config.settings.rules.swap(1, 2);
    config.save().unwrap();
    let rules = Config::load(&path).unwrap().settings.rules;
    assert_eq!(rules, config.settings.rules);
    let winner = rules
        .iter()
        .find(|rule| match &rule.matches {
            Match::TexturePath(path) => globset::Glob::new(path)
                .unwrap()
                .compile_matcher()
                .is_match("textures/sky/cloud.dds"),
            _ => false,
        })
        .unwrap();
    assert_eq!(winner.lines[0].max, Some(Max::Side(1024)));
    assert_eq!(winner.source, Some(1));
}

#[test]
fn errors_name_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    for (text, expected, word) in [
        ("# hi\n[mods", 2, "TOML"),
        ("# hi\nwrong = 0", 2, "wrong"),
        ("[include]\npbr = 'true'", 2, "pbr"),
        ("[advanced]\nthreads = -1", 2, "threads"),
        ("[advanced]\ncomplete_at = 0", 2, "complete_at"),
        ("[advanced]\ncomplete_at = -1", 2, "complete_at"),
        ("[mods]\nprofile = 7", 2, "profile"),
        ("[resize.sizes]\ncolour = { mix = 256 }", 2, "mix"),
        ("[resize.sizes]\nother = {}", 2, "other"),
        ("[resize.sizes]\ncolour = { max = 32 }", 2, "64"),
        ("[resize.sizes]\nnormal = { min = 32768 }", 2, "16384"),
        ("[resize.sizes]\nnormal = { max = 300 }", 2, "power"),
        ("[resize.sizes]\ncolour = { max = 'colour' }", 2, "colour"),
        (
            "[resize.sizes]\npbr-colour = { max = 'half-colour' }",
            2,
            "colour",
        ),
        (
            "[resize.sizes]\ncolour = { max = 'quarter-colour' }",
            2,
            "colour",
        ),
        ("[mipmaps]\nmode = 'leave'", 2, "mode"),
        ("[encoding]\nquality = \"best\"", 2, "best"),
        ("# preset\npreset = 'fast'", 2, "preset"),
        ("# none\n[[rule]]\nname = 'A'", 2, "match"),
        ("rule = [\n {name='A'}]", 2, "match"),
        ("rule = [\n 42]", 2, "table"),
        (
            "[[rule]]\nkind='skin'\n[[rule.line]]\n[[rule.line]]",
            4,
            "type",
        ),
        ("[[rule]]\nkind = 'hair'\ntexture = 'a'", 3, "match"),
        ("[[rule]]\nkind = 'bad'", 2, "kind"),
        ("[[rule]]\nkind = 'skin'\nbuilt_in = 'grass'", 3, "built_in"),
        (
            "[[rule]]\nkind='grass'\nbuilt_in='skin'\n[[rule]]\nkind='skin'\nbuilt_in='skin'",
            6,
            "skin",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[\n {type='all'},\n {type='all'}]",
            5,
            "type",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[\n {type='normal'},\n {type='normal'}]",
            5,
            "type",
        ),
        ("[[rule]]\nkind='skin'\nline=[\n {type='bad'}]", 4, "type"),
        (
            "[[rule]]\nkind='skin'\nline=[\n {type='all', min=300}]",
            4,
            "power",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[\n {type='all', mips='off'}]",
            4,
            "mips",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[\n {type='all', bake=true}]",
            4,
            "false",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[{type='all', fill=true}]",
            3,
            "false",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[{type='all', compress=true}]",
            3,
            "false",
        ),
        (
            "[[rule]]\nkind='skin'\nline=[{type='all', other=1}]",
            3,
            "other",
        ),
    ] {
        fs::write(&path, text).unwrap();
        let error = Config::load(&path).unwrap_err();
        assert!(
            error.to_string().contains(&expected.to_string()),
            "{error} for {text}"
        );
        let ConfigError::Line { line, message } = error else {
            panic!("{error}")
        };
        assert_eq!(line, expected, "{message} for {text}");
        assert!(message.contains(word), "{message} for {text}");
    }
}

#[test]
fn a_broken_file_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let mut config = Config::load(&path).unwrap();
    config.settings.profile = "mine".into();
    fs::write(&path, b"[broken").unwrap();
    assert!(matches!(Config::load(&path), Err(ConfigError::Line { .. })));
    assert!(config.reload().is_err());
    assert_eq!(config.settings.profile, "mine");
    assert!(matches!(config.save(), Err(ConfigError::ChangedOutside)));
    assert_eq!(fs::read(&path).unwrap(), b"[broken");
    fs::write(&path, [0xff]).unwrap();
    assert!(matches!(Config::load(&path), Err(ConfigError::Io(_))));
    assert!(matches!(config.save(), Err(ConfigError::Io(_))));
    assert_eq!(fs::read(&path).unwrap(), [0xff]);
    assert!(matches!(Config::load(dir.path()), Err(ConfigError::Io(_))));
}

#[test]
fn an_outside_edit_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(&path, "[mods]\nprofile = 'one'\n").unwrap();
    let mut config = Config::load(&path).unwrap();
    let outside = "[mods]\nprofile = 'two' # theirs\n";
    fs::write(&path, outside).unwrap();
    assert!(matches!(config.save(), Err(ConfigError::ChangedOutside)));
    assert_eq!(fs::read_to_string(&path).unwrap(), outside);
    config.reload().unwrap();
    assert_eq!(config.settings.profile, "two");
    config.settings.profile = "ours".into();
    fs::write(&path, "# changed again").unwrap();
    assert!(matches!(config.save(), Err(ConfigError::ChangedOutside)));
    config.save_anyway().unwrap();
    assert_eq!(Config::load(&path).unwrap().settings.profile, "ours");
    assert!(fs::read_to_string(&path).unwrap().contains("# theirs"));
    config.save().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(matches!(config.save(), Err(ConfigError::ChangedOutside)));
    assert!(!path.exists());
}

#[test]
fn missing_keys_take_defaults_and_no_rule_means_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(
        &path,
        "[include]\npbr = false\n[resize.sizes]\ncubemap = { max = 'half' }\n",
    )
    .unwrap();
    let mut expected = Settings {
        pbr: false,
        rules: vec![],
        ..Settings::default()
    };
    expected.sizes.get_mut(&Type::Cubemap).unwrap().max = Max::HalfOwn;
    let mut config = Config::load(&path).unwrap();
    assert_eq!(config.settings, expected);
    config.settings.profile = "new".into();
    config.settings.rules.push(rule(Match::Kind(Kind::Skin)));
    config.save().unwrap();
    assert_eq!(Config::load(&path).unwrap().settings, config.settings);
}

#[test]
fn a_preset_that_disagrees_becomes_custom() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    fs::write(&path, "preset = 'make-mipmaps'\n[resize]\nenabled = true\n").unwrap();
    let config = Config::load(&path).unwrap();
    assert!(config.settings.resize);
    assert_eq!(config.settings.preset, Preset::Custom);
}

#[test]
fn windows_text_files_stay_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mippr.toml");
    let text = "\u{feff}[mipmaps]\r\nfill = true\r\n[[rule]]\r\nkind = 'skin'\r\nnote = '''One\r\nTwo'''\r\n";
    fs::write(&path, text).unwrap();
    let mut config = Config::load(&path).unwrap();
    config.settings.fill = false;
    config.settings.preset = Preset::Custom;
    config.save().unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("\r\r"), "{saved:?}");
    assert_eq!(Config::load(&path).unwrap().settings, config.settings);
    for note in [
        "One\r\nTwo, longer",
        "One\nTwo",
        "One\rTwo \"C:\\x\"\t\u{1}",
    ] {
        config.settings.rules[0].note = note.into();
        config.save().unwrap();
        assert_eq!(Config::load(&path).unwrap().settings, config.settings);
    }
}
