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
const MENU_ROW_H: f32 = 34.0;
const SUB_ROW_H: f32 = 34.0;

impl SessionWindow {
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
        let maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        let audio_muted = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .audio_muted;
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
        let (display_label,monitor_count,monitor_index) = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (format!("显示器 {}", guard.monitor_index + 1),guard.monitor_count,guard.monitor_index)
        };

        let mut cc_clicked = false;
        let mut stats_clicked = false;
        let mut close_clicked = false;
        let mut minimize_clicked = false;
        let mut maximize_clicked = false;
        let mut bar_clicked = false;
        let mut switch_clicked = false;
        let mut toggle_mute = false;
        let mut stats_rect = Rect::NOTHING;

        let bar_bottom = if self.fullscreen && connected {
            cc_clicked = self.floating.clicked;
            self.floating.rect.map_or(0., |r| r.bottom())
        } else {
        let bar = TopBottomPanel::top("session_top_bar")
            .frame(
                Frame::NONE
                    .fill(SESSION_BAR_BG)
                    .corner_radius(super::session::session_corners(ctx, true))
                    .stroke(Stroke::new(0.85_f32, BORDER_SOFT))
                    .inner_margin(Margin {
                        left: 12,
                        right: 14,
                        top: 2,
                        bottom: 2,
                    }),
            )
            .show(ctx, |ui| {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    Vec2::new(width, BAR_CONTROL_H),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if let Some(action) = traffic_lights(ui, BAR_CONTROL_H, connected, maximized, true) {
                            match action {
                                TrafficAction::Close => close_clicked = true,
                                TrafficAction::Minimize => minimize_clicked = true,
                                TrafficAction::Maximize => {
                                    self.fullscreen = true;
                                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                                    bar_clicked = true;
                                }
                            }
                        }
                        ui.add_space(8.0);

                        if connected {
                            let short_name = truncate_label(peer_name, 24);
                            let tab = device_tab(ui, &short_name);
                            if !platform_label.is_empty() {
                                tab.on_hover_text(format!("{peer_name} · {platform_label}"));
                            }
                            ui.add_space(6.0);
                            if monitor_count>1 && icon_button(ui,Icon::Grid,28.,"多屏拼接与独立窗口（仅直连）").clicked(){
                                if self.shared.lock().unwrap().link.as_ref().is_some_and(|l|l.live()){
                                    self.overview.active=!self.overview.active;
                                }else{self.ui.toast("多屏预览需要 P2P 直连",true);}
                            }
                            if monitor_count>1 && monitor_count<=6 && width>760.+monitor_count as f32*30.{
                                for i in 0..monitor_count{
                                    if ui.selectable_label(i==monitor_index,format!("屏 {}",i+1)).clicked(){
                                        self.send_host_control("select_monitor",Some(&i.to_string()));
                                    }
                                }
                            }else{
                            let chip = display_chip(ui, &display_label, resolution);
                            if !platform_label.is_empty() {
                                chip.on_hover_text(format!(
                                    "{peer_name} · {platform_label} · 当前共享的{display_label}（{resolution}）"
                                ));
                            }
                            }
                            ui.add_space(4.0);
                            if icon_button(ui, Icon::SwitchScreen, 32.0, "切换下一个屏幕（Ctrl+Alt+→）")
                                .clicked()
                            {
                                switch_clicked = true;
                            }
                            ui.add_space(2.0);
                            let stats = stats_chip(ui, elapsed_secs, self.show_net_stats);
                            stats_rect = stats.rect;
                            if stats.clicked() {
                                stats_clicked = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if control_center_button(ui, self.show_control_center).clicked() {
                                    cc_clicked = true;
                                }
                                if !self.view_only && width > 740. {
                                    let tip = if self.terminal.visible { "返回桌面" } else { "远程终端" };
                                    let icon = if self.terminal.visible { Icon::Monitor } else { Icon::Terminal };
                                    if icon_button(ui,icon,30.,tip).clicked(){ self.toggle_terminal(ctx); }
                                }
                                if audio_active {
                                    ui.add_space(2.0);
                                    let mute_icon = if audio_muted {
                                        Icon::VolumeOff
                                    } else {
                                        Icon::Volume
                                    };
                                    let tip = if audio_muted {
                                        "恢复远程声音"
                                    } else {
                                        "静音远程声音"
                                    };
                                    if icon_button(ui, mute_icon, 32.0, tip).clicked() {
                                        toggle_mute = true;
                                    }
                                }
                                ui.add_space(2.0);
                                let drag_w = ui.available_width().max(0.0);
                                if drag_w > 1.0 {
                                    let (_, drag) = ui.allocate_exact_size(
                                        Vec2::new(drag_w, BAR_CONTROL_H),
                                        Sense::click_and_drag(),
                                    );
                                    if drag.dragged() {
                                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                                    }
                                    if drag.double_clicked() {
                                        maximize_clicked = true;
                                    }
                                    if drag.clicked() {
                                        bar_clicked = true;
                                    }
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
                                ui.label(RichText::new(text).size(14.0).color(MUTED));
                            }
                            if !platform_label.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new(platform_label).size(12.5).color(DIM));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let drag_w = ui.available_width().max(0.0);
                                if drag_w > 1.0 {
                                    let (_, drag) = ui.allocate_exact_size(
                                        Vec2::new(drag_w, BAR_CONTROL_H),
                                        Sense::click_and_drag(),
                                    );
                                    if drag.dragged() {
                                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                                    }
                                }
                            });
                        }
                    },
                );
            });
        bar.response.rect.bottom()
        };

        if close_clicked {
            return true;
        }
        if minimize_clicked {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if maximize_clicked {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if switch_clicked {
            self.send_host_control("next_monitor", None);
        }
        if toggle_mute {
            let now_muted = {
                let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.audio_muted = !audio_muted;
                guard.audio_muted
            };
            self.ui.toast(
                if now_muted {
                    "已静音远程声音，再点一次恢复"
                } else {
                    "已恢复远程声音"
                },
                false,
            );
        }
        if !connected {
            self.close_session_popups(ctx);
            return false;
        }

        // Dismiss an open popup on a click outside it. This is evaluated from
        // last frame's rects instead of a full-screen overlay, so clicks on
        // menu rows/submenu options are never swallowed by a backdrop.
        let popup_open = self.show_control_center || self.show_net_stats;
        if popup_open {
            let click = ctx.input(|i| {
                if i.pointer.any_click() {
                    i.pointer.interact_pos()
                } else {
                    None
                }
            });
            if let Some(pos) = click {
                let in_topbar = if self.fullscreen {
                    self.floating.rect.is_some_and(|r|r.contains(pos))
                } else { pos.y < bar_bottom };
                let in_popup = self.control_menu_rect.is_some_and(|r| r.contains(pos))
                    || self.control_submenu_rect.is_some_and(|r| r.contains(pos))
                    || self.stats_popup_rect.is_some_and(|r| r.contains(pos));
                if !in_topbar && !in_popup {
                    self.close_session_popups(ctx);
                }
            }
        }

        if stats_clicked {
            self.show_net_stats = !self.show_net_stats;
            if self.show_net_stats {
                self.show_control_center = false;
                self.control_submenu = None;
                self.control_menu_rect = None;
                self.control_submenu_rect = None;
                self.release_text_focus(ctx);
            } else {
                self.stats_popup_rect = None;
            }
        }
        if cc_clicked {
            self.show_control_center = !self.show_control_center;
            self.control_submenu = None;
            self.control_submenu_rect = None;
            if self.show_control_center {
                self.show_net_stats = false;
                self.stats_popup_rect = None;
            } else {
                self.control_menu_rect = None;
                self.release_text_focus(ctx);
            }
        }
        if bar_clicked
            && !cc_clicked
            && !stats_clicked
            && (self.show_control_center || self.show_net_stats)
        {
            self.close_session_popups(ctx);
        }
        if (self.show_control_center || self.show_net_stats)
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.close_session_popups(ctx);
            return false;
        }

        let mut disconnect = false;
        if self.show_control_center {
            disconnect = self.ui_control_center(ctx, bar_bottom, audio_active, resolution, fps_text);
        } else {
            self.control_menu_rect = None;
            self.control_submenu_rect = None;
            if self.show_net_stats {
                self.ui_net_stats(ctx, bar_bottom, stats_rect, rtt, resolution, fps_text, host_cfg);
            } else {
                self.stats_popup_rect = None;
            }
        }

        if !self.show_control_center {
            self.control_submenu = None;
            self.control_menu_rect = None;
            self.control_submenu_rect = None;
            self.release_text_focus(ctx);
        }
        if !self.show_net_stats {
            self.stats_popup_rect = None;
        }
        disconnect
    }

    fn toggle_terminal(&mut self, ctx: &Context) {
        self.close_session_popups(ctx);
        if self.terminal.visible {
            self.terminal.hide();
        } else {
            let mut release = Vec::new();
            self.input.release_all(&mut release);
            self.send_msgs(&release);
            self.input.reset();
            self.remote_copy = None;
            if self.overview.active {
                self.overview.active = false;
                self.send_host_control("overview",Some("off"));
            }
            self.terminal.visible = true;
            if let Some(conn) = &self.conn {
                conn.set_workspace_focus(ctx.input(|i| i.focused),true);
            }
        }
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
        self.control_menu_rect = None;
        self.control_submenu_rect = None;
        self.stats_popup_rect = None;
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
        let (
            audio_muted,
            remote_audio_error,
            clipboard_enabled,
            clipboard_error,
            monitor_index,
            quality_preset,
        ) = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.audio_muted,
                guard.audio_remote_error.clone(),
                guard.clipboard_enabled,
                guard.clipboard_error,
                guard.monitor_index,
                guard.quality_preset.clone(),
            )
        };
        let display_label = format!("显示器 {}", monitor_index + 1);
        let maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        let mut disconnect = false;
        let mut close_menu = false;
        let mut hovered_sub: Option<ControlSubmenu> = None;
        let mut clicked_sub: Option<ControlSubmenu> = None;
        let mut hovered_plain_row = false;
        let mut sub_rects: Vec<(ControlSubmenu, Rect)> = Vec::new();

        let menu = egui::Area::new(Id::new("session_control_center"))
            .order(Order::Foreground).movable(false);
        let menu = if let Some(tab) = self.floating.rect.filter(|_| self.fullscreen) {
            let screen = ctx.screen_rect();
            let x = (tab.right()-262.).clamp(screen.left()+6.,(screen.right()-268.).max(screen.left()+6.));
            if tab.bottom()+400. > screen.bottom() && tab.top() > 400. {
                menu.pivot(Align2::LEFT_BOTTOM).fixed_pos(Pos2::new(x,tab.top()-6.))
            } else {
                menu.fixed_pos(Pos2::new(x,tab.bottom()+6.))
            }
        } else {
            menu.anchor(Align2::RIGHT_TOP, Vec2::new(-12.0, bar_bottom + 8.0))
        };
        let area = menu
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(252, 252, 253, 250))
                    .stroke(Stroke::new(0.85_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 210)))
                    .corner_radius(14)
                    .shadow(menu_shadow())
                    .inner_margin(Margin::same(5))
                    .show(ui, |ui| {
                        ui.set_width(250.0);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        let r = control_menu_row(
                            ui,
                            Icon::Monitor,
                            &display_label,
                            "",
                            true,
                            false,
                            true,
                        );
                        sub_rects.push((ControlSubmenu::Display, r.rect));
                        if r.hovered() {
                            hovered_sub = Some(ControlSubmenu::Display);
                        }
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Display);
                        }

                        let r = control_menu_row(
                            ui,
                            Icon::SwitchScreen,
                            "切换下一个屏幕",
                            "Ctrl+Alt+→",
                            false,
                            false,
                            true,
                        );
                        if r.hovered() {
                            hovered_plain_row = true;
                        }
                        if r.clicked() {
                            self.send_host_control("next_monitor", None);
                            close_menu = true;
                            hovered_plain_row = true;
                        }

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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Quality);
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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Window);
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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Sound);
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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Peripherals);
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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::Tools);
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
                        if r.clicked() {
                            clicked_sub = Some(ControlSubmenu::More);
                        }

                        menu_divider(ui);
                        let fs_label = if self.fullscreen {
                            "退出全屏幕"
                        } else {
                            "进入全屏幕"
                        };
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
                            close_menu = true;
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
        self.control_menu_rect = Some(menu_rect);

        if let Some(sub) = clicked_sub {
            self.control_submenu = Some(sub);
        } else if let Some(sub) = hovered_sub {
            self.control_submenu = Some(sub);
        } else if hovered_plain_row {
            self.control_submenu = None;
        }

        if self.control_submenu != Some(ControlSubmenu::Tools) {
            self.release_text_focus(ctx);
        }

        let mut submenu_rect: Option<Rect> = None;
        if let Some(kind) = self.control_submenu {
            if let Some(&(_, row_rect)) = sub_rects.iter().find(|(k, _)| *k == kind) {
                let sub_width = 332.0;
                let left_x = menu_rect.left() - sub_width - 6.0;
                let x = if left_x >= 8.0 {
                    left_x
                } else {
                    menu_rect.right() + 6.0
                };
                let screen = ctx.screen_rect();
                let y = (row_rect.top() - 8.0)
                    .min((screen.bottom() - 240.0).max(screen.top() + 6.0));
                let sub = egui::Area::new(Id::new("session_control_submenu"))
                    .order(Order::Foreground)
                    .fixed_pos(Pos2::new(x, y))
                    .movable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(252, 252, 253, 250))
                            .stroke(Stroke::new(0.85_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 210)))
                            .corner_radius(14)
                            .shadow(menu_shadow())
                            .inner_margin(Margin::same(5))
                            .show(ui, |ui| {
                                ui.set_width(322.0);
                                ui.spacing_mut().item_spacing.y = 0.0;
                                match kind {
                                    ControlSubmenu::Display => {
                                        let label =
                                            format!("{display_label}（当前共享）");
                                        if submenu_option_row(
                                            ui,
                                            &label,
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
                                            "点击主菜单的「切换下一个屏幕」或按 Ctrl+Alt+→ 可切换到被控端的下一块显示屏（需对方连接多块显示屏）；也可在对方电脑的「设置 → 画面与显示」中固定选择。",
                                        );
                                    }
                                    ControlSubmenu::Quality => {
                                        let presets = [
                                            ("auto", "跟随被控端设置", "原始画质"),
                                            ("original", "清晰优先", "最高 3840 px"),
                                            ("balanced", "均衡", "最高 1920 px"),
                                            ("smooth", "省流", "最高 1280 px"),
                                        ];
                                        for (id, label, trailing) in presets {
                                            let selected = quality_preset == id;
                                            if submenu_option_row(
                                                ui, label, trailing, selected, true,
                                            )
                                            .clicked()
                                                && !selected
                                            {
                                                self.send_host_control("quality", Some(id));
                                            }
                                        }
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            &format!(
                                                "当前画面 {} · {fps_text} fps。画质调整仅对本次连接有效，断开后恢复。",
                                                resolution
                                            ),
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
                                            close_menu = true;
                                        }
                                        if submenu_option_row(
                                            ui,
                                            "最大化窗口",
                                            "",
                                            maximized,
                                            !self.fullscreen,
                                        )
                                        .clicked()
                                        {
                                            ctx.send_viewport_cmd(ViewportCommand::Maximized(
                                                !maximized,
                                            ));
                                            close_menu = true;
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
                                            "窗口模式保持原比例。全屏时铺满屏幕，拖动浮动按钮可调整位置。按 Ctrl+Alt+F 退出全屏。",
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
                                                let now_muted = {
                                                    let mut guard = self
                                                        .shared
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner());
                                                    guard.audio_muted = !audio_muted;
                                                    guard.audio_muted
                                                };
                                                self.ui.toast(
                                                    if now_muted {
                                                        "已静音远程声音，再点一次恢复"
                                                    } else {
                                                        "已恢复远程声音"
                                                    },
                                                    false,
                                                );
                                            }
                                            submenu_info_row(
                                                ui,
                                                "当前状态",
                                                if audio_muted { "已静音" } else { "正在播放" },
                                            );
                                        } else if remote_audio_error.is_some() {
                                            submenu_info_row(
                                                ui, "当前状态", "对方未共享系统声音",
                                            );
                                        } else {
                                            submenu_info_row(ui, "当前状态", "未收到远程声音");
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
                                                "播放被控端默认输出设备的系统声音（不采集麦克风）。静音后仅本机停止播放并丢弃收到的音频包，再点一次恢复。",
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
                                        let available = !self.view_only && self.shared.lock().unwrap_or_else(|e| e.into_inner()).files.is_some();
                                        let label = if self.terminal.visible { "返回桌面" } else { "远程终端" };
                                        let terminal = submenu_option_row(ui, label, if self.view_only {"仅观看"} else {"原生 PTY"}, false, !self.view_only);
                                        if !self.terminal.visible && !self.view_only {
                                            terminal.clone().on_hover_text("Windows 被控端需以普通用户身份运行远联才能打开远程终端");
                                        }
                                        if terminal.clicked() && !self.view_only {
                                            self.toggle_terminal(ctx);
                                            close_menu = true;
                                        }
                                        if submenu_option_row(ui, "文件传输", if self.view_only {"仅观看"} else {"文件管理器"}, false, available).clicked() && available {
                                            self.ui.files_open = true;
                                            close_menu = true;
                                        }
                                        submenu_divider(ui);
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
                                            self.ui.open_config_dir();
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
                                            self.control_menu_rect = None;
                                            self.control_submenu_rect = None;
                                            self.release_text_focus(ctx);
                                        }
                                        if submenu_option_row(
                                            ui, "关于远联", "", false, true,
                                        )
                                        .clicked()
                                        {
                                            self.ui.show_about = true;
                                            close_menu = true;
                                        }
                                        submenu_divider(ui);
                                        submenu_hint(
                                            ui,
                                            &format!(
                                                "远联 v{} · 连接详情请点击信号图标",
                                                env!("CARGO_PKG_VERSION")
                                            ),
                                        );
                                    }
                                }
                            });
                    });
                submenu_rect = Some(sub.response.rect);
            }
        }
        self.control_submenu_rect = submenu_rect;

        if close_menu {
            self.show_control_center = false;
            self.control_submenu = None;
            self.control_menu_rect = None;
            self.control_submenu_rect = None;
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
        resolution: &str,
        fps_text: &str,
        host_cfg: &Config,
    ) {
        let (decode_ms, path, native, lan_note, codec_note, host_version, video_target, cipher, mux) = {
            let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (s.frame_latency_ms, s.video_path, s.frame.as_ref().and_then(|f| f.native.as_ref()).map(|p|p.stats),
                s.lan_note, s.codec_note.clone(), s.host_version.clone(), s.video_target, s.cipher,s.link.as_ref().is_some_and(|l|l.live()))
        };
        let direct = path.direct();
        let hardware = direct && decode_ms.is_none();
        let rtt_text = rtt.map(|v| format!("{v} ms")).unwrap_or_else(|| "—".to_string());
        let screen = ctx.screen_rect();
        let x = if anchor == Rect::NOTHING {
            screen.right() - 330.0
        } else {
            anchor.left() - 18.0
        };
        let x = x.clamp(12.0, (screen.right() - 312.0).max(12.0));
        let (relay, sample, switches, file_route)={
            let s=self.shared.lock().unwrap_or_else(|e|e.into_inner());
            let route = if self.view_only || s.files.is_none() {
                "未启用"
            } else if let Some(direct) = s.file_backend.as_ref().filter(|c| c.advanced()).and_then(|c| c.direct()) {
                if direct { "P2P 直连（QUIC）" } else { "加密中继 · 传块需授权" }
            } else if mux {
                "仅 P2P · 已就绪"
            } else {
                "等待直连"
            };
            (s.relay.clone(),s.route_sample.clone(),s.switches,route)
        };
        let relay=if relay.is_empty(){&host_cfg.server}else{&relay};
        let secure=relay.starts_with("wss://") || relay.starts_with("https://");

        let area = egui::Area::new(Id::new("session_net_stats"))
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
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::hover());
                            paint_icon(ui, Icon::SignalBars, rect.center(), 17.0, OK, None);
                            ui.add_space(2.0);
                            ui.label(title(format!("控制通道延时：{rtt_text}"), 15.5));
                        });
                        stats_divider(ui);
                        if let Some(ms) = self.first_frame_ms {
                            stats_row(ui,"连接到首帧",&format!("{ms} ms"));
                        }
                        if let Some(n)=native {
                            let ms=|us:u32|if us<5 {"<0.01 ms".into()} else {format!("{:.2} ms", us as f32/1000.)};
                            stats_row(ui,"取帧 / 编码",&format!("{} / {}", ms(n.capture_us),ms(n.encode_us)));
                            if let Some(us)=n.read_us {stats_row(ui,"画面包读取",&ms(us));}
                            stats_row(ui,"解码耗时",&ms(n.decode_us));
                        } else {
                            stats_row(ui,"解码耗时",&decode_ms.map(|ms|format!("{ms} ms")).unwrap_or_else(||"—".into()));
                        }
                        stats_row(ui,"解码 / 显示",&format!("{:.0} / {fps_text} fps",self.decoded_fps));
                        if let (Some(_), Some((fps, bps))) = (native, video_target) {
                            stats_row(ui, "编码目标", &format!("{fps} fps · {:.1} Mbps", bps as f32 / 1e6));
                        }
                        stats_row(ui, "有效带宽", &format!("{:.1} Mbps", self.bandwidth_mbps));
                        stats_row(ui, "画面分辨率", resolution);
                        stats_divider(ui);
                        if let Some(cipher)=cipher {
                            stats_row(ui, "控制通道", if mux {"P2P 直连（QUIC）"}else{"中继转发（端到端加密）"});
                            stats_row(ui, "设备认证", "双向证书 · OPAQUE");
                            stats_row(ui, "会话加密", cipher);
                            stats_row(ui, "中继信令", if secure {"WSS"} else {"WS（未加密）"});
                        }
                        stats_row(ui,"当前中继",relay.split_once("://").map_or(relay.as_str(),|(_,s)|s));
                        if let Some(sample)=&sample{
                            stats_row(ui,"中继往返 / 抖动",&format!("{} / {} ms",sample.ms,sample.jitter));
                            stats_row(ui,"探测超时 / 切换",&format!("{} / 3 · {} 次",sample.missed,switches));
                        }else if switches>0 {stats_row(ui,"中继切换",&format!("{switches} 次"));}
                        let delivery=native.and_then(|n|n.delivery);
                        stats_row(ui, "画面通道", if mux && matches!(path,crate::control::VideoPath::Relay) {"P2P 直连（QUIC）"}else if mux && matches!(path,crate::control::VideoPath::Lan) {"局域网直连（QUIC）"}else{path.label_for(delivery)});
                        stats_row(ui, "文件通道", file_route);
                        if let Some(d)=delivery {
                            stats_row(ui,"数据报 / 修复",&format!("{} 帧 / {} 帧",d.frames,d.repaired));
                            if d.fallback {stats_row(ui,"传输回退","已切回可靠传输");}
                        }
                        stats_row(
                            ui,
                            "本机版本",
                            &format!("v{}", env!("CARGO_PKG_VERSION")),
                        );
                        stats_row(ui, "本机系统", crate::host_config::platform_name());
                        stats_row(ui, "对方版本", host_version.as_deref().unwrap_or("对方未报告"));
                        if !direct && let Some(note) = lan_note {
                            stats_row(ui, "直连状态", note);
                            if !secure {
                                stats_row(ui, "跨网 P2P", "需使用 WSS 中继");
                            }
                        }
                        stats_divider(ui);
                        if let Some(n)=native {
                            stats_row(ui,"采集 / 编码",match n.backend {
                                1 => "DXGI · NVENC",
                                3 => "DXGI · 硬件 MFT",
                                2 => "SCK · VideoToolbox",
                                _ => "原生视频",
                            });
                            stats_row(ui,&format!("{} 解码",n.codec.label()),if n.nvdec {"NVDEC · 硬解"} else if n.openh264 {"OpenH264 · 软解"} else if n.software {"系统软解"} else if cfg!(windows) {"D3D11"} else {"VideoToolbox"});
                            if let Some(reason) = n.fallback {
                                stats_row(ui,"切换原因",reason);
                            }
                            if n.recoveries > 0 {
                                stats_row(ui,"画面恢复",&format!("{} 次", n.recoveries));
                            }
                            stats_row(ui, "显示", self.renderer.mode());
                        } else {
                            stats_row(ui, "编解码器", if hardware { "H.264 · FFmpeg" } else { "JPEG" });
                            stats_row(ui, "采集方式", "xcap 显示器采集");
                            if !hardware && let Some(note) = codec_note.as_deref() {
                                let mut lines = note.lines();
                                stats_row(ui, "原生视频", lines.next().unwrap_or("—"));
                                if let Some(detail) = lines.next() {
                                    stats_row(ui, "回退前收到", detail);
                                }
                                if let Some(detail) = lines.next() {
                                    stats_row(ui, "备用解码", detail);
                                }
                            }
                        }
                    });
            });
        self.stats_popup_rect = Some(area.response.rect);
    }
}

