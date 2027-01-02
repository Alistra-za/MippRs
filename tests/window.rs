use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use eframe::egui::{
    self,
    accesskit::{Action, Role, Toggled},
    Key,
};
use egui_kittest::{
    kittest::{NodeT, Queryable},
    Harness,
};
use mipprs::config::Config;
use mipprs::mods;
use mipprs::settings::{
    built_in_rules, Kind, Line, Match, Max, MipMode, Preset, Quality, Settings, Type,
};
use mipprs::window::{look, App, Available, Runner, Screen, Status};

const ALL: Available = Available::ALL;
const COMPRESS: &str = "Make mipmaps and compress textures";
const BAKE: &str = "Bake normals into roughness";
const PBR: &str = "Include Community Shaders";
const COMPLEX: &str = "Include complex material";
const READY: &str = "Ready. Your original files are never changed.";

#[derive(Default)]
struct Calls {
    prepared: Vec<Settings>,
    started: Vec<Settings>,
    start_error: Option<String>,
    cancelled: usize,
    opened: Vec<String>,
    status: Option<Status>,
    answers: Vec<usize>,
}

#[derive(Default, Clone)]
struct Fake(Rc<RefCell<Calls>>);

impl Runner for Fake {
    fn prepare(&mut self, s: &Settings) {
        self.0.borrow_mut().prepared.push(s.clone());
    }
    fn start(&mut self, s: &Settings) -> Result<(), String> {
        if let Some(error) = &self.0.borrow().start_error {
            return Err(error.clone());
        }
        self.0.borrow_mut().started.push(s.clone());
        Ok(())
    }

    fn cancel(&mut self) {
        self.0.borrow_mut().cancelled += 1;
    }

    fn answer(&mut self, index: usize) {
        let mut calls = self.0.borrow_mut();
        calls.answers.push(index);
        calls.status = None;
    }

    fn status(&self) -> Status {
        let calls = self.0.borrow();
        if let Some(status) = &calls.status {
            status.clone()
        } else if calls.started.len() > calls.cancelled {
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
    dir: tempfile::TempDir,
    path: PathBuf,
    fake: Fake,
}

impl Trial {
    fn new() -> Self {
        let dir = tempfile::tempdir_in(".").unwrap();
        Self {
            path: dir.path().join("mippr.toml"),
            dir,
            fake: Fake::default(),
        }
    }

    fn app(&self, available: Available) -> App {
        let config = Config::load(&self.path).unwrap();
        let mut app = App::new(config, available, Box::new(self.fake.clone()));
        let calls = self.fake.0.clone();
        app.set_opener(move |file| {
            calls.borrow_mut().opened.push(file.to_owned());
            Ok(())
        });
        app
    }

    fn window(&self) -> Window {
        window(self.app(ALL))
    }

    fn screen(&self, inside: bool) -> Harness<'static, Screen> {
        let screen = Screen::open(&self.path, inside, ALL, Box::new(self.fake.clone()));
        Harness::builder()
            .with_size([760., 652.])
            .with_context_setup(look::apply)
            .build_ui_state(|ui, s: &mut Screen| s.ui(ui), screen)
    }

    fn instance(&self) -> PathBuf {
        let root = self.dir.path().join("MO2");
        for name in ["Default", "Other"] {
            let dir = root.join("profiles").join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("modlist.txt"), "").unwrap();
        }
        fs::write(
            root.join("ModOrganizer.ini"),
            "[General]\nselected_profile=@ByteArray(Other)",
        )
        .unwrap();
        root
    }

    fn ready(&self) -> App {
        let mut app = self.app(ALL);
        app.choose_instance(self.instance());
        app.config.settings.profile = "Default".into();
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

fn click<T>(h: &mut Harness<'_, T>, name: &str) {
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
    value(&h, "Profile", "Choose a profile");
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
    checked(&h, "Optimise grey maps (BC4)", false);
    click(&mut h, "Compress uncompressed textures");
    click(&mut h, "Optimise grey maps (BC4)");
    checked(&h, "Optimise grey maps (BC4)", true);
    checked(&h, "Compress uncompressed textures", false);
    value(&h, "Preset", "Custom");
    click(&mut h, "Preset");
    click(&mut h, "Resize: Quality");
    value(&h, "Preset", "Resize: Quality");
    checked(&h, "Resize textures", true);
    checked(&h, "Make mipmaps", false);
    checked(&h, "Compress uncompressed textures", false);
    value(&h, "Colour max", "4096");
}

#[test]
fn encoding_quality_by_mouse() {
    let trial = Trial::new();
    let mut h = trial.window();
    value(&h, "Encoding quality", "Fast");
    choose(&mut h, "Preset", COMPRESS);
    value(&h, "Encoding quality", "Default");
    choose(&mut h, "Preset", "Resize: Balanced");
    let rect = h.get_by_label("Encoding quality").rect();
    assert_eq!(text_in(&h, rect).fallback_color.a(), 115);
    choose(&mut h, "Encoding quality", "Max");
    assert_eq!(h.state().config.settings.quality, Quality::Max);
    value(&h, "Preset", "Resize: Balanced");
}

#[test]
fn encoding_quality_by_keyboard() {
    let trial = Trial::new();
    let mut h = trial.window();
    tab_to(&mut h, "Encoding quality");
    press(&mut h, Key::Space);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().config.settings.quality, Quality::Max);
    value(&h, "Encoding quality", "Max");
    value(&h, "Preset", "Custom");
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
    assert!(h.get_by_label(COMPLEX).rect().top() < h.get_by_label(PBR).rect().top());
    let positions = [
        "Vanilla",
        "Colour max",
        "Cubemaps max",
        "Complex",
        "Complex material max",
        "Community Shaders",
        "PBR colour max",
    ]
    .map(|label| h.get_by_label(label).rect().top());
    assert!(positions.is_sorted());
    click(&mut h, "RMAOS max");
    click(&mut h, "Same as colour");
    click(&mut h, PBR);
    assert!(h.query_by_label("RMAOS max").is_none());
    assert!(h.query_by_label("Community Shaders").is_none());
    h.get_by_label(BAKE);
    click(&mut h, COMPLEX);
    assert!(h.query_by_label("Complex material min").is_none());
    assert!(h.query_by_label("Complex").is_none());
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
    assert!(h.query_by_label("Quarter of colour").is_none());
    click(&mut h, "Quarter of own size");
    assert_eq!(
        h.state().config.settings.sizes[&Type::Colour].max,
        Max::QuarterOwn
    );
    checked(&h, "Resize textures", false);
    value(&h, "Colour max", "Quarter of own size");
    value(&h, "Preset", "Custom");
}

fn text_in(h: &Window, rect: egui::Rect) -> &egui::epaint::TextShape {
    h.output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if rect.contains(t.pos) => Some(t),
            _ => None,
        })
        .unwrap_or_else(|| panic!("No text in {rect:?}"))
}

