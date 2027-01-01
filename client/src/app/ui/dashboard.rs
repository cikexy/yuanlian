use super::*;

use eframe::egui::{
    Align, Button, CentralPanel, Color32, Frame, Label, Layout, Margin, RichText, ScrollArea,
    Shadow, Stroke, TextEdit, Ui,
};

use crate::host_config::Config;
use crate::host_ops;
use crate::host_state::{
    APPROVAL_TIMEOUT_SECS, ConnectedInfo, PendingApprovalInfo, Runtime, now_ms,
};
use crate::protocol;

/// OpenRemote-style content card: pure white surface, hairline border, 14 px
/// radius, 24 px padding and only a whisper of shadow.
pub(super) fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(0.85_f32, BORDER))
        .corner_radius(14)
        .shadow(Shadow {
            offset: [0, 2],
            blur: 12,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(16, 24, 40, 12),
        })
        .inner_margin(Margin::same(24))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Hairline divider spanning the card's inner content width.
pub(super) fn card_rule(ui: &mut Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
}

/// Small ghost/link text button in the accent colour.
pub(super) fn link_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        Button::new(
            RichText::new(text)
                .size(15.0)
                .family(crate::fonts::semibold_family())
                .color(ACCENT),
        )
        .frame(false),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Main content surface: flat white area to the right of the grey sidebar,
/// matching OpenRemote's desktop layout (no tinted rounded sheet).
pub(super) fn main_panel(ctx: &Context, add: impl FnOnce(&mut Ui)) {
    CentralPanel::default()
        .frame(Frame::NONE.fill(MAIN_BG))
        .show(ctx, |ui| {
            add(ui);
        });
}

/// Scrollable page body: centred column up to 980 px wide with 32 px page
/// padding, white background. The page title lives in the top bar.
pub(super) fn page_body(ui: &mut Ui, heading: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .id_salt(("page", heading))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered(ui, |ui| {
                ui.add_space(16.0);
                add(ui);
                ui.add_space(48.0);
            });
        });
}

fn field_label(ui: &Ui, rect: Rect, label: &str) {
    ui.painter().text(
        rect.min + Vec2::new(0.0, 15.0),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(15.0),
        MUTED,
    );
}

