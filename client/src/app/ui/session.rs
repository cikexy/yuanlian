use super::*;

use eframe::egui::{
    Align2, CentralPanel, Color32, FontId, Frame, Id, Label, Margin, Order, Rect, RichText, Sense,
    Spinner, Stroke, Ui,
};

use crate::host_config::Config;
use crate::host_state::Runtime;

// On Linux the transparent viewport supplies the shape. Windows and macOS
// use compositor-managed corners, including native maximize transitions.
pub(super) fn session_corners(ctx: &Context, top: bool) -> egui::CornerRadius {
    let square = ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false));
    let radius = if cfg!(target_os = "linux") && !square { 10 } else { 0 };
    let (upper, lower) = if top { (radius, 0) } else { (0, radius) };
    egui::CornerRadius { nw: upper, ne: upper, sw: lower, se: lower }
}

fn picture_rect(stage: Rect, image: Vec2, fullscreen: bool) -> Rect {
    if fullscreen { stage } else { fit_contain(stage, image) }
}

#[test]
fn fullscreen_maps_the_entire_desktop_even_on_ultrawide_monitors() {
    let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(3440.,1440.));
    let size = Vec2::new(1920.,1080.);
    assert!(picture_rect(stage, size, false).left() > 0.);
    let full = picture_rect(stage, size, true);
    assert_eq!(full, stage);
    assert_eq!(normalize_in(full, stage.min), (0.,0.));
    assert_eq!(normalize_in(full, stage.center()), (0.5,0.5));
    assert_eq!(normalize_in(full, stage.max), (1.,1.));
}

impl SessionWindow {
    pub(super) fn ui_session(
        &mut self,
        ctx: &Context,
        status: &Status,
        rtt: Option<u32>,
        audio_active: bool,
        host_rt: &Runtime,
        host_cfg: &Config,
    ) {
        let connected = status.is_connected();
        session_resize_handles(ctx, connected && !self.fullscreen);
        let resolution = self
            .texture
            .as_ref()
            .map(|t| {
                let [w, h] = t.size();
                format!("{w}×{h}")
            })
            .or_else(|| self.renderer.picture.as_ref().map(|p| format!("{}×{}",p.w,p.h)))
            .unwrap_or_else(|| "—".to_string());
        let fps_text = if connected {
            format!("{:.0}", self.fps.round())
        } else {
            "—".to_string()
        };

        let closing = self.ui_session_bar(
            ctx,
            status,
            rtt,
            audio_active,
            &resolution,
            &fps_text,
            host_cfg,
        );

        // Paint the last complete frame before the compositor hides the window.
        let mut overlay_action = OverlayAction::None;

        CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let stage = ui.available_rect_before_wrap();
                if stage.width() <= 1.0 || stage.height() <= 1.0 {
                    self.stage_rect = None;
                    return;
                }
                if self.terminal.visible && connected && !closing {
                    self.stage_rect = None;
                    let active = !self.show_control_center && !self.show_net_stats && host_rt.pending_approval.is_none();
                    self.terminal.show(ui, active, host_cfg);
                    return;
                }
                ui.allocate_rect(stage, Sense::hover());
                ui.painter().rect_filled(stage, session_corners(ctx, false), STAGE_BG);

                if connected && self.shared.lock().unwrap_or_else(|e|e.into_inner()).desktop_paused {
                    self.stage_rect=None;
                    ui.painter().text(stage.center()-egui::vec2(0.,20.),Align2::CENTER_CENTER,"对方的桌面已暂停", FontId::proportional(20.),Color32::WHITE);
                    ui.painter().text(stage.center()+egui::vec2(0.,15.),Align2::CENTER_CENTER,"请在对方电脑上解锁或完成系统确认，随后会自动恢复。",FontId::proportional(14.),Color32::LIGHT_GRAY);
                    return;
                }
                // Render and map input against the same rect for both decoders.
                let image = if connected {
                    self.texture.as_ref().and_then(|texture| {
                        let size = texture.size_vec2();
                        if size.x <= 0.0 || size.y <= 0.0 {
                            return None;
                        }
                        Some((texture.id(), picture_rect(stage, size, self.fullscreen)))
                    })
                } else {
                    None
                };

                if let Some(p) = self.renderer.picture.as_ref().filter(|_| connected) {
                    let rect = picture_rect(stage, Vec2::new(p.w as f32,p.h as f32), self.fullscreen);
                    self.renderer.paint(ui,rect,closing || self.closed);
                    self.stage_rect=Some(rect);
                } else if let Some((texture_id, rect)) = image {
                    let radius = if rect.bottom() >= stage.bottom() - 0.5 {
                        session_corners(ctx, false)
                    } else { egui::CornerRadius::ZERO };
                    egui::Image::new((texture_id, rect.size())).corner_radius(radius).paint_at(ui, rect);
                    self.stage_rect = Some(rect);
                } else {
                    self.stage_rect = None;
                }

                if (!connected || ((closing || self.closed) && self.renderer.picture.is_none())) && self.renderer.allocated() {
                    self.renderer.picture=None;
                    self.renderer.paint(ui,stage,true);
                }

                // Dim the stage and show a centered card for connecting / error states.
                match status {
                    Status::Connecting { title, detail } => {
                        dim_stage(ui, stage);
                        overlay_action = overlay(ctx, OverlayKind::Connecting, title, detail, None);
                    }
                    Status::Error { title, detail } => {
                        dim_stage(ui, stage);
                        let change = self.shared.lock().unwrap_or_else(|e|e.into_inner()).pin_change.clone();
                        overlay_action = overlay(ctx, OverlayKind::Error, title, detail,
                            change.as_ref().map(|_| &mut self.fingerprint_checked));
                        if matches!(overlay_action,OverlayAction::Retry)
                            && let Some(change) = change
                            && let Err(e) = self.ui.host.history.replace_verified_pin(&change) {
                            self.fingerprint_checked = false;
                            self.ui.toast(format!("未更新证书：{e}"),true);
                            overlay_action = OverlayAction::None;
                        }
                    }
                    Status::Connected { .. } if self.texture.is_none() && self.renderer.picture.is_none() => {
                        dim_stage(ui, stage);
                        let elapsed = self.session_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        let (title, detail) = if elapsed >= 6 {
                            let shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                            let detail = if let Some(error) = &shared.video_error {
                                format!("{error}（已收到 {} 个画面包）。可取消后重新连接。", shared.video_packets)
                            } else if shared.video_packets == 0 {
                                "会话已建立，但尚未收到画面。请查看对方客户端的屏幕共享状态和日志。".into()
                            } else {
                                format!("已收到 {} 个画面包，正在解码。已等待 {elapsed} 秒。", shared.video_packets)
                            };
                            ("画面尚未就绪", detail)
                        } else {
                            ("正在接收远程画面…", "已建立会话，正在等待对方的第一帧画面".into())
                        };
                        overlay_action = overlay(
                            ctx,
                            OverlayKind::Connecting,
                            title,
                            &detail,
                            None,
                        );
                    }
                    _ => {}
                }
            });

        // A subtle hint while connected (hidden while the pointer is over the remote screen).
        if let (true, Some(rect)) = (connected, self.stage_rect) {
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let over_screen = self.show_control_center
                || self.show_net_stats
                || hover_pos.is_some_and(|pos| rect.contains(pos));
            if !over_screen && !self.fullscreen {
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
        self.ui.ui_pending_overlay(ctx, host_rt);

        if closing { self.close(ctx); return; }
        match overlay_action {
            OverlayAction::None => {}
            OverlayAction::Cancel => self.close(ctx),
            OverlayAction::Retry => {
                self.reconnect();
            }
            OverlayAction::Back => self.close(ctx),
        }
    }
}

