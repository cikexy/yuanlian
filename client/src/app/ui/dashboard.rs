use super::*;

use eframe::egui::{
    Align, Button, CentralPanel, Color32, Frame, Label, Layout, Margin, RichText, ScrollArea,
    Spinner, Stroke, TextEdit, Ui,
};

use crate::host_config::Config;
use crate::host_state::{
    APPROVAL_TIMEOUT_SECS, ConnectedInfo, PendingApprovalInfo, Runtime, now_ms,
};
use crate::host_ops;
use crate::protocol;

pub(super) fn centered<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let avail = ui.available_width();
    let content = (avail - 36.0).max(0.0).min(1180.0);
    let pad = ((avail - content) * 0.5).max(18.0);
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(content);
            add(ui)
        })
        .inner
    })
    .inner
}

pub(super) fn small_primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).strong().color(ON_ACCENT))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(9)
            .min_size(Vec2::new(78.0, 34.0)),
    )
}

pub(super) fn small_secondary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(12.5).color(TEXT))
            .fill(Color32::from_rgb(15, 26, 44))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(8)
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

pub(super) fn copy_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(12.5).color(TEXT))
            .fill(Color32::from_rgb(15, 26, 44))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(9)
            .min_size(Vec2::new(92.0, 34.0)),
    )
}

pub(super) fn danger_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).color(RED_LIGHT))
            .fill(Color32::from_rgb(58, 24, 32))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(122, 48, 60)))
            .corner_radius(9)
            .min_size(Vec2::new(0.0, 34.0)),
    )
}

pub(super) fn ribbon(ui: &mut Ui, fill: Color32, border: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(16)
        .inner_margin(Margin::symmetric(20, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

impl App {
    pub(super) fn ui_dashboard(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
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

                            let gap = 18.0;
                            let col = ((ui.available_width() - gap) * 0.5).max(360.0);
                            let mut submit = false;
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(col);
                                    self.ui_local_card(ctx, ui, rt, cfg);
                                });
                                ui.add_space(gap);
                                ui.vertical(|ui| {
                                    ui.set_width(col);
                                    submit = self.ui_connect_card(ui);
                                });
                            });
                            if submit {
                                self.begin_connect(ctx);
                            }

                            ui.add_space(16.0);
                            if let Some(id) = self.ui_recent_devices(ui) {
                                self.prefill_device(ctx, &id, "已选择设备，请输入对方当前的连接密码");
                            }

                            ui.add_space(14.0);
                            ui_steps_card(ui);

                            ui.add_space(14.0);
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    Label::new(
                                        RichText::new(format!(
                                            "远联 YuanLian v{} · 本机「{}」· {} · 中继 {} · 无需注册登录",
                                            env!("CARGO_PKG_VERSION"),
                                            cfg.name,
                                            crate::host_config::platform_name(),
                                            cfg.server
                                        ))
                                        .size(11.0)
                                        .color(DIM),
                                    )
                                    .wrap(),
                                );
                            });
                            ui.add_space(12.0);
                        });
                    });
            });
    }
}

fn ui_steps_card(ui: &mut Ui) {
    let steps = [
        ("1", "两台电脑都安装并打开同一个远联客户端", "无需注册或登录，启动后自动获得本机设备 ID。"),
        ("2", "被协助方分享设备 ID 和连接密码", "在左侧「本机设备」复制后发给协助方；随机临时密码在会话结束后自动更换，自定义密码保持不变。"),
        ("3", "协助方在右侧输入并发起连接", "验证通过后立即进入远程桌面；可按需开启人工确认。"),
    ];
    Frame::NONE
        .fill(Color32::from_rgb(10, 18, 32))
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(16)
        .inner_margin(Margin::symmetric(22, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("远程协助怎么用").size(13.0).strong().color(TEXT));
            ui.add_space(8.0);
            let gap = 18.0;
            let col = ((ui.available_width() - gap * 2.0) / 3.0).max(180.0);
            ui.horizontal(|ui| {
                for (index, (num, title, detail)) in steps.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(gap);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        ui.label(RichText::new(format!("{}  {}", num, title)).size(12.5).strong().color(ACCENT));
                        ui.add_space(2.0);
                        ui.add(Label::new(RichText::new(*detail).size(11.5).color(MUTED)).wrap());
                    });
                }
            });
        });
}