#[test]
fn folder_text_lines_up_like_the_profile() {
    let trial = Trial::new();
    let h = window(trial.ready());
    let offset = |field: &str| {
        let rect = h.get_by_label(field).rect();
        let t = text_in(&h, rect);
        t.pos.y + t.galley.size().y / 2. - rect.center().y
    };
    let profile = offset("Profile");
    for field in ["Mod Organizer folder", "Output mod"] {
        let folder = offset(field);
        assert!(
            (folder - profile).abs() <= 1.,
            "{field}: {folder} vs {profile}"
        );
    }
}

#[test]
fn edits_clear_start_hints_but_keep_runner_errors() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.config.settings.profile.clear();
    let mut h = window(app);
    click(&mut h, "Start");
    click(&mut h, "Profile");
    h.get_by_label("Choose a profile first.");
    click(&mut h, "Profile: Other");
    h.get_by_label(READY);
    trial.fake.0.borrow_mut().start_error = Some("Could not start.".into());
    click(&mut h, "Start");
    click(&mut h, PBR);
    h.get_by_label("Could not start.");
    h.state_mut().save();
    h.run();
    h.get_by_label(READY);
}

#[test]
fn start_says_what_is_missing() {
    let trial = Trial::new();
    let mut h = trial.window();
    click(&mut h, "Start");
    h.get_by_label("Choose your Mod Organizer folder first.");
    h.state_mut().config.settings.instance = trial.instance();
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
fn cancel_works_while_running() {
    let trial = Trial::new();
    let mut h = window(trial.ready());
    click(&mut h, "Start");
    trial.fake.0.borrow_mut().status = Some(question());
    h.run();
    click(&mut h, "Keep");
    h.get_by_label_contains("Scanning");
    h.get_by_label_contains("3 / 7");
    for name in [
        "Preset",
        "Profile",
        "Colour max",
        PBR,
        "Make mipmaps",
        "Rebuild all",
        "Encoding quality",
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

fn question() -> Status {
    Status::Ask {
        text: "Keep the mipmaps too?".into(),
        answers: vec!["Keep".into(), "Remove".into(), "Cancel".into()],
    }
}

#[test]
fn a_question_is_shown_and_answered() {
    let trial = Trial::new();
    let mut h = window(trial.ready());
    click(&mut h, "Start");
    for (i, expected) in [1, 0, 2, 2].into_iter().enumerate() {
        trial.fake.0.borrow_mut().status = Some(question());
        h.run();
        h.get_by_label("Keep the mipmaps too?");
        h.get_by_label("Cancel");
        match i {
            0 => click(&mut h, "Remove"),
            1 => {
                tab_to(&mut h, "Keep");
                press(&mut h, Key::Enter);
            }
            2 => press(&mut h, Key::Escape),
            _ => click(&mut h, "Close"),
        }
        assert_eq!(trial.fake.0.borrow().answers[i..], [expected]);
        assert!(h.query_by_label("Keep the mipmaps too?").is_none());
    }
    trial.fake.0.borrow_mut().status = Some(Status::Ask {
        text: "Write them now?".into(),
        answers: vec!["Write".into(), "Cancel".into()],
    });
    h.run();
    press(&mut h, Key::Escape);
    assert_eq!(trial.fake.0.borrow().answers, [1, 0, 2, 2, 1]);
}

#[test]
fn all_parts_are_shown() {
    let trial = Trial::new();
    let h = window(trial.app(Available::ALL));
    checked(&h, BAKE, true);
    checked(&h, "Fill colour behind transparency", true);
    checked(&h, "Compress uncompressed textures", false);
    let mut h = rules(trial.app(Available::ALL));
    for name in ["All types bake", "All types fill", "All types compression"] {
        h.get_by_label(name);
    }
    trial.fake.0.borrow_mut().status = Some(question());
    h.run();
    assert!(h.get_by_label("+ New rule").accesskit_node().is_disabled());
}

#[test]
fn closing_during_a_run_asks_and_waits() {
    for asking in [false, true] {
        let trial = Trial::new();
        let mut h = window(trial.ready());
        click(&mut h, "Start");
        trial.fake.0.borrow_mut().status = Some(if asking {
            question()
        } else {
            Status::Running {
                phase: "Writing textures".into(),
                done: 2,
                total: 8,
            }
        });
        h.run();
        assert!(!h.state_mut().close_requested());
        h.run();
        h.get_by_label("MippRs is still working. Stop after the textures in work?");
        answer(&mut h, "Go on", false);
        assert_eq!(trial.fake.0.borrow().cancelled, 0);
        assert!(trial.fake.0.borrow().answers.is_empty());
        if asking {
            h.get_by_label("Keep the mipmaps too?");
        }
        assert!(!h.state_mut().close_requested());
        h.run();
        answer(&mut h, "Stop and close", false);
        assert!(!h.state_mut().close_requested());
        h.run();
        assert!(h.query_by_label("Stop and close").is_none());
        h.get_by_label("Stopping after the textures in work");
        if asking {
            assert_eq!(trial.fake.0.borrow().answers, [2]);
        } else {
            assert_eq!(trial.fake.0.borrow().cancelled, 1);
        }
        trial.fake.0.borrow_mut().status = Some(Status::Done("Cancelled.".into()));
        h.step();
        assert!(h.output().viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Close));
        assert!(h.state_mut().close_requested());
    }
}

#[test]
fn dropping_the_worker_releases_the_run_lock_before_returning() {
    use mipprs::run::{Host, Worker};

    let trial = Trial::new();
    let mut settings = trial.ready().config.settings;
    settings.advanced.threads = 1;
    fs::write(
        settings.instance.join("ModOrganizer.ini"),
        format!(
            "[General]\ngamePath={}\n",
            trial.dir.path().join("Game").display()
        ),
    )
    .unwrap();
    let mut worker = Worker::new(Host {
        data: trial.dir.path().into(),
        report: trial.dir.path().join("mippr-report.txt"),
        free_space: |_| Some(u64::MAX),
        processes: || vec!["pgpatcher.exe".into()],
    });
    worker.start(&settings).unwrap();
    loop {
        match worker.status() {
            Status::Running { phase, .. } if phase == "Waiting for PGPatcher to finish" => break,
            Status::Running { .. } => std::thread::yield_now(),
            status => panic!("{status:?}"),
        }
    }
    let lock = trial.dir.path().join("run.lock");
    assert!(fs::File::open(&lock).is_err());
    drop(worker);
    fs::File::open(lock).unwrap();
}

#[test]
fn open_report_opens_the_report() {
    let trial = Trial::new();
    let mut h = window(trial.ready());
    assert!(h.query_by_label("Open report").is_none());
    click(&mut h, "mippr.toml");
    click(&mut h, "Start");
    assert!(h.query_by_label("Open report").is_none());
    let text = "412 textures changed, 3.1 GB. 7 need a look, see mippr-report.txt. Enable MippRs_Output in Mod Organizer and put it last.";
    trial.fake.0.borrow_mut().status = Some(Status::Done(text.into()));
    h.run();
    assert!(h.get_by_label(text).rect().right() <= 760.);
    fs::write(&trial.path, "# outside edit").unwrap();
    click(&mut h, "Open report");
    assert_eq!(
        trial.fake.0.borrow().opened,
        ["mippr.toml", "mippr-report.txt"]
    );
    assert_eq!(fs::read_to_string(&trial.path).unwrap(), "# outside edit");
}

fn answer(h: &mut Window, button: &str, closes: bool) {
    h.get_by_label(button).click();
    // The command is only in the frame that handles the click.
    h.step();
    let commands = &h.output().viewport_output[&egui::ViewportId::ROOT].commands;
    assert_eq!(
        commands.contains(&egui::ViewportCommand::Close),
        closes,
        "{button}"
    );
    h.run();
}

#[test]
fn an_outside_edit_is_asked_about() {
    for action in ["Start", "mippr.toml", "Close"] {
        for load in [true, false] {
            let trial = Trial::new();
            let mut app = trial.ready();
            app.save();
            let mut h = window(app);
            let outside = format!(
                "[mods]\ninstance = '{}'\nprofile = 'Outside'\noutput = 'Output'",
                h.state().config.settings.instance.display()
            );
            fs::write(&trial.path, &outside).unwrap();
            if action == "Close" {
                assert!(!h.state_mut().close_requested());
                h.run();
            } else {
                click(&mut h, action);
            }
            h.get_by_label("mippr.toml was changed outside the app.");
            assert!(trial.fake.0.borrow().started.is_empty());
            assert!(trial.fake.0.borrow().opened.is_empty());
            assert_eq!(
                Config::load(&trial.path).unwrap().settings.profile,
                "Outside"
            );
            answer(
                &mut h,
                if load {
                    "Load the file"
                } else {
                    "Keep what the window shows"
                },
                action == "Close",
            );
            let expected = if load { "Outside" } else { "Default" };
            assert_eq!(h.state().config.settings.profile, expected);
            assert_eq!(
                Config::load(&trial.path).unwrap().settings.profile,
                expected
            );
            let calls = trial.fake.0.borrow();
            assert_eq!(calls.started.len(), usize::from(action == "Start" && !load));
            assert_eq!(calls.opened.len(), usize::from(action == "mippr.toml"));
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
    click(&mut h, PBR);
    h.get_by_label_contains("Could not read or write mippr.toml.");
    assert!(trial.fake.0.borrow().started.is_empty());
    assert!(!h.state_mut().close_requested());
    h.run();
    answer(&mut h, "Go back", false);
    assert!(h.query_by_label("Close without saving").is_none());
    assert!(!h.state_mut().close_requested());
    h.run();
    answer(&mut h, "Close without saving", true);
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
fn keyboard_starts_at_the_first_option_when_the_value_is_missing() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.config.settings.profile.clear();
    app.config
        .settings
        .sizes
        .get_mut(&Type::Colour)
        .unwrap()
        .max = Max::Side(16384);
    let mut h = window(app);
    tab_to(&mut h, "Profile");
    press(&mut h, Key::Space);
    assert!(h.get_by_label("Profile: Default").is_focused());
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Enter);
    value(&h, "Profile", "Profile: Other");
    tab_to(&mut h, "Colour max");
    press(&mut h, Key::Enter);
    assert!(h.get_by_label("No limit").is_focused());
    press(&mut h, Key::Space);
    value(&h, "Colour max", "No limit");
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
    h.set_size(egui::vec2(760., 652.)).run();
    assert!(h.get_by_label("Feature 2 min").rect().bottom() + 21. <= 652.);
    assert!(h.get_by_label(READY).rect().bottom() <= 652.);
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
    check_names(&h);
}

fn check_names(h: &Window) {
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
    assert_eq!(
        h.get_by_label("Vanilla").rect().height(),
        h.get_by_label("Colour").rect().height()
    );
    for (heading, field) in [("Max", "max"), ("Min", "min")] {
        let x = h.get_by_label(heading).rect().left();
        for ty in Type::ALL {
            let cell = h.get_by_label(&format!("{} {field}", ty.label())).rect();
            assert!(cell.height() >= 24., "{ty:?} {field}: {cell:?}");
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
fn empty_mo2_paths_use_the_defaults() {
    let trial = Trial::new();
    let root = trial.instance();
    fs::write(
        root.join("ModOrganizer.ini"),
        "[Settings]\nbase_directory=  \nprofiles_directory=\nmod_directory=   ",
    )
    .unwrap();
    assert_eq!(mods::profiles(&root).unwrap(), ["Default", "Other"]);
    assert_eq!(
        mods::default_output(&root).unwrap(),
        root.join("mods/MippRs_Output")
    );
}

#[test]
fn relative_instance_uses_the_base_directory_once() {
    let trial = Trial::new();
    let root = trial.instance();
    let relative = root.strip_prefix(std::env::current_dir().unwrap()).unwrap();
    fs::write(
        &trial.path,
        format!("[mods]\ninstance = '{}'", relative.display()),
    )
    .unwrap();
    for prefix in ["%BASE_DIR%/", ""] {
        fs::write(
            root.join("ModOrganizer.ini"),
            format!(
                "[Settings]\nprofiles_directory={prefix}profiles\nmod_directory={prefix}My mods"
            ),
        )
        .unwrap();
        let app = trial.app(ALL);
        assert_eq!(app.profiles, ["Default", "Other"]);
        assert_eq!(
            mods::default_output(&app.config.settings.instance).unwrap(),
            relative.join("My mods/MippRs_Output")
        );
    }
}

#[test]
fn readable_profiles_stay_available_when_another_is_locked() {
    use std::os::windows::fs::OpenOptionsExt;
    let trial = Trial::new();
    let root = trial.instance();
    let _locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("profiles/Other/modlist.txt"))
        .unwrap();
    assert_eq!(mods::profiles(&root).unwrap(), ["Default"]);
    fs::remove_file(root.join("profiles/Default/modlist.txt")).unwrap();
    assert!(mods::profiles(&root)
        .unwrap_err()
        .contains("Could not read the profiles"));
}

#[test]
fn profiles_come_from_the_instance() {
    let trial = Trial::new();
    let root = trial.instance();
    fs::write(
        root.join("ModOrganizer.ini"),
        "\u{feff}[Settings]\nbase_directory=Data\nprofiles_directory=%BASE_DIR%/My profiles",
    )
    .unwrap();
    let dir = root.join("Data/My profiles");
    for name in ["Zulu", "alpha", "Empty", "Folder"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    for name in ["Zulu", "alpha"] {
        fs::write(dir.join(name).join("modlist.txt"), "").unwrap();
    }
    fs::create_dir(dir.join("Folder/modlist.txt")).unwrap();
    fs::write(dir.join("File"), "").unwrap();
    assert_eq!(mods::profiles(&root).unwrap(), ["alpha", "Zulu"]);
}

#[test]
fn default_output_is_in_the_mods_folder() {
    let trial = Trial::new();
    let root = trial.instance();
    assert_eq!(
        mods::default_output(&root).unwrap(),
        root.join("mods/MippRs_Output")
    );
    fs::write(
        root.join("ModOrganizer.ini"),
        "[Settings]\nbase_directory=Data\nmod_directory=My mods",
    )
    .unwrap();
    assert_eq!(
        mods::default_output(&root).unwrap(),
        root.join("Data/My mods/MippRs_Output")
    );
}

#[test]
fn choosing_an_instance_uses_its_profile_and_keeps_a_chosen_output() {
    let trial = Trial::new();
    let root = trial.instance();
    let mut app = trial.app(ALL);
    app.choose_instance(root.clone());
    assert_eq!(app.profiles, ["Default", "Other"]);
    assert_eq!(app.config.settings.profile, "Other");
    assert_eq!(app.config.settings.output, root.join("mods/MippRs_Output"));
    let chosen = root.join("My output");
    app.config.settings.output = chosen.clone();
    fs::remove_file(root.join("profiles/Other/modlist.txt")).unwrap();
    app.choose_instance(root);
    assert_eq!(app.profiles, ["Default"]);
    assert!(app.config.settings.profile.is_empty());
    assert_eq!(app.config.settings.output, chosen);
}

#[test]
fn a_lost_instance_or_profile_is_said() {
    let trial = Trial::new();
    let mut app = trial.ready();
    let root = app.config.settings.instance.clone();
    app.config.settings.profile = "Other".into();
    app.save();
    fs::remove_file(root.join("profiles/Other/modlist.txt")).unwrap();
    let mut h = trial.screen(false);
    let missing = "This profile was not found.";
    h.get_by_label(missing);
    click(&mut h, PBR);
    h.get_by_label(missing);
    assert_eq!(
        h.get_by_label("Profile").value().as_deref(),
        Some("Profile: Other")
    );
    click(&mut h, "Profile");
    click(&mut h, "Profile: Default");
    h.get_by_label(READY);
    let list = root.join("profiles/Default/modlist.txt");
    fs::remove_file(&list).unwrap();
    click(&mut h, "Start");
    h.get_by_label(missing);
    fs::write(list, "").unwrap();
    fs::remove_file(root.join("ModOrganizer.ini")).unwrap();
    click(&mut h, "Start");
    let gone = "This Mod Organizer folder was not found.";
    h.get_by_label(gone);
    assert!(trial.fake.0.borrow().started.is_empty());
    let mut h = trial.screen(false);
    h.get_by_label(gone);
    assert_eq!(
        h.get_by_label("Mod Organizer folder").value().as_deref(),
        root.to_str()
    );
    assert_eq!(
        h.get_by_label("Profile").value().as_deref(),
        Some("Profile: Other")
    );
    trial.instance();
    click(&mut h, "Start");
    assert_eq!(trial.fake.0.borrow().started.len(), 1);
}

#[test]
fn an_unreadable_instance_is_not_missing() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.save();
    let ini = app.config.settings.instance.join("ModOrganizer.ini");
    fs::remove_file(&ini).unwrap();
    fs::create_dir(ini).unwrap();
    let mut h = trial.screen(false);
    h.get_by_label_contains("Could not read ModOrganizer.ini");
    click(&mut h, "Start");
    h.get_by_label_contains("Could not read ModOrganizer.ini");
    assert!(trial.fake.0.borrow().started.is_empty());
}

#[test]
fn inside_mo2_only_the_message_is_shown() {
    let trial = Trial::new();
    for original in [None, Some("# untouched\r\n[mods]\r\nprofile = 'Other'")] {
        if let Some(text) = original {
            fs::write(&trial.path, text).unwrap();
        }
        let mut h = trial.screen(true);
        h.get_by_label("Please start MippRs on its own, not from inside Mod Organizer 2.");
        assert!(h.query_by_label("Preset").is_none());
        assert!(h.query_by_role(Role::Button).is_none());
        assert!(h.state_mut().close_requested());
        if let Some(text) = original {
            assert_eq!(fs::read(&trial.path).unwrap(), text.as_bytes());
        } else {
            assert!(!trial.path.try_exists().unwrap());
        }
    }
}

#[test]
fn only_a_ready_screen_can_save() {
    let trial = Trial::new();
    fs::create_dir(&trial.path).unwrap();
    assert!(matches!(trial.screen(true).state(), Screen::InsideMo2));
    let mut h = trial.screen(false);
    assert!(matches!(h.state(), Screen::Broken { .. }));
    assert!(h.state_mut().close_requested());
    fs::remove_dir(&trial.path).unwrap();
    click(&mut h, "Try again");
    assert!(matches!(h.state(), Screen::Ready(_)));
    assert!(h.state_mut().close_requested());
    assert!(fs::read_to_string(&trial.path)
        .unwrap()
        .starts_with("# MippRs settings."));
}

#[test]
fn a_broken_config_offers_try_again_and_is_kept() {
    let trial = Trial::new();
    let broken = "# keep me\n[mods]\nprofile = 42";
    fs::write(&trial.path, broken).unwrap();
    let mut h = trial.screen(false);
    for _ in 0..2 {
        h.get_by_label_contains("Line 3 in mippr.toml");
        assert!(h.query_by_label("Preset").is_none());
        click(&mut h, "Try again");
        assert!(h.state_mut().close_requested());
        assert_eq!(fs::read_to_string(&trial.path).unwrap(), broken);
    }
    fs::write(&trial.path, "[mods]\nprofile = 'Corrected'").unwrap();
    click(&mut h, "Try again");
    let Screen::Ready(app) = h.state() else {
        panic!("did not reload")
    };
    assert_eq!(app.config.settings.profile, "Corrected");
}

fn rules(app: App) -> Window {
    builder()
        .with_size([1040., 820.])
        .build_ui_state(|ui, app| app.rules_ui(ui), app)
}

fn edit(h: &mut Window, name: &str, text: &str) {
    click(h, name);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.run();
    if text.is_empty() {
        press(h, Key::Backspace);
    } else {
        h.get_by_label(name).type_text(text);
        h.run();
    }
}

fn choose(h: &mut Window, name: &str, option: &str) {
    click(h, name);
    h.get_by_role(Role::ListBox).get_by_label(option).click();
    h.run();
}

#[test]
fn all_textures_stays_last_and_switches_work_by_mouse_and_keyboard() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    h.get_by_role_and_label(Role::Button, "All textures")
        .click();
    h.run();
    assert!(h.query_by_label("Match by").is_none());
    for name in ["Move up", "Move down", "Remove rule"] {
        assert!(h.get_by_label(name).accesskit_node().is_disabled());
    }
    edit(&mut h, "Display name", "Everywhere");
    edit(&mut h, "Note", "For all paths");
    for name in [
        "All types resize",
        "All types mips",
        "All types compression",
        "All types optimise",
    ] {
        value(&h, name, "Default");
        tab_to(&mut h, name);
        press(&mut h, Key::Enter);
        press(&mut h, Key::ArrowDown);
        press(&mut h, Key::Enter);
        value(&h, name, "On");
        choose(&mut h, name, "Off");
        value(&h, name, "Off");
    }
    choose(&mut h, "All types resize", "On");
    click(&mut h, "Skin");
    assert!(h.get_by_label("Remove rule").rect().bottom() <= 820.);
    let alpha = |h: &Window, name| text_in(h, h.get_by_label(name).rect()).fallback_color.a();
    assert_eq!(alpha(&h, "Colour max"), 255);
    assert_eq!(alpha(&h, "Colour build"), 115);
    for name in ["Colour resize", "Colour mips", "Colour compression"] {
        assert_eq!(alpha(&h, name), 255);
    }
    choose(&mut h, "Colour resize", "Off");
    choose(&mut h, "Colour mips", "On");
    assert_eq!(alpha(&h, "Colour max"), 115);
    assert_eq!(alpha(&h, "Colour build"), 255);
    choose(&mut h, "Colour fill", "Off");
    assert_eq!(alpha(&h, "Colour fill"), 115);
    choose(&mut h, "Colour fill", "Default");
    assert_eq!(alpha(&h, "Colour fill"), 255);
    click(&mut h, "Everywhere");
    assert_eq!(
        h.state().config.settings.rules.last().unwrap().note,
        "For all paths"
    );
    click(&mut h, "Restore built-in rules");
    assert_eq!(h.state().config.settings.rules, built_in_rules());
}

#[test]
fn rule_count_ignores_an_all_textures_line_with_only_defaults() {
    let trial = Trial::new();
    let mut h = trial.window();
    let all = h.state_mut().config.settings.rules.last_mut().unwrap();
    all.name = "Everywhere".into();
    all.lines.push(Line {
        ty: Some(Type::Colour),
        ..Line::default()
    });
    h.run();
    h.get_by_label("Edit rules (5)");
    h.state_mut()
        .config
        .settings
        .rules
        .last_mut()
        .unwrap()
        .lines[1]
        .compress = Some(false);
    h.run();
    h.get_by_label("Edit rules (6)");
}

#[test]
fn groups_show_only_when_used() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    let groups = |h: &Window, singles| {
        assert_eq!(h.query_by_label("Single textures").is_some(), singles);
        h.get_by_label("Mesh and texture paths");
        h.get_by_label("Kinds of things");
    };
    groups(&h, false);
    click(&mut h, "+ New rule");
    choose(&mut h, "Match by", "Single texture");
    groups(&h, true);
    click(&mut h, "Remove rule");
    groups(&h, false);
    click(&mut h, "Remove rule");
    assert!(h.query_by_label("Mesh and texture paths").is_none());
    for _ in 0..4 {
        click(&mut h, "Remove rule");
    }
    assert!(h.query_by_label("Kinds of things").is_none());
    click(&mut h, "Restore built-in rules");
    groups(&h, false);
}

#[test]
fn a_new_rule_tops_its_group_and_is_selected() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    click(&mut h, "+ New rule");
    choose(&mut h, "Match by", "Single texture");
    click(&mut h, "Dragons");
    click(&mut h, "+ New rule");
    let s = &h.state().config.settings;
    assert_eq!(h.state().selected, 1);
    assert_eq!(s.rules.len(), 8);
    assert_eq!(s.rules[1].matches, Match::TexturePath(String::new()));
    assert_eq!(s.rules[1].lines, [Line::default()]);
    assert_eq!(s.rules[2].shown(), "Face tints");
    value(&h, "Match by", "Texture path");
    value(&h, "All types max", "Default");
}

#[test]
fn changing_the_match_moves_the_rule() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    click(&mut h, "Dragons");
    for (option, expected) in [
        ("Mesh path", Match::MeshPath(String::new())),
        ("Single texture", Match::Texture(String::new())),
        ("Kind of thing", Match::Kind(Kind::Mountains)),
    ] {
        choose(&mut h, "Match by", option);
        let rules = &h.state().config.settings.rules;
        let current = &rules[h.state().selected];
        assert_eq!(current.built_in.as_deref(), Some("dragons"));
        assert_eq!(current.matches, expected);
        assert!(rules.iter().map(|r| r.matches.group()).is_sorted());
    }
    choose(&mut h, "Kind", "Hair");
    assert_eq!(
        h.state().config.settings.rules[h.state().selected].matches,
        Match::Kind(Kind::Hair)
    );
}

#[test]
fn moving_stops_at_the_group_edge() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    click(&mut h, "+ New rule");
    choose(&mut h, "Match by", "Mesh path");
    click(&mut h, "Move down");
    click(&mut h, "Move down");
    assert_eq!(h.state().selected, 1);
    assert_eq!(h.state().config.settings.rules[0].shown(), "Face tints");
    click(&mut h, "Mountains");
    click(&mut h, "Move up");
    assert_eq!(h.state().selected, 2);
    assert_eq!(h.state().config.settings.rules[2].shown(), "Mountains");
}

