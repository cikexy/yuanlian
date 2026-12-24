//! In-session top bar, "控制中心" dropdown and network-details popup, modelled
//! after UU Remote's connected window: brand + peer name, active display tab,
//! signal/timer chip on the left and the control-center button on the right.

use super::*;

use eframe::egui::{
    Align, Align2, Button, Color32, Context, FontId, Frame, Id, Key, Label, Layout, Margin, Order,
    Pos2, Rect, Response, RichText, Shadow, Stroke, StrokeKind, TextEdit, TopBottomPanel, Ui, Vec2,
};

use crate::host_config::Config;
use crate::protocol;

const BAR_CONTROL_H: f32 = 32.0;
const MENU_ROW_H: f32 = 36.0;
const SUB_ROW_H: f32 = 34.0;

impl App {
    /// Draws the session top bar (and its dropdowns). Returns `true` when the
    /// user chose "退出远控" / disconnected from the control center.
    pub(super) fn ui_session_bar(
        &mut self,
        ctx: &Context,
        status: &Status,
        rtt: Option<u32>,
        audio_active: bool,
        resolution: &str,
        fps_text: &str,
        host_cfg: &Config,
    ) -> bool {
        let connected = status.is_connected();
        let (peer_name, platform) = match status {
            Status::Connected { peer_name, platform } => (peer_name.as_str(), platform.as_str()),
            Status::Connecting { .. } => ("正在建立会话", ""),
            Status::Error { .. } => ("会话未建立", ""),
            Status::Idle => ("", ""),
        };
        let platform_label = protocol::platform_label(platform);
        let elapsed_secs = self
            .session_started
            .map(|start| start.elapsed().as_secs())
            .unwrap_or(0);

        let mut cc_clicked = false;
        let mut stats_clicked = false;
        let mut stats_rect = Rect::NOTHING;

        let bar = TopBottomPanel::top("session_top_bar")
            .frame(
                Frame::NONE
                    .fill(TOPBAR_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    Vec2::new(width, BAR_CONTROL_H),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        brand_mark(ui, 26.0);
                        ui.add_space(4.0);

                        let right_reserved = if connected { 124.0 } else { 0.0 };
                        let chips_reserved = if connected { 240.0 } else { 0.0 };
                        let name_max = (ui.available_width() - right_reserved - chips_reserved)
                            .clamp(90.0, 260.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(name_max, BAR_CONTROL_H),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let label = ui.add(Label::new(title(peer_name, 15.0)).truncate());
                                if !platform_label.is_empty() {
                                    label.on_hover_text(format!("{peer_name} · {platform_label}"));
                                }
                            },
                        );

                        if connected {
                            ui.add_space(4.0);
                            let chip = display_chip(ui, resolution);
                            if !platform_label.is_empty() {
                                chip.on_hover_text(format!(
                                    "{peer_name} · {platform_label} · 当前共享的显示屏（{resolution}）"
                                ));
                            }
                            ui.add_space(4.0);
                            let stats = stats_chip(ui, elapsed_secs, self.show_net_stats);
                            stats_rect = stats.rect;
                            if stats.clicked() {
                                stats_clicked = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if control_center_button(ui, self.show_control_center).clicked() {
                                    cc_clicked = true;
                                }
                            });
                        } else {
                            let (text, color) = match status {
                                Status::Connecting { .. } => ("连接中…", WARN),
                                Status::Error { .. } => ("连接失败", DANGER),
                                _ => ("", DIM),
                            };
                            if !text.is_empty() {
                                let (dot, _) =
                                    ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 4.0, color);
                                ui.label(RichText::new(text).size(12.5).color(MUTED));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !platform_label.is_empty() {
                                    ui.label(RichText::new(platform_label).size(12.0).color(MUTED));
                                }
                            });
                        }
                    },
                );
            });
        let bar_bottom = bar.response.rect.bottom();

        if !connected {
            self.close_session_popups(ctx);
            return false;
        }

        if stats_clicked {
            self.show_net_stats = !self.show_net_stats;
            if self.show_net_stats {
                self.show_control_center = false;
                self.control_submenu = None;
                self.release_text_focus(ctx);
            }
        }
        if cc_clicked {
            self.show_control_center = !self.show_control_center;
            self.control_submenu = None;
            if self.show_control_center {
                self.show_net_stats = false;
            } else {
                self.release_text_focus(ctx);
            }
        }
        if (self.show_control_center || self.show_net_stats)
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.close_session_popups(ctx);
            return false;
        }

        let popup_open = self.show_control_center || self.show_net_stats;
        if popup_open {
            // Invisible click-catching layer under the dropdown/card: any click
            // outside dismisses the popup, like UU's menu.
            let screen = ctx.screen_rect();
            let mut dismiss = false;
            egui::Area::new(Id::new("session_popup_backdrop"))
                .order(Order::Foreground)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    let (_, response) = ui.allocate_exact_size(screen.size(), Sense::click());
                    if response.clicked() || response.secondary_clicked() {
                        dismiss = true;
                    }
                });
            if dismiss {
                self.close_session_popups(ctx);
                return false;
            }
        }

        let mut disconnect = false;
        if self.show_control_center {
            disconnect = self.ui_control_center(
                ctx,
                bar_bottom,
                audio_active,
                resolution,
                fps_text,
            );
        } else if self.show_net_stats {
            self.ui_net_stats(ctx, bar_bottom, stats_rect, rtt, resolution, fps_text, host_cfg);
        }

        if !self.show_control_center {
            self.control_submenu = None;
            self.release_text_focus(ctx);
        }
        disconnect
    }

    pub(super) fn release_text_focus(&mut self, ctx: &Context) {
        if self.text_focus {
            ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
            self.text_focus = false;
        }
    }

    pub(super) fn close_session_popups(&mut self, ctx: &Context) {
        self.show_control_center = false;
        self.show_net_stats = false;
        self.control_submenu = None;
        self.release_text_focus(ctx);
    }

    fn ui_control_center(
        &mut self,
        ctx: &Context,
        bar_bottom: f32,
        audio_active: bool,
        resolution: &str,
        fps_text: &str,
    ) -> bool {
        let (audio_muted, remote_audio_error, clipboard_enabled, clipboard_error) = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.audio_muted,
                guard.audio_remote_error.clone(),
                guard.clipboard_enabled,
                guard.clipboard_error,
            )
        };
        let mut disconnect = false;
        let mut hovered_sub: Option<ControlSubmenu> = None;
        let mut hovered_plain_row = false;
        let mut sub_rects: Vec<(ControlSubmenu, Rect)> = Vec::new();

        let area = egui::Area::new(Id::new("session_control_center"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_TOP, Vec2::new(-14.0, bar_bottom + 6.0))
            .movable(false)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(12)
                    .shadow(menu_shadow())
                    .inner_margin(Margin::symmetric(8, 8))
                    .show(ui, |ui| {
                        ui.set_width(248.0);
                        ui.spacing_mut().item_spacing.y = 1.0;

                        let r = control_menu_row(
                            ui,
                            Icon::Monitor,
                            "显示屏 1",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Display, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Display);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::SwitchScreen,
                            "切换下一个屏幕",
                            "Ctrl+Alt+→",
                            false,
                            false,
                            false,
                        );
                        let _ = r.on_hover_text("当前版本一次仅共享被控端的一块显示屏");

                        let r = control_menu_row(
                            ui,
                            Icon::Picture,
                            "画质",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Quality, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Quality);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::Window,
                            "窗口",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Window, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Window);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::Volume,
                            "声音",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Sound, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Sound);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::Usb,
                            "外设",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Peripherals, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Peripherals);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::Cube,
                            "工具",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Tools, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Tools);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::Grid,
                            "更多",
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::More, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::More);
                        }

                        menu_divider(ui);
                        let fs_label = if self.fullscreen { "退出全屏" } else { "全屏" };
                        let r = control_menu_row(
                            ui,
                            Icon::Fullscreen,
                            fs_label,
                            "Ctrl+Alt+F",
                            false,
                            false,
                            true,
                        );
                        if r.hovered() {
                            hovered_plain_row = true;
                        }
                        if r.clicked() {
                            self.fullscreen = !self.fullscreen;
                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
                            hovered_plain_row = true;
                        }
                        menu_divider(ui);
                        let r = control_menu_row(
                            ui,
                            Icon::Exit,
                            "退出远控",
                            "",
                            false,
                            true,
                            true,
                        );
                        if r.hovered() {
                            hovered_plain_row = true;
                        }
                        if r.clicked() {
                            disconnect = true;
                        }
                    });
            });
        let menu_rect = area.response.rect;

        if let Some(sub) = hovered_sub {
            self.control_submenu = Some(sub);
        } else if hovered_plain_row {
            self.control_submenu = None;
        }

        if self.control_submenu != Some(ControlSubmenu::Tools) {
            self.release_text_focus(ctx);
        }

        let mut close_menu = false;
        if let Some(kind) = self.control_submenu {
            if let Some(&(_, row_rect)) = sub_rects.iter().find(|(k, _)| *k == kind) {
                let sub_width = 288.0;
                let left_x = menu_rect.left() - sub_width - 6.0;
                let x = if left_x >= 8.0 {
                    left_x
                } else {
                    menu_rect.right() + 6.0
                };
                let screen = ctx.screen_rect();
                let y = (row_rect.top() - 8.0).min((screen.bottom() - 220.0).max(bar_bottom + 6.0));
                egui::Area::new(Id::new("session_control_submenu"))
                    .order(Order::Foreground)
                    .fixed_pos(Pos2::new(x, y))
                    .movable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(12)
                            .shadow(menu_shadow())
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(268.0);
                                ui.spacing_mut().item_spacing.y = 3.0;
                                match kind {
                                    ControlSubmenu::Display => {
                                        if submenu_option_row(
                                            ui,
                                            "显示屏 1",
                                            resolution,
                                            true,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            close_menu = true;
                                        }
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            "当前正在共享被控端的一块显示屏；如需切换显示器，请在对方电脑的「设置 → 画面与显示」中修改。",
                                        );
                                    }
                                    ControlSubmenu::Quality => {
                                        submenu_info_row(ui, "分辨率", resolution);
                                        submenu_info_row(
                                            ui,
                                            "当前帧率",
                                            &format!("{fps_text} fps"),
                                        );
                                        submenu_info_row(ui, "画面编码", "JPEG");
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            "画质由被控端「设置 → 画面与显示」决定（分辨率上限、帧率上限与压缩质量）。",
                                        );
                                    }
                                    ControlSubmenu::Window => {
                                        if submenu_option_row(
                                            ui,
                                            "全屏显示",
                                            "Ctrl+Alt+F",
                                            self.fullscreen,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            self.fullscreen = !self.fullscreen;
                                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(
                                                self.fullscreen,
                                            ));
                                        }
                                        let size = ctx.screen_rect().size();
                                        submenu_info_row(
                                            ui,
                                            "窗口大小",
                                            &format!("{:.0}×{:.0}", size.x, size.y),
                                        );
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            "连接后可自由拖拽窗口边缘调整大小，远程画面会按比例自动适应窗口。",
                                        );
                                    }
                                    ControlSubmenu::Sound => {
                                        if audio_active {
                                            if submenu_option_row(
                                                ui,
                                                "静音远程声音",
                                                "",
                                                audio_muted,
                                                true,
                                            )
                                            .clicked()
                                            {
                                                let mut guard = self
                                                    .shared
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                guard.audio_muted = !audio_muted;
                                            }
                                        } else {
                                            let text = if remote_audio_error.is_some() {
                                                "对方未共享系统声音"
                                            } else {
                                                "未收到远程声音"
                                            };
                                            let _ = submenu_option_row(
                                                ui, text, "", false, false,
                                            );
                                        }
                                        submenu_divider(ui);
                                        if let Some(reason) =
                                            remote_audio_error.filter(|r| !r.is_empty())
                                        {
                                            submenu_hint(
                                                ui,
                                                &format!("对方未能共享系统声音：{reason}"),
                                            );
                                        } else {
                                            submenu_hint(
                                                ui,
                                                "播放被控端默认输出设备的系统声音（不采集麦克风）。",
                                            );
                                        }
                                    }
                                    ControlSubmenu::Peripherals => {
                                        let clip = if !clipboard_enabled {
                                            "已关闭"
                                        } else if clipboard_error {
                                            "写入失败"
                                        } else {
                                            "已开启（文字 + 截图）"
                                        };
                                        submenu_info_row(ui, "剪贴板同步", clip);
                                        submenu_info_row(ui, "外设重定向", "暂未支持");
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            "会话中可直接用 Cmd/Ctrl+C、X、V 同步文字与截图；当前版本暂不支持摄像头、打印机、U 盘等外设。",
                                        );
                                    }
                                    ControlSubmenu::Tools => {
                                        ui.label(
                                            RichText::new("发送文字到远程").size(12.5).color(DIM),
                                        );
                                        let send_id = send_text_id();
                                        let mut send_clicked = false;
                                        ui.horizontal(|ui| {
                                            let btn_w = 50.0;
                                            let edit_w =
                                                (ui.available_width() - btn_w - 8.0).max(90.0);
                                            let edit = ui.add(
                                                TextEdit::singleline(&mut self.text_input)
                                                    .id(send_id)
                                                    .hint_text("输入要发送的文字…")
                                                    .desired_width(edit_w - 16.0)
                                                    .min_size(Vec2::new(edit_w, 30.0))
                                                    .char_limit(MAX_TEXT_INPUT)
                                                    .margin(Margin::symmetric(8, 4)),
                                            );
                                            self.text_focus = edit.has_focus();
                                            let enter = edit.lost_focus()
                                                && ui.input(|i| i.key_pressed(Key::Enter));
                                            let send = ui.add(
                                                Button::new(
                                                    RichText::new("发送")
                                                        .size(12.5)
                                                        .color(ON_ACCENT),
                                                )
                                                .fill(ACCENT)
                                                .stroke(Stroke::NONE)
                                                .corner_radius(7)
                                                .min_size(Vec2::new(btn_w, 30.0)),
                                            );
                                            if send.clicked() || enter {
                                                send_clicked = true;
                                            }
                                        });
                                        if send_clicked {
                                            self.send_text();
                                            ctx.memory_mut(|m| m.request_focus(send_id));
                                            self.text_focus = true;
                                        }
                                        ui.add_space(2.0);
                                        submenu_divider(ui);
                                        if submenu_option_row(
                                            ui,
                                            "打开配置文件夹",
                                            "",
                                            false,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            self.open_config_dir();
                                            close_menu = true;
                                        }
                                        submenu_hint(
                                            ui,
                                            "文字会直接发送到被控端当前的输入焦点，最多 4000 个字符。",
                                        );
                                    }
                                    ControlSubmenu::More => {
                                        let rtt_label = rtt_or_dash(
                                            self.shared
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .rtt_ms,
                                        );
                                        if submenu_option_row(
                                            ui, "网络详情", &rtt_label, false, true,
                                        )
                                        .clicked()
                                        {
                                            self.show_net_stats = true;
                                            self.show_control_center = false;
                                            self.control_submenu = None;
                                            self.release_text_focus(ctx);
                                        }
                                        if submenu_option_row(
                                            ui, "关于远联", "", false, true,
                                        )
                                        .clicked()
                                        {
                                            self.show_about = true;
                                            close_menu = true;
                                        }
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            &format!(
                                                "远联 v{} · 经中继服务器转发连接",
                                                env!("CARGO_PKG_VERSION")
                                            ),
                                        );
                                    }
                                }
                            });
                    });
            }
        }

        if close_menu {
            self.show_control_center = false;
            self.control_submenu = None;
            self.release_text_focus(ctx);
        }
        disconnect
    }

    fn ui_net_stats(
        &mut self,
        ctx: &Context,
        bar_bottom: f32,
        anchor: Rect,
        rtt: Option<u32>,
        _resolution: &str,
        fps_text: &str,
        host_cfg: &Config,
    ) {
        let decode_ms = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frame_latency_ms;
        let rtt_text = rtt.map(|v| format!("{v} ms")).unwrap_or_else(|| "—".to_string());
        let screen = ctx.screen_rect();
        let x = if anchor == Rect::NOTHING {
            screen.right() - 330.0
        } else {
            anchor.left() - 18.0
        };
        let x = x.clamp(12.0, (screen.right() - 312.0).max(12.0));
        let secure = host_cfg.server.starts_with("wss://") || host_cfg.server.starts_with("https://");

        egui::Area::new(Id::new("session_net_stats"))
            .order(Order::Foreground)
            .fixed_pos(Pos2::new(x, bar_bottom + 6.0))
            .movable(false)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(12)
                    .shadow(menu_shadow())
                    .inner_margin(Margin::symmetric(18, 16))
                    .show(ui, |ui| {
                        ui.set_width(268.0);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::hover());
                            paint_icon(ui, Icon::SignalBars, rect.center(), 17.0, OK, None);
                            ui.add_space(2.0);
                            ui.label(title(format!("网络延时：{rtt_text}"), 15.5));
                        });
                        stats_divider(ui);
                        stats_row(
                            ui,
                            "帧延时",
                            &decode_ms
                                .map(|ms| format!("{ms} ms"))
                                .unwrap_or_else(|| "—".to_string()),
                        );
                        stats_row(ui, "帧率", &format!("{fps_text} fps"));
                        stats_row(ui, "带宽占用", &format!("{:.1} Mbps", self.bandwidth_mbps));
                        stats_row(ui, "丢包率", "0.0%（TCP）");
                        stats_divider(ui);
                        stats_row(
                            ui,
                            "加密通道",
                            if secure {
                                "WSS 中继转发（TLS）"
                            } else {
                                "WS 中继转发（未加密）"
                            },
                        );
                        stats_row(ui, "被控端 IP", "经中继转发（已隐藏）");
                        stats_row(ui, "控制端 IP", "本机（经中继转发）");
                        stats_row(
                            ui,
                            "客户端版本",
                            &format!("v{}", env!("CARGO_PKG_VERSION")),
                        );
                        stats_row(ui, "客户端系统", crate::host_config::platform_name());
                        stats_divider(ui);
                        stats_row(ui, "编解码器", "JPEG（软件编/解码）");
                        stats_row(ui, "编码模式", "整帧 JPEG");
                        stats_row(ui, "采集方式", "xcap 显示器采集");
                    });
            });
    }
}

