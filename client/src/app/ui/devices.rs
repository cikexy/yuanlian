use super::dashboard::{
    card, card_rule, danger_button, main_panel, page_body, small_primary,
};
use super::*;

use eframe::egui::{Align, Label, Layout, Margin, RichText, Stroke, TextEdit, Ui};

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
        let heading = if self.favorites_only { "收藏设备" } else { "全部设备" };
        main_panel(ctx, |ui| {
            page_body(ui, heading, |ui| {
                self.ui_host_alerts(ui, rt, cfg);
                action = self.ui_device_list(ui);
                ui.add_space(16.0);
                self.ui_add_device_card(ui, cfg);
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

        // OpenRemote section heading above the list group.
        ui.horizontal(|ui| {
            ui.label(title(
                if favorites_only { "收藏的设备" } else { "已保存设备" },
                16.0,
            ));
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("{visible_total} 台"))
                    .size(13.0)
                    .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if visible_total > 4 {
                    ui.add(
                        TextEdit::singleline(&mut self.device_search)
                            .hint_text("搜索名称或设备 ID")
                            .desired_width(200.0)
                            .margin(Margin::symmetric(12, 7)),
                    );
                }
            });
        });
        ui.add_space(10.0);

        card(ui, |ui| {
            if visible_total == 0 {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 28.0, ACCENT_SOFT);
                    paint_icon(
                        ui,
                        if favorites_only { Icon::Star } else { Icon::Monitor },
                        rect.center(),
                        if favorites_only { 24.0 } else { 28.0 },
                        ACCENT,
                        Some(ACCENT_SOFT),
                    );
                    ui.add_space(12.0);
                    ui.label(title(
                        if favorites_only {
                            "还没有收藏的设备"
                        } else {
                            "还没有保存的设备"
                        },
                        15.0,
                    ));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(if favorites_only {
                            "在设备行点击星标即可收藏"
                        } else {
                            "连接成功一次后，对方会保存到这里"
                        })
                        .size(12.5)
                        .color(DIM),
                    );
                });
                ui.add_space(18.0);
            } else if devices.is_empty() {
                ui.add_space(22.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!("没有匹配「{}」的设备", self.device_search.trim()))
                            .size(13.0)
                            .color(MUTED),
                    );
                });
                ui.add_space(22.0);
            } else {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, device) in devices.iter().enumerate() {
                    if index > 0 {
                        card_rule(ui);
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        platform_badge(ui, &device.platform, 40.0, false);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let name = if device.display_name() == "未知设备" {
                                    "未命名设备".to_string()
                                } else {
                                    device.display_name().to_string()
                                };
                                ui.add(Label::new(title(name, 15.0)).truncate());
                                if device.favorite {
                                    let (star_rect, _) = ui
                                        .allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    paint_icon(
                                        ui,
                                        Icon::Star,
                                        star_rect.center(),
                                        13.0,
                                        Color32::from_rgb(214, 158, 46),
                                        None,
                                    );
                                }
                            });
                            let platform = protocol::platform_label(&device.platform);
                            let mut meta = vec![protocol::format_device_id(&device.id)];
                            if !platform.is_empty() {
                                meta.push(platform);
                            }
                            if device.last_connected_at_ms > 0 {
                                meta.push(format!(
                                    "上次连接 {}",
                                    crate::history::format_timestamp(device.last_connected_at_ms)
                                ));
                                meta.push(format!("连接 {} 次", device.connect_count));
                            }
                            ui.add(
                                Label::new(
                                    RichText::new(meta.join(" · ")).size(12.5).color(MUTED),
                                )
                                .truncate(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if danger_button(ui, "移除").clicked() {
                                action = Some(DeviceAction::Remove(device.id.clone()));
                            }
                            let tip = if device.favorite {
                                "取消收藏"
                            } else {
                                "收藏该设备"
                            };
                            if icon_button(ui, Icon::Star, 32.0, tip).clicked() {
                                action = Some(DeviceAction::ToggleFavorite(device.id.clone()));
                            }
                            if small_primary(ui, "连接").clicked() {
                                action = Some(DeviceAction::Connect(device.id.clone()));
                            }
                        });
                    });
                    ui.add_space(14.0);
                }
            }
        });
        action
    }

    fn ui_add_device_card(&mut self, ui: &mut Ui, cfg: &Config) {
        card(ui, |ui| {
            ui.label(title("添加设备", 20.0));
            ui.label(
                RichText::new("手动保存设备 ID 和备注名；备注名只保存在本机")
                    .size(13.0)
                    .color(MUTED),
            );
            ui.add_space(8.0);
            card_rule(ui);
            ui.add_space(8.0);

            let gap = 16.0;
            let inner_w = ui.available_width();
            let field_w = ((inner_w - gap) * 0.5).max(200.0);
            let mut submit = false;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(field_w);
                    ui.allocate_ui_with_layout(
                        Vec2::new(field_w, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new("设备 ID").size(14.0).color(TEXT));
                        },
                    );
                    let id_resp = ui.add(
                        TextEdit::singleline(&mut self.device_add_id)
                            .hint_text("9 位数字，例如 312 973 047")
                            .desired_width(f32::INFINITY)
                            .char_limit(11)
                            .min_size(Vec2::new(field_w, 38.0))
                            .margin(Margin::symmetric(12, 9)),
                    );
                    if id_resp.changed() {
                        self.device_add_id = protocol::format_device_id(&self.device_add_id);
                        self.device_form_error = None;
                    }
                    if let Some(existing) = protocol::valid_device_id(&self.device_add_id)
                        .and_then(|id| self.host.history.device(&id))
                    {
                        let hint = if existing.alias.trim().is_empty() {
                            format!(
                                "该设备已在列表中（{}），保存将更新备注名",
                                existing.display_name()
                            )
                        } else {
                            format!(
                                "该设备已在列表中，当前备注为「{}」，保存将覆盖备注名",
                                existing.alias.trim()
                            )
                        };
                        ui.add_space(4.0);
                        ui.add(Label::new(RichText::new(hint).size(12.0).color(WARN)).wrap());
                    }
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_width(field_w);
                    ui.allocate_ui_with_layout(
                        Vec2::new(field_w, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new("备注名（可选）").size(14.0).color(TEXT));
                        },
                    );
                    ui.add(
                        TextEdit::singleline(&mut self.device_add_alias)
                            .hint_text("例如 办公室电脑")
                            .desired_width(f32::INFINITY)
                            .char_limit(32)
                            .min_size(Vec2::new(field_w, 38.0))
                            .margin(Margin::symmetric(12, 9)),
                    );
                });
            });

            if let Some(error) = &self.device_form_error {
                ui.add_space(10.0);
                error_banner(ui, error);
            }
            ui.add_space(14.0);
            let save = ui.add(
                Button::new(
                    RichText::new("保存到设备列表")
                        .size(14.0)
                        .family(crate::fonts::semibold_family())
                        .color(ON_ACCENT),
                )
                .fill(ACCENT)
                .stroke(Stroke::NONE)
                .corner_radius(255)
                .min_size(Vec2::new(148.0, 38.0)),
            );
            if save.clicked() {
                submit = true;
            }
            if submit {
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
