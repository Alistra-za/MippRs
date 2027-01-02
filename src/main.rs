#![windows_subsystem = "windows"]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use eframe::egui::{self, CentralPanel, ViewportBuilder, ViewportCommand, ViewportId};
use mipprs::run::{Host, Worker};
use mipprs::window::{look, Available, Screen};
use windows::core::{w, HSTRING};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn inside_mo2() -> bool {
    modscan::mo2::detect_launch().is_some()
        // SAFETY: w! supplies a static, null-terminated name. We never use or free the handle.
        || unsafe { GetModuleHandleW(w!("usvfs_x64.dll")).is_ok() }
}

fn open_config(path: &Path) -> Result<(), String> {
    let file = HSTRING::from(path);
    // SAFETY: The null-terminated file name lives through the call. Other pointers are null or static.
    let code =
        unsafe { ShellExecuteW(None, w!("open"), &file, None, None, SW_SHOWNORMAL) }.0 as usize;
    if let Some(mut command) = open_fallback(path, code)? {
        return command
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open {}. {e}", path.display()));
    }
    Ok(())
}

fn open_fallback(path: &Path, code: usize) -> Result<Option<Command>, String> {
    match code {
        33.. => Ok(None),
        31 => {
            let mut command = Command::new("notepad.exe");
            command.arg(path);
            Ok(Some(command))
        }
        _ => Err(format!(
            "Could not open {}. Windows error {code}.",
            path.display()
        )),
    }
}

#[test]
fn only_an_unassociated_file_opens_in_notepad() {
    for file in ["mippr.toml", "mippr-report.txt"] {
        let path = Path::new("folder with spaces").join(file);
        let command = open_fallback(&path, 31).unwrap().unwrap();
        assert_eq!(command.get_program(), "notepad.exe");
        assert!(command.get_args().eq([path.as_os_str()]));
        assert!(open_fallback(&path, 33).unwrap().is_none());
        let error = open_fallback(&path, 32).unwrap_err();
        assert!(error.contains(file) && error.contains("32"));
    }
}

fn free_space(path: &Path) -> Option<u64> {
    for folder in path.ancestors() {
        match folder.symlink_metadata() {
            Ok(meta) if meta.is_dir() || (meta.is_symlink() && folder.is_dir()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return None,
        }
        let name = HSTRING::from(folder.join("").as_path());
        let mut available = 0;
        // SAFETY: name is null-terminated and both it and the output live through the call.
        unsafe { GetDiskFreeSpaceExW(&name, Some(&mut available), None, None) }.ok()?;
        return Some(available);
    }
    None
}

fn worker(local_data: &Path, config: &Path) -> Worker {
    Worker::new(Host {
        data: local_data.join("MippRs"),
        report: config.with_file_name("mippr-report.txt"),
        free_space,
        processes: modscan::win::process_names,
    })
}

#[test]
fn free_space_follows_a_folder_link_but_not_a_broken_one() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("output");
    std::fs::create_dir(&target).unwrap();
    let dest = std::fs::canonicalize(&target).unwrap();
    if let Err(e) = std::os::windows::fs::symlink_dir(&dest, &link) {
        assert_eq!(e.raw_os_error(), Some(1314));
        assert!(Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(std::path::absolute(&link).unwrap())
            .arg(std::path::absolute(&target).unwrap())
            .output()
            .unwrap()
            .status
            .success());
    }
    assert!(free_space(&link).is_some_and(|bytes| bytes > 0));
    std::fs::remove_dir(target).unwrap();
    assert_eq!(free_space(&link), None);
}

#[test]
fn free_space_uses_the_parent_only_for_a_missing_folder() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let output = dir.path().join("mods").join("MippRs_Output");
    assert!(free_space(&output).is_some_and(|bytes| bytes > 0));
    assert!(!output.exists());
    std::fs::write(output.parent().unwrap(), "a file").unwrap();
    assert_eq!(free_space(&output), None);
}

struct Window {
    screen: Screen,
    icon: Arc<egui::IconData>,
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
            app.set_opener(move |file| open_config(&path.with_file_name(file)));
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
                    .with_icon(self.icon.clone())
                    .with_inner_size([1040., 820.])
                    .with_min_inner_size([1040., 200.]),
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
    let icon = Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/mipprs-256.png"))
            .expect("the icon is a valid PNG"),
    );
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_icon(icon.clone())
            .with_inner_size([760., 720.])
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
            let local_data = std::env::var_os("LOCALAPPDATA")
                .filter(|path| !path.is_empty())
                .ok_or("Windows did not give MippRs a folder for its data.")?;
            let runner = worker(Path::new(&local_data), &path);
            Ok(Box::new(Window {
                screen: Screen::open(&path, inside_mo2(), Available::ALL, Box::new(runner)),
                icon,
                config_path: Some(path),
            }))
        }),
    )
}

#[test]
fn edit_rules_restores_and_focuses_an_open_window_once() {
    use eframe::App as _;
    use egui_kittest::{kittest::Queryable, Harness};

    let dir = tempfile::tempdir_in(".").unwrap();
    let path = dir.path().join("mippr.toml");
    let screen = Screen::open(
        &path,
        false,
        Available::ALL,
        Box::new(worker(dir.path(), &path)),
    );
    let window = Window {
        screen,
        icon: Arc::default(),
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
        .with_size([760., 720.])
        .with_context_setup(|ctx| {
            ctx.set_embed_viewports(false);
            look::apply(ctx);
        })
        .build_ui_state(move |ui, app: &mut Window| app.ui(ui, &mut frame), window);
    let id = ViewportId::from_hash_of("rules");
    h.get_by_label("Edit rules (5)").click();
    h.run();
    assert_eq!(
        h.output().viewport_output[&id].builder.inner_size,
        Some(egui::vec2(1040., 820.))
    );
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
