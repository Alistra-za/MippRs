use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use eframe::egui::{
    self,
    accesskit::{Action, Toggled},
    Key,
};
use egui_kittest::{
    kittest::{NodeT, Queryable},
    Harness,
};
use mipprs::config::Config;
use mipprs::settings::{Match, Max, Preset, Settings, Type};
use mipprs::window::{look, App, Available, Runner, Screen, Status};

const ALL: Available = Available {
    compress: true,
    fill: true,
    bake: true,
};
const COMPRESS: &str = "Make mipmaps and compress textures";
const BAKE: &str = "Bake normals into roughness";
const PBR: &str = "Include True PBR textures";
const COMPLEX: &str = "Include complex material textures";
const READY: &str = "Ready. Your original files are never changed.";

#[derive(Default)]
struct Calls {
    started: Vec<Settings>,
    cancelled: usize,
    opened: usize,
}

#[derive(Default, Clone)]
struct Fake(Rc<RefCell<Calls>>);

impl Runner for Fake {
    fn start(&mut self, s: &Settings) -> Result<(), String> {
        self.0.borrow_mut().started.push(s.clone());
        Ok(())
    }

    fn cancel(&mut self) {
        self.0.borrow_mut().cancelled += 1;
    }

    fn status(&self) -> Status {
        let calls = self.0.borrow();
        if calls.started.len() > calls.cancelled {
            Status::Running {
                phase: "Scanning".into(),
                done: 3,
                total: 7,
            }
        } else {
            Status::Idle
        }
    }
}

type Window = Harness<'static, App>;

struct Trial {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Fake,
}

impl Trial {
    fn new() -> Self {
        let dir = tempfile::tempdir_in(".").unwrap();
        Self {
            path: dir.path().join("mippr.toml"),
            _dir: dir,
            fake: Fake::default(),
        }
    }

    fn app(&self, available: Available) -> App {
        let config = Config::load(&self.path).unwrap();
        let mut app = App::new(config, available, Box::new(self.fake.clone()));
        let calls = self.fake.0.clone();
        app.set_opener(move || {
            calls.borrow_mut().opened += 1;
            Ok(())
        });
        app.profiles = vec!["Default".into(), "Other".into()];
        app
    }

    fn window(&self) -> Window {
        window(self.app(ALL))
    }

    fn ready(&self) -> App {
        let mut app = self.app(ALL);
        let s = &mut app.config.settings;
        s.instance = r"C:\MO2".into();
        s.profile = "Default".into();
        s.output = r"C:\MO2\mods\MippRs_Output".into();
        app
    }
}

fn builder() -> egui_kittest::HarnessBuilder<App> {
    Harness::builder()
        .with_size([760., 720.])
        .with_theme(egui::Theme::Dark)
        .with_context_setup(look::apply)
}

fn window(app: App) -> Window {
    builder().build_ui_state(|ui, app| app.main_ui(ui), app)
}

fn click(h: &mut Window, name: &str) {
    h.get_by_label(name).click();
    h.run();
}

fn value(h: &Window, name: &str, expected: &str) {
    assert_eq!(
        h.get_by_label(name).value().as_deref(),
        Some(expected),
        "{name}"
    );
}

fn checked(h: &Window, name: &str, on: bool) {
    assert_eq!(
        h.get_by_label(name).accesskit_node().toggled(),
        Some(Toggled::from(on)),
        "{name}"
    );
}

#[test]
fn opens_with_make_mipmaps() {
    let trial = Trial::new();
    let h = trial.window();
    value(&h, "Preset", "Make mipmaps");
    checked(&h, "Make mipmaps", true);
    checked(&h, "Resize textures", false);
    h.get_by_label(READY);
    assert!(!trial.path.exists());
}

