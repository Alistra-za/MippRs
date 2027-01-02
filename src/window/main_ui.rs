use std::path::{Path, PathBuf};

use eframe::egui::{self, vec2, Button, Color32, Response, RichText, Ui};

use super::{AfterSave, App, Available, Question, Status};
use crate::settings::{Family, Max, MipMode, Preset, Quality, Settings, Type};

impl App {
    pub fn main_ui(&mut self, ui: &mut Ui) {
        let status = self.runner.status();
        let running = status.running();
        if running || matches!(status, Status::Preparing { .. }) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        if matches!(self.question, Some(Question::Stopping)) {
            ui.label("Stopping after the textures in work");
            ui.disable();
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            ui.spacing_mut().interact_size.y = 26.;
            ui.add_enabled_ui(!running, |ui| {
                preset(ui, &mut self.config.settings, self.available.compress);
            });
            let width = ui.available_width();
            let left = ((width - 12.) * 1.3 / 2.3).round();
            let before = (!running).then(|| self.config.settings.clone());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                ui.vertical(|ui| {
                    ui.set_width(left);
                    ui.spacing_mut().item_spacing.x = 8.;
                    if running {
                        ui.disable();
                    }
                    mods(ui, self);
                    group(ui, "Resize", |ui| resize(ui, &mut self.config.settings));
                });
                ui.vertical(|ui| {
                    ui.set_width(width - left - 12.);
                    ui.spacing_mut().item_spacing = vec2(8., 4.);
                    ui.add_enabled_ui(!running, |ui| {
                        let s = &mut self.config.settings;
                        switches(ui, s, self.available);
                        if let Some(before) = &before {
                            s.edited(before);
                        }
                        self.settings_buttons(ui);
                    });
                    if matches!(status, Status::Ask { .. }) {
                        return;
                    }
                    ui.add_space(5.);
                    let title = if running { "Cancel" } else { "Start" };
                    let button = Button::new(RichText::new(title).size(16.).color(Color32::WHITE))
                        .fill(ui.visuals().selection.bg_fill);
                    if ui.add_sized([ui.available_width(), 38.], button).clicked() {
                        if running {
                            self.runner.cancel();
                        } else {
                            self.start();
                        }
                    }
                    self.clear_stale_hint();
                    self.status_line(ui, &status);
                });
            });
        });
        self.ask(ui.ctx(), &status);
        if !running {
            self.prepare();
        }
    }

    fn settings_buttons(&mut self, ui: &mut Ui) {
        group(ui, "Rules", |ui| {
            ui.weak(if self.available.compress {
                "Exceptions for sizes, mips and compression"
            } else {
                "Exceptions for sizes and mips"
            });
            let edit = Button::new(format!(
                "Edit rules ({})",
                self.config.settings.rule_count()
            ));
            if ui.add_sized([ui.available_width(), 26.], edit).clicked() {
                self.focus_rules = self.rules_open;
                self.rules_open = true;
            }
        });
        ui.add_space(6.);
        ui.columns(2, |cols| {
            let size = [cols[0].available_width(), 26.];
            if cols[0]
                .add_sized(size, Button::new("Restore defaults"))
                .clicked()
            {
                self.config.settings.restore_defaults();
            }
            if cols[1].add_sized(size, Button::new("mippr.toml")).clicked() {
                self.save_for(AfterSave::Open);
            }
        });
    }

    fn status_line(&mut self, ui: &mut Ui, status: &Status) {
        if let Some(message) = self.message.as_deref().or_else(|| self.mods_error()) {
            ui.colored_label(ui.visuals().error_fg_color, message);
            return;
        }
        match status {
            Status::Preparing { .. } => {
                ui.label(
                    RichText::new("Reading your mods in the background")
                        .small()
                        .weak(),
                );
            }
            Status::Idle => {
                ui.weak("Ready. Your original files are never changed.");
            }
            Status::Running { phase, done, total } => {
                ui.label(format!("{phase}   {done} / {total}"));
                ui.add(egui::ProgressBar::new(
                    *done as f32 / (*total).max(1) as f32,
                ));
            }
            Status::Ask { .. } => {}
            Status::Done(text) => {
                ui.horizontal_top(|ui| {
                    if ui.button("Open report").clicked() {
                        self.message = (self.opener)("mippr-report.txt").err();
                    }
                    ui.add(egui::Label::new(text).wrap());
                });
            }
            Status::Failed(text) => {
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
        }
    }
}

