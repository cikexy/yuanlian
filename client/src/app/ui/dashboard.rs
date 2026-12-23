use super::*;

use eframe::egui::{
    Align, Button, CentralPanel, Color32, Frame, Label, Layout, Margin, RichText, ScrollArea,
    Stroke, Ui, TextEdit,
};

use crate::host_config::Config;
use crate::host_state::{
    APPROVAL_TIMEOUT_SECS, ConnectedInfo, PendingApprovalInfo, Runtime, now_ms,
};
use crate::host_ops;
use crate::protocol;

fn panel(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::NONE.fill(CARD).stroke(Stroke::new(1.0_f32, BORDER_SOFT)).corner_radius(9)
        .inner_margin(Margin::symmetric(23,20)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

fn toggle(ui: &mut Ui, on: bool) -> egui::Response {
    let (r, response) = ui.allocate_exact_size(Vec2::new(45.,24.), Sense::click());
    ui.painter().rect_filled(r,12., if on {ACCENT} else {Color32::from_rgb(170,181,199)});
    ui.painter().circle_filled(r.center() + Vec2::new(if on {10.5} else {-10.5},0.),9.,CARD);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    pub(super) fn ui_dashboard(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        CentralPanel::default().frame(Frame::NONE.fill(BG)).show(ctx, |ui| {
            ScrollArea::vertical().id_salt("assist").auto_shrink([false,false]).show(ui, |ui| {
                centered(ui, |ui| {
                    ui.add_space(22.);
                    ui.label(RichText::new("远程协助").strong().size(25.));
                    ui.add_space(13.);
                    self.ui_host_alerts(ui, rt, cfg);
                    panel(ui, |ui| self.local_device(ui,ctx,rt,cfg));
                    ui.add_space(14.);
                    panel(ui, |ui| self.partner_device(ui,ctx));
                    ui.add_space(16.);
                    let recent = self.host.history.recent_devices(3);
                    if !recent.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("最近连接").strong().size(16.));
                            ui.with_layout(Layout::right_to_left(Align::Center),|ui| {
                                if ui.link("全部记录  ›").clicked() { self.tab = HomeTab::History; }
                            });
                        });
                        ui.columns(recent.len(), |cols| {
                            for (ui, d) in cols.iter_mut().zip(recent) {
                                let inner = ui.available_width();
                                let clicked = Frame::NONE
                                    .fill(CARD)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(14, 10))
                                    .show(ui, |ui| {
                                        ui.set_min_width(inner - 28.0);
                                        ui.vertical(|ui| {
                                            ui.add(
                                                Label::new(RichText::new(d.display_name()).strong().size(14.0))
                                                    .truncate(),
                                            );
                                            ui.label(
                                                RichText::new(protocol::format_device_id(&d.id))
                                                    .size(12.0)
                                                    .color(MUTED),
                                            );
                                        });
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if clicked.clicked() {
                                    self.prefill_device(ctx, &d.id, "已选择设备，请输入当前验证码");
                                }
                            }
                        });
                    }
                });
            });
        });
    }

    fn local_device(&mut self, ui: &mut Ui, ctx: &Context, rt: &Runtime, cfg: &Config) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("本设备").size(18.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle(ui,cfg.allow_assistance).on_hover_text("关闭将断开当前被控会话，仍可协助其他设备").clicked() {
                    if let Err(e) = host_ops::set_assistance(&self.host,!cfg.allow_assistance) { self.toast(e,true); }
                    self.show_local_password = false;
                }
                ui.label("允许他人远程协助");
            });
        });
        ui.add_space(9.);
        ui.separator();
        ui.add_space(14.);
        if !cfg.allow_assistance {
            ui.label("已停止接收远程协助请求。你仍可连接伙伴设备。");
            return;
        }
        if !rt.online || cfg.id.is_none() {
            ui.label(RichText::new(rt.last_error.as_deref().unwrap_or("正在连接中继服务器…")).color(WARN));
            if ui.link("设置中继服务器").clicked() { self.tab = HomeTab::Settings; }
            return;
        }
        let id = protocol::format_device_id(cfg.id.as_deref().unwrap_or_default());
        let fixed = cfg.custom_password.is_some();
        let busy = rt.connected.is_some();
        let width = ui.available_width();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width*0.30);
                ui.label(RichText::new("本设备 ID").size(13.).color(DIM));
                if ui.add(Label::new(RichText::new(&id).size(25.).strong()).sense(Sense::click())).on_hover_text("点击复制 ID").clicked() {
                    ctx.copy_text(id.clone());
                    self.toast("设备 ID 已复制",false);
                }
                if ui.link("复制 ID").clicked() { ctx.copy_text(id.clone()); self.toast("设备 ID 已复制",false); }
            });
            ui.vertical(|ui| {
                ui.set_width(width*0.46);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if fixed {"固定验证码"} else {"临时验证码"}).size(13.).color(DIM));
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.menu_button("选项 ▾", |ui| {
                            if ui.button("复制验证码").clicked() { ctx.copy_text(rt.password.clone()); self.toast("验证码已复制",false); ui.close_menu(); }
                            if !fixed && ui.button("立即刷新").clicked() { host_ops::regenerate_password(&self.host); ui.close_menu(); }
                            if ui.button("设置固定验证码").clicked() { self.tab=HomeTab::Settings; ui.close_menu(); }
                        });
                    });
                });
                ui.horizontal(|ui| {
                    let show = self.show_local_password && !busy;
                    let value = if show { rt.password.as_str() } else { "••••••••" };
                    ui.allocate_ui_with_layout(
                        Vec2::new(width * 0.46 - 48.0, 32.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(Label::new(RichText::new(value).strong().size(24.0)).truncate());
                        },
                    );
                    if ui
                        .add_enabled(!busy, Button::new(if show { "隐藏" } else { "显示" }).frame(false))
                        .clicked()
                    {
                        self.show_local_password = !show;
                    }
                });
                ui.label(RichText::new(if fixed {"手动修改后生效"} else {"每次协助结束后刷新"}).color(DIM).size(12.));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!busy,Button::new("复制并分享").min_size(Vec2::new(118.,40.)).corner_radius(6)).clicked() {
                    ctx.copy_text(format!("远联设备 ID：{id}\n验证码：{}",rt.password));
                    self.toast("已复制 ID 和验证码，仅分享给信任的人",false);
                }
            });
        });
    }

    fn paste_shared_invite(&mut self, ctx: &Context) {
        let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(text) => text,
            Err(error) => {
                self.toast(format!("无法读取剪贴板：{error}"), true);
                return;
            }
        };
        if let Some((id, password)) = parse_invite(&text) {
            self.device_id = protocol::format_device_id(&id);
            self.password = password;
            self.form_error = None;
            self.toast("已识别分享信息并填入设备 ID 和验证码", false);
        } else if let Some(id) = protocol::valid_device_id(text.trim()) {
            self.device_id = protocol::format_device_id(&id);
            self.form_error = None;
            self.toast("已从剪贴板填入设备 ID", false);
        } else {
            self.toast("剪贴板中没有可识别的远联分享信息或 9 位设备 ID", true);
        }
        ctx.memory_mut(|m| m.request_focus(password_id()));
    }

    fn partner_device(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.label(RichText::new("远控伙伴设备").size(18.).strong());
        ui.label(RichText::new("输入伙伴的设备 ID 和验证码，或粘贴对方分享的连接信息。").size(13.).color(DIM));
        ui.add_space(9.);
        ui.separator();
        ui.add_space(12.);
        let field = (ui.available_width()-152.)/2.;
        let mut submit = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(field);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("伙伴设备 ID").size(13.).color(MUTED));
                    ui.menu_button("最近连接 ▾", |ui| {
                        let recent = self.host.history.recent_devices(10);
                        if recent.is_empty() { ui.label("暂无连接记录"); }
                        for d in recent {
                            if ui.button(format!("{}   {}",d.display_name(),protocol::format_device_id(&d.id))).clicked() {
                                self.prefill_device(ctx,&d.id,"已选择设备，请输入验证码");
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.add(Button::new(RichText::new("粘贴分享信息").size(12.0).color(ACCENT)).frame(false)).clicked() {
                        self.paste_shared_invite(ctx);
                    }
                });
                let resp = ui.add(TextEdit::singleline(&mut self.device_id).hint_text("输入 9 位设备 ID").desired_width(f32::INFINITY).margin(Margin::symmetric(12,11)));
                if resp.changed() {
                    self.password.clear();
                    if let Some((id, password)) = parse_invite(&self.device_id) {
                        self.password = password;
                        self.device_id = id;
                    }
                    self.device_id = protocol::format_device_id(&self.device_id);
                    self.form_error = None;
                    if let Some(mut state) = TextEdit::load_state(ctx,resp.id) {
                        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(self.device_id.chars().count()))));
                        state.store(ctx,resp.id);
                    }
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { ctx.memory_mut(|m| m.request_focus(password_id())); }
            });
            ui.vertical(|ui| {
                ui.set_width(field);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("设备验证码").size(13.).color(MUTED));
                    if ui.small_button(if self.show_password {"隐藏"} else {"显示"}).clicked() {self.show_password = !self.show_password;}
                });
                let pw = ui.add(TextEdit::singleline(&mut self.password).id(password_id()).password(!self.show_password).hint_text("输入连接密码").desired_width(f32::INFINITY).char_limit(64).margin(Margin::symmetric(12,11)));
                if pw.changed() {self.form_error = None;}
                submit = pw.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            ui.vertical(|ui| {
                ui.set_width(136.);
                let ready = protocol::valid_device_id(&self.device_id).is_some() && !self.password.is_empty();
                if ui.add_enabled(ready,Button::new(RichText::new("连接").color(ON_ACCENT).size(15.)).fill(if ready {ACCENT} else {Color32::from_rgb(170,179,195)}).min_size(Vec2::new(136.,40.)).corner_radius(6)).clicked() {submit = true;}
            });
        });
        if submit {self.begin_connect(ctx);}
        if let Some(error) = &self.form_error {error_banner(ui,error);}
    }
}