#[test]
fn choosing_a_preset_sets_the_switches() {
    let trial = Trial::new();
    let mut h = trial.window();
    click(&mut h, "Preset");
    click(&mut h, COMPRESS);
    checked(&h, "Compress uncompressed textures", true);
    click(&mut h, "Preset");
    click(&mut h, "Resize: Quality");
    value(&h, "Preset", "Resize: Quality");
    checked(&h, "Resize textures", true);
    checked(&h, "Make mipmaps", false);
    checked(&h, "Compress uncompressed textures", false);
    value(&h, "Colour max", "4096");
}

#[test]
fn an_edit_turns_the_preset_to_custom() {
    let trial = Trial::new();
    let mut h = trial.window();
    click(&mut h, PBR);
    value(&h, "Preset", "Make mipmaps");
    click(&mut h, "Rebuild all");
    value(&h, "Preset", "Custom");
    click(&mut h, "Restore defaults");
    assert_eq!(h.state().config.settings, Settings::default());
    click(&mut h, "Edit rules (5)");
    assert!(h.state().rules_open);
}

#[test]
fn switches_hide_their_rows() {
    let trial = Trial::new();
    let mut h = trial.window();
    click(&mut h, "RMAOS max");
    click(&mut h, "Same as colour");
    click(&mut h, PBR);
    assert!(h.query_by_label("RMAOS max").is_none());
    h.get_by_label(BAKE);
    click(&mut h, COMPLEX);
    assert!(h.query_by_label("Complex material min").is_none());
    assert!(h.query_by_label(BAKE).is_none());
    click(&mut h, PBR);
    value(&h, "RMAOS max", "Same as colour");
    checked(&h, BAKE, true);
}

#[test]
fn a_greyed_size_can_still_be_changed() {
    let trial = Trial::new();
    fs::write(
        &trial.path,
        "[resize.sizes]\ncolour = { max = 16384, min = 64 }",
    )
    .unwrap();
    let mut h = trial.window();
    value(&h, "Colour max", "16384");
    value(&h, "Colour min", "64");
    click(&mut h, "Colour max");
    assert!(h.query_by_label("Half of colour").is_none());
    click(&mut h, "Quarter of own size");
    assert_eq!(
        h.state().config.settings.sizes[&Type::Colour].max,
        Max::QuarterOwn
    );
    checked(&h, "Resize textures", false);
    value(&h, "Colour max", "Quarter of own size");
    value(&h, "Preset", "Custom");
}

#[test]
fn start_says_what_is_missing() {
    let trial = Trial::new();
    let mut h = trial.window();
    click(&mut h, "Start");
    h.get_by_label("Choose your Mod Organizer folder first.");
    h.state_mut().config.settings.instance = "MO2".into();
    click(&mut h, "Start");
    h.get_by_label("Choose a profile first.");
    click(&mut h, "Profile");
    click(&mut h, "Profile: Other");
    click(&mut h, "Start");
    h.get_by_label("Choose an output folder first.");
    let s = &mut h.state_mut().config.settings;
    s.output = "Here".into();
    s.rules[0].matches = Match::TexturePath("[".into());
    click(&mut h, "Start");
    h.get_by_label_contains("The rule “Face tints” has a path that cannot be read: ");
    assert!(trial.fake.0.borrow().started.is_empty());
    assert!(!trial.path.exists());
    h.state_mut().config.settings.rules[0].matches = Match::TexturePath("**".into());
    click(&mut h, "Resize textures");
    let expected = h.state().config.settings.clone();
    assert_eq!(expected.profile, "Other");
    click(&mut h, "Start");
    assert_eq!(
        trial.fake.0.borrow().started,
        std::slice::from_ref(&expected)
    );
    assert_eq!(Config::load(&trial.path).unwrap().settings, expected);
}

#[test]
fn running_disables_all_but_cancel() {
    let trial = Trial::new();
    let mut h = window(trial.ready());
    click(&mut h, "Start");
    h.get_by_label_contains("Scanning");
    h.get_by_label_contains("3 / 7");
    for name in [
        "Preset",
        "Profile",
        "Colour max",
        PBR,
        "Make mipmaps",
        "Rebuild all",
        "Edit rules (5)",
        "Restore defaults",
        "mippr.toml",
    ] {
        assert!(
            h.get_by_label(name).accesskit_node().is_disabled(),
            "{name}"
        );
    }
    click(&mut h, "Resize textures");
    assert!(!h.state().config.settings.resize);
    click(&mut h, "Cancel");
    assert_eq!(trial.fake.0.borrow().cancelled, 1);
    h.get_by_label("Start");
}