impl App {
    pub(super) fn ui_host_alerts(&mut self, ui: &mut Ui, rt: &Runtime, cfg: &Config) {
        if let Some(pending) = rt.pending_approval.clone() {
            self.ui_pending_card(ui, &pending);
            ui.add_space(10.0);
        }
        if let Some(connected) = rt.connected.clone() {
            self.ui_controlled_card(ui, &connected, cfg);
            ui.add_space(10.0);
        }
    }

    fn ui_pending_card(&mut self, ui: &mut Ui, pending: &PendingApprovalInfo) {
        let elapsed = now_ms().saturating_sub(pending.since_ms) / 1000;
        let remaining = APPROVAL_TIMEOUT_SECS.saturating_sub(elapsed);
        let request_id = pending.request_id.clone();
        let mut decision: Option<bool> = None;
        ribbon(
            ui,
            Color32::from_rgba_unmultiplied(251, 191, 36, 18),
            Color32::from_rgba_unmultiplied(251, 191, 36, 120),
            |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, WARN);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("有设备请求控制本机").size(15.5).strong().color(TEXT));
                        let who = pending
                            .viewer
                            .as_ref()
                            .map(crate::host::describe_viewer)
                            .map(|label| format!("{label} "))
                            .unwrap_or_default();
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "{who}已通过密码验证，正在等待你确认。请求将在 {remaining} 秒后自动失效。"
                                ))
                                .size(12.0)
                                .color(MUTED),
                            )
                            .wrap(),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_primary(ui, "允许").clicked() {
                            decision = Some(true);
                        }
                        ui.add_space(2.0);
                        if small_secondary(ui, "拒绝").clicked() {
                            decision = Some(false);
                        }
                    });
                });
            },
        );
        if let Some(allow) = decision {
            match host_ops::approve(&self.host, &request_id, allow) {
                Ok(()) => self.toast(if allow { "已允许对方控制本机" } else { "已拒绝本次连接请求" }, false),
                Err(error) => self.toast(error.message().to_string(), true),
            }
        }
    }
}

impl App {
    fn ui_controlled_card(&mut self, ui: &mut Ui, connected: &ConnectedInfo, cfg: &Config) {
        let elapsed = now_ms().saturating_sub(connected.connected_at_ms) / 1000;
        let input_mode = if cfg.allow_input { "允许远程键鼠" } else { "仅观看模式" };
        let audio_mode = if cfg.send_audio { "共享系统声音" } else { "不共享声音" };
        let clipboard_mode = if cfg.sync_clipboard { "同步剪贴板" } else { "不同步剪贴板" };
        let rt = self.host.runtime.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let viewer_label = connected
            .viewer
            .as_ref()
            .map(crate::host::describe_viewer)
            .unwrap_or_else(|| "对方设备".to_string());
        let mut disconnect = false;
        ribbon(
            ui,
            Color32::from_rgba_unmultiplied(52, 211, 153, 16),
            Color32::from_rgba_unmultiplied(52, 211, 153, 110),
            |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, OK);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("本机正在被远程控制").size(15.5).strong().color(TEXT));
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "{viewer_label} 已连接 {} · {input_mode} · {audio_mode} · {clipboard_mode} · 已发送 {} 帧 / {}",
                                    fmt_duration(elapsed),
                                    rt.frames_sent,
                                    fmt_bytes(rt.bytes_sent)
                                ))
                                .size(12.0)
                                .color(MUTED),
                            )
                            .wrap(),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if danger_button(ui, "断开远程控制").clicked() {
                            disconnect = true;
                        }
                    });
                });
            },
        );
        if disconnect {
            match host_ops::disconnect(&self.host) {
                Ok(()) => self.toast("已断开对方的远程控制", false),
                Err(error) => self.toast(error.message().to_string(), true),
            }
        }
    }

    pub(super) fn ui_pending_overlay(&mut self, ctx: &Context, rt: &Runtime) {
        let Some(pending) = rt.pending_approval.clone() else { return; };
        egui::Area::new(Id::new("session_approval"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 64.0))
            .movable(false)
            .show(ctx, |ui| {
                ui.set_width(560.0);
                self.ui_pending_card(ui, &pending);
            });
    }
}

