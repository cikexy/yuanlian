use super::dashboard::{centered, danger_button, fmt_duration, small_secondary};
use super::*;

use eframe::egui::{
    Align, CentralPanel, Color32, Frame, Label, Layout, Margin, RichText, ScrollArea, Stroke, Ui,
};

use crate::history::{HistoryRecord, STATUS_ACTIVE, STATUS_CANCELLED, STATUS_SUCCESS};
use crate::host_config::Config;
use crate::host_state::Runtime;
use crate::protocol;

fn status_color(record: &HistoryRecord) -> Color32 {
    match record.status.as_str() {
        STATUS_SUCCESS => OK,
        STATUS_ACTIVE => WARN,
        STATUS_CANCELLED => MUTED,
        _ => DANGER,
    }
}

fn status_fill(record: &HistoryRecord) -> Color32 {
    match record.status.as_str() {
        STATUS_SUCCESS => Color32::from_rgba_unmultiplied(52, 211, 153, 26),
        STATUS_ACTIVE => Color32::from_rgba_unmultiplied(251, 191, 36, 26),
        STATUS_CANCELLED => Color32::from_rgb(20, 32, 50),
        _ => Color32::from_rgba_unmultiplied(248, 113, 113, 26),
    }
}

impl App {
    pub(super) fn ui_history_tab(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        let records = self.host.history.records();
        let outgoing = records.iter().filter(|record| record.is_outgoing()).count();
        let incoming = records.len().saturating_sub(outgoing);
        let succeeded = records.iter().filter(|record| record.status == STATUS_SUCCESS).count();

        let mut chosen: Option<String> = None;
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        centered(ui, |ui| {
                            ui.add_space(16.0);
                            self.ui_host_alerts(ui, rt, cfg);
                            ui.add_space(2.0);

                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("连接记录").size(20.0).strong().color(TEXT));
                                    ui.label(
                                        RichText::new("本机发起的远程连接和本机被远程协助的会话都会自动记录在这里，方便回看与再次连接。")
                                            .size(12.0)
                                            .color(MUTED),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !records.is_empty() {
                                        // A first click only arms the button; if it is not
                                        // confirmed within a few seconds it disarms again.
                                        if self
                                            .history_clear_armed_at
                                            .is_some_and(|at| at.elapsed() > std::time::Duration::from_secs(4))
                                        {
                                            self.history_clear_armed = false;
                                            self.history_clear_armed_at = None;
                                        }
                                        let label = if self.history_clear_armed { "确认清空？" } else { "清空记录" };
                                        if danger_button(ui, label).clicked() {
                                            if self.history_clear_armed {
                                                self.host.history.clear_records();
                                                self.history_clear_armed = false;
                                                self.history_clear_armed_at = None;
                                                self.toast("已清空全部连接记录", false);
                                            } else {
                                                self.history_clear_armed = true;
                                                self.history_clear_armed_at = Some(std::time::Instant::now());
                                            }
                                        }
                                    }
                                });
                            });

                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                stat_chip(ui, "全部记录", &records.len().to_string(), TEXT);
                                stat_chip(ui, "我控制对方", &outgoing.to_string(), ACCENT);
                                stat_chip(ui, "对方控制我", &incoming.to_string(), WARN);
                                stat_chip(ui, "成功连接", &succeeded.to_string(), OK);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("最多保留最近 {} 条", crate::history::MAX_HISTORY_RECORDS))
                                            .size(11.0)
                                            .color(DIM),
                                    );
                                });
                            });
                            ui.add_space(12.0);

                            Frame::NONE
                                .fill(CARD)
                                .stroke(Stroke::new(1.0_f32, BORDER))
                                .corner_radius(18)
                                .inner_margin(Margin::symmetric(20, 16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    if records.is_empty() {
                                        ui.add_space(18.0);
                                        ui.vertical_centered(|ui| {
                                            ui.label(RichText::new("暂无连接记录").size(14.0).strong().color(TEXT));
                                            ui.add_space(4.0);
                                            ui.add(
                                                Label::new(
                                                    RichText::new("在「远程协助」连接过一台电脑，或有其他电脑连上本机后，对应的时间、对方设备、时长和结果都会显示在这里。")
                                                        .size(12.0)
                                                        .color(MUTED),
                                                )
                                                .wrap(),
                                            );
                                        });
                                        ui.add_space(18.0);
                                    } else {
                                        for (index, record) in records.iter().enumerate() {
                                            if index > 0 {
                                                ui.separator();
                                            }
                                            ui.add_space(6.0);
                                            if self.ui_history_row(ui, record) {
                                                if protocol::valid_device_id(&record.peer_id).is_some() {
                                                    chosen = Some(record.peer_id.clone());
                                                }
                                            }
                                            ui.add_space(6.0);
                                        }
                                    }
                                });
                            ui.add_space(14.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "记录保存在本机：{}（不记录连接密码）",
                                        self.host.history.path().display()
                                    ))
                                    .size(10.5)
                                    .color(DIM),
                                );
                            });
                            ui.add_space(12.0);
                        });
                    });
            });

        if let Some(id) = chosen {
            self.prefill_device(ctx, &id, "已从连接记录填入设备 ID，请输入对方当前的连接密码");
        }
    }

    /// Draws one history row. Returns true when its "再次连接" button was clicked.
    fn ui_history_row(&mut self, ui: &mut Ui, record: &HistoryRecord) -> bool {
        let mut connect = false;
        let outgoing = record.is_outgoing();
        let accent = if outgoing { ACCENT } else { WARN };
        let direction_label = if outgoing { "→ 我控制对方" } else { "← 对方控制我" };

        ui.horizontal(|ui| {
            // Direction icon tile.
            let (rect, _) = ui.allocate_exact_size(Vec2::new(38.0, 38.0), Sense::hover());
            let tile_fill = if outgoing {
                Color32::from_rgb(11, 36, 40)
            } else {
                Color32::from_rgb(40, 32, 12)
            };
            ui.painter().circle_filled(rect.center(), 19.0, tile_fill);
            ui.painter().circle_stroke(rect.center(), 19.0, Stroke::new(1.0_f32, accent));
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                if outgoing { "→" } else { "←" },
                FontId::proportional(17.0),
                accent,
            );

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let name = if record.peer_display_name() == "未知设备" {
                        "未知设备".to_string()
                    } else {
                        record.peer_display_name().to_string()
                    };
                    ui.label(RichText::new(name).size(14.0).strong().color(TEXT));
                    if !record.peer_id.is_empty() {
                        ui.label(
                            RichText::new(protocol::format_device_id(&record.peer_id))
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                    let platform = protocol::platform_label(&record.platform);
                    if !platform.is_empty() {
                        ui.label(RichText::new(platform).size(10.5).color(DIM));
                    }
                    Frame::NONE
                        .fill(Color32::from_rgb(15, 27, 45))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(RichText::new(direction_label).size(10.5).color(accent));
                        });
                });
                ui.add_space(2.0);
                let mut parts = vec![crate::history::format_timestamp(record.started_at_ms)];
                if record.connected_at_ms.is_some() {
                    parts.push(format!("持续 {}", fmt_duration(record.duration_secs)));
                } else if record.started_at_ms > 0 {
                    let wait_secs = record.ended_at_ms.saturating_sub(record.started_at_ms) / 1000;
                    if wait_secs > 0 && !record.is_active() {
                        parts.push(format!("耗时 {wait_secs} 秒"));
                    }
                }
                if !record.detail.trim().is_empty() {
                    parts.push(record.detail.trim().to_string());
                }
                ui.add(
                    Label::new(RichText::new(parts.join(" · ")).size(11.5).color(MUTED)).wrap(),
                );
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if protocol::valid_device_id(&record.peer_id).is_some()
                    && record.status != STATUS_ACTIVE
                    && small_secondary(ui, "再次连接").clicked()
                {
                    connect = true;
                }
                status_pill(ui, record.status_label(), status_color(record), status_fill(record));
            });
        });
        connect
    }
}

/// Fixed-size rounded label drawn directly so it stays compact inside a
/// right-to-left toolbar (a `Frame` there would inherit RTL layout).
fn status_pill(ui: &mut Ui, label: &str, color: Color32, fill: Color32) {
    let width = (label.chars().count() as f32 * 11.5 + 20.0).max(48.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 9.0, fill);
    ui.painter()
        .rect_stroke(rect, 9.0, Stroke::new(1.0_f32, color), StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        color,
    );
}

fn stat_chip(ui: &mut Ui, label: &str, value: &str, color: Color32) {
    Frame::NONE
        .fill(Color32::from_rgb(10, 18, 32))
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(11)
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(value).size(15.0).strong().color(color));
                ui.label(RichText::new(label).size(11.5).color(MUTED));
            });
        });
}
