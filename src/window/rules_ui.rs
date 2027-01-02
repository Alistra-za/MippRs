use eframe::egui::{self, vec2, Button, RichText, Ui};

use super::main_ui::{combo, combo_list, family_heading, group, max_text, maxes, type_tip, MINS};
use super::{App, Available};
use crate::rules::check_path;
use crate::settings::{Kind, Line, Match, Max, MipMode, Rule, Settings, Type};

#[derive(Default)]
pub(super) struct PathCheck;

impl egui::cache::ComputerMut<(&str, &str), Option<String>> for PathCheck {
    fn compute(&mut self, (path, root): (&str, &str)) -> Option<String> {
        check_path(path, root).err()
    }
}

impl App {
    pub fn rules_ui(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6., 5.);
            ui.spacing_mut().interact_size.y = 26.;
            if self.runner.status().running() {
                ui.disable();
            }
            let parts = if self.available.compress {
                "sizes, mips and compression"
            } else {
                "sizes and mips"
            };
            ui.weak(format!(
                "Exceptions for {parts}. Single textures win over paths, paths over kinds, and All textures comes last. \
                 Within a group the first fit wins. Default follows All textures, then the main window."
            ));
            self.rule_list(ui);
            let s = &mut self.config.settings;
            let selected = &mut self.selected;
            if s.rules.is_empty() {
                if ui.button("Restore built-in rules").clicked() {
                    s.restore_built_in();
                }
                return;
            }
            group(ui, &s.rules[*selected].shown(), |ui| {
                let columns = Columns::new(ui, s, self.available);
                let (before, after) = s.rules.split_at_mut(*selected + 1);
                let rule = &mut before[*selected];
                let all = after.last().filter(|r| r.matches == Match::All);
                let old_group = rule.matches.group();
                fields(ui, rule);
                columns.lines(ui, &mut rule.lines, all);
                let new_group = rule.matches.group();
                if old_group != new_group {
                    let rule = s.rules.remove(*selected);
                    *selected = insert_rule(&mut s.rules, rule);
                }
                ui.add_space(6.);
                rule_buttons(ui, s, selected);
            });
        });
        self.clear_stale_hint();
    }

    fn rule_list(&mut self, ui: &mut Ui) {
        let rules = &mut self.config.settings.rules;
        self.selected = self.selected.min(rules.len().saturating_sub(1));
        let headings = [
            "Single textures",
            "Mesh and texture paths",
            "Kinds of things",
            "Defaults",
        ];
        let mut add = rules.is_empty() && ui.button("+ New rule").clicked();
        let mut first = 0;
        for rows in rules.chunk_by(|a, b| a.matches.group() == b.matches.group()) {
            ui.weak(headings[rows[0].matches.group() as usize]);
            ui.horizontal_wrapped(|ui| {
                for (i, rule) in rows.iter().enumerate() {
                    let warning = match &rule.matches {
                        Match::Texture(path) | Match::TexturePath(path) | Match::MeshPath(path)
                            if path.trim().is_empty() =>
                        {
                            Some("Enter a path.")
                        }
                        Match::TexturePath(path) => {
                            self.path_checks.get((path.as_str(), "textures")).as_deref()
                        }
                        Match::MeshPath(path) => {
                            self.path_checks.get((path.as_str(), "meshes")).as_deref()
                        }
                        _ => None,
                    };
                    let selected = first + i == self.selected;
                    let mut text = RichText::new(rule.shown());
                    if warning.is_some() {
                        text = text.color(ui.visuals().warn_fg_color);
                    } else if selected {
                        text = text.color(egui::Color32::WHITE);
                    }
                    let response = ui.add(Button::new(text).selected(selected).wrap());
                    if response.clicked() {
                        self.selected = first + i;
                    }
                    let tip = warning.unwrap_or(&rule.note);
                    if !tip.is_empty() {
                        response.on_hover_text(tip);
                    }
                }
                if first + rows.len() == rules.len() {
                    if ui.available_size_before_wrap().x < 80. {
                        ui.end_row();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        add = ui.button("+ New rule").clicked();
                    });
                }
            });
            first += rows.len();
        }
        self.path_checks.evict_cache();
        if add {
            self.selected = insert_rule(
                rules,
                Rule {
                    source: None,
                    built_in: None,
                    name: String::new(),
                    note: String::new(),
                    matches: Match::TexturePath(String::new()),
                    lines: vec![Line::default()],
                },
            );
        }
    }
}