#[test]
fn name_and_note_are_shown() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    edit(&mut h, "Display name", "Faces");
    edit(&mut h, "Note", "For portraits.");
    h.get_by_role_and_label(Role::Button, "Faces").hover();
    h.run_steps(6);
    h.get_by_label("For portraits.");
    edit(&mut h, "Display name", "");
    h.get_by_role_and_label(Role::Button, "textures/actors/character/facegendata/**");
    assert!(h.query_by_label("Faces").is_none());
}

#[test]
fn default_and_off_only() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    for name in ["All types fill", "All types bake"] {
        value(&h, name, "Default");
        click(&mut h, name);
        let list = h.get_by_role(Role::ListBox);
        assert_eq!(list.get_all_by_role(Role::Button).count(), 2);
        list.get_by_label("Default");
        list.get_by_label("Off").click();
        h.run();
        value(&h, name, "Off");
    }
    choose(&mut h, "All types build", "Rebuild");
    let line = &h.state().config.settings.rules[0].lines[0];
    assert!(line.fill_off && line.bake_off);
    assert_eq!(line.build, Some(MipMode::Rebuild));
}

#[test]
fn off_parts_are_marked_and_editable() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.config.settings.fill = false;
    app.config.settings.bake = false;
    let mut h = rules(app);
    for heading in [
        "Resize (off)",
        "Compression (off)",
        "Mips",
        "Fill (off)",
        "Bake (off)",
    ] {
        let t = text_in(&h, h.get_by_label(heading).rect());
        assert_eq!(
            t.fallback_color.a(),
            if heading == "Mips" { 255 } else { 115 },
            "{heading}"
        );
    }
    choose(&mut h, "All types max", "512");
    choose(&mut h, "All types min", "Default");
    choose(&mut h, "All types bake", "Off");
    let s = &h.state().config.settings;
    let line = &s.rules[0].lines[0];
    assert!(!s.resize && !s.bake);
    assert_eq!(line.max, Some(Max::Side(512)));
    assert_eq!(line.min, None);
    assert!(line.bake_off);
    h.state_mut().config.settings.apply(Preset::Balanced);
    h.run();
    h.get_by_label("Mips (off)");
    h.get_by_label("Resize");
    choose(&mut h, "All types mips", "Off");
    assert_eq!(
        h.state().config.settings.rules[0].lines[0].mips,
        Some(false)
    );
}

