pub mod look;
mod main_ui;
mod rules_ui;

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::config::{Config, ConfigError};
use crate::mods;
use crate::rules::Matcher;
use crate::settings::Settings;

#[derive(Clone, Debug)]
pub enum Status {
    Idle,
    Preparing {
        phase: String,
        done: usize,
        total: usize,
    },
    Running {
        phase: String,
        done: usize,
        total: usize,
    },
    Ask {
        text: String,
        answers: Vec<String>,
    },
    Done(String),
    Failed(String),
}

impl Status {
    fn running(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Ask { .. })
    }
}

pub trait Runner {
    fn prepare(&mut self, _s: &Settings) {}
    fn start(&mut self, s: &Settings) -> Result<(), String>;
    fn cancel(&mut self);
    fn answer(&mut self, index: usize);
    fn status(&self) -> Status;
}

#[derive(Clone, Copy)]
pub struct Available {
    pub compress: bool,
    pub fill: bool,
    pub bake: bool,
}

impl Available {
    pub const ALL: Self = Self {
        compress: true,
        fill: true,
        bake: true,
    };
}

type Opener = dyn FnMut(&str) -> Result<(), String>;

pub(crate) struct List {
    instance: PathBuf,
    profile: String,
    output: PathBuf,
    include_bsa: bool,
}

impl List {
    pub(crate) fn new(s: &Settings) -> Self {
        Self {
            instance: s.instance.clone(),
            profile: s.profile.clone(),
            output: s.output.clone(),
            include_bsa: s.advanced.include_bsa,
        }
    }

    pub(crate) fn matches(&self, s: &Settings) -> bool {
        self.instance == s.instance
            && self.profile == s.profile
            && self.output == s.output
            && self.include_bsa == s.advanced.include_bsa
    }
}

pub struct App {
    list: Option<List>,
    pub config: Config,
    pub profiles: Vec<String>,
    pub message: Option<String>,
    pub rules_open: bool,
    pub focus_rules: bool,
    pub selected: usize,
    instance_error: Option<String>,
    path_checks: egui::cache::FrameCache<Option<String>, rules_ui::PathCheck>,
    invalid_settings: Option<Box<Settings>>,
    available: Available,
    runner: Box<dyn Runner>,
    opener: Box<Opener>,
    question: Option<Question>,
    close_ready: bool,
}

#[derive(Clone, Copy)]
enum AfterSave {
    Nothing,
    Start,
    Open,
    Close,
}

#[derive(Clone, Copy)]
enum Question {
    Changed(AfterSave),
    CloseWithoutSaving,
    StopAndClose,
    Stopping,
}

impl App {
    pub fn new(config: Config, available: Available, runner: Box<dyn Runner>) -> App {
        let mut app = Self {
            list: None,
            config,
            profiles: Vec::new(),
            message: None,
            rules_open: false,
            focus_rules: false,
            selected: 0,
            instance_error: None,
            path_checks: Default::default(),
            invalid_settings: None,
            available,
            runner,
            opener: Box::new(|_| Ok(())),
            question: None,
            close_ready: false,
        };
        app.refresh_profiles();
        app.prepare();
        app
    }

    fn prepare(&mut self) {
        let s = &self.config.settings;
        if self.close_ready || self.list.as_ref().is_some_and(|list| list.matches(s)) {
            return;
        }
        if s.instance.as_os_str().is_empty()
            || s.profile.trim().is_empty()
            || s.output.as_os_str().to_string_lossy().trim().is_empty()
            || self.mods_error().is_some()
        {
            if self.list.take().is_some()
                && matches!(self.runner.status(), Status::Preparing { .. })
            {
                self.runner.cancel();
            }
            return;
        }
        if !self.runner.status().running() {
            self.runner.prepare(s);
            self.list = Some(List::new(s));
        }
    }