pub(super) fn group(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(15.);
    let frame = egui::Frame::group(ui.style())
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: 17,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            contents(ui);
        });
    let origin = frame.response.rect.left_top() + vec2(8., -9.);
    let size = vec2(frame.response.rect.width() - 16., 18.);
    let mut legend =
        ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(origin, size)));
    egui::Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(egui::Margin::symmetric(4, 0))
        .show(&mut legend, |ui| {
            ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
        });
}

fn mods(ui: &mut Ui, app: &mut App) {
    group(ui, "Mods and output", |ui| {
        if let Some(path) = folder(
            ui,
            "Mod Organizer folder",
            &app.config.settings.instance,
            "Choose the folder that contains ModOrganizer.ini.",
        ) {
            app.choose_instance(path);
        }
        let s = &mut app.config.settings;
        combo(
            ui,
            "Profile",
            ui.available_width(),
            &mut s.profile,
            app.profiles.iter().cloned(),
            |name| {
                if name.is_empty() {
                    "Choose a profile".into()
                } else {
                    format!("Profile: {name}")
                }
            },
        )
        .on_hover_text("Choose the profile whose mods you want to use.");
        if let Some(path) = folder(
            ui,
            "Output mod",
            &s.output,
            "Choose a folder for the new textures.",
        ) {
            s.output = path;
        }
    });
}

fn folder(ui: &mut Ui, name: &str, path: &Path, tip: &str) -> Option<PathBuf> {
    ui.horizontal(|ui| {
        let width = ui.available_width() - 72. - ui.spacing().item_spacing.x;
        let text = path.to_string_lossy();
        let mut shown = text.as_ref();
        ui.add_sized(
            [width, 26.],
            egui::TextEdit::singleline(&mut shown)
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(name)
                .background_color(ui.visuals().text_edit_bg_color())
                .margin(egui::Margin::symmetric(4, 2)),
        )
        .accessible_name(name)
        .on_hover_text(tip);
        if ui
            .add_sized([72., 26.], Button::new("Browse"))
            .on_hover_text(tip)
            .clicked()
        {
            return rfd::FileDialog::new().pick_folder();
        }
        None
    })
    .inner
}

pub(super) fn combo<T: PartialEq>(
    ui: &mut Ui,
    name: &str,
    width: f32,
    current: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(&T) -> String,
) -> Response {
    combo_list(ui, name, width, current, options, label, |_| None).accessible_name(name)
}

pub(super) fn combo_list<T: PartialEq>(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    width: f32,
    current: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(&T) -> String,
    family: impl Fn(&T) -> Option<Family>,
) -> Response {
    let result = egui::ComboBox::from_id_salt(id)
        .width(width)
        .height(350.)
        .truncate()
        .selected_text(label(current))
        .show_ui(ui, |ui| {
            let mut selected = None;
            let mut previous = None;
            for option in options {
                family_heading(ui, &mut previous, family(&option));
                let text = label(&option);
                let active = *current == option;
                let r = ui.selectable_value(current, option, text);
                if r.clicked() {
                    ui.close();
                }
                if active || selected.is_none() {
                    selected = Some(r);
                }
            }
            selected
        });
    if result.response.clicked() && result.response.has_focus() {
        if let Some(selected) = result.inner.flatten() {
            selected.request_focus();
        }
    }
    result.response
}

