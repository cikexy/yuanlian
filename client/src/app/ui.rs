use super::*;

use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Id, Label,
    Layout, Margin, Order, RichText, Sense, Stroke, StrokeKind, TextStyle, TopBottomPanel, Ui,
};

mod dashboard;
mod navigation;
mod devices;
mod history;
mod session;
mod settings;

use crate::control::Status as ControlStatus;
use crate::host_config::Config;
use crate::host_state::Runtime;

pub fn configure_style(ctx: &Context) {
    ctx.set_theme(egui::Theme::Light);
    let mut visuals = egui::Visuals::light();
    visuals.override_text_color = Some(TEXT);
    visuals.window_fill = CARD;
    visuals.panel_fill = BG;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = BG;
    visuals.selection.bg_fill = Color32::from_rgb(206, 224, 255);
    visuals.selection.stroke = Stroke::new(1.5_f32, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.weak_bg_fill = CARD;
    visuals.widgets.inactive.bg_fill = TOPBAR_BG;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(228, 237, 255);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open = visuals.widgets.hovered;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(11.0, 6.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.text_edit_width = 200.0;
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(24.0)),
            (TextStyle::Body, FontId::proportional(14.5)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
    });
}

pub fn host_status(rt: &Runtime) -> (&'static str, Color32) {
    match if rt.online {
        "online"
    } else {
        rt.status.as_str()
    } {
        "online" => ("在线", OK),
        "connecting" => ("正在连接中继…", WARN),
        "starting" => ("正在启动…", WARN),
        _ => ("中继未连接", DANGER),
    }
}

pub(super) fn brand_mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size * 0.5, ACCENT);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "远",
        FontId::proportional(size * 0.5),
        ON_ACCENT,
    );
}

pub(super) fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

pub(super) fn topbar_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).color(TEXT))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(8)
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

pub(super) fn primary_button(ui: &mut Ui, label: &str, height: f32) -> egui::Response {
    let width = ui.available_width();
    ui.add_sized(
        Vec2::new(width, height),
        Button::new(RichText::new(label).size(15.0).strong().color(ON_ACCENT))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(11),
    )
}

pub(super) fn secondary_button(ui: &mut Ui, label: &str, height: f32) -> egui::Response {
    let width = ui.available_width();
    ui.add_sized(
        Vec2::new(width, height),
        Button::new(RichText::new(label).size(14.0).color(TEXT))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(10),
    )
}

pub(super) fn error_banner(ui: &mut Ui, text: &str) {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(248, 113, 113, 22))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(248, 113, 113, 90)))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(12.5).color(DANGER)).wrap());
        });
}


