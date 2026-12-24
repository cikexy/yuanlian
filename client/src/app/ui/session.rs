use super::*;

use eframe::egui::{
    Align, Align2, Button, CentralPanel, Color32, FontId, Frame, Id, Label, Layout, Margin, Order,
    Rect, RichText, Sense, Spinner, Stroke, TextEdit, TopBottomPanel, Ui,
};

use crate::host_config::Config;
use crate::host_state::Runtime;
use crate::protocol;

impl App {
    pub(super) fn ui_session(
        &mut self,
        ctx: &Context,
        status: &Status,
        rtt: Option<u32>,
        audio_active: bool,
        host_rt: &Runtime,
        _host_cfg: &Config,
    ) {
        let connected = status.is_connected();
        let (peer_name, platform) = match status {
            Status::Connected { peer_name, platform } => (peer_name.as_str(), platform.as_str()),
            Status::Connecting { .. } => ("正在建立会话", ""),
            Status::Error { .. } => ("会话未建立", ""),
            Status::Idle => ("", ""),
        };
        let platform_label = protocol::platform_label(platform);
        let dot_color = match status {
            Status::Connected { .. } => OK,
            Status::Connecting { .. } => WARN,
            Status::Error { .. } => DANGER,
            Status::Idle => DIM,
        };

        let resolution = self
            .texture
            .as_ref()
            .map(|t| {
                let [w, h] = t.size();
                format!("{w}×{h}")
            })
            .unwrap_or_else(|| "—".to_string());
        let rtt_text = rtt.map(|v| format!("{v} ms")).unwrap_or_else(|| "—".to_string());
        let fps_text = if connected {
            format!("{:.0}", self.fps.round())
        } else {
            "—".to_string()
        };

        let mut disconnect_clicked = false;
        let mut toggle_fullscreen = false;
        let audio_muted = self.shared.lock().unwrap_or_else(|e| e.into_inner()).audio_muted;
        let clipboard_status = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (guard.clipboard_enabled, guard.clipboard_error)
        };
        let mut toggle_mute = false;
        let mut toggle_center = false;