fn field_icon(ui: &mut Ui, rect: Rect, icon: Icon, tip: &str) -> bool {
    let pos = rect.right_bottom() - Vec2::new(16.0, 31.0);
    let response = ui.interact(
        Rect::from_center_size(pos, Vec2::splat(30.0)),
        ui.id().with(tip),
        Sense::click(),
    );
    paint_icon(
        ui,
        icon,
        pos,
        22.0,
        if response.hovered() { ACCENT } else { MUTED },
        None,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
}

impl App {
    pub(super) fn ui_dashboard(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        main_panel(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("dashboard")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let pad = ((ui.available_width() - 1040.0) / 2.0).max(20.0);
                    let mut body = ui.available_rect_before_wrap();
                    body.min.x += pad;
                    body.max.x -= pad;
                    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                        ui.set_width(body.width());
                        ui.add_space(if ui.available_height() >= 610.0 { 34.0 } else { 18.0 });
                        self.ui_host_alerts(ui, rt, cfg);
                        self.local_device(ui, ctx, rt, cfg);
                        ui.add_space(14.0);
                        self.frequent_devices(ui, ctx);
                        ui.add_space(20.0);
                        card_rule(ui);
                        ui.add_space(12.0);
                        self.partner_device(ui, ctx);
                        ui.add_space(16.0);
                    });
                });
        });
    }

    pub(super) fn ui_lan(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        main_panel(ctx, |ui| {
            page_body(ui, "局域网配对", |ui| {
                self.ui_host_alerts(ui, rt, cfg);
                let discovery = self.discovery.get_or_insert_with(Default::default);
                discovery.poll(cfg, rt.online);
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(title(&format!("附近的设备  {}",discovery.peers.len()),19.0));
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui| {
                            if link_button(ui, "重新搜索").clicked() {
                                *discovery = Default::default();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new("两台电脑打开此页即可互相发现。允许协助且中继在线时，本机会广播名称、系统和设备 ID。离开此页即停止。").color(MUTED));
                    if let Some(message) = &discovery.error {
                        ui.colored_label(WARN,message);
                    } else if discovery.peers.is_empty() {
                        ui.add_space(10.0);
                        ui.label(RichText::new("正在搜索… 若路由器隔离设备或拦截广播，可在下方手动连接。").color(DIM));
                    }
                    for (peer,_) in discovery.peers.values() {
                        ui.add_space(10.0);
                        card_rule(ui);
                        ui.horizontal(|ui| {
                            status_dot(ui,OK);
                            ui.add_sized([ui.available_width()*0.4,36.0],Label::new(title(&peer.name,16.)).truncate());
                            ui.label(protocol::platform_label(&peer.platform));
                            ui.label(protocol::format_device_id(&peer.id));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if small_primary(ui,"配对").clicked() {
                                    self.device_id = protocol::format_device_id(&peer.id);
                                    self.password.clear();
                                    self.show_password = false;
                                    self.form_error = None;
                                    ctx.memory_mut(|m| m.request_focus(password_id()));
                                }
                            });
                        });
                    }
                });
                ui.add_space(16.0);
                card(ui, |ui| {
                    ui.label(title("连接同一局域网的设备", 19.0));
                    ui.label(RichText::new("输入对方的设备 ID 和验证码。认证后优先使用 P2P，连接失败时文件传输暂停。").color(MUTED));
                    ui.add_space(12.0);
                    self.partner_device(ui, ctx);
                });
                ui.add_space(16.0);
                card(ui,|ui|{
                    ui.label(title("局域网唤醒",18.));
                    ui.label(RichText::new("目标网卡需支持并启用 Wake-on-LAN。只在本地网络发送唤醒包。").color(MUTED));
                    ui.horizontal(|ui|{
                        ui.add(TextEdit::singleline(&mut self.access.mac).char_limit(17).hint_text("网卡地址 02:11:22:33:44:55").desired_width(260.));
                        if small_secondary(ui,"发送唤醒包").clicked(){
                            match crate::access::wake(&self.access.mac){
                                Ok(())=>self.ui.toast("已发送，设备上线后可连接",false),
                                Err(e)=>self.ui.toast(e.to_string(),true)
                            }
                        }
                    });
                });
                ui.add_space(16.);
                ui.label(title("当前连接", 18.0));
                let mut count = 0;
                for window in &self.windows {
                    if let Some(mode) = self.connection_label(&window.device_id) {
                        count += 1;
                        ui.horizontal(|ui| {
                            status_dot(ui, OK);
                            ui.label(protocol::format_device_id(&window.device_id));
                            ui.label(mode);
                            if link_button(ui, "查看窗口").clicked() {
                                ctx.send_viewport_cmd_to(
                                    window.viewport,
                                    ViewportCommand::Minimized(false),
                                );
                                ctx.send_viewport_cmd_to(window.viewport, ViewportCommand::Focus);
                            }
                        });
                    }
                }
                if count == 0 {
                    ui.label(RichText::new("连接成功后，这里会显示画面是否已直连。").color(MUTED));
                }
            })
        });
    }

    fn local_device(&mut self, ui: &mut Ui, ctx: &Context, rt: &Runtime, cfg: &Config) {
        if !cfg.allow_assistance || !rt.online || cfg.id.is_none() {
            card(ui, |ui| {
                if !cfg.allow_assistance {
                    ui.label("已关闭远程协助，本机不会接收他人的连接请求。");
                    if small_primary(ui, "允许远程协助").clicked() {
                        self.set_assistance(true);
                    }
                } else {
                    ui.label(
                        RichText::new(rt.last_error.as_deref().unwrap_or("正在连接中继服务器…"))
                            .color(WARN),
                    );
                    if link_button(ui, "前往设置检查中继服务器").clicked() {
                        self.tab = HomeTab::Settings;
                    }
                }
            });
            return;
        }
        let id = protocol::format_device_id(cfg.id.as_deref().unwrap_or_default());
        let fixed = cfg.verifier.is_some();
        let busy = rt.connected.is_some();
        let (panel, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 106.0), Sense::hover());
        ui.painter().rect_stroke(
            panel,
            10.0,
            Stroke::new(1.0_f32, BORDER),
            StrokeKind::Inside,
        );
        let w = panel.width() / 3.0;
        let column = |n: f32| {
            Rect::from_min_size(
                panel.min + Vec2::new(n * w + 20.0, 0.0),
                Vec2::new(w - 40.0, 106.0),
            )
        };
        for n in [1.0, 2.0] {
            ui.painter().vline(
                panel.left() + n * w,
                panel.top() + 24.0..=panel.bottom() - 24.0,
                Stroke::new(1.0_f32, BORDER),
            );
        }
        let font = FontId::new((w / 10.2).min(29.0), crate::fonts::semibold_family());

        let left = column(0.0);
        field_label(ui, left, "本机 ID");
        let number = ui.painter().text(
            left.left_bottom() - Vec2::new(0.0, 31.0),
            Align2::LEFT_CENTER,
            &id,
            font.clone(),
            TEXT,
        );
        let copy = ui
            .interact(number, ui.id().with("copy_id"), Sense::click())
            .on_hover_text("复制设备 ID");
        if field_icon(ui, left, Icon::Copy, "复制设备 ID") || copy.clicked() {
            ctx.copy_text(id.clone());
            self.ui.toast("设备 ID 已复制", false);
        }
        let mid = column(1.0);
        field_label(
            ui,
            mid,
            if fixed {
                "固定验证码"
            } else {
                "临时验证码"
            },
        );
        let visible = self.show_local_password && !busy;
        let value = if fixed { "已设置" } else if visible {
            rt.password.as_str()
        } else {
            "••••••••"
        };
        let mut job = egui::text::LayoutJob::simple_singleline(value.to_owned(), font, TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(mid.width() - 34.0);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            mid.left_bottom() - Vec2::new(0.0, 31.0 + galley.size().y / 2.0),
            galley,
            TEXT,
        );
        if !fixed && field_icon(
            ui,
            mid,
            if visible { Icon::EyeOff } else { Icon::Eye },
            "显示或隐藏验证码",
        ) && !busy
        {
            self.show_local_password = !visible;
        }
        if !busy {
            let refresh = mid.translate(Vec2::new(0.0, -48.0));
            if field_icon(ui, refresh, Icon::Refresh, "更换验证码") {
                if fixed {
                    self.tab = HomeTab::Settings;
                } else {
                    host_ops::regenerate_password(&self.ui.host);
                }
                self.show_local_password = false;
            }
        }
        let share = column(2.0).shrink2(Vec2::new(6.0, 28.0));
        let response = ui
            .interact(share, ui.id().with("share"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            share,
            9.0,
            if response.hovered() {
                Color32::from_rgb(208, 228, 255)
            } else {
                ACCENT_SOFT
            },
        );
        paint_icon(
            ui,
            Icon::Share,
            share.center() - Vec2::new(63.0, 0.0),
            21.0,
            ACCENT,
            None,
        );
        ui.painter().text(
            share.center() + Vec2::new(13.0, 0.0),
            Align2::CENTER_CENTER,
            if fixed { "复制设备 ID" } else { "复制分享信息" },
            FontId::proportional(17.0),
            ACCENT,
        );
        if response.clicked() {
            if fixed { ctx.copy_text(id.clone().to_string()); self.ui.toast("已复制设备 ID，固定密码请另行告知",false); return; }
            ctx.copy_text(format!("远联设备 ID：{id}\n验证码：{}", rt.password));
            self.ui.toast("已复制设备 ID 和验证码", false);
        }
    }

    fn paste_shared_invite(&mut self, ctx: &Context) {
        let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(text) => text,
            Err(error) => {
                self.ui.toast(format!("无法读取剪贴板：{error}"), true);
                return;
            }
        };
        if let Some((id, password)) = parse_invite(&text) {
            self.device_id = protocol::format_device_id(&id);
            self.password = password;
            self.form_error = None;
            self.ui.toast("已自动填入设备 ID 和验证码", false);
            ctx.memory_mut(|m| m.request_focus(password_id()));
        } else if let Some(id) = protocol::valid_device_id(text.trim()) {
            self.device_id = protocol::format_device_id(&id);
            let saved = self.ui.host.history.password_for(&id);
            self.form_error = None;
            match saved {
                Some(password) => {
                    self.password = password;
                    self.ui.toast("已自动填入设备 ID 和记住的验证码", false);
                }
                None => {
                    self.password.clear();
                    self.ui.toast("已自动填入设备 ID，请输入连接验证码", false);
                    ctx.memory_mut(|m| m.request_focus(password_id()));
                }
            }
        } else {
            self.ui
                .toast("剪贴板中没有可识别的远联分享信息或 9 位设备 ID", true);
        }
    }

    fn partner_device(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            ui.label(title("连接其他设备", 22.0));
            ui.add_space(6.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            paint_icon(ui, Icon::Copy, rect.center(), 20.0, ACCENT, None);
            if link_button(ui, "粘贴分享信息").clicked() {
                self.paste_shared_invite(ctx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_button(ui, "观看模式").clicked() {
                    self.begin_connect_with(ctx, true);
                }
                ui.add(TextEdit::singleline(&mut *self.access.code).password(true).char_limit(6).hint_text("动态码（可选）").desired_width(112.));
            });
        });
        ui.add_space(5.0);
        let button = (ui.available_width() * 0.19).min(175.0);
        let field = (ui.available_width() - button - 24.0) / 2.0;
        let mut submit = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.spacing_mut().interact_size.y = 48.0;
            let previous = protocol::valid_device_id(&self.device_id);
            let margin = Margin {
                left: 44,
                right: 12,
                top: 10,
                bottom: 10,
            };
            let resp = ui.add(
                TextEdit::singleline(&mut self.device_id)
                    .hint_text(RichText::new("输入设备 ID").color(DIM))
                    .font(FontId::proportional(16.0))
                    .desired_width(field - margin.sum().x)
                    .margin(margin)
                    .vertical_align(Align::Center)
                    .min_size(Vec2::new(field, 48.0)),
            );
            paint_icon(
                ui,
                Icon::Monitor,
                resp.rect.left_center() - Vec2::new(22.0, 0.0),
                20.0,
                MUTED,
                None,
            );
            if resp.changed() {
                self.access.code=Default::default();
                self.form_error = None;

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
                        self.password = current
                            .as_deref()
                            .and_then(|id| self.ui.host.history.password_for(id))
                            .unwrap_or_default();
                    }
                }
                if let Some(mut state) = TextEdit::load_state(ctx, resp.id) {
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(
                            self.device_id.chars().count(),
                        ))));
                    state.store(ctx, resp.id);
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ctx.memory_mut(|m| m.request_focus(password_id()));
            }

            let margin = Margin {
                right: 42,
                ..margin
            };
            let pw = ui.add(
                TextEdit::singleline(&mut self.password)
                    .id(password_id())
                    .hint_text(RichText::new("输入验证码").color(DIM))
                    .font(FontId::proportional(16.0))
                    .password(!self.show_password)
                    .char_limit(64)
                    .desired_width(field - margin.sum().x)
                    .margin(margin)
                    .vertical_align(Align::Center)
                    .min_size(Vec2::new(field, 48.0)),
            );
            paint_icon(
                ui,
                Icon::Lock,
                pw.rect.left_center() - Vec2::new(22.0, 0.0),
                20.0,
                MUTED,
                None,
            );
            let eye = Rect::from_center_size(
                pw.rect.right_center() + Vec2::new(20.0, 0.0),
                Vec2::splat(32.0),
            );
            paint_icon(
                ui,
                if self.show_password {
                    Icon::EyeOff
                } else {
                    Icon::Eye
                },
                eye.center(),
                19.0,
                MUTED,
                None,
            );
            if ui
                .interact(eye, ui.id().with("show_partner"), Sense::click())
                .on_hover_text("显示或隐藏验证码")
                .clicked()
            {
                self.show_password = !self.show_password;
            }
            if pw.changed() {
                self.form_error = None;
            }
            submit = pw.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui
                .add_sized(
                    [button, 48.0],
                    Button::new(title("连接", 18.0).color(ON_ACCENT))
                        .fill(ACCENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(8),
                )
                .clicked()
            {
                submit = true;
            }
        });
        if submit {
            self.begin_connect(ctx);
        }
        if let Some(error) = &self.form_error {
            error_banner(ui, error);
        } else if !self.password.is_empty()
            && protocol::valid_device_id(&self.device_id).is_some_and(|id| {
                self.ui.host.history.password_for(&id).as_deref() == Some(self.password.as_str())
            })
        {
            ui.label(
                RichText::new("已填入上次连接成功的验证码，可直接连接")
                    .size(12.5)
                    .color(MUTED),
            );
        }
    }
}