#[test]
fn all_types_uses_the_defaults_of_only_the_types_it_covers() {
    let trial = Trial::new();
    let mut app = trial.ready();
    let s = &mut app.config.settings;
    s.mips = false;
    let all = s.rules.last_mut().unwrap();
    all.lines.push(Line {
        ty: Some(Type::Normal),
        resize: Some(true),
        mips: Some(true),
        ..Line::default()
    });
    let mut h = rules(app);
    let check = |h: &Window, field: &str, alpha| {
        let name = format!("All types {field}");
        let text = text_in(h, h.get_by_label(&name).rect());
        assert_eq!(text.fallback_color.a(), alpha, "{name}");
    };
    for field in ["max", "min", "build"] {
        check(&h, field, 255);
    }
    check(&h, "bake", 115);
    check(&h, "fill", 115);

    let rules = &mut h.state_mut().config.settings.rules;
    rules[0].lines.push(Line {
        ty: Some(Type::Normal),
        ..Line::default()
    });
    h.run();
    for field in ["max", "min", "build"] {
        check(&h, field, 115);
    }

    let all = h.state_mut().config.settings.rules.last_mut().unwrap();
    all.lines[0].bake_off = true;
    all.lines[0].fill_off = true;
    for ty in [Type::Complex, Type::PbrColour] {
        all.lines.push(Line {
            ty: Some(ty),
            mips: Some(true),
            ..Line::default()
        });
    }
    h.run();
    check(&h, "bake", 255);
    check(&h, "fill", 255);
}