pub(super) fn family_heading(ui: &mut Ui, previous: &mut Option<Family>, family: Option<Family>) {
    if *previous == family {
        return;
    }
    if let Some(f) = family {
        ui.strong(f.heading());
    }
    *previous = family;
}

fn preset(ui: &mut Ui, s: &mut Settings, compress: bool) {
    use Preset::*;
    let choices = [
        MakeMipmaps,
        MipmapsCompress,
        Quality,
        Balanced,
        Performance,
        Custom,
    ];
    ui.horizontal(|ui| {
        let label = ui.strong("Preset");
        let shown = if !compress && s.preset == MipmapsCompress {
            Custom
        } else {
            s.preset
        };
        let mut chosen = shown;
        combo(
            ui,
            "Preset",
            ui.available_width(),
            &mut chosen,
            choices
                .into_iter()
                .filter(|p| compress || *p != MipmapsCompress),
            |p| {
                match p {
                    MakeMipmaps => "Make mipmaps",
                    MipmapsCompress => "Make mipmaps and compress textures",
                    Quality => "Resize: Quality",
                    Balanced => "Resize: Balanced",
                    Performance => "Resize: Performance",
                    Custom => "Custom",
                }
                .into()
            },
        )
        .labelled_by(label.id)
        .on_hover_text("Choose a starting set of settings for your textures.");
        if chosen != shown {
            s.apply(chosen);
        }
    });
}

pub(super) const MINS: [u32; 6] = [4096, 2048, 1024, 512, 256, 128];

const MAXES: [Max; 12] = [
    Max::NoLimit,
    Max::Side(8192),
    Max::Side(4096),
    Max::Side(2048),
    Max::Side(1024),
    Max::Side(512),
    Max::Side(256),
    Max::HalfOwn,
    Max::QuarterOwn,
    Max::SameAsColour,
    Max::HalfOfColour,
    Max::QuarterOfColour,
];

pub(super) fn maxes(ty: Option<Type>) -> impl Iterator<Item = Max> {
    MAXES
        .into_iter()
        .filter(move |m| !ty.is_some_and(Type::is_colour) || !m.follows_colour())
}

pub(super) fn max_text(max: &Max) -> String {
    match max {
        Max::NoLimit => "No limit",
        Max::Side(n) => return n.to_string(),
        Max::HalfOwn => "Half its own size",
        Max::QuarterOwn => "Quarter of own size",
        Max::SameAsColour => "Same as colour",
        Max::HalfOfColour => "Half of colour",
        Max::QuarterOfColour => "Quarter of colour",
    }
    .into()
}

fn resize(ui: &mut Ui, s: &mut Settings) {
    ui.checkbox(&mut s.resize, "Resize textures")
        .on_hover_text("Shrink textures by dropping whole mip levels.");
    if !s.resize {
        ui.multiply_opacity(0.45);
    }
    ui.spacing_mut().item_spacing.y = 2.;
    ui.spacing_mut().interact_size.y = 24.;
    let max_width = 165.;
    let min_width = 68.;
    let label_width =
        ui.available_width() - max_width - min_width - 2. * ui.spacing().item_spacing.x;
    ui.horizontal(|ui| {
        ui.scope(|ui| {
            ui.set_width(label_width);
            ui.weak("Type");
        });
        ui.scope(|ui| {
            ui.set_width(max_width);
            ui.weak("Max");
        });
        ui.weak("Min");
    });
    let mut previous = None;
    for ty in Type::ALL {
        if !ty.family().included(s) {
            continue;
        }
        family_heading(ui, &mut previous, Some(ty.family()));
        let sizes = s.sizes.get_mut(&ty).unwrap();
        let label = ty.label();
        let tip = type_tip(ty);
        ui.horizontal(|ui| {
            ui.scope(|ui| {
                ui.set_width(label_width);
                ui.label(label).on_hover_text(tip);
            });
            combo(
                ui,
                &format!("{label} max"),
                max_width,
                &mut sizes.max,
                maxes(Some(ty)),
                max_text,
            )
            .on_hover_text(tip);
            combo(
                ui,
                &format!("{label} min"),
                min_width,
                &mut sizes.min,
                MINS,
                u32::to_string,
            )
            .on_hover_text(tip);
        });
    }
}