fn parse_invite(text: &str) -> Option<(String, String)> {
    let (label, value) = text.trim().split_once(['：', ':'])?;
    if label.trim_end() != "远联设备 ID" {
        return None;
    }
    let (header, password) = value.split_once(['：', ':'])?;
    let id = ["验证码", "临时密码", "自定义密码"]
        .iter()
        .find_map(|key| header.trim_end().strip_suffix(*key))?;
    let password = crate::host_config::normalize_custom_password(password).ok()?;
    Some((protocol::valid_device_id(id.trim())?, password))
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

#[test]
fn shared_invitation_preserves_colons_and_labels_in_password() {
    for label in ["验证码", "临时密码", "自定义密码"] {
        for (first, second) in [(":", ":"), ("：", ":"), (":", "："), ("：", "：")] {
            let text = format!("远联设备 ID {first} 123456789\n{label} {second} ab:验证码：cd");
            assert_eq!(
                parse_invite(&text),
                Some(("123456789".into(), "ab:验证码：cd".into()))
            );
        }
    }
    assert!(parse_invite("远联设备 ID:123456789 备注:abcd").is_none());
}

pub(super) fn centered<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let avail = ui.available_width();
    let content = (avail - 64.0).clamp(0.0, 980.0);
    let pad = ((avail - content) * 0.5).max(24.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.spacing_mut().item_spacing.y = 8.0;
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
        .corner_radius(255)
        .min_size(Vec2::new(64.0, 30.0)),
    )
}