#[test]
fn rule_columns_line_up_with_long_values() {
    let trial = Trial::new();
    let mut app = trial.ready();
    app.config.settings.rules[0].lines.push(Line {
        ty: Some(Type::Complex),
        max: Some(Max::QuarterOwn),
        build: Some(MipMode::Add),
        ..Line::default()
    });
    let mut h = rules(app);
    let uses = h
        .get_all_by_label("Use")
        .map(|n| n.rect().left())
        .collect::<Vec<_>>();
    let left_of = |label| h.get_by_label(label).rect().left();
    for (field, left) in [
        ("type", left_of("Type")),
        ("resize", uses[0]),
        ("max", left_of("Max")),
        ("min", left_of("Min")),
        ("mips", uses[1]),
        ("build", left_of("Build")),
        ("bake", left_of("Bake")),
        ("fill", left_of("Fill")),
        ("compression", uses[2]),
        ("optimise", left_of("Optimise")),
    ] {
        for ty in ["All types", "Complex material"] {
            let name = format!("{ty} {field}");
            let rect = h.get_by_label(&name).rect();
            assert!(
                (rect.left() - left).abs() < 1.,
                "{name}: {rect:?} vs {left}"
            );
            assert!(!text_in(&h, rect).galley.elided, "{name}");
        }
    }
    let right = h.get_by_label("Note").rect().right();
    assert!((left_of("Compression (off)") - uses[2]).abs() < 1.);
    for name in ["Remove All types", "Remove Complex material"] {
        let x = h.get_by_label(name).rect().right();
        assert!((x - right).abs() <= 1., "{name}: {x} vs {right}");
    }
    click(&mut h, "Skin");
    for (name, alpha) in [
        ("Colour bake", 115),
        ("RMAOS bake", 255),
        ("Colour fill", 255),
        ("PBR colour fill", 255),
        ("Normal maps fill", 115),
        ("RMAOS fill", 115),
        ("Colour optimise", 115),
        ("Shine and glow optimise", 255),
    ] {
        assert_eq!(
            text_in(&h, h.get_by_label(name).rect()).fallback_color.a(),
            alpha,
            "{name}"
        );
    }
}

