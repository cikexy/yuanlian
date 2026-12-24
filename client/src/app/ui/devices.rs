use super::dashboard::{
    card, card_rule, danger_button, main_panel, page_body, small_primary, small_secondary,
};
use super::*;

use eframe::egui::{
    Align, Color32, Frame, Label, Layout, Margin, RichText, Stroke, TextEdit, Ui,
};

use crate::history::SavedDevice;
use crate::host_config::Config;
use crate::host_state::Runtime;
use crate::protocol;

enum DeviceAction {
    Connect(String),
    ToggleFavorite(String),
    Remove(String),
}

impl App {
    pub(super) fn ui_devices_tab(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        let mut action: Option<DeviceAction> = None;
        let heading = if self.favorites_only { "收藏设备" } else { "我的设备" };
        main_panel(ctx, |ui| {
            page_body(ui, heading, |ui| {
                self.ui_host_alerts(ui, rt, cfg);
                let gap = 16.0;
                let left = ((ui.available_width() - gap) * 0.63).max(440.0);
                let right = (ui.available_width() - gap - left).max(250.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(left);
                        action = self.ui_device_list(ui);
                    });
                    ui.add_space(gap - 8.0);
                    ui.vertical(|ui| {
                        ui.set_width(right);
                        self.ui_add_device_card(ui, cfg);
                    });
                });
            });
        });

        match action {
            Some(DeviceAction::Connect(id)) => {
                self.prefill_device(ctx, &id);
                if !self.password.is_empty() {
                    // Password remembered from a previous successful connection:
                    // connect straight away without asking for it again.
                    self.toast("正在使用已记住的验证码连接…", false);
                    self.begin_connect(ctx);
                }
            }
            Some(DeviceAction::ToggleFavorite(id)) => {
                if let Some(favorite) = self.host.history.toggle_favorite(&id) {
                    self.toast(if favorite { "已收藏该设备" } else { "已取消收藏" }, false);
                }
            }
            Some(DeviceAction::Remove(id)) => {
                if self.host.history.remove_device(&id) {
                    self.toast("已从设备列表移除", false);
                }
            }
            None => {}
        }
    }

    fn ui_device_list(&mut self, ui: &mut Ui) -> Option<DeviceAction> {
        let mut action = None;
        let all = self.host.history.devices();
        let query = self.device_search.trim().to_lowercase();
        let favorites_only = self.favorites_only;
        let visible_total = all.iter().filter(|device| !favorites_only || device.favorite).count();
        let devices: Vec<SavedDevice> = all
            .iter()
            .filter(|device| {
                (!favorites_only || device.favorite)
                    && (query.is_empty()
                        || device.id.contains(&query)
                        || device.display_name().to_lowercase().contains(&query)
                        || protocol::format_device_id(&device.id).contains(&query))
            })
            .cloned()
            .collect();

        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(title(if favorites_only { "收藏的设备" } else { "已保存设备" }, 16.0));
                Frame::NONE
                    .fill(ACCENT_SOFT)
                    .corner_radius(9)
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new(format!("{visible_total} 台")).size(11.0).color(ACCENT));
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if visible_total > 4 {
                        ui.add(
                            TextEdit::singleline(&mut self.device_search)
                                .hint_text("搜索名称或设备 ID")
                                .desired_width(176.0)
                                .margin(Margin::symmetric(10, 6)),
                        );
                    }
                });
            });
            ui.add_space(12.0);
            card_rule(ui);
            ui.add_space(12.0);

            if visible_total == 0 {
                ui.add_space(26.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 26.0, ACCENT_SOFT);
                    paint_icon(
                        ui,
                        if favorites_only { Icon::Star } else { Icon::Monitor },
                        rect.center(),
                        if favorites_only { 22.0 } else { 28.0 },
                        ACCENT,
                        Some(ACCENT_SOFT),
                    );
                    ui.add_space(10.0);
                    ui.label(title(if favorites_only { "还没有收藏的设备" } else { "还没有保存的设备" }, 14.5));
                });
                ui.add_space(30.0);
            } else if devices.is_empty() {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!("没有匹配「{}」的设备", self.device_search.trim()))
                            .size(12.5)
                            .color(MUTED),
                    );
                });
                ui.add_space(16.0);
            }

            for (index, device) in devices.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                Frame::NONE
                    .fill(Color32::from_rgb(247, 249, 253))
                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let avatar_color = if device.favorite { WARN } else { ACCENT };
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(38.0, 38.0), Sense::hover());
                            ui.painter().circle_filled(
                                rect.center(),
                                19.0,
                                if device.favorite { Color32::from_rgb(255, 245, 226) } else { ACCENT_SOFT },
                            );
                            let initial = device
                                .display_name()
                                .chars()
                                .next()
                                .map(|ch| ch.to_uppercase().to_string())
                                .unwrap_or_else(|| "?".to_string());
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                initial,
                                FontId::new(16.0, crate::fonts::semibold_family()),
                                avatar_color,
                            );

                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let name = if device.display_name() == "未知设备" {
                                        "未命名设备".to_string()
                                    } else {
                                        device.display_name().to_string()
                                    };
                                    ui.add(Label::new(title(name, 14.0)).truncate());
                                    if device.favorite {
                                        let (star_rect, _) =
                                            ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                        paint_icon(ui, Icon::Star, star_rect.center(), 13.0, WARN, None);
                                    }
                                });
                                ui.label(
                                    RichText::new(protocol::format_device_id(&device.id))
                                        .size(12.0)
                                        .color(MUTED),
                                );
                                let mut meta: Vec<String> = Vec::new();
                                if device.last_connected_at_ms > 0 {
                                    meta.push(format!(
                                        "上次连接 {}",
                                        crate::history::format_timestamp(device.last_connected_at_ms)
                                    ));
                                    meta.push(format!("连接 {} 次", device.connect_count));
                                }
                                let platform = protocol::platform_label(&device.platform);
                                if !platform.is_empty() {
                                    meta.push(platform);
                                }
                                if !meta.is_empty() {
                                    ui.add(Label::new(RichText::new(meta.join(" · ")).size(11.0).color(DIM)).truncate());
                                }
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if danger_button(ui, "移除").clicked() {
                                    action = Some(DeviceAction::Remove(device.id.clone()));
                                }
                                if small_secondary(ui, if device.favorite { "已收藏" } else { "收藏" }).clicked() {
                                    action = Some(DeviceAction::ToggleFavorite(device.id.clone()));
                                }
                                if small_primary(ui, "连接").clicked() {
                                    action = Some(DeviceAction::Connect(device.id.clone()));
                                }
                            });
                        });
                    });
            }
        });
        action
    }

    fn ui_add_device_card(&mut self, ui: &mut Ui, cfg: &Config) {
        card(ui, |ui| {
            ui.label(title("添加设备", 16.0));
            ui.add_space(14.0);

            ui.label(RichText::new("设备 ID").size(12.5).color(DIM));
            ui.add_space(2.0);
            let id_resp = ui.add(
                TextEdit::singleline(&mut self.device_add_id)
                    .hint_text("9 位数字，例如 312 973 047")
                    .desired_width(f32::INFINITY)
                    .char_limit(11)
                    .margin(Margin::symmetric(12, 10)),
            );
            if id_resp.changed() {
                self.device_add_id = protocol::format_device_id(&self.device_add_id);
                self.device_form_error = None;
            }
            if let Some(existing) = protocol::valid_device_id(&self.device_add_id)
                .and_then(|id| self.host.history.device(&id))
            {
                let hint = if existing.alias.trim().is_empty() {
                    format!("该设备已在列表中（{}），保存将更新备注名", existing.display_name())
                } else {
                    format!("该设备已在列表中，当前备注为「{}」，保存将覆盖备注名", existing.alias.trim())
                };
                ui.add(Label::new(RichText::new(hint).size(11.0).color(WARN)).wrap());
            }
            ui.add_space(10.0);
            ui.label(RichText::new("备注名（可选）").size(12.5).color(DIM));
            ui.add_space(2.0);
            ui.add(
                TextEdit::singleline(&mut self.device_add_alias)
                    .hint_text("例如 办公室电脑")
                    .desired_width(f32::INFINITY)
                    .char_limit(32)
                    .margin(Margin::symmetric(12, 10)),
            );
            if let Some(error) = &self.device_form_error {
                ui.add_space(8.0);
                error_banner(ui, error);
            }
            ui.add_space(14.0);
            if primary_button(ui, "保存到设备列表", 40.0).clicked() {
                self.save_manual_device(cfg);
            }
        });
    }

    fn save_manual_device(&mut self, cfg: &Config) {
        let Some(id) = protocol::valid_device_id(&self.device_add_id) else {
            self.device_form_error = Some("请输入 9 位数字设备 ID（首位不能为 0）。".to_string());
            return;
        };
        if cfg.id.as_deref() == Some(id.as_str()) {
            self.device_form_error = Some("这是本机的设备 ID，请填写另一台电脑的 ID。".to_string());
            return;
        }
        let alias = self.device_add_alias.trim().to_string();
        if alias.chars().count() > 32 {
            self.device_form_error = Some("备注名不能超过 32 个字符。".to_string());
            return;
        }
        let device = self.host.history.add_device(&id, &alias);
        self.device_add_id.clear();
        self.device_add_alias.clear();
        self.device_form_error = None;
        let label = if alias.is_empty() {
            format!("设备 {}", protocol::format_device_id(&device.id))
        } else {
            format!("「{alias}」")
        };
        self.toast(format!("已保存{label}到设备列表"), false);
    }
}
