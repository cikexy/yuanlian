use super::*;

use eframe::egui::{
    Align, Button, CentralPanel, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText,
    ScrollArea, Shadow, Stroke, TextEdit, Ui,
};

use crate::host_config::Config;
use crate::host_state::{
    APPROVAL_TIMEOUT_SECS, ConnectedInfo, PendingApprovalInfo, Runtime, now_ms,
};
use crate::host_ops;
use crate::protocol;

/// Rounded card used for every panel inside the main sheet (UU Remote style:
/// white fill, hairline border and a very soft shadow).
pub(super) fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .shadow(Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(31, 56, 110, 14),
        })
        .inner_margin(Margin::symmetric(24, 20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Divider that spans the full card width (edge to edge) like UU's cards,
/// even though the card body is inset by its 24 px inner margin.
pub(super) fn card_rule(ui: &mut Ui) {
    let content = ui.max_rect();
    let top = ui.cursor().top();
    let rect = egui::Rect::from_min_size(
        Pos2::new(content.left() - 24.0, top),
        Vec2::new(content.width() + 48.0, 1.0),
    );
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(1.0);
}

/// Small link-style text button (no frame) in the accent colour.
pub(super) fn link_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(Button::new(RichText::new(text).size(12.5).color(ACCENT)).frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Main content sheet: the window/ sidebar colour stays visible as a thin
/// gutter around a near-white rounded panel, matching UU Remote's layout.
pub(super) fn main_panel(ctx: &Context, add: impl FnOnce(&mut Ui)) {
    CentralPanel::default()
        .frame(Frame::NONE.fill(BG).inner_margin(Margin {
            left: 0,
            right: 12,
            top: 8,
            bottom: 12,
        }))
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, CornerRadius::same(14), MAIN_BG);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                add(ui);
            });
        });
}

/// Scrollable page body inside a main sheet with the UU-like page heading.
pub(super) fn page_body(ui: &mut Ui, heading: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .id_salt(("page", heading))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered(ui, |ui| {
                ui.add_space(24.0);
                ui.label(title(heading, 26.0));
                ui.add_space(16.0);
                add(ui);
                ui.add_space(20.0);
            });
        });
}