impl App {
    fn ui_local_card(&mut self, ctx: &Context, ui: &mut Ui, rt: &Runtime, cfg: &Config) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(20)
            .inner_margin(Margin::symmetric(24, 20))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("本机设备").size(17.0).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("让别人控制这台电脑").size(11.5).color(DIM));
                    });
                });
                let custom_password = cfg.custom_password.is_some();
                let password_label = if custom_password { "自定义密码" } else { "临时密码" };
                ui.add(
                    Label::new(
                        RichText::new(format!(
                            "把下面的设备 ID 和{password_label}告诉协助方，对方在其客户端输入后即可连接并控制这台电脑。"
                        ))
                        .size(12.0)
                        .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(14.0);

                ui.label(RichText::new("设备 ID").size(12.5).color(MUTED));
                let formatted_id = cfg.id.as_deref().map(protocol::format_device_id);
                if let Some(id_text) = &formatted_id {
                    ui.label(RichText::new(id_text).size(38.0).strong().color(TEXT));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if copy_button(ui, "复制 ID").clicked() {
                            ctx.copy_text(id_text.clone());
                            self.toast("设备 ID 已复制到剪贴板", false);
                        }
                        let invite = format!("远联设备 ID：{id_text}\n{password_label}：{}", rt.password);
                        if copy_button(ui, "复制设备信息").clicked() {
                            ctx.copy_text(invite);
                            self.toast(format!("设备 ID 和{password_label}已复制"), false);
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new().size(20.0).color(ACCENT));
                        ui.label(RichText::new("正在向中继注册设备…").size(22.0).color(MUTED));
                    });
                    ui.label(RichText::new("首次启动会分配一个固定的 9 位设备 ID").size(11.5).color(DIM));
                }

                if !rt.online {
                    ui.add_space(8.0);
                    let reason = rt
                        .last_error
                        .as_deref()
                        .filter(|e| !e.trim().is_empty())
                        .map(|e| format!("中继连接异常：{e}"))
                        .unwrap_or_else(|| "正在连接中继服务器，请稍候…".to_string());
                    if rt.last_error.is_some() {
                        error_banner(ui, &reason);
                    } else {
                        ui.label(RichText::new(reason).size(12.0).color(WARN));
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(password_label).size(12.5).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.show_local_password { "隐藏" } else { "显示" };
                        if ui
                            .add(Button::new(RichText::new(label).size(12.0).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            self.show_local_password = !self.show_local_password;
                        }
                    });
                });
                let shown_password = if self.show_local_password {
                    rt.password.clone()
                } else {
                    "••••••••".to_string()
                };
                ui.label(RichText::new(shown_password).size(32.0).strong().color(ACCENT));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if copy_button(ui, "复制密码").clicked() {
                        ctx.copy_text(rt.password.clone());
                        self.toast(format!("{password_label}已复制到剪贴板"), false);
                    }
                    if custom_password {
                        if copy_button(ui, "修改密码").clicked() {
                            self.tab = HomeTab::Settings;
                            self.toast("可在「设置与日志」中修改自定义密码，或清空后恢复随机临时密码", false);
                        }
                    } else if copy_button(ui, "更换密码").clicked() {
                        let password = host_ops::regenerate_password(&self.host);
                        self.toast(format!("临时密码已更换为 {password}"), false);
                    }
                });

                ui.add_space(10.0);
                let hint = if custom_password {
                    "当前使用自定义密码，会话结束或连续 5 次密码错误都不会自动更换。可在「设置与日志」中修改；清空自定义密码即恢复随机临时密码。"
                } else {
                    "每次会话结束或手动更换后，临时密码都会自动更新。对方输入错误的密码连续 5 次时，本次连接会被中断并更换密码。"
                };
                ui.add(Label::new(RichText::new(hint).size(11.5).color(DIM)).wrap());
            });
    }
}