pub(super) fn screenshot_job_from_env() -> Option<ScreenshotJob> {
    let path = std::env::var_os("YUANLIAN_SCREENSHOT")?;
    let delay_ms = std::env::var("YUANLIAN_SCREENSHOT_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1500);
    let exit_after = std::env::var("YUANLIAN_SCREENSHOT_EXIT").is_ok_and(|value| value == "1");
    Some(ScreenshotJob {
        path: std::path::PathBuf::from(path),
        due: Instant::now() + Duration::from_millis(delay_ms),
        requested: false,
        saved: false,
        exit_after,
    })
}

fn run_screenshot_job(ctx: &Context, job: &mut ScreenshotJob) -> bool {
    if job.saved {
        return false;
    }
    let image = ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(image) = image {
        let [width, height] = image.size;
        let rgba = image.as_raw();
        let saved = image::save_buffer_with_format(
            &job.path,
            rgba,
            width as u32,
            height as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        );
        match saved {
            Ok(()) => eprintln!("[debug] screenshot saved: {} ({width}x{height})", job.path.display()),
            Err(error) => eprintln!("[debug] failed to save screenshot: {error}"),
        }
        job.saved = true;
        return job.exit_after;
    }
    if !job.requested && Instant::now() >= job.due {
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        job.requested = true;
    }
    if job.requested {
        ctx.request_repaint_after(Duration::from_millis(30));
    } else {
        ctx.request_repaint_after(job.due.saturating_duration_since(Instant::now()));
    }
    false
}

impl App {
    pub(super) fn handle_session_input(&mut self, ctx: &Context, blocked: bool, platform: &str) {
        if blocked {
            if !self.input.is_empty() {
                let mut out = Vec::new();
                self.input.release_all(&mut out);
                self.send_msgs(&out);
            }
            return;
        }
        let (events, current_mods, current_focus, hover_pos) = ctx.input(|i| {
            (
                i.events.clone(),
                Mods::from_egui(&i.modifiers).for_peer(cfg!(target_os = "macos"), platform),
                i.focused,
                i.pointer.hover_pos(),
            )
        });

        let mut out: Vec<String> = Vec::new();
        if !current_focus {
            self.remote_copy = None;
            if !self.input.is_empty() {
                self.input.release_all(&mut out);
                self.send_msgs(&out);
            }
            return;
        }

        // Clicking the remote screen takes keyboard focus away from the "send text" box.
        let stage = self.stage_rect;
        if self.text_focus {
            let clicked_stage = events.iter().any(|event| match event {
                egui::Event::PointerButton { pos, pressed: true, .. } => {
                    stage.is_some_and(|rect| rect.contains(*pos))
                }
                _ => false,
            });
            if clicked_stage {
                self.text_focus = false;
                ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
            }
        }

        for event in &events {
            match event {
                egui::Event::PointerMoved(pos) => {
                    if let Some(rect) = stage {
                        if rect.contains(*pos) {
                            let (x, y) = normalize_in(rect, *pos);
                            self.input.mouse_move(x, y, &mut out);
                        }
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let Some(name) = button_name(*button) else { continue; };
                    let inside = stage.is_some_and(|rect| rect.contains(*pos));
                    if *pressed {
                        if let Some(rect) = stage {
                            if inside {
                                let (x, y) = normalize_in(rect, *pos);
                                self.input.mouse_move(x, y, &mut out);
                                self.input.mouse_down(name, &mut out);
                                continue;
                            }
                        }
                        // Clicking the toolbar (or letterbox) must not leave remote keys held.
                        self.input.release_all(&mut out);
                    } else if self.input.has_button(name) {
                        if let Some(rect) = stage {
                            let (x, y) = normalize_in(rect, *pos);
                            self.input.mouse_move(x, y, &mut out);
                        }
                        self.input.mouse_up(name, &mut out);
                    }
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    if let (Some(rect), Some(pos)) = (stage, hover_pos) {
                        if rect.contains(pos) {
                            let (dx, dy) = input::wheel_delta(*unit, *delta);
                            self.input.wheel(dx, dy, &mut out);
                        }
                    }
                }
                egui::Event::Key { key, physical_key, pressed, repeat, modifiers } => {
                    if self.text_focus {
                        continue;
                    }
                    // Modifier changes arrive as their own events; mirror them before the key itself.
                    self.input.sync_modifiers(Mods::from_egui(modifiers).for_peer(cfg!(target_os = "macos"), platform), &mut out);
                    if *repeat {
                        continue;
                    }
                    let code = (*physical_key)
                        .and_then(code_for_key)
                        .or_else(|| code_for_key(*key));
                    if let Some(code) = code {
                        // An image on the clipboard produces no egui Event::Paste
                        // (only text does). Send the local screenshot right before
                        // the paste keystroke so the remote paste uses fresh data.
                        let primary = modifiers.command || modifiers.mac_cmd || modifiers.ctrl;
                        if *pressed && !*repeat && code == "KeyV" && primary {
                            let sync_image = self.shared.lock().unwrap_or_else(|e| e.into_inner()).clipboard_enabled;
                            if sync_image {
                                if let Some(frame) = crate::clipboard::local_image_frame() {
                                    self.send_binary(frame);
                                }
                            }
                        }
                        if *pressed {
                            self.input.key_down(code, &mut out);
                        } else {
                            self.input.key_up(code, &mut out);
                        }
                    }
                }
                egui::Event::Copy | egui::Event::Cut if !self.text_focus => {
                    let code = if matches!(event, egui::Event::Cut) { "KeyX" } else { "KeyC" };
                    self.input.clipboard_shortcut(code, platform == "macos", &mut out);
                    self.remote_copy = Some(Instant::now());
                }
                egui::Event::Paste(text) if !self.text_focus => {
                    // A rapid copy/paste within the remote desktop can beat the return trip.
                    let just_copied = self.remote_copy.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
                    if !just_copied && self.shared.lock().unwrap_or_else(|e| e.into_inner()).clipboard_enabled {
                        if crate::clipboard::sanitize_clipboard_text(text).is_none() {
                            self.toast("仅支持粘贴最多 32768 个字符的纯文本", true);
                            continue;
                        }
                        out.push(crate::clipboard::clipboard_message(text));
                    }
                    self.input.clipboard_shortcut("KeyV", platform == "macos", &mut out);
                }
                _ => {}
            }
        }

        if !self.text_focus {
            self.input.sync_modifiers(current_mods, &mut out);
        }
        if !out.is_empty() {
            self.send_msgs(&out);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let (status, frame_gen, rtt, audio_active) = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (guard.status.clone(), guard.frame_gen, guard.rtt_ms, guard.audio_active)
        };
        let connected = status.is_connected();

        let host_rt = self.host.runtime.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let host_cfg = self.host.config_snapshot();
        let host_pending = host_rt.pending_approval.is_some();

        self.poll_monitors();
        if let Some((_, _, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            }
        }

        if let Some(fullscreen) = ctx.input(|i| i.viewport().fullscreen) {
            self.fullscreen = fullscreen;
        }

        // Leaving the connected state (disconnect, error, peer gone): release everything remote.
        if self.was_connected && !connected {
            let mut out = Vec::new();
            self.input.release_all(&mut out);
            self.send_msgs(&out);
            self.input.reset();
            self.text_focus = false;
            self.text_input.clear();
            self.reset_metrics();
            ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
        }
        self.was_connected = connected;

        if matches!(status, ControlStatus::Idle) {
            self.conn = None;
            self.texture = None;
            self.stage_rect = None;
            self.frame_gen_seen = frame_gen;
        }

        if connected {
            if frame_gen != self.frame_gen_seen {
                let frame = {
                    let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.frame.clone()
                };
                if let Some(frame) = frame {
                    self.apply_frame(ctx, frame);
                }
                self.frame_gen_seen = frame_gen;
            }
            self.update_fps();
            if let ControlStatus::Connected { platform, .. } = &status {
                self.handle_session_input(ctx, host_pending || self.view_only || self.show_control_center, platform);
                let (clipboard_error, audio_error) = {
                    let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    (std::mem::take(&mut guard.clipboard_error), guard.audio_error.clone())
                };
                if clipboard_error { self.toast("剪贴板写入失败，请关闭占用剪贴板的程序后重试", true); }
                if let Some(error) = audio_error {
                    if self.audio_error_shown.as_deref() != Some(error.as_str()) {
                        self.toast(format!("无法播放远程声音：{error}"), true);
                        self.audio_error_shown = Some(error);
                    }
                }
            }
        }

        match &status {
            ControlStatus::Idle => {
                self.ui_top_bar(ctx, &host_rt, &host_cfg);
                match self.tab {
                    HomeTab::Remote => self.ui_dashboard(ctx, &host_rt, &host_cfg),
                    HomeTab::Devices => self.ui_devices_tab(ctx, &host_rt, &host_cfg),
                    HomeTab::History => self.ui_history_tab(ctx, &host_rt, &host_cfg),
                    HomeTab::Settings => self.ui_settings_tab(ctx, &host_rt, &host_cfg),
                }
            }
            _ => self.ui_session(ctx, &status, rtt, audio_active, &host_rt, &host_cfg),
        }
        self.ui_about_window(ctx);
        self.ui_toast_overlay(ctx);

        if matches!(status, ControlStatus::Idle) {
            // Poll the host runtime (online state, approvals, logs) a few times per second.
            ctx.request_repaint_after(Duration::from_millis(120));
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        if let Some(job) = &mut self.screenshot {
            if run_screenshot_job(ctx, job) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

impl App {
    pub(super) fn ui_toast_overlay(&mut self, ctx: &Context) {
        let Some((text, is_error, at)) = &self.toast else { return; };
        if at.elapsed() > Duration::from_secs(4) {
            self.toast = None;
            return;
        }
        let (fg, fill, border) = if *is_error {
            (
                Color32::from_rgb(252, 165, 165),
                Color32::from_rgba_unmultiplied(58, 24, 32, 245),
                Color32::from_rgba_unmultiplied(248, 113, 113, 140),
            )
        } else {
            (
                Color32::from_rgb(153, 246, 228),
                Color32::from_rgba_unmultiplied(10, 34, 38, 245),
                Color32::from_rgba_unmultiplied(45, 212, 191, 130),
            )
        };
        egui::Area::new(Id::new("app_toast"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -68.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(RichText::new(text.as_str()).size(12.5).color(fg)).wrap(),
                        );
                    });
            });
    }
}

impl App {
    fn ui_about_window(&mut self, ctx: &Context) {
        if !self.show_about {
            return;
        }
        let cfg = self.host.config_snapshot();
        let mut open = true;
        egui::Window::new("关于远联 YuanLian")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.horizontal(|ui| {
                    brand_mark(ui, 38.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("远联 YuanLian").size(18.0).strong().color(TEXT));
                        ui.label(
                            RichText::new(format!("版本 v{} · {}", env!("CARGO_PKG_VERSION"), crate::host_config::platform_name()))
                                .size(11.5)
                                .color(DIM),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.add(
                    Label::new(
                        RichText::new("跨平台原生远程桌面：同一个客户端既能接受别人的远程协助，也能远程控制另一台电脑。无需注册登录，通过你自己的服务器中继连接。")
                            .size(12.5)
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(RichText::new(format!("本机设备：{}（{}）", cfg.id.as_deref().map(protocol::format_device_id).unwrap_or_else(|| "等待分配".to_string()), cfg.name)).size(12.0).color(TEXT));
                ui.label(RichText::new(format!("中继服务器：{}", cfg.server)).size(12.0).color(MUTED));
                ui.label(RichText::new(format!("配置目录：{}", self.host.config_path.parent().map(|p| p.display().to_string()).unwrap_or_default())).size(11.5).color(DIM));
                ui.label(RichText::new(format!("连接记录：{}", self.host.history.path().display())).size(11.5).color(DIM));
                ui.add_space(8.0);
                ui.label(RichText::new("功能：远程桌面控制 · 系统声音 · 双向文本剪贴板 · 自定义密码 · 4K/120 fps · 连接记录与设备列表 · 开机自启 · 人工确认 · 仅观看模式").size(11.5).color(MUTED));
                ui.add_space(10.0);
                if primary_button(ui, "关闭", 36.0).clicked() {
                    self.show_about = false;
                }
            });
        if !open {
            self.show_about = false;
        }
    }
}

/// Fits `image` inside `stage` preserving aspect ratio (CSS `object-fit: contain`).
pub fn fit_contain(stage: Rect, image: Vec2) -> Rect {
    if image.x <= 0.0 || image.y <= 0.0 || stage.width() <= 0.0 || stage.height() <= 0.0 {
        return stage;
    }
    let scale = (stage.width() / image.x).min(stage.height() / image.y);
    let size = image * scale;
    Rect::from_center_size(stage.center(), size)
}

/// Maps a pointer position inside the drawn image to normalized [0, 1] remote coordinates.
pub fn normalize_in(rect: Rect, pos: Pos2) -> (f32, f32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return (0.0, 0.0);
    }
    let x = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
    let y = ((pos.y - rect.min.y) / rect.height()).clamp(0.0, 1.0);
    (x, y)
}

pub fn button_name(button: egui::PointerButton) -> Option<&'static str> {
    Some(match button {
        egui::PointerButton::Primary => "left",
        egui::PointerButton::Secondary => "right",
        egui::PointerButton::Middle => "middle",
        egui::PointerButton::Extra1 => "back",
        egui::PointerButton::Extra2 => "forward",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn fits_wide_image_with_letterbox_top_and_bottom() {
        let stage = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(1000.0, 600.0));
        let rect = fit_contain(stage, Vec2::new(1600.0, 900.0));
        assert!(approx(rect.width(), 1000.0));
        assert!(approx(rect.height(), 562.5));
        assert!(approx(rect.center().x, 500.0));
        assert!(approx(rect.center().y, 300.0));
        assert!(approx(rect.min.y, 18.75));
    }

    #[test]
    fn fits_tall_image_with_pillarbox() {
        let stage = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(800.0, 800.0));
        let rect = fit_contain(stage, Vec2::new(400.0, 800.0));
        assert!(approx(rect.width(), 400.0));
        assert!(approx(rect.height(), 800.0));
        assert!(approx(rect.center().x, 410.0));
        assert!(approx(rect.center().y, 420.0));
    }

    #[test]
    fn normalizes_pointer_into_drawn_image() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(800.0, 450.0));
        assert_eq!(normalize_in(rect, Pos2::new(100.0, 50.0)), (0.0, 0.0));
        assert_eq!(normalize_in(rect, Pos2::new(500.0, 275.0)), (0.5, 0.5));
        assert_eq!(normalize_in(rect, Pos2::new(900.0, 500.0)), (1.0, 1.0));
        assert_eq!(normalize_in(rect, Pos2::new(1200.0, 0.0)), (1.0, 0.0));
    }

    #[test]
    fn maps_mouse_buttons() {
        assert_eq!(button_name(egui::PointerButton::Primary), Some("left"));
        assert_eq!(button_name(egui::PointerButton::Secondary), Some("right"));
        assert_eq!(button_name(egui::PointerButton::Middle), Some("middle"));
        assert_eq!(button_name(egui::PointerButton::Extra1), Some("back"));
        assert_eq!(button_name(egui::PointerButton::Extra2), Some("forward"));
    }
}