fn rtt_or_dash(rtt: Option<u32>) -> String {
    rtt.map(|v| format!("{v} ms")).unwrap_or_else(|| "—".to_string())
}

fn menu_shadow() -> Shadow {
    Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(31, 56, 110, 36),
    }
}

fn fmt_clock(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn display_chip(ui: &mut Ui, resolution: &str) -> Response {
    let label = "显示屏 1";
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            FontId::proportional(13.5),
            Color32::from_rgb(36, 43, 54),
        )
    });
    let width = 35.0 + galley.size().x + 13.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, CARD);
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(1.0_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );
    paint_icon_at(
        painter,
        Icon::Monitor,
        Pos2::new(rect.left() + 20.5, rect.center().y),
        16.0,
        Color32::from_rgb(56, 66, 82),
        None,
    );
    painter.galley(
        Pos2::new(rect.left() + 35.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );
    let _ = resolution;
    response
}

fn stats_chip(ui: &mut Ui, elapsed_secs: u64, open: bool) -> Response {
    let timer = fmt_clock(elapsed_secs);
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(timer, FontId::proportional(12.5), MUTED)
    });
    let width = 37.0 + galley.size().x;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::click());
    let painter = ui.painter();
    let fill = if open {
        Color32::from_rgb(228, 238, 255)
    } else if response.hovered() {
        Color32::from_rgb(244, 247, 252)
    } else {
        Color32::from_rgb(248, 250, 253)
    };
    painter.rect_filled(rect, 9.0, fill);
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(
            1.0_f32,
            if open {
                Color32::from_rgb(190, 208, 242)
            } else {
                BORDER_SOFT
            },
        ),
        StrokeKind::Inside,
    );
    paint_icon_at(
        painter,
        Icon::SignalBars,
        Pos2::new(rect.left() + 15.0, rect.center().y),
        14.0,
        OK,
        None,
    );
    painter.galley(
        Pos2::new(rect.left() + 26.0, rect.center().y - galley.size().y * 0.5),
        galley,
        MUTED,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("会话状态与网络详情")
}