fn toggle(ui: &mut Ui, on: bool) -> egui::Response {
    let (r, response) = ui.allocate_exact_size(Vec2::new(42.0, 24.0), Sense::click());
    ui.painter().rect_filled(
        r,
        r.height() / 2.0,
        if on { ACCENT } else { Color32::from_rgb(196, 203, 214) },
    );
    let knob_x = if on { r.right() - 12.0 } else { r.left() + 12.0 };
    ui.painter().circle_filled(Pos2::new(knob_x, r.center().y), 9.0, CARD);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    pub(super) fn ui_dashboard(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        main_panel(ctx, |ui| {
            page_body(ui, "远程协助", |ui| {
                self.ui_host_alerts(ui, rt, cfg);
                card(ui, |ui| self.local_device(ui, ctx, rt, cfg));
                ui.add_space(16.0);
                card(ui, |ui| self.partner_device(ui, ctx));
            });
        });
    }

    fn local_device(&mut self, ui: &mut Ui, ctx: &Context, rt: &Runtime, cfg: &Config) {
        // ---- card header: title + allow-assistance toggle
        ui.horizontal(|ui| {
            ui.label(title("本设备", 17.5));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let toggle_response = toggle(ui, cfg.allow_assistance)
                    .on_hover_text("关闭将断开当前被控会话，仍可协助其他设备");
                if toggle_response.clicked() {
                    if let Err(error) = host_ops::set_assistance(&self.host, !cfg.allow_assistance) {
                        self.toast(error, true);
                    }
                    self.show_local_password = false;
                }
                ui.add_space(2.0);
                ui.label(RichText::new("允许他人远程协助").size(13.5).color(TEXT));
            });
        });
        ui.add_space(14.0);
        card_rule(ui);
        ui.add_space(18.0);

        if !cfg.allow_assistance {
            ui.label(RichText::new("已关闭远程协助，本机不会接收他人的连接请求。").size(13.0).color(MUTED));
            return;
        }
        if !rt.online || cfg.id.is_none() {
            ui.label(
                RichText::new(rt.last_error.as_deref().unwrap_or("正在连接中继服务器…"))
                    .size(13.0)
                    .color(WARN),
            );
            ui.add_space(2.0);
            if link_button(ui, "前往设置检查中继服务器").clicked() {
                self.tab = HomeTab::Settings;
            }
            return;
        }
        let id = protocol::format_device_id(cfg.id.as_deref().unwrap_or_default());
        let fixed = cfg.custom_password.is_some();
        let busy = rt.connected.is_some();
        let available = ui.available_width();

        ui.horizontal(|ui| {
            // ---- device ID column
            ui.vertical(|ui| {
                ui.set_width(236.0);
                ui.label(RichText::new("本设备 ID").size(12.5).color(DIM));
                ui.add_space(4.0);
                let id_response = ui.add(
                    Label::new(title(&id, 25.0))
                        .sense(Sense::click())
                        .truncate(),
                );
                if id_response.clone().on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("点击复制 ID").clicked() {
                    ctx.copy_text(id.clone());
                    self.toast("设备 ID 已复制", false);
                }
                ui.add_space(4.0);
                if link_button(ui, "复制 ID").clicked() {
                    ctx.copy_text(id.clone());
                    self.toast("设备 ID 已复制", false);
                }
            });

            // ---- verification code column
            ui.vertical(|ui| {
                ui.set_width((available - 236.0 - 128.0).max(260.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("验证方式：").size(12.5).color(DIM));
                    let method = if fixed { "自定义固定验证码" } else { "仅使用临时验证码" };
                    let verify_popup = Id::new("verify_method_popup");
                    let method_resp = ui.add_enabled(
                        !busy,
                        Label::new(RichText::new(method).size(12.5).color(MUTED))
                            .sense(Sense::click()),
                    )
                    .on_hover_text("点击切换验证方式");
                    paint_icon_at(
                        ui.painter(),
                        Icon::ChevronDown,
                        Pos2::new(method_resp.rect.right() + 10.0, method_resp.rect.center().y + 1.0),
                        13.0,
                        MUTED,
                        None,
                    );
                    ui.add_space(14.0);
                    if method_resp.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(verify_popup));
                    }
                    if ui.memory(|m| m.is_popup_open(verify_popup)) {
                        egui::popup::popup_below_widget(
                            ui,
                            verify_popup,
                            &method_resp,
                            egui::PopupCloseBehavior::CloseOnClickOutside,
                            |ui| {
                                ui.set_min_width(176.0);
                                if ui.button("复制验证码").clicked() {
                                    ctx.copy_text(rt.password.clone());
                                    self.toast("验证码已复制", false);
                                    ui.close_menu();
                                }
                                if !fixed && ui.button("立即刷新验证码").clicked() {
                                    host_ops::regenerate_password(&self.host);
                                    ui.close_menu();
                                }
                                if ui
                                    .button(if fixed { "修改或取消固定验证码" } else { "设置固定验证码" })
                                    .clicked()
                                {
                                    self.tab = HomeTab::Settings;
                                    ui.close_menu();
                                }
                            },
                        );
                    }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let show = self.show_local_password && !busy;
                    let value = if show { rt.password.as_str() } else { "••••••••" };
                    ui.add(
                        Label::new(
                            title(value, 23.0)
                                .color(if show { ACCENT } else { TEXT })
                                .extra_letter_spacing(if show { 0.6 } else { 1.8 }),
                        )
                        .truncate(),
                    );
                    ui.add_space(2.0);
                    let toggle_label = if show { "隐藏" } else { "显示" };
                    let response = ui.add_enabled(
                        !busy,
                        Button::new(RichText::new(toggle_label).size(12.5).color(ACCENT)).frame(false),
                    );
                    if response.clicked() {
                        self.show_local_password = !show;
                    }
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new(if fixed {
                        "自定义验证码长期有效，可在设置中修改"
                    } else {
                        "每次远程协助结束后自动刷新"
                    })
                    .size(12.0)
                    .color(DIM),
                );
            });

            // ---- share button
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let share = ui.add(
                    Button::new(RichText::new("复制并分享").size(13.5).color(TEXT))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(8)
                        .min_size(Vec2::new(112.0, 38.0)),
                );
                if share.clicked() {
                    ctx.copy_text(format!("远联设备 ID：{id}\n验证码：{}", rt.password));
                    self.toast("已复制设备 ID 和验证码，请仅分享给信任的人", false);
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
            self.toast("已自动填入设备 ID 和验证码", false);
            ctx.memory_mut(|m| m.request_focus(password_id()));
        } else if let Some(id) = protocol::valid_device_id(text.trim()) {
            self.device_id = protocol::format_device_id(&id);
            let saved = self.host.history.password_for(&id);
            self.form_error = None;
            match saved {
                Some(password) => {
                    self.password = password;
                    self.toast("已自动填入设备 ID 和记住的验证码", false);
                }
                None => {
                    self.password.clear();
                    self.toast("已自动填入设备 ID，请输入连接验证码", false);
                    ctx.memory_mut(|m| m.request_focus(password_id()));
                }
            }
        } else {
            self.toast("剪贴板中没有可识别的远联分享信息或 9 位设备 ID", true);
        }
    }

    fn partner_device(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.label(title("远控伙伴设备", 17.5));
        ui.add_space(3.0);
        ui.label(
            RichText::new("输入伙伴的设备 ID 和连接验证码，或粘贴对方分享的连接信息。")
                .size(12.5)
                .color(MUTED),
        );
        ui.add_space(14.0);
        card_rule(ui);
        ui.add_space(18.0);

        let remembered = !self.password.is_empty()
            && protocol::valid_device_id(&self.device_id).is_some_and(|id| {
                self.host.history.password_for(&id).as_deref() == Some(self.password.as_str())
            });

        let gap = 12.0;
        let button_width = 112.0;
        let field_width = ((ui.available_width() - gap * 2.0 - button_width) / 2.0).max(140.0);
        let input_height = 40.0;
        let mut submit = false;
        let mut paste_clicked = false;
        let mut toggle_show = false;

        // ---- labels row: three columns matching the inputs and button below
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                Vec2::new(field_width, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(field_width);
                    ui.label(RichText::new("伙伴的设备 ID").size(12.5).color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(Button::new(RichText::new("粘贴分享信息").size(12.0).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            paste_clicked = true;
                        }
                    });
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(field_width, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(field_width);
                    ui.label(RichText::new("连接验证码").size(12.5).color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.show_password { "隐藏" } else { "显示" };
                        if ui
                            .add(Button::new(RichText::new(label).size(12.0).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            toggle_show = true;
                        }
                    });
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(button_width, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(button_width);
                },
            );
        });
        if toggle_show {
            self.show_password = !self.show_password;
        }
        if paste_clicked {
            self.paste_shared_invite(ctx);
        }
        ui.add_space(5.0);

        // ---- inputs + connect button: one row, identical outer height, so the
        // button's top and bottom edges line up exactly with the input boxes.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // partner device ID
            let resp = ui.add(
                TextEdit::singleline(&mut self.device_id)
                    .hint_text("输入 9 位设备 ID")
                    .desired_width(field_width - 24.0)
                    .min_size(Vec2::new(field_width, input_height))
                    .margin(Margin::symmetric(12, 10)),
            );
            if resp.changed() {
                self.form_error = None;
                let previous = protocol::valid_device_id(&self.device_id);
                let mut raw = self.device_id.clone();
                let mut from_invite = false;
                if let Some((id, password)) = parse_invite(&raw) {
                    self.password = password;
                    raw = id;
                    from_invite = true;
                }
                self.device_id = protocol::format_device_id(&raw);
                if !from_invite {
                    let current = protocol::valid_device_id(&self.device_id);
                    if current != previous {
                        // Switching to another device: fill in its remembered password
                        // (or clear the previous device's password).
                        self.password = current
                            .as_deref()
                            .and_then(|id| self.host.history.password_for(id))
                            .unwrap_or_default();
                    }
                }
                if let Some(mut state) = TextEdit::load_state(ctx, resp.id) {
                    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(
                        self.device_id.chars().count(),
                    ))));
                    state.store(ctx, resp.id);
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ctx.memory_mut(|m| m.request_focus(password_id()));
            }

            // password
            let pw = ui.add(
                TextEdit::singleline(&mut self.password)
                    .id(password_id())
                    .password(!self.show_password)
                    .hint_text("输入连接验证码")
                    .desired_width(field_width - 24.0)
                    .min_size(Vec2::new(field_width, input_height))
                    .char_limit(64)
                    .margin(Margin::symmetric(12, 10)),
            );
            if pw.changed() {
                self.form_error = None;
            }
            submit = pw.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            // connect button aligned with the inputs
            let ready = protocol::valid_device_id(&self.device_id).is_some() && !self.password.is_empty();
            let button = Button::new(
                RichText::new("连接")
                    .size(15.0)
                    .family(crate::fonts::semibold_family())
                    .color(ON_ACCENT),
            )
            .fill(if ready { ACCENT } else { Color32::from_rgb(190, 198, 210) })
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(Vec2::new(button_width, input_height));
            if ui.add_enabled(ready, button).clicked() {
                submit = true;
            }
        });

        if remembered {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                status_dot(ui, OK);
                ui.label(RichText::new("已自动填入上次连接成功的验证码").size(12.0).color(DIM));
            });
        }
        if submit {
            self.begin_connect(ctx);
        }
        if let Some(error) = &self.form_error {
            ui.add_space(8.0);
            error_banner(ui, error);
        }
    }
}