#[test]
fn an_outside_edit_is_asked_about() {
    for action in ["Start", "mippr.toml", "Close"] {
        for load in [true, false] {
            let trial = Trial::new();
            let mut app = trial.ready();
            app.save();
            let mut h = window(app);
            let outside = "[mods]\ninstance = 'MO2'\nprofile = 'Outside'\noutput = 'Output'";
            fs::write(&trial.path, outside).unwrap();
            if action == "Close" {
                assert!(!h.state_mut().close_requested());
                h.run();
            } else {
                click(&mut h, action);
            }
            h.get_by_label("mippr.toml was changed outside the app.");
            assert!(trial.fake.0.borrow().started.is_empty());
            assert_eq!(trial.fake.0.borrow().opened, 0);
            assert_eq!(
                Config::load(&trial.path).unwrap().settings.profile,
                "Outside"
            );
            click(
                &mut h,
                if load {
                    "Load the file"
                } else {
                    "Keep what the window shows"
                },
            );
            let expected = if load { "Outside" } else { "Default" };
            assert_eq!(h.state().config.settings.profile, expected);
            assert_eq!(
                Config::load(&trial.path).unwrap().settings.profile,
                expected
            );
            let calls = trial.fake.0.borrow();
            assert_eq!(calls.started.len(), usize::from(action == "Start" && !load));
            assert_eq!(calls.opened, usize::from(action == "mippr.toml"));
            if action == "Close" {
                assert!(h.state_mut().close_requested());
            }
            if load {
                assert_eq!(fs::read_to_string(&trial.path).unwrap(), outside);
            }
        }
    }
}

#[test]
fn closing_waits_for_a_failed_save() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.save();
    let original = fs::metadata(&trial.path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&trial.path, locked).unwrap();
    let mut h = window(app);
    click(&mut h, "Resize textures");
    click(&mut h, "Start");
    h.get_by_label_contains("Could not read or write mippr.toml.");
    assert!(trial.fake.0.borrow().started.is_empty());
    assert!(!h.state_mut().close_requested());
    h.run();
    click(&mut h, "Go back");
    assert!(h.query_by_label("Close without saving").is_none());
    assert!(!h.state_mut().close_requested());
    h.run();
    click(&mut h, "Close without saving");
    assert!(h.state_mut().close_requested());
    fs::set_permissions(&trial.path, original).unwrap();
    assert!(!Config::load(&trial.path).unwrap().settings.resize);
}

fn press(h: &mut Window, key: Key) {
    h.key_press(key);
    h.run();
}

fn tab_to(h: &mut Window, name: &str) {
    for _ in 0..60 {
        if h.get_by_label(name).is_focused() {
            return;
        }
        press(h, Key::Tab);
    }
    panic!("Tab did not reach {name}");
}

#[test]
fn works_from_the_keyboard() {
    let trial = Trial::new();
    let mut h = window(trial.ready());
    tab_to(&mut h, "Preset");
    press(&mut h, Key::Space);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().config.settings.preset, Preset::MipmapsCompress);
    tab_to(&mut h, "Colour max");
    press(&mut h, Key::Enter);
    press(&mut h, Key::ArrowUp);
    press(&mut h, Key::Space);
    value(&h, "Colour max", "4096");
    checked(&h, "Resize textures", false);
    tab_to(&mut h, "Start");
    press(&mut h, Key::Enter);
    assert_eq!(trial.fake.0.borrow().started.len(), 1);
    tab_to(&mut h, "Cancel");
    press(&mut h, Key::Space);
    assert_eq!(trial.fake.0.borrow().cancelled, 1);
}