fn insert_rule(rules: &mut Vec<Rule>, rule: Rule) -> usize {
    let index = rules.partition_point(|r| r.matches.group() < rule.matches.group());
    rules.insert(index, rule);
    index
}

fn rule_buttons(ui: &mut Ui, s: &mut Settings, selected: &mut usize) {
    ui.horizontal(|ui| {
        let group = s.rules[*selected].matches.group();
        let fixed = s.rules[*selected].matches == Match::All;
        for (name, step) in [("Move up", -1), ("Move down", 1)] {
            let target = selected.wrapping_add_signed(step);
            let can_move = !fixed
                && s.rules
                    .get(target)
                    .is_some_and(|r| r.matches.group() == group);
            if ui.add_enabled(can_move, Button::new(name)).clicked() {
                s.rules.swap(*selected, target);
                *selected = target;
            }
        }
        if ui.add_enabled(!fixed, Button::new("Remove rule")).clicked() {
            s.rules.remove(*selected);
            *selected = (*selected).min(s.rules.len().saturating_sub(1));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Restore built-in rules").clicked() {
                s.restore_built_in();
                *selected = 0;
            }
        });
    });
}

fn field(ui: &mut Ui, name: &str, text: &mut String, width: f32) {
    ui.add_sized(
        [width, 26.],
        egui::TextEdit::singleline(text)
            .hint_text(name)
            .align(egui::Align2::LEFT_CENTER),
    )
    .accessible_name(name);
}

fn fields(ui: &mut Ui, rule: &mut Rule) {
    ui.horizontal(|ui| {
        let by = match rule.matches {
            Match::All => {
                ui.label("All textures");
                return;
            }
            Match::Kind(_) => "Kind of thing",
            Match::TexturePath(_) => "Texture path",
            Match::MeshPath(_) => "Mesh path",
            Match::Texture(_) => "Single texture",
        };
        let mut choice = by;
        combo(
            ui,
            "Match by",
            140.,
            &mut choice,
            [
                "Kind of thing",
                "Texture path",
                "Mesh path",
                "Single texture",
            ],
            |s| s.to_string(),
        );
        if choice != by {
            rule.matches = match choice {
                "Kind of thing" => Match::Kind(Kind::Mountains),
                "Texture path" => Match::TexturePath(String::new()),
                "Mesh path" => Match::MeshPath(String::new()),
                _ => Match::Texture(String::new()),
            };
        }
        match &mut rule.matches {
            Match::All => unreachable!(),
            Match::Kind(kind) => {
                combo(ui, "Kind", ui.available_width(), kind, Kind::ALL, |k| {
                    k.label().into()
                });
            }
            Match::Texture(path) | Match::TexturePath(path) | Match::MeshPath(path) => {
                field(ui, "Applies to", path, ui.available_width());
            }
        }
    });
    ui.horizontal(|ui| {
        field(ui, "Display name", &mut rule.name, 200.);
        field(ui, "Note", &mut rule.note, ui.available_width());
    });
}

const GAP: f32 = 4.;
const SMALL: f32 = 72.;
const REMOVE: f32 = 26.;

struct Columns {
    ty: f32,
    max: f32,
    build: f32,
    resize: bool,
    mips: bool,
    bake: Option<bool>,
    fill: Option<bool>,
    compress: Option<bool>,
}

fn dim(ui: &mut Ui, on: bool, contents: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        if !on {
            ui.multiply_opacity(0.45);
        }
        contents(ui);
    });
}

fn heading(ui: &mut Ui, name: &str, width: f32, on: bool) {
    dim(ui, on, |ui| {
        ui.set_width(width);
        ui.strong(if on {
            name.into()
        } else {
            format!("{name} (off)")
        });
        let rect = ui.min_rect();
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() + 1.,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    });
}