        TopBottomPanel::top("session_top_bar")
            .frame(
                Frame::NONE
                    .fill(TOPBAR_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, dot_color);
                    ui.label(title(peer_name, 14.5));
                    if !platform_label.is_empty() {
                        Frame::NONE
                            .fill(BG)
                            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                            .corner_radius(9)
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(RichText::new(platform_label).size(11.0).color(MUTED));
                            });
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if connected {
                            let disconnect = ui.add(
                                Button::new(RichText::new("断开").size(13.0).color(RED_LIGHT))
                                    .fill(Color32::from_rgb(255, 245, 245))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(251, 211, 211)))
                                    .corner_radius(9)
                                    .min_size(Vec2::new(54.0, 30.0)),
                            );
                            if disconnect.clicked() {
                                disconnect_clicked = true;
                            }

                            let center_label = if self.show_control_center { "收起控制中心" } else { "控制中心" };
                            if topbar_button(ui, center_label).clicked() {
                                toggle_center = true;
                            }
                        }

                        let fs_label = if self.fullscreen { "退出全屏" } else { "全屏" };
                        if topbar_button(ui, fs_label).clicked() {
                            toggle_fullscreen = true;
                        }

                        if connected && audio_active {
                            let mute_label = if audio_muted { "恢复声音" } else { "静音" };
                            if topbar_button(ui, mute_label).clicked() {
                                toggle_mute = true;
                            }
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        if connected {
                            topbar_metric(ui, "分辨率", &resolution);
                            topbar_metric(ui, "FPS", &fps_text);
                            topbar_metric(ui, "RTT", &rtt_text);
                            if audio_active {
                                topbar_metric(ui, "声音", if audio_muted { "已静音" } else { "播放中" });
                            }
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);

                            let send_id = send_text_id();
                            let mut send_clicked = ui
                                .add(
                                    Button::new(RichText::new("发送").size(13.0).color(ON_ACCENT))
                                        .fill(ACCENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(8)
                                        .min_size(Vec2::new(48.0, 30.0)),
                                )
                                .clicked();
                            let edit = ui.add(
                                TextEdit::singleline(&mut self.text_input)
                                    .id(send_id)
                                    .hint_text("发送文字到远程…")
                                    .desired_width(170.0)
                                    .char_limit(MAX_TEXT_INPUT)
                                    .margin(Margin::symmetric(10, 7)),
                            );
                            self.text_focus = edit.has_focus();
                            let enter = edit.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if enter {
                                send_clicked = true;
                            }
                            if edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                ui.memory_mut(|m| m.surrender_focus(send_id));
                                self.text_focus = false;
                            }
                            if send_clicked {
                                self.send_text();
                                ui.memory_mut(|m| m.request_focus(send_id));
                                self.text_focus = true;
                            }
                        } else {
                            self.text_focus = false;
                        }
                    });
                });
            });

        if toggle_center {
            self.show_control_center = !self.show_control_center;
        }
        if toggle_mute {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.audio_muted = !audio_muted;
        }

        if self.show_control_center && connected {
            let mut close_center = false;
            egui::Area::new(Id::new("session_control_center"))
                .order(Order::Foreground)
                .anchor(Align2::RIGHT_TOP, Vec2::new(-16.0, 54.0))
                .movable(false)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(12)
                        .inner_margin(Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_width(268.0);
                            ui.horizontal(|ui| {
                                ui.label(title("控制中心", 15.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("关闭").clicked() {
                                        close_center = true;
                                    }
                                });
                            });
                            ui.separator();
                            let mut full = self.fullscreen;
                            if ui.checkbox(&mut full, "全屏显示").changed() {
                                self.fullscreen = full;
                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(full));
                            }
                            let (mut muted, remote_audio_error) = {
                                let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                                (guard.audio_muted, guard.audio_remote_error.clone())
                            };
                            let audio_label = if audio_active {
                                "静音远程声音"
                            } else if remote_audio_error.is_some() {
                                "对方未共享系统声音"
                            } else {
                                "未收到远程声音"
                            };
                            let mut audio_box = ui.add_enabled(
                                audio_active,
                                egui::Checkbox::new(&mut muted, audio_label),
                            );
                            if let Some(reason) = remote_audio_error.filter(|reason| !reason.is_empty()) {
                                audio_box = audio_box.on_disabled_hover_text(format!("对方未能共享系统声音：{reason}"));
                            }
                            if audio_box.changed() {
                                self.shared.lock().unwrap_or_else(|e| e.into_inner()).audio_muted = muted;
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("剪贴板同步").size(13.5).color(TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (label, color) = if clipboard_status.1 {
                                        ("写入失败", DANGER)
                                    } else if clipboard_status.0 {
                                        ("已开启", OK)
                                    } else {
                                        ("已关闭", DIM)
                                    };
                                    ui.label(RichText::new(label).size(12.0).color(color));
                                });
                            });
                            ui.add(
                                Label::new(
                                    RichText::new("会话中可直接用 Cmd/Ctrl+C、C、X、V 操作远端；同步文字与截图，文字最多 32768 个字符。")
                                        .size(11.0)
                                        .color(DIM),
                                )
                                .wrap(),
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if ui.button("发送文字").clicked() {
                                    ctx.memory_mut(|m| m.request_focus(send_text_id()));
                                    self.show_control_center = false;
                                }
                                if ui.button("断开连接").clicked() {
                                    disconnect_clicked = true;
                                }
                            });
                        });
                });
            if close_center {
                self.show_control_center = false;
            }
        }

        if disconnect_clicked {
            self.leave_session(ctx, true, true);
            return;
        }
        if toggle_fullscreen {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
        }

        let mut overlay_action = OverlayAction::None;

        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                let stage = ui.available_rect_before_wrap();
                if stage.width() <= 1.0 || stage.height() <= 1.0 {
                    self.stage_rect = None;
                    return;
                }
                ui.allocate_rect(stage, Sense::hover());
                ui.painter().rect_filled(stage, 0.0, STAGE_BG);

                // Paint the remote frame, letterboxed ("contain") inside the stage.
                let image = if connected {
                    self.texture.as_ref().and_then(|texture| {
                        let size = texture.size_vec2();
                        if size.x <= 0.0 || size.y <= 0.0 {
                            return None;
                        }
                        Some((texture.id(), fit_contain(stage, size)))
                    })
                } else {
                    None
                };

                if let Some((texture_id, rect)) = image {
                    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                    ui.painter().image(texture_id, rect, uv, Color32::WHITE);
                    self.stage_rect = Some(rect);
                } else {
                    self.stage_rect = None;
                }

                // Dim the stage and show a centered card for connecting / error states.
                match status {
                    Status::Connecting { title, detail } => {
                        dim_stage(ui, stage);
                        overlay_action = overlay(ctx, OverlayKind::Connecting, title, detail, false);
                    }
                    Status::Error { title, detail } => {
                        dim_stage(ui, stage);
                        overlay_action = overlay(ctx, OverlayKind::Error, title, detail, true);
                    }
                    Status::Connected { .. } if self.texture.is_none() => {
                        dim_stage(ui, stage);
                        overlay_action = overlay(
                            ctx,
                            OverlayKind::Connecting,
                            "正在接收远程画面…",
                            "已建立会话，正在等待对方的第一帧画面",
                            false,
                        );
                    }
                    _ => {}
                }
            });

        // A subtle hint while connected (hidden while the pointer is over the remote screen).
        if let (true, Some(rect)) = (connected, self.stage_rect) {
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let over_screen = hover_pos.is_some_and(|pos| rect.contains(pos));
            if !over_screen {
                let hint = if self.text_focus {
                    "正在输入要发送的文字 · 点击画面返回远程键鼠控制"
                } else {
                    "点击画面即可操作远程键鼠 · Cmd/Ctrl+C、V 等快捷键会转发到对方"
                };
                egui::Area::new(Id::new("stage_hint"))
                    .order(Order::Foreground)
                    .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -22.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                            .corner_radius(14)
                            .inner_margin(Margin::symmetric(14, 7))
                            .show(ui, |ui| {
                                ui.label(RichText::new(hint).size(12.0).color(MUTED));
                            });
                    });
            }
        }

        // An incoming request for THIS computer can arrive while we are controlling another one.
        self.ui_pending_overlay(ctx, host_rt);

        match overlay_action {
            OverlayAction::None => {}
            OverlayAction::Cancel => self.leave_session(ctx, false, true),
            OverlayAction::Retry => self.begin_connect(ctx),
            OverlayAction::Back => self.leave_session(ctx, false, true),
        }
    }
}

