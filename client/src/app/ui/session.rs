use super::*;

use eframe::egui::{
    Align2, CentralPanel, Color32, FontId, Frame, Id, Label, Margin, Order, Rect, RichText, Sense,
    Spinner, Stroke, Ui,
};

use crate::host_config::Config;
use crate::host_state::Runtime;

impl App {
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
            .unwrap_or_else(|| "—".to_string());
        let fps_text = if connected {
            format!("{:.0}", self.fps.round())
        } else {
            "—".to_string()
        };

        if self.ui_session_bar(
            ctx,
            status,
            rtt,
            audio_active,
            &resolution,
            &fps_text,
            host_cfg,
        ) {
            self.leave_session(ctx, true, true);
            return;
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
            let over_screen = self.show_control_center
                || self.show_net_stats
                || hover_pos.is_some_and(|pos| rect.contains(pos));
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
            OverlayAction::Retry => {
                let view_only = self.view_only;
                self.begin_connect_with(ctx, view_only);
            }
            OverlayAction::Back => self.leave_session(ctx, false, true),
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