/// Frameless windows lose the native resize border, so thin invisible drag
/// strips along the window edges/corners request resizes explicitly.
fn session_resize_handles(ctx: &Context, enabled: bool) {
    if !enabled {
        return;
    }
    let screen = ctx.screen_rect();
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 12.0;
    use egui::viewport::ResizeDirection as Dir;
    let strips: [(Dir, Rect, egui::CursorIcon); 8] = [
        (
            Dir::North,
            Rect::from_min_max(Pos2::new(screen.left() + CORNER, screen.top()), Pos2::new(screen.right() - CORNER, screen.top() + EDGE)),
            egui::CursorIcon::ResizeVertical,
        ),
        (
            Dir::South,
            Rect::from_min_max(Pos2::new(screen.left() + CORNER, screen.bottom() - EDGE), Pos2::new(screen.right() - CORNER, screen.bottom())),
            egui::CursorIcon::ResizeVertical,
        ),
        (
            Dir::West,
            Rect::from_min_max(Pos2::new(screen.left(), screen.top() + CORNER), Pos2::new(screen.left() + EDGE, screen.bottom() - CORNER)),
            egui::CursorIcon::ResizeHorizontal,
        ),
        (
            Dir::East,
            Rect::from_min_max(Pos2::new(screen.right() - EDGE, screen.top() + CORNER), Pos2::new(screen.right(), screen.bottom() - CORNER)),
            egui::CursorIcon::ResizeHorizontal,
        ),
        (
            Dir::NorthWest,
            Rect::from_min_max(screen.min, Pos2::new(screen.left() + CORNER, screen.top() + CORNER)),
            egui::CursorIcon::ResizeNwSe,
        ),
        (
            Dir::NorthEast,
            Rect::from_min_max(Pos2::new(screen.right() - CORNER, screen.top()), Pos2::new(screen.right(), screen.top() + CORNER)),
            egui::CursorIcon::ResizeNeSw,
        ),
        (
            Dir::SouthWest,
            Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - CORNER), Pos2::new(screen.left() + CORNER, screen.bottom())),
            egui::CursorIcon::ResizeNeSw,
        ),
        (
            Dir::SouthEast,
            Rect::from_min_max(Pos2::new(screen.right() - CORNER, screen.bottom() - CORNER), screen.max),
            egui::CursorIcon::ResizeNwSe,
        ),
    ];
    egui::Area::new(Id::new("session_resize_handles"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .movable(false)
        .show(ctx, |ui| {
            for (index, (direction, rect, cursor)) in strips.into_iter().enumerate() {
                let response = ui.interact(rect, Id::new(("session_resize", index)), Sense::drag());
                if response.dragged() {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                }
                let _ = response.on_hover_cursor(cursor);
            }
        });
}

pub(super) enum OverlayKind {
    Connecting,
    Error,
}

pub(super) fn dim_stage(ui: &Ui, stage: Rect) {
    ui.painter()
        .rect_filled(stage, session_corners(ui.ctx(), false), Color32::from_rgba_unmultiplied(4, 8, 16, 185));
}

pub(super) fn overlay(
    ctx: &Context,
    kind: OverlayKind,
    title: &str,
    detail: &str,
    verify_pin: Option<&mut bool>,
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
                                if let Some(checked) = verify_pin {
                                    ui.checkbox(checked,"我已在对方设备上核对完整指纹，确认一致");
                                    ui.add_space(4.);
                                    ui.add_enabled_ui(*checked,|ui|{
                                        if primary_button(ui,"更新证书并重新连接",40.).clicked() {
                                            action=OverlayAction::Retry;
                                        }
                                    });
                                } else if primary_button(ui, "重新连接", 40.0).clicked() {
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