    pub fn choose_instance(&mut self, path: PathBuf) {
        self.message = None;
        self.invalid_settings = None;
        self.config.settings.instance = path;
        self.config.settings.profile.clear();
        if let Some(instance) = self.refresh_profiles() {
            let s = &mut self.config.settings;
            s.profile = instance
                .selected_profile()
                .filter(|name| self.profiles.contains(name))
                .unwrap_or_default();
            if s.output.as_os_str().is_empty() {
                s.output = instance.default_output();
            }
        }
    }

    fn refresh_profiles(&mut self) -> Option<mods::Instance> {
        let path = &self.config.settings.instance;
        self.instance_error = None;
        self.profiles.clear();
        if path.as_os_str().is_empty() {
            return None;
        }
        match mods::Instance::read(path).and_then(|instance| {
            self.profiles = instance.profiles()?;
            Ok(instance)
        }) {
            Ok(instance) => Some(instance),
            Err(error) => {
                self.instance_error = Some(error);
                None
            }
        }
    }

    fn mods_error(&self) -> Option<&str> {
        let s = &self.config.settings;
        if let Some(error) = &self.instance_error {
            return Some(error);
        }
        (!s.instance.as_os_str().is_empty()
            && !s.profile.is_empty()
            && !self.profiles.contains(&s.profile))
        .then_some("This profile was not found.")
    }

    pub fn set_opener(&mut self, opener: impl FnMut(&str) -> Result<(), String> + 'static) {
        self.opener = Box::new(opener);
    }

    fn start(&mut self) {
        self.refresh_profiles();
        if self.mods_error().is_some() {
            self.message = None;
            return;
        }
        let s = &self.config.settings;
        self.message = if s.instance.as_os_str().is_empty() {
            Some("Choose your Mod Organizer folder first.".into())
        } else if s.profile.trim().is_empty() {
            Some("Choose a profile first.".into())
        } else if s.output.as_os_str().is_empty() {
            Some("Choose an output folder first.".into())
        } else if let Err(bad) = Matcher::new(&s.rules) {
            Some(format!(
                "The rule “{}” has a path that cannot be read: {}",
                s.rules[bad.index].shown(),
                bad.message
            ))
        } else {
            return self.save_for(AfterSave::Start);
        };
        self.invalid_settings = Some(Box::new(s.clone()));
    }

    fn clear_stale_hint(&mut self) {
        if self
            .invalid_settings
            .as_deref()
            .is_some_and(|s| s != &self.config.settings)
        {
            self.invalid_settings = None;
            self.message = None;
        }
    }

    pub fn save(&mut self) {
        self.save_for(AfterSave::Nothing);
    }

    pub fn close_requested(&mut self) -> bool {
        if !self.close_ready && self.question.is_none() {
            if self.runner.status().running() {
                self.question = Some(Question::StopAndClose);
            } else {
                self.save_for(AfterSave::Close);
            }
        }
        if self.close_ready && matches!(self.runner.status(), Status::Preparing { .. }) {
            self.runner.cancel();
        }
        self.close_ready
    }

    fn save_for(&mut self, action: AfterSave) {
        let result = self.config.save();
        self.finish_save(action, result);
    }

    fn finish_save(&mut self, action: AfterSave, result: Result<(), ConfigError>) {
        self.question = None;
        self.invalid_settings = None;
        self.message = None;
        match result {
            Err(ConfigError::ChangedOutside) => self.question = Some(Question::Changed(action)),
            Err(err) => {
                self.message = Some(err.to_string());
                if matches!(action, AfterSave::Close) {
                    self.question = Some(Question::CloseWithoutSaving);
                }
            }
            Ok(()) => match action {
                AfterSave::Start => match self.runner.start(&self.config.settings) {
                    Ok(()) => self.list = Some(List::new(&self.config.settings)),
                    Err(error) => self.message = Some(error),
                },
                AfterSave::Open => self.message = (self.opener)("mippr.toml").err(),
                AfterSave::Close => self.close_ready = true,
                AfterSave::Nothing => {}
            },
        }
    }