fn rtt_or_dash(rtt: Option<u32>) -> String {
    rtt.map(|v| format!("{v} ms")).unwrap_or_else(|| "—".to_string())
}

fn menu_shadow() -> Shadow {
    Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(16, 24, 40, 44),
    }
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn fmt_clock(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn device_tab(ui: &mut Ui, name: &str) -> Response {
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            name.to_string(),
            FontId::new(14.5, crate::fonts::semibold_family()),
            TEXT,
        )
    });
    let width = 12.0 + galley.size().x + 6.0 + 15.0 + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, CARD);
    painter.rect_stroke(
        rect,
        10.0,
        Stroke::new(0.85_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(rect.left() + 12.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );
    let shield_x = rect.right() - 12.0 - 7.5;
    paint_icon_at(
        painter,
        Icon::Shield,
        Pos2::new(shield_x, rect.center().y),
        15.0,
        OK,
        None,
    );
    response
}

fn display_chip(ui: &mut Ui, label: &str, resolution: &str) -> Response {
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            FontId::proportional(13.5),
            TEXT,
        )
    });
    let width = 12.0 + 16.0 + 6.0 + galley.size().x + 13.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, CARD);
    painter.rect_stroke(
        rect,
        10.0,
        Stroke::new(0.85_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );
    paint_icon_at(
        painter,
        Icon::Monitor,
        Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
        16.0,
        TEXT,
        None,
    );
    painter.galley(
        Pos2::new(rect.left() + 12.0 + 16.0 + 6.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );
    let _ = resolution;
    response
}

fn stats_chip(ui: &mut Ui, elapsed_secs: u64, open: bool) -> Response {
    let timer = fmt_clock(elapsed_secs);
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            timer,
            FontId::new(12.5, egui::FontFamily::Monospace),
            MUTED,
        )
    });
    let width = 35.0 + galley.size().x + 8.0;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::click());
    let painter = ui.painter();
    if open {
        painter.rect_filled(rect, 8.0, CARD);
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(0.85_f32, BORDER_SOFT),
            StrokeKind::Inside,
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 8.0, Color32::from_rgba_unmultiplied(255, 255, 255, 140));
    }
    paint_icon_at(
        painter,
        Icon::SignalBars,
        Pos2::new(rect.left() + 15.0, rect.center().y),
        15.0,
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
    let width = 12.0 + 16.0 + 6.0 + galley.size().x + 12.0;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, BAR_CONTROL_H), Sense::click());
    let painter = ui.painter();
    if open {
        painter.rect_filled(rect, 9.0, Color32::from_rgba_unmultiplied(22, 24, 29, 26));
    } else if response.hovered() {
        painter.rect_filled(rect, 9.0, Color32::from_rgba_unmultiplied(22, 24, 29, 14));
    }
    paint_icon_at(
        painter,
        Icon::ControlCenter,
        Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
        16.0,
        TEXT,
        None,
    );
    painter.galley(
        Pos2::new(rect.left() + 12.0 + 16.0 + 6.0, rect.center().y - galley.size().y * 0.5),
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
    let active = enabled && response.hovered();
    let painter = ui.painter();
    if active {
        painter.rect_filled(
            rect,
            6.0,
            if danger { DANGER } else { ACCENT },
        );
    }
    let secondary = if active {
        Color32::from_rgba_unmultiplied(255, 255, 255, 200)
    } else {
        MUTED
    };
    let text_color = if !enabled {
        Color32::from_rgba_unmultiplied(92, 99, 112, 165)
    } else if active {
        ON_ACCENT
    } else if danger {
        DANGER
    } else {
        TEXT
    };
    let icon_color = if !enabled {
        Color32::from_rgba_unmultiplied(92, 99, 112, 165)
    } else if active {
        ON_ACCENT
    } else if danger {
        DANGER
    } else {
        MUTED
    };
    paint_icon_at(
        painter,
        icon,
        Pos2::new(rect.left() + 16.5, rect.center().y),
        17.0,
        icon_color,
        None,
    );
    painter.text(
        Pos2::new(rect.left() + 33.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.5),
        text_color,
    );
    if chevron {
        paint_icon_at(
            painter,
            Icon::ChevronRight,
            Pos2::new(rect.right() - 11.0, rect.center().y),
            16.0,
            secondary,
            None,
        );
    } else if !trailing.is_empty() {
        painter.text(
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            trailing,
            FontId::proportional(13.0),
            secondary,
        );
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn menu_divider(ui: &mut Ui) {
    ui.add_space(4.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(4.0);
}

fn submenu_divider(ui: &mut Ui) {
    ui.add_space(4.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER_SOFT);
    ui.add_space(4.0);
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
        ui.allocate_exact_size(Vec2::new(width, SUB_ROW_H), if enabled {Sense::click()} else {Sense::hover()});
    let active = enabled && response.hovered();
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, 6.0, ACCENT);
    }
    let fg = if !enabled {
        Color32::from_rgba_unmultiplied(92, 99, 112, 165)
    } else if active {
        ON_ACCENT
    } else {
        TEXT
    };
    let dim = if active {
        Color32::from_rgba_unmultiplied(255, 255, 255, 200)
    } else {
        MUTED
    };
    if selected {
        paint_icon_at(
            painter,
            Icon::Check,
            Pos2::new(rect.left() + 14.0, rect.center().y),
            16.0,
            if !enabled { DIM } else { fg },
            None,
        );
    }
    painter.text(
        Pos2::new(rect.left() + 29.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.5),
        fg,
    );
    if !trailing.is_empty() {
        painter.text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            trailing,
            FontId::proportional(12.5),
            dim,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn run_frame(ctx: &Context, time: f64, events: Vec<egui::Event>, clicked: &mut bool, sub_clicked: &mut bool) {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::Area::new(Id::new("test_menu"))
                .order(Order::Foreground)
                .fixed_pos(Pos2::new(100.0, 100.0))
                .show(ctx, |ui| {
                    ui.set_width(248.0);
                    let row = control_menu_row(ui, Icon::Exit, "退出远控", "", false, true, true);
                    if row.clicked() {
                        *clicked = true;
                    }
                    let option = submenu_option_row(ui, "均衡", "最高 1920 px", true, true);
                    if option.clicked() {
                        *sub_clicked = true;
                    }
                });
        });
    }

    #[test]
    fn custom_menu_rows_receive_pointer_clicks() {
        let ctx = Context::default();
        let _ = crate::fonts::install(&ctx);
        let mut clicked = false;
        let mut sub_clicked = false;
        // Let the Area complete its first-frame sizing pass before clicking.
        run_frame(&ctx, 0.0, vec![], &mut clicked, &mut sub_clicked);
        run_frame(&ctx, 0.05, vec![], &mut clicked, &mut sub_clicked);
        // Exit row is 36px tall at the top of the Area (top-left 100,100).
        let exit_pos = Pos2::new(200.0, 118.0);
        run_frame(&ctx, 0.1, vec![egui::Event::PointerMoved(exit_pos)], &mut clicked, &mut sub_clicked);
        run_frame(
            &ctx,
            0.15,
            vec![egui::Event::PointerButton {
                pos: exit_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut clicked,
            &mut sub_clicked,
        );
        run_frame(
            &ctx,
            0.2,
            vec![egui::Event::PointerButton {
                pos: exit_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut clicked,
            &mut sub_clicked,
        );
        run_frame(&ctx, 0.25, vec![], &mut clicked, &mut sub_clicked);
        assert!(clicked, "custom main menu row should register clicks");

        // Submenu option row sits below the main row: click at y=160.
        let option_pos = Pos2::new(200.0, 160.0);
        run_frame(&ctx, 0.3, vec![egui::Event::PointerMoved(option_pos)], &mut clicked, &mut sub_clicked);
        run_frame(
            &ctx,
            0.35,
            vec![egui::Event::PointerButton {
                pos: option_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut clicked,
            &mut sub_clicked,
        );
        run_frame(
            &ctx,
            0.4,
            vec![egui::Event::PointerButton {
                pos: option_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut clicked,
            &mut sub_clicked,
        );
        run_frame(&ctx, 0.45, vec![], &mut clicked, &mut sub_clicked);
        assert!(sub_clicked, "custom submenu option row should register clicks");
    }
}