fn parse_invite(text: &str) -> Option<(String,String)> {
    let value = text.trim().strip_prefix("远联设备 ID：")?;
    for key in ["验证码：", "临时密码：", "自定义密码："] {
        if let Some((id, password)) = value.split_once(key) {
            let password = crate::host_config::normalize_custom_password(password).ok()?;
            return Some((protocol::valid_device_id(id.trim())?,password));
        }
    }
    None
}

#[test]
fn recognizes_shared_invitation_with_newline_or_space() {
    for sep in ["\r\n", " ", ""] {
        assert_eq!(parse_invite(&format!("远联设备 ID：123 456 789{sep}验证码：a4b5c6")), Some(("123456789".into(), "a4b5c6".into())));
    }
    assert!(parse_invite("123456789").is_none());
}

pub(super) fn centered<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let avail = ui.available_width();
    let content = (avail - 60.0).clamp(0.0, 1000.0);
    let pad = ((avail - content) * 0.5).max(18.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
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
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(8)
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

pub(super) fn danger_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).color(RED_LIGHT))
            .fill(Color32::from_rgb(255, 245, 245))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(251, 211, 211)))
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
                    let width = ui.available_width() - 184.0;
                    ui.vertical(|ui| {
                        ui.set_width(width);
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
                                    "{who}已通过密码验证（设备信息由对方填写），正在等待你确认。请求将在 {remaining} 秒后自动失效。"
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
                    let width = ui.available_width() - 155.0;
                    ui.vertical(|ui| {
                        ui.set_width(width);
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