fn control_center_button(ui: &mut Ui, open: bool) -> Response {
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            "控制中心".to_string(),
            FontId::new(14.0, crate::fonts::semibold_family()),
            TEXT,
        )
    });
    let width = 11.0 + 17.0 + 6.0 + galley.size().x + 12.0;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::click());
    let painter = ui.painter();
    if open {
        painter.rect_filled(rect, 9.0, Color32::from_rgb(211, 220, 234));
    } else if response.hovered() {
        painter.rect_filled(rect, 9.0, Color32::from_rgb(226, 233, 244));
    }
    paint_icon_at(
        painter,
        Icon::ControlCenter,
        Pos2::new(rect.left() + 19.5, rect.center().y),
        17.0,
        Color32::from_rgb(45, 55, 72),
        None,
    );
    painter.galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn control_menu_row(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    trailing: &str,
    chevron: bool,
    danger: bool,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, MENU_ROW_H), Sense::click());
    let hovered = enabled && response.hovered();
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect.shrink2(Vec2::new(0.0, 1.0)), 8.0, Color32::from_rgb(242, 245, 250));
    }
    let text_color = if !enabled {
        Color32::from_rgb(156, 165, 178)
    } else if danger {
        DANGER
    } else {
        Color32::from_rgb(36, 43, 54)
    };
    let icon_color = if !enabled {
        Color32::from_rgb(166, 174, 186)
    } else if danger {
        DANGER
    } else {
        Color32::from_rgb(78, 89, 105)
    };
    paint_icon_at(
        painter,
        icon,
        Pos2::new(rect.left() + 18.0, rect.center().y),
        18.0,
        icon_color,
        None,
    );
    painter.text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(14.0, crate::fonts::semibold_family()),
        text_color,
    );
    if chevron {
        paint_icon_at(
            painter,
            Icon::ChevronRight,
            Pos2::new(rect.right() - 12.0, rect.center().y),
            13.0,
            if enabled {
                Color32::from_rgb(112, 122, 138)
            } else {
                Color32::from_rgb(178, 186, 198)
            },
            None,
        );
    } else if !trailing.is_empty() {
        painter.text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            trailing,
            FontId::proportional(12.0),
            Color32::from_rgb(140, 150, 164),
        );
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn menu_divider(ui: &mut Ui) {
    ui.add_space(2.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(2.0);
}

fn submenu_divider(ui: &mut Ui) {
    ui.add_space(2.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(2.0);
}

fn submenu_option_row(
    ui: &mut Ui,
    label: &str,
    trailing: &str,
    selected: bool,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, SUB_ROW_H), Sense::click());
    let hovered = enabled && response.hovered();
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, 8.0, Color32::from_rgb(242, 245, 250));
    }
    if selected {
        paint_icon_at(
            painter,
            Icon::Check,
            Pos2::new(rect.left() + 14.0, rect.center().y),
            14.0,
            if enabled { ACCENT } else { DIM },
            None,
        );
    }
    painter.text(
        Pos2::new(rect.left() + 29.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        if enabled { TEXT } else { DIM },
    );
    if !trailing.is_empty() {
        painter.text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            trailing,
            FontId::proportional(11.5),
            DIM,
        );
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn submenu_info_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(
            Vec2::new(92.0, 22.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(92.0);
                ui.label(RichText::new(label).size(12.5).color(MUTED));
            },
        );
        ui.add(Label::new(RichText::new(value).size(12.5).color(TEXT)).truncate());
    });
}

fn submenu_hint(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.add(Label::new(RichText::new(text).size(11.5).color(DIM)).wrap());
}

fn stats_divider(ui: &mut Ui) {
    ui.add_space(1.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(1.0);
}

fn stats_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(
            Vec2::new(92.0, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(92.0);
                ui.label(RichText::new(label).size(12.5).color(MUTED));
            },
        );
        ui.add(Label::new(RichText::new(value).size(12.5).color(TEXT)).truncate());
    });
}