#[test]
fn bake_disappears_with_both_switches_off() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    h.state_mut().config.settings.pbr = false;
    h.run();
    h.get_by_label("All types bake");
    h.state_mut().config.settings.complex = false;
    h.run();
    assert!(h.query_by_label_contains("Bake").is_none());
    assert!(h.query_by_label("All types bake").is_none());
    h.get_by_label("All types fill");
}

#[test]
fn rule_families_keep_file_order_and_keyboard_focus() {
    let trial = Trial::new();
    let mut app = trial.ready();
    let lines = &mut app.config.settings.rules[0].lines;
    *lines = [
        Some(Type::Rmaos),
        Some(Type::Cubemap),
        None,
        Some(Type::Colour),
    ]
    .map(|ty| Line {
        ty,
        ..Line::default()
    })
    .to_vec();
    let mut h = rules(app);
    let positions = [
        "All types type",
        "Vanilla",
        "Colour type",
        "Cubemaps type",
        "Community Shaders",
        "RMAOS type",
    ]
    .map(|label| h.get_by_label(label).rect().top());
    assert!(positions.is_sorted());
    assert!(h.query_by_label("Complex").is_none());
    tab_to(&mut h, "Cubemaps type");
    press(&mut h, Key::Enter);
    let list = h.get_by_role(Role::ListBox);
    for label in ["Vanilla", "Complex", "Community Shaders"] {
        list.get_by_label(label);
    }
    press(&mut h, Key::ArrowDown);
    assert!(h.get_by_label("Complex material").is_focused());
    press(&mut h, Key::ArrowDown);
    assert!(h.get_by_label("PBR colour").is_focused());
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::ArrowDown);
    press(&mut h, Key::Enter);
    assert!(h.get_by_label("Feature 1 type").is_focused());
    assert!(
        h.get_by_label("Feature 1 type").rect().top() > h.get_by_label("RMAOS type").rect().top()
    );
    assert_eq!(
        h.state().config.settings.rules[0]
            .lines
            .iter()
            .map(|l| l.ty)
            .collect::<Vec<_>>(),
        [
            Some(Type::Rmaos),
            Some(Type::Feature1),
            None,
            Some(Type::Colour)
        ]
    );
}