#[test]
fn missing_parts_are_not_shown() {
    let trial = Trial::new();
    let mut app = trial.app(Available {
        compress: false,
        fill: false,
        bake: false,
    });
    app.config.settings.apply(Preset::MipmapsCompress);
    let mut h = window(app);
    value(&h, "Preset", "Custom");
    assert_eq!(h.state().config.settings.preset, Preset::MipmapsCompress);
    click(&mut h, "Preset");
    for text in [
        BAKE,
        "Fill colour behind transparency",
        "Compression",
        "Compress uncompressed textures",
        COMPRESS,
    ] {
        assert!(h.query_by_label(text).is_none(), "{text}");
    }
    h.get_by_label("Resize: Balanced");
    click(&mut h, "Resize: Balanced");
    assert_eq!(h.state().config.settings.preset, Preset::Balanced);
}

#[test]
fn every_control_has_a_name() {
    let trial = Trial::new();
    let h = trial.window();
    for name in [
        "Mod Organizer folder",
        "Profile",
        "Output mod",
        "Colour max",
        "Colour min",
    ] {
        h.get_by_label(name);
    }
    for node in h.get_all_by(|n| n.data().supports_action(Action::Focus)) {
        assert!(
            node.accesskit_node()
                .label()
                .is_some_and(|s| !s.trim().is_empty()),
            "{node:?}"
        );
    }
}

#[test]
fn fits_or_scrolls() {
    let trial = Trial::new();
    let mut h = trial.window();
    assert!(h.get_by_label(READY).rect().bottom() <= 720.);
    assert!(h.get_by_label("Feature 2 min").rect().bottom() <= 720.);
    for (heading, field) in [("Max", "max"), ("Min", "min")] {
        let x = h.get_by_label(heading).rect().left();
        for ty in Type::ALL {
            let cell = h.get_by_label(&format!("{} {field}", ty.label())).rect();
            assert!(
                (cell.left() - x).abs() < 1.,
                "{ty:?} {field}: {cell:?} vs {x}"
            );
        }
    }
    h.set_size(egui::vec2(760., 500.)).run();
    h.get_by_label("Start").scroll_to_me();
    h.run();
    assert!(h.get_by_label("Start").rect().bottom() <= 500.);
    click(&mut h, "Start");
    h.get_by_label("Choose your Mod Organizer folder first.");
}

#[test]
fn only_a_ready_screen_can_save() {
    let trial = Trial::new();
    let open = |inside| Screen::open(&trial.path, inside, ALL, Box::new(trial.fake.clone()));
    fs::create_dir(&trial.path).unwrap();
    assert!(matches!(open(true), Screen::InsideMo2));
    let mut h = Harness::builder().build_ui_state(|ui, s: &mut Screen| s.ui(ui), open(false));
    assert!(matches!(h.state(), Screen::Broken { .. }));
    assert!(h.state_mut().close_requested());
    fs::remove_dir(&trial.path).unwrap();
    fs::write(&trial.path, "[mods]\nprofile = 'Corrected'").unwrap();
    h.get_by_label("Try again").click();
    h.run();
    let Screen::Ready(app) = h.state() else {
        panic!("did not reload")
    };
    assert_eq!(app.config.settings.profile, "Corrected");
}

#[test]
#[ignore = "Set MIPPRS_PICTURES to the folder for the two window pictures"]
fn main_pictures() {
    let dir = PathBuf::from(std::env::var_os("MIPPRS_PICTURES").unwrap());
    let trial = Trial::new();
    let mut h = builder().wgpu().build_ui_state(
        |ui, app| {
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0., ui.visuals().panel_fill);
            app.main_ui(ui);
        },
        trial.ready(),
    );
    for (preset, file) in [
        (Preset::MakeMipmaps, "main-mips.png"),
        (Preset::Balanced, "main-resize.png"),
    ] {
        h.state_mut().config.settings.apply(preset);
        h.run();
        let image = h.render().unwrap();
        assert_eq!(image.dimensions(), (760, 720));
        image.save(dir.join(file)).unwrap();
    }
}
