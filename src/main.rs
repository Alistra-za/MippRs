#![windows_subsystem = "windows"]

use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::{self, CentralPanel, ViewportBuilder, ViewportCommand, ViewportId};
use mipprs::settings::Settings;
use mipprs::window::{look, Available, Runner, Screen, Status};
use windows::core::{w, HSTRING};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

struct StageOne;

impl Runner for StageOne {
    fn start(&mut self, _: &Settings) -> Result<(), String> {
        Err("This version cannot change textures yet.".into())
    }

    fn cancel(&mut self) {}

    fn answer(&mut self, _: usize) {}

    fn status(&self) -> Status {
        Status::Idle
    }
}

fn inside_mo2() -> bool {
    modscan::mo2::detect_launch().is_some()
        // SAFETY: w! supplies a static, null-terminated name. We never use or free the handle.
        || unsafe { GetModuleHandleW(w!("usvfs_x64.dll")).is_ok() }
}

fn open_config(path: &Path) -> Result<(), String> {
    let file = HSTRING::from(path);
    // SAFETY: `file` is a null-terminated string that outlives the call; every other pointer is null or static.
    let code =
        unsafe { ShellExecuteW(None, w!("open"), &file, None, None, SW_SHOWNORMAL) }.0 as usize;
    match code {
        33.. => Ok(()),
        // No program is set for .toml files.
        31 => Command::new("notepad.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open mippr.toml. {e}")),
        _ => Err(format!("Could not open mippr.toml. Windows error {code}.")),
    }
}

struct Window {
    screen: Screen,
    config_path: Option<PathBuf>,
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.screen.close_requested() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        CentralPanel::default().show(ui, |ui| self.screen.ui(ui));
        let Screen::Ready(app) = &mut self.screen else {
            return;
        };
        if let Some(path) = self.config_path.take() {
            app.set_opener(move || open_config(&path));
        }
        if app.rules_open {
            let id = ViewportId::from_hash_of("rules");
            if std::mem::take(&mut app.focus_rules) {
                ui.ctx()
                    .send_viewport_cmd_to(id, ViewportCommand::Minimized(false));
                ui.ctx().send_viewport_cmd_to(id, ViewportCommand::Focus);
            }
            ui.ctx().show_viewport_immediate(
                id,
                ViewportBuilder::default()
                    .with_title("Rules")
                    .with_inner_size([760., 560.]),
                |ui, _| {
                    if ui.input(|i| i.viewport().close_requested()) {
                        app.rules_open = false;
                        app.selected = 0;
                    }
                    CentralPanel::default().show(ui, |ui| app.rules_ui(ui));
                },
            );
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([760., 652.])
            .with_min_inner_size([760., 200.])
            .with_max_inner_size([760., 10_000.])
            .with_maximize_button(false),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "MippRs",
        options,
        Box::new(|cc| {
            look::apply(&cc.egui_ctx);
            let path = std::env::current_exe()?.with_file_name("mippr.toml");
            let available = Available {
                compress: false,
                fill: false,
                bake: false,
            };
            Ok(Box::new(Window {
                screen: Screen::open(&path, inside_mo2(), available, Box::new(StageOne)),
                config_path: Some(path),
            }))
        }),
    )
}

#[test]
fn edit_rules_restores_and_focuses_an_open_window_once() {
    use eframe::App as _;
    use egui_kittest::{kittest::Queryable, Harness};

    let dir = tempfile::tempdir().unwrap();
    let screen = Screen::open(
        &dir.path().join("mippr.toml"),
        false,
        Available {
            compress: false,
            fill: false,
            bake: false,
        },
        Box::new(StageOne),
    );
    let window = Window {
        screen,
        config_path: None,
    };
    let mut frame = eframe::Frame::_new_kittest();
    egui::Context::set_immediate_viewport_renderer(|ctx, child| {
        let mut input = egui::RawInput {
            viewport_id: child.ids.this,
            ..Default::default()
        };
        input.viewports.entry(child.ids.this).or_default().parent = Some(child.ids.parent);
        ctx.run_ui(input, child.viewport_ui_cb)
            .textures_delta
            .clear();
    });
    let mut h = Harness::builder()
        .with_size([760., 652.])
        .with_context_setup(|ctx| {
            ctx.set_embed_viewports(false);
            look::apply(ctx);
        })
        .build_ui_state(move |ui, app: &mut Window| app.ui(ui, &mut frame), window);
    let id = ViewportId::from_hash_of("rules");
    h.get_by_label("Edit rules (5)").click();
    h.run();
    for minimized in [false, true] {
        h.input_mut().viewports.entry(id).or_default().minimized = Some(minimized);
        h.get_by_label("Edit rules (5)").click();
        h.step();
        let commands = &h.output().viewport_output[&id].commands;
        assert!(commands.contains(&ViewportCommand::Focus), "{commands:?}");
        if minimized {
            assert!(commands.contains(&ViewportCommand::Minimized(false)));
        }
        h.step();
        assert!(!h.output().viewport_output[&id]
            .commands
            .contains(&ViewportCommand::Focus));
    }
}