#[test]
fn types_are_offered_once_and_one_line_stays() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    click(&mut h, "+ Add type");
    click(&mut h, "Colour type");
    let list = h.get_by_role(Role::ListBox);
    assert!(list.query_by_label("All types").is_none());
    list.get_by_label("Normal maps").click();
    h.run();
    click(&mut h, "All types type");
    let list = h.get_by_role(Role::ListBox);
    assert!(list.query_by_label("Normal maps").is_none());
    list.get_by_label("Colour").click();
    h.run();
    click(&mut h, "Remove Colour");
    click(&mut h, "Remove Normal maps");
    let lines = &h.state().config.settings.rules[0].lines;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].ty, Some(Type::Normal));
}

#[test]
fn a_line_turned_into_colour_drops_only_a_size_relative_to_colour() {
    for (max, kept) in [
        (Max::HalfOfColour, None),
        (Max::QuarterOfColour, None),
        (Max::Side(128), Some(Max::Side(128))),
    ] {
        let trial = Trial::new();
        let mut app = trial.ready();
        app.config.settings.rules[0].lines[0].max = Some(max);
        let mut h = rules(app);
        click(&mut h, "All types type");
        let list = h.get_by_role(Role::ListBox);
        list.get_by_label("Colour").click();
        h.run();
        let line = &h.state().config.settings.rules[0].lines[0];
        assert_eq!((line.ty, line.max), (Some(Type::Colour), kept));
    }
}

#[test]
fn a_broken_path_is_marked() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    for (path, reason) in [
        ("", "Enter a path.".to_owned()),
        ("[", mipprs::rules::check_path("[", "textures").unwrap_err()),
        ("**", "Soft colour only, 1024 is plenty.".to_owned()),
    ] {
        edit(&mut h, "Applies to", path);
        let button = h.get_by_role_and_label(Role::Button, "Face tints");
        let rect = button.rect();
        button.hover();
        h.run_steps(6);
        h.get_by_label(&reason);
        let color = text_in(&h, rect).galley.job.sections[0].format.color;
        let amber = color == egui::Color32::from_rgb(230, 160, 30);
        assert_eq!(amber, path != "**", "{path}");
    }
}

