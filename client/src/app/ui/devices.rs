use super::dashboard::{centered, danger_button, small_primary, small_secondary};
use super::*;

use eframe::egui::{
    Align, CentralPanel, Frame, Label, Layout, Margin, RichText, ScrollArea,
    Stroke, TextEdit, Ui,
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
                                    if self.favorites_only {
                                        ui.label(RichText::new("收藏设备").size(20.0).strong().color(TEXT));
                                        ui.label(
                                            RichText::new("收藏的设备会置顶显示在「我的设备」中，方便快速找到常连的电脑。")
                                                .size(12.0)
                                                .color(MUTED),
                                        );
                                    } else {
                                        ui.label(RichText::new("我的设备").size(20.0).strong().color(TEXT));
                                        ui.label(
                                            RichText::new("成功连接过的电脑会自动保存在这里，方便下次一键填入设备 ID；也可以手动添加常用设备。")
                                                .size(12.0)
                                                .color(MUTED),
                                        );
                                    }
                                });
                            });
                            ui.add_space(14.0);

                            let gap = 18.0;
                            let left = ((ui.available_width() - gap) * 0.62).max(420.0);
                            let right = (ui.available_width() - gap - left).max(280.0);
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(left);
                                    action = self.ui_device_list(ui);
                                });
                                ui.add_space(gap - 8.0);
                                ui.vertical(|ui| {
                                    ui.set_width(right);
                                    self.ui_add_device_card(ui, cfg);
                                    ui.add_space(14.0);
                                    ui_device_notes_card(ui, &self.host.config_path);
                                });
                            });
                            ui.add_space(16.0);
                        });
                    });
            });

        match action {
            Some(DeviceAction::Connect(id)) => {
                self.prefill_device(ctx, &id, "已选择设备，请输入对方当前的连接密码");
            }
            Some(DeviceAction::ToggleFavorite(id)) => {
                if let Some(favorite) = self.host.history.toggle_favorite(&id) {
                    self.toast(if favorite { "已收藏该设备" } else { "已取消收藏" }, false);
                }
            }
            Some(DeviceAction::Remove(id)) => {
                if self.host.history.remove_device(&id) {
                    self.toast("已从设备列表移除（连接记录不受影响）", false);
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

        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(22, 18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if favorites_only { "收藏的设备" } else { "我的设备" })
                            .size(16.0)
                            .strong()
                            .color(TEXT),
                    );
                    Frame::NONE
                        .fill(TOPBAR_BG)
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(RichText::new(format!("{} 台", visible_total)).size(11.0).color(ACCENT));
                        });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if visible_total > 4 {
                            ui.add(
                                TextEdit::singleline(&mut self.device_search)
                                    .hint_text("搜索名称或设备 ID")
                                    .desired_width(200.0)
                                    .margin(Margin::symmetric(10, 6)),
                            );
                        }
                    });
                });
                ui.add_space(10.0);

                if visible_total == 0 {
                    ui.add_space(14.0);
                    ui.vertical_centered(|ui| {
                        let (title, hint) = if favorites_only {
                            (
                                "还没有收藏的设备",
                                "在「我的设备」中点击设备右侧的「收藏」，常用电脑就会出现在这里并置顶显示。",
                            )
                        } else {
                            (
                                "还没有保存的设备",
                                "在「远程协助」成功连接过一台电脑后，它会自动出现在这里；也可以在右侧手动添加设备的 9 位 ID。",
                            )
                        };
                        ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
                        ui.add_space(4.0);
                        ui.add(
                            Label::new(RichText::new(hint).size(12.0).color(MUTED)).wrap(),
                        );
                    });
                    ui.add_space(14.0);
                } else if devices.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new(format!("没有匹配「{}」的设备", self.device_search.trim())).size(12.5).color(MUTED));
                    ui.add_space(10.0);
                }

                for device in &devices {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(BG)
                        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                        .corner_radius(13)
                        .inner_margin(Margin::symmetric(14, 11))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let avatar_color = if device.favorite {
                                    WARN
                                } else {
                                    ACCENT
                                };
                                let (rect, _) = ui.allocate_exact_size(Vec2::new(38.0, 38.0), Sense::hover());
                                ui.painter().circle_filled(rect.center(), 19.0, TOPBAR_BG);
                                ui.painter().circle_stroke(rect.center(), 19.0, Stroke::new(1.0_f32, BORDER));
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
                                    FontId::proportional(16.0),
                                    avatar_color,
                                );

                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        let title = if device.display_name() == "未知设备" {
                                            "未命名设备".to_string()
                                        } else {
                                            device.display_name().to_string()
                                        };
                                        ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
                                        if device.favorite {
                                            ui.label(RichText::new("★ 已收藏").size(10.5).color(WARN));
                                        }
                                        let platform = protocol::platform_label(&device.platform);
                                        if !platform.is_empty() {
                                            ui.label(RichText::new(platform).size(10.5).color(DIM));
                                        }
                                    });
                                    ui.label(
                                        RichText::new(format!("设备 ID：{}", protocol::format_device_id(&device.id)))
                                            .size(12.0)
                                            .color(ACCENT),
                                    );
                                    let meta = if device.last_connected_at_ms > 0 {
                                        format!(
                                            "上次连接 {} · 成功连接 {} 次",
                                            crate::history::format_timestamp(device.last_connected_at_ms),
                                            device.connect_count
                                        )
                                    } else {
                                        "手动添加，尚未连接".to_string()
                                    };
                                    ui.label(RichText::new(meta).size(11.0).color(DIM));
                                });

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if danger_button(ui, "移除").clicked() {
                                        action = Some(DeviceAction::Remove(device.id.clone()));
                                    }
                                    if small_secondary(ui, if device.favorite { "取消收藏" } else { "收藏" }).clicked() {
                                        action = Some(DeviceAction::ToggleFavorite(device.id.clone()));
                                    }
                                    if small_primary(ui, "连接").clicked() {
                                        action = Some(DeviceAction::Connect(device.id.clone()));
                                    }
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        action
    }

    fn ui_add_device_card(&mut self, ui: &mut Ui, cfg: &Config) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(20, 18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("添加设备").size(16.0).strong().color(TEXT));
                ui.add(
                    Label::new(
                        RichText::new("手动保存一台电脑的设备 ID 和备注名。连接时仍需输入对方当前的连接密码（密码不会保存）。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);

                ui.label(RichText::new("设备 ID").size(12.5).color(MUTED));
                let id_resp = ui.add(
                    TextEdit::singleline(&mut self.device_add_id)
                        .hint_text("9 位数字，例如 312 973 047")
                        .desired_width(f32::INFINITY)
                        .char_limit(11)
                        .margin(Margin::symmetric(10, 8)),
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
                    ui.label(RichText::new(hint).size(11.0).color(WARN));
                }
                ui.add_space(4.0);
                ui.label(RichText::new("备注名（可选）").size(12.5).color(MUTED));
                ui.add(
                    TextEdit::singleline(&mut self.device_add_alias)
                        .hint_text("例如 办公室电脑、家里的台式机")
                        .desired_width(f32::INFINITY)
                        .char_limit(32)
                        .margin(Margin::symmetric(10, 8)),
                );
                if let Some(error) = &self.device_form_error {
                    ui.add_space(4.0);
                    error_banner(ui, error);
                }
                ui.add_space(10.0);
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

fn ui_device_notes_card(ui: &mut Ui, config_path: &std::path::Path) {
    Frame::NONE
        .fill(BG)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(16)
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("说明").size(13.0).strong().color(TEXT));
            ui.add_space(6.0);
            for line in [
                "• 连接成功后自动记录对方的设备 ID、名称和平台，并更新「上次连接时间」。",
                "• 备注名（别名）只保存在本机，会覆盖对方上报的设备名称显示。",
                "• 收藏的设备会排在列表最前面，并可从「最近连接」快速再次连接（显示最近 3 台）。",
                "• 移除设备只会把它从列表里删除，不会删除「连接记录」和对方的任何数据。",
                "• 设备列表（我的设备）保存在本机 history.json 中，与 config.json 位于同一目录。",
            ] {
                ui.add(Label::new(RichText::new(line).size(11.5).color(MUTED)).wrap());
                ui.add_space(2.0);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "数据目录：{}",
                    config_path.parent().map(|p| p.display().to_string()).unwrap_or_default()
                ))
                .size(10.5)
                .color(DIM),
            );
        });
}