    fn ask(&mut self, ctx: &egui::Context, status: &Status) {
        match self.question {
            None => {
                if let Status::Ask { text, answers } = status {
                    if let Some(index) = prompt(ctx, text, answers) {
                        self.runner.answer(index);
                    }
                }
                return;
            }
            Some(Question::StopAndClose) => {
                let Some(choice) = prompt(
                    ctx,
                    "MippRs is still working. Stop after the textures in work?",
                    &["Stop and close", "Go on"],
                ) else {
                    return;
                };
                if choice != 0 {
                    self.question = None;
                    return;
                }
                match status {
                    Status::Ask { answers, .. } => self.runner.answer(answers.len() - 1),
                    Status::Running { .. } => self.runner.cancel(),
                    _ => {}
                }
                self.question = Some(Question::Stopping);
                ctx.request_repaint();
            }
            Some(Question::Stopping) => {
                if !status.running() {
                    self.save_for(AfterSave::Close);
                    ctx.request_repaint();
                }
            }
            Some(Question::Changed(action)) => {
                egui::Modal::new(egui::Id::unique("save")).show(ctx, |ui| {
                    ui.label(ConfigError::ChangedOutside.to_string());
                    ui.horizontal(|ui| {
                        if ui.button("Load the file").clicked() {
                            let result = self.config.reload();
                            if result.is_ok() {
                                self.selected = 0;
                                self.refresh_profiles();
                            }
                            let next = match action {
                                AfterSave::Start => AfterSave::Nothing,
                                other => other,
                            };
                            self.finish_save(next, result);
                        }
                        if ui.button("Keep what the window shows").clicked() {
                            let result = self.config.save_anyway();
                            self.finish_save(action, result);
                        }
                    });
                });
            }
            Some(Question::CloseWithoutSaving) => {
                egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
                    if let Some(message) = &self.message {
                        ui.label(message);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Close without saving").clicked() {
                            self.question = None;
                            self.close_ready = true;
                        }
                        if ui.button("Go back").clicked() {
                            self.question = None;
                        }
                    });
                });
            }
        }
        if self.close_ready {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn prompt(ctx: &egui::Context, text: &str, answers: &[impl AsRef<str>]) -> Option<usize> {
    let last = answers.len().checked_sub(1)?;
    let mut choice = None;
    egui::Modal::new(egui::Id::unique("question").with(text)).show(ctx, |ui| {
        ui.set_width(380.);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(340.);
                ui.label(text);
            });
            if ui.button("×").accessible_name("Close").clicked() {
                choice = Some(last);
            }
        });
        ui.horizontal(|ui| {
            for (i, answer) in answers.iter().enumerate() {
                if ui.button(answer.as_ref()).clicked() {
                    choice = Some(i);
                }
            }
        });
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return Some(last);
    }
    choice
}

pub enum Screen {
    InsideMo2,
    Broken {
        path: PathBuf,
        error: String,
        available: Available,
        runner: Box<dyn Runner>,
    },
    Ready(Box<App>),
}

impl Screen {
    pub fn open(
        path: &Path,
        inside_mo2: bool,
        available: Available,
        runner: Box<dyn Runner>,
    ) -> Screen {
        if inside_mo2 {
            return Self::InsideMo2;
        }
        match Config::load(path) {
            Ok(config) => Self::Ready(Box::new(App::new(config, available, runner))),
            Err(error) => Self::Broken {
                path: path.into(),
                error: error.to_string(),
                available,
                runner,
            },
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        match self {
            Self::InsideMo2 => {
                ui.label("Please start MippRs on its own, not from inside Mod Organizer 2.");
            }
            Self::Broken { error, .. } => {
                ui.label(error.as_str());
                if ui.button("Try again").clicked() {
                    if let Self::Broken {
                        path,
                        available,
                        runner,
                        ..
                    } = std::mem::replace(self, Self::InsideMo2)
                    {
                        *self = Self::open(&path, false, available, runner);
                    }
                }
            }
            Self::Ready(app) => app.main_ui(ui),
        }
    }

    pub fn close_requested(&mut self) -> bool {
        match self {
            Self::Ready(app) => app.close_requested(),
            Self::InsideMo2 | Self::Broken { .. } => true,
        }
    }
}