#[test]
fn restore_built_in_keeps_own_rules() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    click(&mut h, "Remove rule");
    click(&mut h, "+ New rule");
    edit(&mut h, "Applies to", "landscape/**");
    let own = h.state().config.settings.rules[0].clone();
    assert_eq!(own.matches, Match::TexturePath("landscape/**".into()));
    click(&mut h, "Restore built-in rules");
    let rules = &h.state().config.settings.rules;
    assert_eq!(rules[0], own);
    assert_eq!(rules[1..], built_in_rules());
}

#[test]
fn missing_parts_have_no_columns() {
    let trial = Trial::new();
    let h = rules(trial.app(Available {
        compress: false,
        bake: false,
        fill: false,
    }));
    h.get_by_label_contains("Exceptions for sizes and mips.");
    for word in [
        "compression",
        "Compression",
        "Bake",
        "Fill",
        "All types bake",
        "All types fill",
        "All types compression",
        "All types optimise",
    ] {
        assert!(h.query_by_label_contains(word).is_none(), "{word}");
    }
    h.get_by_label("All types build");
}

#[test]
fn rules_work_from_the_keyboard() {
    let trial = Trial::new();
    let mut h = rules(trial.ready());
    check_names(&h);
    tab_to(&mut h, "+ New rule");
    press(&mut h, Key::Space);
    tab_to(&mut h, "Display name");
    h.get_by_label("Display name").type_text("My rule");
    h.run();
    tab_to(&mut h, "Move down");
    press(&mut h, Key::Enter);
    assert_eq!(h.state().selected, 1);
    assert_eq!(h.state().config.settings.rules[1].name, "My rule");
    tab_to(&mut h, "Remove rule");
    press(&mut h, Key::Space);
    assert_eq!(h.state().config.settings.rules, built_in_rules());
}

#[test]
#[ignore = "Set MIPPRS_PICTURES to the folder for the window pictures"]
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
    let mut h = builder().with_size([1040., 820.]).wgpu().build_ui_state(
        |ui, app| {
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0., ui.visuals().panel_fill);
            app.rules_ui(ui);
        },
        trial.ready(),
    );
    h.run();
    h.render()
        .unwrap()
        .save(dir.join("rules-face.png"))
        .unwrap();
    h.state_mut().config.settings.apply(Preset::Balanced);
    click(&mut h, "+ New rule");
    choose(&mut h, "Match by", "Single texture");
    edit(&mut h, "Applies to", "textures/landscape/rock.dds");
    click(&mut h, "+ New rule");
    edit(&mut h, "Applies to", "[");
    click(&mut h, "Skin");
    h.remove_cursor();
    h.run();
    h.render()
        .unwrap()
        .save(dir.join("rules-skin.png"))
        .unwrap();
}

#[test]
fn a_restored_profile_keeps_the_finished_run_and_report() {
    let h = finish_after_restoring_profile(Status::Done("Three textures changed.".into()));
    h.get_by_label("Three textures changed.");
    h.get_by_label("Open report");
}

#[test]
fn a_restored_profile_keeps_the_run_error() {
    let h = finish_after_restoring_profile(Status::Failed("The disk is full.".into()));
    h.get_by_label("The disk is full.");
}

fn finish_after_restoring_profile(status: Status) -> Window {
    let t = Trial::new();
    let mut app = t.ready();
    app.save();
    let list = app
        .config
        .settings
        .instance
        .join("profiles/Default/modlist.txt");
    fs::remove_file(&list).unwrap();
    let mut h = t.window();
    h.get_by_label("This profile was not found.");
    fs::write(list, "").unwrap();
    click(&mut h, "Start");
    h.get_by_label("Cancel");
    t.fake.0.borrow_mut().status = Some(status);
    h.run();
    h.step();
    assert!(t.fake.0.borrow().prepared.is_empty());
    h
}

#[test]
fn prepares_only_complete_lists_on_open_and_when_the_list_changes() {
    let t = Trial::new();
    let mut app = t.ready();
    assert!(t.fake.0.borrow().prepared.is_empty());
    app.save();
    let app = t.app(ALL);
    assert_eq!(
        t.fake.0.borrow().prepared,
        std::slice::from_ref(&app.config.settings)
    );
    let mut h = window(app);
    click(&mut h, PBR);
    assert_eq!(t.fake.0.borrow().prepared.len(), 1);
    click(&mut h, "Profile");
    click(&mut h, "Profile: Other");
    assert_eq!(t.fake.0.borrow().prepared[1].profile, "Other");
    h.state_mut().config.settings.output.clear();
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 2);
    h.state_mut().config.settings.output = t.dir.path().join("Result");
    h.run();
    h.state_mut().config.settings.advanced.include_bsa = false;
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 4);
    assert!(!t.fake.0.borrow().prepared[3].advanced.include_bsa);
    h.state_mut().config.settings.profile = "Lost".into();
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 4);
    h.state_mut().choose_instance(t.dir.path().join("missing"));
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 4);
    h.state_mut().choose_instance(t.instance());
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 5);
    click(&mut h, "Start");
    h.state_mut().config.settings.advanced.include_bsa = true;
    h.run();
    assert_eq!(t.fake.0.borrow().prepared.len(), 5);
}

#[test]
fn preparing_leaves_controls_and_close_available() {
    for close in [false, true] {
        let t = Trial::new();
        let app = t.ready();
        t.fake.0.borrow_mut().status = Some(Status::Preparing {
            phase: "Reading texture headers".into(),
            done: 2,
            total: 3,
        });
        let mut h = window(app);
        h.get_by_label("Reading your mods in the background");
        click(&mut h, "Resize textures");
        assert!(h.state().config.settings.resize);
        if close {
            assert!(h.state_mut().close_requested());
            assert_eq!(t.fake.0.borrow().cancelled, 1);
        } else {
            click(&mut h, "Start");
            assert!(t.fake.0.borrow().started[0].resize);
        }
    }
}
