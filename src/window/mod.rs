pub mod look;
mod main_ui;
mod rules_ui;

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::config::{Config, ConfigError};
use crate::rules::Matcher;
use crate::settings::Settings;

pub enum Status {
    Idle,
    Running {
        phase: String,
        done: usize,
        total: usize,
    },
    Done(String),
    Failed(String),
}

pub trait Runner {
    fn start(&mut self, s: &Settings) -> Result<(), String>;
    fn cancel(&mut self);
    fn status(&self) -> Status;
}

#[derive(Clone, Copy)]
pub struct Available {
    pub compress: bool,
    pub fill: bool,
    pub bake: bool,
}

pub struct App {
    pub config: Config,
    pub profiles: Vec<String>,
    pub message: Option<String>,
    pub rules_open: bool,
    pub selected: usize,
    path_checks: egui::cache::FrameCache<Option<String>, rules_ui::PathCheck>,
    invalid_settings: Option<Box<Settings>>,
    available: Available,
    runner: Box<dyn Runner>,
    opener: Box<dyn FnMut() -> Result<(), String>>,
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
}

impl App {
    pub fn new(config: Config, available: Available, runner: Box<dyn Runner>) -> App {
        Self {
            config,
            profiles: Vec::new(),
            message: None,
            rules_open: false,
            selected: 0,
            path_checks: Default::default(),
            invalid_settings: None,
            available,
            runner,
            opener: Box::new(|| Ok(())),
            question: None,
            close_ready: false,
        }
    }

    pub fn set_opener(&mut self, opener: impl FnMut() -> Result<(), String> + 'static) {
        self.opener = Box::new(opener);
    }

    fn start(&mut self) {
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
            self.save_for(AfterSave::Close);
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
                AfterSave::Start => self.message = self.runner.start(&self.config.settings).err(),
                AfterSave::Open => self.message = (self.opener)().err(),
                AfterSave::Close => self.close_ready = true,
                AfterSave::Nothing => {}
            },
        }
    }

    fn ask(&mut self, ctx: &egui::Context) {
        let Some(question) = self.question else {
            return;
        };
        egui::Modal::new(egui::Id::unique("save")).show(ctx, |ui| match question {
            Question::Changed(action) => {
                ui.label(ConfigError::ChangedOutside.to_string());
                ui.horizontal(|ui| {
                    if ui.button("Load the file").clicked() {
                        let result = self.config.reload();
                        if result.is_ok() {
                            self.selected = 0;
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
            }
            Question::CloseWithoutSaving => {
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
            }
        });
        if self.close_ready {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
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