fn topbar_metric(ui: &mut Ui, name: &str, value: &str) {
    ui.label(RichText::new(value).size(12.0).strong().color(TEXT));
    ui.label(RichText::new(name).size(11.5).color(DIM));
    ui.add_space(2.0);
}

pub(super) enum OverlayKind {
    Connecting,
    Error,
}

pub(super) fn dim_stage(ui: &Ui, stage: Rect) {
    ui.painter()
        .rect_filled(stage, 0.0, Color32::from_rgba_unmultiplied(4, 8, 16, 185));
}

pub(super) fn overlay(
    ctx: &Context,
    kind: OverlayKind,
    title: &str,
    detail: &str,
    can_retry: bool,
) -> OverlayAction {
    let mut action = OverlayAction::None;
    egui::Area::new(Id::new("session_overlay"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, 22.0))
        .movable(false)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(28, 24))
                .show(ui, |ui| {
                    ui.set_width(360.0);
                    ui.vertical_centered(|ui| {
                        match kind {
                            OverlayKind::Connecting => {
                                ui.add(Spinner::new().size(30.0).color(ACCENT));
                            }
                            OverlayKind::Error => {
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                                let painter = ui.painter();
                                painter.circle_filled(
                                    rect.center(),
                                    21.0,
                                    Color32::from_rgba_unmultiplied(248, 113, 113, 40),
                                );
                                painter.circle_stroke(
                                    rect.center(),
                                    21.0,
                                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(248, 113, 113, 140)),
                                );
                                painter.text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    "!",
                                    FontId::proportional(22.0),
                                    DANGER,
                                );
                            }
                        }
                        ui.add_space(10.0);
                        ui.add(Label::new(RichText::new(title).size(18.0).strong().color(TEXT)).wrap());
                        ui.add_space(2.0);
                        ui.add(Label::new(RichText::new(detail).size(13.0).color(MUTED)).wrap());
                        ui.add_space(14.0);
                        match kind {
                            OverlayKind::Connecting => {
                                if secondary_button(ui, "取消连接", 38.0).clicked() {
                                    action = OverlayAction::Cancel;
                                }
                            }
                            OverlayKind::Error => {
                                if can_retry && primary_button(ui, "重新连接", 40.0).clicked() {
                                    action = OverlayAction::Retry;
                                }
                                ui.add_space(4.0);
                                if secondary_button(ui, "返回", 38.0).clicked() {
                                    action = OverlayAction::Back;
                                }
                            }
                        }
                    });
                });
        });
    action
}