pub(super) fn type_tip(ty: Type) -> &'static str {
    match ty {
        Type::Colour => "These textures give objects their colour.",
        Type::Normal => "Normal maps make a flat surface look bumpy.",
        Type::Shine => "These maps control where surfaces shine or glow. True PBR surfaces use this size too.",
        Type::Parallax => "Height maps give surfaces depth. True PBR surfaces use this size too.",
        Type::Cubemap => "Cubemaps show the surroundings in reflections.",
        Type::Complex => "These maps control how complex materials reflect light.",
        Type::PbrColour => "This is the base colour of a True PBR surface.",
        Type::PbrNormal => "These maps give True PBR surfaces fine bumps.",
        Type::Rmaos => "These maps control roughness, metal and shading. Advanced Skin maps (_rfaos) count here too.",
        Type::Feature1 => "These maps add a coat or fuzz to True PBR surfaces. Wet skin maps count here too.",
        Type::Feature2 => "These maps add coat colour or light scattered under the surface. Hair flow maps count here too.",
    }
}

fn switches(ui: &mut Ui, s: &mut Settings, available: Available) {
    group(ui, "Textures", |ui| {
        ui.checkbox(
            &mut s.complex,
            format!("Include {}", Family::Complex.in_sentence()),
        )
        .on_hover_text("Turn this off to leave complex material maps alone.");
        ui.checkbox(&mut s.pbr, format!("Include {}", Family::CommunityShaders.label()))
            .on_hover_text("True PBR textures, Advanced Skin maps and hair flow. Turn this off to leave them all alone.");
    });
    group(ui, "Mips", |ui| {
        ui.checkbox(&mut s.mips, "Make mipmaps").on_hover_text(
            "Make smaller versions of a texture for the game to show at a distance.",
        );
        if !s.mips {
            ui.multiply_opacity(0.45);
        }
        ui.horizontal_top(|ui| {
            ui.add_space(22.);
            ui.vertical(|ui| {
                ui.radio_value(&mut s.mip_mode, MipMode::Add, "Add missing")
                    .on_hover_text("Keep existing levels and add the missing ones.");
                ui.radio_value(&mut s.mip_mode, MipMode::Rebuild, "Rebuild all")
                    .on_hover_text("Make all the smaller levels again from the largest one.");
                ui.horizontal(|ui| {
                    let label = ui.label("Encoding quality");
                    combo(
                        ui,
                        "Encoding quality",
                        ui.available_width(),
                        &mut s.quality,
                        [Quality::Fast, Quality::Default, Quality::Max],
                        |q| format!("{q:?}"),
                    )
                    .labelled_by(label.id)
                    .on_hover_text(
                        "Fast is enough for most textures. Max takes about four times as long.",
                    );
                });
                if available.bake && s.bakes_shown() {
                    ui.checkbox(&mut s.bake, "Bake normals into roughness")
                        .on_hover_text(
                            "Make bumpy surfaces rougher at a distance to reduce sparkle.",
                        );
                }
                if available.fill {
                    ui.checkbox(&mut s.fill, "Fill colour behind transparency")
                        .on_hover_text(
                            "Fill transparent pixels with nearby colours to avoid dark edges.",
                        );
                }
            });
        });
    });
    if available.compress {
        group(ui, "Compression", |ui| {
            ui.checkbox(&mut s.compress, "Compress uncompressed textures")
                .on_hover_text("Save space by compressing textures that are still uncompressed.");
            ui.checkbox(&mut s.optimise, "Optimise grey maps (BC4)")
                .on_hover_text("Parallax, environment masks and specular maps that are only grey take half the space as BC4. Other maps stay as they are.");
        });
    }
}