fn type_name(ty: Option<Type>) -> &'static str {
    ty.map_or("All types", Type::label)
}

impl Columns {
    fn new(ui: &Ui, s: &Settings, available: Available) -> Self {
        let bake = (available.bake && s.bakes_shown()).then_some(s.bake);
        let fill = available.fill.then_some(s.fill);
        let compress = available.compress.then_some(s.compress || s.optimise);
        let narrow =
            3 + [bake, fill].iter().flatten().count() + 2 * usize::from(available.compress);
        let wide = ui.available_width() - REMOVE - GAP * 3. - narrow as f32 * (SMALL + GAP);
        let ty = (wide * 0.35).round();
        let max = (wide * 0.38).round();
        Self {
            ty,
            max,
            build: wide - ty - max,
            resize: s.resize,
            mips: s.mips,
            bake,
            fill,
            compress,
        }
    }

    fn headings(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(self.ty + GAP);
            heading(ui, "Resize", self.max + 2. * (GAP + SMALL), self.resize);
            let switches = self.bake.is_some() as u8 + self.fill.is_some() as u8;
            heading(
                ui,
                "Mips",
                self.build + (1 + switches) as f32 * (GAP + SMALL),
                self.mips,
            );
            if let Some(on) = self.compress {
                heading(ui, "Compression", 2. * (SMALL + GAP) + REMOVE, on);
            }
        });
        ui.horizontal(|ui| {
            let mut label = |name: &str, width, on| {
                dim(ui, on, |ui| {
                    ui.set_width(width);
                    ui.weak(name);
                });
            };
            label("Type", self.ty, true);
            label("Use", SMALL, true);
            label("Max", self.max, self.resize);
            label("Min", SMALL, self.resize);
            label("Use", SMALL, true);
            label("Build", self.build, self.mips);
            if let Some(on) = self.bake {
                label(
                    if on { "Bake" } else { "Bake (off)" },
                    SMALL,
                    self.mips && on,
                );
            }
            if let Some(on) = self.fill {
                label(
                    if on { "Fill" } else { "Fill (off)" },
                    SMALL,
                    self.mips && on,
                );
            }
            if self.compress.is_some() {
                label("Use", SMALL, true);
                label("Optimise", SMALL, true);
            }
        });
    }

    fn lines(&self, ui: &mut Ui, lines: &mut Vec<Line>, all: Option<&Rule>) {
        ui.spacing_mut().item_spacing.x = GAP;
        self.headings(ui);
        let types = Type::ALL.into_iter().map(Some).chain([None]);
        let unused = types
            .filter(|ty| !lines.iter().any(|l| l.ty == *ty))
            .collect::<Vec<_>>();
        let mut remove = None;
        let can_remove = lines.len() > 1;
        let mut order: Vec<_> = lines.iter_mut().enumerate().collect();
        order.sort_by_key(|(_, line)| line.ty);
        let mut previous = None;
        for (i, line) in order {
            family_heading(ui, &mut previous, line.ty.map(Type::family));
            ui.horizontal(|ui| {
                let current = line.ty;
                let name = type_name(current);
                let options = [None]
                    .into_iter()
                    .chain(Type::ALL.map(Some))
                    .filter(|ty| *ty == current || unused.contains(ty));
                let response = combo_list(
                    ui,
                    ("type", i),
                    self.ty,
                    &mut line.ty,
                    options,
                    |t| type_name(*t).into(),
                    |t| t.map(Type::family),
                )
                .accessible_name(format!("{name} type"))
                .on_hover_text(line.ty.map_or(
                    "This line applies to all types without their own line.",
                    type_tip,
                ));
                if line.ty != current {
                    response.request_focus();
                }
                // A colour cannot follow the colour; the planner would take the default.
                if line.ty != current
                    && line.ty.is_some_and(Type::is_colour)
                    && line.max.is_some_and(Max::follows_colour)
                {
                    line.max = None;
                }
                self.values(ui, line, all, &unused);
                if ui
                    .add_enabled(can_remove, Button::new("×").min_size(vec2(REMOVE, 26.)))
                    .accessible_name(format!("Remove {name}"))
                    .on_hover_text("Remove this type from the rule.")
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            lines.remove(i);
        }
        if ui
            .add_enabled(!unused.is_empty(), Button::new("+ Add type"))
            .clicked()
        {
            lines.push(Line {
                ty: unused[0],
                ..Line::default()
            });
        }
    }

    fn values(&self, ui: &mut Ui, line: &mut Line, all: Option<&Rule>, unused: &[Option<Type>]) {
        let name = type_name(line.ty);
        let use_part = |ui: &mut Ui, field: &str, value: &mut Option<bool>, tip: &str| {
            combo(
                ui,
                &format!("{name} {field}"),
                SMALL,
                value,
                [None, Some(true), Some(false)],
                |v| {
                    match v {
                        None => "Default",
                        Some(true) => "On",
                        Some(false) => "Off",
                    }
                    .into()
                },
            )
            .on_hover_text(tip);
        };
        let covered = Type::ALL.into_iter().filter(|&ty| match line.ty {
            Some(own) => ty == own,
            None => unused.contains(&Some(ty)),
        });
        let mut resize = false;
        let mut mips = false;
        let mut bake = false;
        let mut fill = false;
        let mut optimise = false;
        for ty in covered {
            let effective = line.with_defaults(all, Some(ty));
            optimise |= matches!(ty, Type::Parallax | Type::Shine);
            resize |= effective.resize.unwrap_or(self.resize);
            if effective.mips.unwrap_or(self.mips) {
                mips = true;
                bake |= ty.bakes() && !effective.bake_off;
                fill |= ty.is_colour() && !effective.fill_off;
            }
        }
        use_part(
            ui,
            "resize",
            &mut line.resize,
            "On works even when the main window has resizing off.",
        );
        dim(ui, resize, |ui| {
            combo(
                ui,
                &format!("{name} max"),
                self.max,
                &mut line.max,
                [None].into_iter().chain(maxes(line.ty).map(Some)),
                |m| m.as_ref().map_or_else(|| "Default".into(), max_text),
            );
            combo(
                ui,
                &format!("{name} min"),
                SMALL,
                &mut line.min,
                [None].into_iter().chain(MINS.map(Some)),
                |m| m.map_or_else(|| "Default".into(), |v| v.to_string()),
            );
        });
        use MipMode::*;
        use_part(
            ui,
            "mips",
            &mut line.mips,
            "On works even when the main window has mipmaps off.",
        );
        dim(ui, mips, |ui| {
            combo(
                ui,
                &format!("{name} build"),
                self.build,
                &mut line.build,
                [None, Some(Add), Some(Rebuild)],
                |m| {
                    match m {
                        None => "Default",
                        Some(Add) => "Add missing",
                        Some(Rebuild) => "Rebuild",
                    }
                    .into()
                },
            )
            .on_hover_text("Choose which mipmaps to make for this type.");
        });
        let mut switch = |field: &str, on, off: &mut bool, tip: &str| {
            dim(ui, on, |ui| {
                combo(
                    ui,
                    &format!("{name} {field}"),
                    SMALL,
                    off,
                    [false, true],
                    |off| if *off { "Off" } else { "Default" }.into(),
                )
                .on_hover_text(tip);
            });
        };
        if let Some(on) = self.bake {
            switch(
                "bake",
                on && bake,
                &mut line.bake_off,
                "Choose whether to bake normals into roughness.",
            );
        }
        if let Some(on) = self.fill {
            switch(
                "fill",
                on && fill,
                &mut line.fill_off,
                "Choose whether to fill colour behind transparency.",
            );
        }
        if self.compress.is_some() {
            use_part(
                ui,
                "compression",
                &mut line.compress,
                "On works even when the main window has compression off.",
            );
            dim(ui, optimise, |ui| {
                use_part(
                    ui,
                    "optimise",
                    &mut line.optimise,
                    "Save plain grey height, mask and specular maps as BC4.",
                );
            });
        }
    }
}
