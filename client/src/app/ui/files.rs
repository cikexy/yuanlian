use super::dashboard::{fmt_bytes, small_primary, small_secondary};
use super::*;
use crate::transfer::{Endpoint, receive_dir};

impl WindowUi {
    pub(super) fn ui_files(&mut self, ctx: &Context, endpoint: Option<&Endpoint>, can_send: bool) {
        let Some(files) = endpoint else {
            self.file_picker = None;
            self.files_open = false;
            self.file_path.clear();
            return;
        };
        let state = files.status();
        self.files_open |= state.pending.is_some();
        if !self.files_open {
            return;
        }
        if let Some(rx) = &self.file_picker {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Ok(path) => {
                    if let Some(path) = path {
                        self.file_path = path;
                    }
                    self.file_picker = None;
                }
                Err(TryRecvError::Disconnected) => self.file_picker = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if !state.active && can_send {
            if let Some(path) =
                ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
            {
                self.file_path = path.display().to_string();
            }
        }
        let mut open = true;
        egui::Window::new("文件传输")
            .id(Id::new(("files", ctx.viewport_id())))
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.set_width(410.0_f32.min(ctx.screen_rect().width() - 56.0).max(160.0));
                ui.add_space(6.);
                if !state.name.is_empty() {
                    ui.add(
                        Label::new(
                            RichText::new(format!("{}  ·  {}", state.name, fmt_bytes(state.total)))
                                .strong(),
                        )
                        .wrap(),
                    );
                }
                if !state.message.is_empty() {
                    ui.add(Label::new(&state.message).wrap());
                    ui.add_space(6.);
                }
                if let Some(id) = state.pending {
                    ui.add(Label::new(format!("保存到 {}", receive_dir().display())).wrap());
                    ui.add_space(10.);
                    ui.horizontal(|ui| {
                        if small_primary(ui, "接收并保存").clicked() {
                            files.accept(id);
                        }
                        if small_secondary(ui, "拒绝").clicked() {
                            files.cancel();
                        }
                    });
                } else if state.active {
                    ui.add(
                        egui::ProgressBar::new(state.done as f32 / state.total.max(1) as f32)
                            .show_percentage(),
                    );
                    ui.add_space(6.);
                    if small_secondary(ui, "取消传输").clicked() {
                        files.cancel();
                    }
                } else if can_send {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.file_path)
                            .hint_text("拖入一个文件，或粘贴文件完整路径")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        #[cfg(any(windows, target_os = "macos"))]
                        ui.add_enabled_ui(self.file_picker.is_none(), |ui| {
                            if small_secondary(ui, "选择文件").clicked() {
                                let (tx, rx) = std::sync::mpsc::channel();
                                self.file_picker = Some(rx);
                                std::thread::spawn(move || {
                                    let _ = tx.send(choose_file());
                                });
                            }
                        });
                        ui.add_enabled_ui(
                            self.file_picker.is_none() && !self.file_path.trim().is_empty(),
                            |ui| {
                                if small_primary(ui, "发送文件").clicked() {
                                    let path = self.file_path.trim().trim_matches('"');
                                    if files.send(path.into()) {
                                        self.file_path.clear();
                                    } else {
                                        self.toast("文件通道已关闭，请重新连接", true);
                                    }
                                }
                            },
                        );
                        ui.label(
                            RichText::new("需对方确认 · 最大 8 GiB")
                                .size(12.)
                                .color(MUTED),
                        );
                    });
                }
                ui.add_space(6.);
            });
        if !open {
            if state.pending.is_some() {
                files.cancel();
            }
            self.file_picker = None;
            self.files_open = false;
            self.file_path.clear();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
}

#[cfg(windows)]
fn choose_file() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW,
    };
    let mut path = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    // The dialog owns its event loop and writes only into this live buffer.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    String::from_utf16(&path[..path.iter().position(|&x| x == 0)?]).ok()
}

#[cfg(target_os = "macos")]
fn choose_file() -> Option<String> {
    let result = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "POSIX path of (choose file with prompt \"选择要发送的文件\")",
        ])
        .output()
        .ok()?;
    if !result.status.success() {
        return None;
    }
    Some(
        String::from_utf8(result.stdout)
            .ok()?
            .trim_end_matches('\n')
            .to_string(),
    )
}