impl App {
    fn ui_connect_card(&mut self, ui: &mut Ui) -> bool {
        let mut submit = false;
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(20)
            .inner_margin(Margin::symmetric(24, 20))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("连接远程电脑").size(17.0).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("控制另一台电脑").size(11.5).color(DIM));
                    });
                });
                ui.add(
                    Label::new(
                        RichText::new("输入对方客户端「本机设备」中显示的 9 位设备 ID 和连接密码（随机临时密码或自定义密码），点击开始连接。")
                            .size(12.0)
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(14.0);

                ui.label(RichText::new("对方设备 ID").size(12.5).color(MUTED));
                let id_resp = ui.add(
                    TextEdit::singleline(&mut self.device_id)
                        .hint_text("例如 312 973 047")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(12, 10)),
                );
                if id_resp.changed() {
                    self.device_id = protocol::format_device_id(&self.device_id);
                    self.form_error = None;
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), id_resp.id) {
                        let end = CCursor::new(self.device_id.chars().count());
                        state.cursor.set_char_range(Some(CCursorRange::one(end)));
                        state.store(ui.ctx(), id_resp.id);
                    }
                }
                ui.label(RichText::new("9 位数字，首位不能为 0；输入时自动按 XXX XXX XXX 分组").size(11.5).color(DIM));
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("连接密码").size(12.5).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let toggle = if self.show_password { "隐藏" } else { "显示" };
                        if ui
                            .add(Button::new(RichText::new(toggle).size(12.0).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            self.show_password = !self.show_password;
                        }
                    });
                });
                let pw_resp = ui.add(
                    TextEdit::singleline(&mut self.password)
                        .id(password_id())
                        .password(!self.show_password)
                        .hint_text("输入对方客户端上显示的连接密码")
                        .desired_width(f32::INFINITY)
                        .char_limit(128)
                        .margin(Margin::symmetric(12, 10)),
                );
                if pw_resp.changed() {
                    self.form_error = None;
                }
                let pw_enter = pw_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                if let Some(error) = &self.form_error {
                    ui.add_space(4.0);
                    error_banner(ui, error);
                }

                ui.add_space(10.0);
                let clicked = primary_button(ui, "开始连接", 46.0).clicked();
                if clicked || pw_enter {
                    submit = true;
                }
                ui.add_space(6.0);
                ui.add(
                    Label::new(
                        RichText::new("验证通过后直接进入远程桌面；若对方开启了「连接需要确认」，对方客户端会弹出允许提示。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );
            });
        submit
    }
}

impl App {
    /// Compact "recent devices" strip under the two main cards. Returns a device
    /// ID when the user clicks one of its "连接" buttons.
    fn ui_recent_devices(&mut self, ui: &mut Ui) -> Option<String> {
        let devices = self.host.history.recent_devices(4);
        if devices.is_empty() {
            return None;
        }
        let mut chosen = None;
        Frame::NONE
            .fill(Color32::from_rgb(10, 18, 32))
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(20, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("最近连接的设备").size(13.0).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("点击「连接」自动填入设备 ID").size(11.0).color(DIM));
                    });
                });
                ui.add_space(8.0);
                let gap = 12.0;
                let count = devices.len().max(1) as f32;
                let col = ((ui.available_width() - gap * (count - 1.0)) / count).max(140.0);
                ui.horizontal(|ui| {
                    for (index, device) in devices.iter().enumerate() {
                        if index > 0 {
                            ui.add_space(gap);
                        }
                        Frame::NONE
                            .fill(Color32::from_rgb(13, 24, 40))
                            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                            .corner_radius(12)
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(col - 26.0);
                                // Frame contents inherit the outer horizontal layout,
                                // so reset to a vertical stack for each card.
                                ui.vertical(|ui| {
                                    ui.set_width(col - 26.0);
                                    ui.horizontal(|ui| {
                                        let platform = protocol::platform_label(&device.platform);
                                        let name = device.display_name().to_string();
                                        ui.add(
                                            Label::new(RichText::new(name).size(13.0).strong().color(TEXT))
                                                .truncate(),
                                        );
                                        if !platform.is_empty() {
                                            ui.label(RichText::new(platform).size(10.5).color(DIM));
                                        }
                                    });
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(protocol::format_device_id(&device.id))
                                            .size(11.5)
                                            .color(ACCENT),
                                    );
                                    ui.add_space(4.0);
                                    let connected_at = if device.last_connected_at_ms > 0 {
                                        crate::history::format_timestamp(device.last_connected_at_ms)
                                    } else {
                                        "手动添加".to_string()
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(connected_at).size(10.5).color(DIM));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if small_primary(ui, "连接").clicked() {
                                                chosen = Some(device.id.clone());
                                            }
                                        });
                                    });
                                });
                            });
                    }
                });
            });
        chosen
    }
}

pub(super) fn fmt_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(super) fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}