fn parse_invite(text: &str) -> Option<(String, String)> {
    let value = text.trim().strip_prefix("远联设备 ID：")?;
    for key in ["验证码：", "临时密码：", "自定义密码："] {
        if let Some((id, password)) = value.split_once(key) {
            let password = crate::host_config::normalize_custom_password(password).ok()?;
            return Some((protocol::valid_device_id(id.trim())?, password));
        }
    }
    None
}

#[test]
fn recognizes_shared_invitation_with_newline_or_space() {
    for sep in ["\r\n", " ", ""] {
        assert_eq!(
            parse_invite(&format!("远联设备 ID：123 456 789{sep}验证码：a4b5c6")),
            Some(("123456789".into(), "a4b5c6".into()))
        );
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
        Button::new(
            RichText::new(label)
                .size(13.0)
                .family(crate::fonts::semibold_family())
                .color(ON_ACCENT),
        )
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(8)
        .min_size(Vec2::new(66.0, 32.0)),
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
        Button::new(RichText::new(label).size(12.5).color(RED_LIGHT))
            .fill(Color32::from_rgb(255, 246, 246))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(250, 214, 214)))
            .corner_radius(8)
            .min_size(Vec2::new(0.0, 32.0)),
    )
}

pub(super) fn ribbon(ui: &mut Ui, fill: Color32, border: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(12)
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
            ui.add_space(12.0);
        }
        if let Some(connected) = rt.connected.clone() {
            self.ui_controlled_card(ui, &connected, cfg);
            ui.add_space(12.0);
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
                        ui.label(title("有设备请求控制本机", 15.5));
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
                        ui.label(title("本机正在被远程控制", 15.5));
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