pub(super) fn small_secondary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).color(TEXT))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(255)
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

pub(super) fn danger_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(13.0).color(DANGER))
            .fill(Color32::from_rgba_unmultiplied(229, 72, 77, 26))
            .stroke(Stroke::NONE)
            .corner_radius(255)
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

pub(super) fn ribbon(ui: &mut Ui, fill: Color32, border: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(14)
        .inner_margin(Margin::symmetric(20, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

impl App {
    pub(super) fn ui_host_alerts(&mut self, ui: &mut Ui, rt: &Runtime, cfg: &Config) {
        if let Some(pending) = rt.pending_approval.clone() {
            self.ui.ui_pending_card(ui, &pending);
            ui.add_space(12.0);
        }
        if let Some(connected) = rt.connected.clone() {
            self.ui_controlled_card(ui, &connected, cfg);
            ui.add_space(12.0);
        }
    }
}

impl WindowUi {
    fn ui_pending_card(&mut self, ui: &mut Ui, pending: &PendingApprovalInfo) {
        let elapsed = now_ms().saturating_sub(pending.since_ms) / 1000;
        let remaining = APPROVAL_TIMEOUT_SECS.saturating_sub(elapsed);
        let request_id = pending.request_id.clone();
        let mut decision: Option<bool> = None;
        let shield=Id::new(("curtain",&request_id));
        let mut curtain=ui.data(|d|d.get_temp::<bool>(shield).unwrap_or(false));
        let key=Id::new(("mic",&request_id));
        let mut microphone=ui.data(|d|d.get_temp::<bool>(key).unwrap_or(false));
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
                        #[cfg(windows)]
                        let supported=crate::windows_startup::supports_curtain();
                        #[cfg(not(windows))]
                        let supported=cfg!(target_os="macos");
                        if supported {
                            let note=if cfg!(windows){"本次遮住本机屏幕 · Ctrl+Alt+F10 结束协助"}else{"本次遮住本机屏幕 · 点击本机按钮结束协助"};
                            if ui.checkbox(&mut curtain,note).changed(){ui.data_mut(|d|d.insert_temp(shield,curtain));}
                        }
                        if ui.checkbox(&mut microphone,"仅本次直连共享麦克风").changed(){ui.data_mut(|d|d.insert_temp(key,microphone));}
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
            match host_ops::approve(&self.host, &request_id, allow,microphone,curtain) {
                Ok(()) => self.toast(
                    if allow {
                        "已允许对方控制本机"
                    } else {
                        "已拒绝本次连接请求"
                    },
                    false,
                ),
                Err(error) => self.toast(error.message().to_string(), true),
            }
        }
    }
}

impl App {
    fn ui_controlled_card(&mut self, ui: &mut Ui, connected: &ConnectedInfo, cfg: &Config) {
        let elapsed = now_ms().saturating_sub(connected.connected_at_ms) / 1000;
        let input_mode = if cfg.allow_input {
            "允许远程键鼠"
        } else {
            "仅观看模式"
        };
        let audio_mode = if cfg.send_audio {
            "共享系统声音"
        } else {
            "不共享系统声音"
        };
        let clipboard_mode = if cfg.sync_clipboard {
            "同步剪贴板"
        } else {
            "不同步剪贴板"
        };
        let rt = self
            .ui
            .host
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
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
                let host = &self.ui.host;
                if cfg.terminal_enabled {
                    ui.horizontal_wrapped(|ui| {
                        for (owner,(total,detached)) in host.terminals.activity() {
                            ui.label(RichText::new(format!("{owner} · 终端 {total} 个，后台 {detached} 个")).color(ACCENT));
                        }
                        if rt.terminal_disabled.as_ref() == Some(&connected.request_id) {
                            ui.label("本次协助已禁用终端");
                        } else if small_secondary(ui,"本次禁用并停止终端").clicked(){
                            host_ops::disable_terminal(host);
                        }
                    });
                }
                if connected.microphone && small_secondary(ui,"停止本次麦克风共享").clicked(){
                    let _=self.ui.host.host_tx.try_send(crate::host_state::HostCommand::StopMicrophone);
                }
                if rt.files.is_some() && small_secondary(ui, "文件传输").clicked() {
                    self.ui.files_open = true;
                }
            },
        );
        if disconnect {
            match host_ops::disconnect(&self.ui.host) {
                Ok(()) => self.ui.toast("已断开对方的远程控制", false),
                Err(error) => self.ui.toast(error.message().to_string(), true),
            }
        }
    }
}

impl WindowUi {
    pub(super) fn ui_pending_overlay(&mut self, ctx: &Context, rt: &Runtime) {
        let Some(pending) = rt.pending_approval.clone() else {
            return;
        };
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
