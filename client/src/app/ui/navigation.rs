use super::*;

const SIDEBAR_WIDTH: f32 = 192.0;
const NAV_ROW_HEIGHT: f32 = 42.0;

fn nav_item(ui: &mut Ui, icon: Icon, label: &str, active: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), NAV_ROW_HEIGHT),
        Sense::click(),
    );
    let bg = if active {
        SIDEBAR_SELECTED
    } else if response.hovered() {
        SIDEBAR_HOVER
    } else {
        SIDEBAR_BG
    };
    let ink = if active { ON_ACCENT } else { TEXT };
    ui.painter().rect_filled(r, 8.0, bg);
    paint_icon(
        ui,
        icon,
        r.left_center() + Vec2::new(28.0, 0.0),
        22.0,
        ink,
        Some(bg),
    );
    ui.painter().text(
        r.left_center() + Vec2::new(56.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(17.0),
        ink,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(super) fn popup(ui: &Ui, response: egui::Response, add: impl FnOnce(&mut Ui)) {
    let id = response.id.with("actions");
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup_below_widget(
        ui,
        id,
        &response,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.spacing_mut().interact_size.y = 28.0;
            ui.spacing_mut().button_padding = Vec2::new(8.0, 5.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.set_min_width(136.0);
            add(ui);
        },
    );
}

fn window_action(ctx: &Context, action: TrafficAction, maximized: bool) {
    ctx.send_viewport_cmd(match action {
        TrafficAction::Close => ViewportCommand::Close,
        TrafficAction::Minimize => ViewportCommand::Minimized(true),
        TrafficAction::Maximize => ViewportCommand::Maximized(!maximized),
    });
}

fn draggable(ui: &Ui, rect: Rect, maximized: bool) {
    let drag = ui.interact(rect, ui.id().with("drag"), Sense::click_and_drag());
    if drag.double_clicked() {
        window_action(ui.ctx(), TrafficAction::Maximize, maximized);
    } else if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

impl App {
    pub(super) fn ui_top_bar(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        let mac = cfg!(target_os = "macos")
            || (cfg!(debug_assertions)
                && self.screenshot.is_some()
                && std::env::var_os("YUANLIAN_PREVIEW_MAC").is_some());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let height = if mac { 94.0 } else { 76.0 };
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(SIDEBAR_WIDTH)
            .frame(
                Frame::NONE
                    .fill(SIDEBAR_BG)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| {
                let panel = ui.max_rect();
                ui.painter().vline(
                    panel.right() + 11.5,
                    panel.y_range(),
                    Stroke::new(1.0_f32, Color32::from_rgb(215, 220, 229)),
                );
                ui.spacing_mut().item_spacing.y = 6.0;
                if mac {
                    ui.spacing_mut().interact_size.y = 24.0;
                    if let Some(action) = traffic_lights(ui, 24.0, true, maximized) {
                        window_action(ctx, action, maximized);
                    }
                }
                let brand = ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), if mac { 54.0 } else { height }),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(18.0);
                        brand_mark(ui, 34.0);
                        ui.label(title("远联", 23.0));
                    },
                );
                draggable(ui, brand.response.rect, maximized);
                ui.add_space(if mac { 42.0 } else { 48.0 });
                for (label, icon, tab, favorites) in [
                    ("远程协助", Icon::Monitor, HomeTab::Remote, false),
                    ("全部设备", Icon::Devices, HomeTab::Devices, false),
                    ("局域网配对", Icon::Network, HomeTab::Lan, false),
                    ("收藏设备", Icon::Star, HomeTab::Devices, true),
                ] {
                    let active = self.tab == tab
                        && (tab != HomeTab::Devices || favorites == self.favorites_only);
                    if nav_item(ui, icon, label, active) {
                        self.tab = tab;
                        self.favorites_only = favorites;
                        self.device_search.clear();
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(16.0);
                    if nav_item(ui, Icon::Settings, "设置", self.tab == HomeTab::Settings) {
                        self.tab = HomeTab::Settings;
                    }
                    ui.add_space(6.0);
                    ui.separator();
                });
            });
        TopBottomPanel::top("app_top_bar")
            .exact_height(height)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(CARD))
            .show(ctx, |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        ui.add_space(24.0);
                        let heading = match self.tab {
                            HomeTab::Remote => "远程协助",
                            HomeTab::Lan => "局域网配对",
                            HomeTab::Devices if self.favorites_only => "收藏设备",
                            HomeTab::Devices => "全部设备",
                            HomeTab::Settings => "设置",
                        };
                        let label = ui.label(title(heading, 25.0));
                        draggable(ui, label.rect, maximized);
                        ui.add_space(8.0);
                        ui.add(
                            egui::Separator::default()
                                .spacing(8.0)
                                .shrink((height - 24.0) / 2.0),
                        );
                        ui.add_space(2.0);
                        let (status, color) = host_status(rt);
                        status_dot(ui, color);
                        let label = if rt.online { "中继在线" } else { status };
                        let status = ui
                            .add(Label::new(RichText::new(label).size(16.0)).sense(Sense::click()))
                            .on_hover_text(&cfg.server);
                        popup(ui, status, |ui| menu_items(self, ctx, ui));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_space(if mac { 18.0 } else { 8.0 });
                            if !mac {
                                for (icon, tip, action) in [
                                    (Icon::WindowClose, "关闭", TrafficAction::Close),
                                    (
                                        if maximized {
                                            Icon::WindowRestore
                                        } else {
                                            Icon::WindowMaximize
                                        },
                                        if maximized { "还原" } else { "最大化" },
                                        TrafficAction::Maximize,
                                    ),
                                    (Icon::WindowMinimize, "最小化", TrafficAction::Minimize),
                                ] {
                                    if icon_button(ui, icon, 36.0, tip).clicked() {
                                        #[cfg(windows)]
                                        if action == TrafficAction::Close && cfg.close_to_tray
                                            && rt.connected.is_none() && rt.pending_approval.is_none()
                                            && self.tray.as_ref().is_some_and(|tray| tray.hide()) {
                                            continue;
                                        }
                                        window_action(ctx, action, maximized);
                                    }
                                }
                                ui.add(
                                    egui::Separator::default()
                                        .spacing(8.0)
                                        .shrink((height - 22.0) / 2.0),
                                );
                            }
                            let profile =
                                icon_button(ui, Icon::Profile, 36.0, "本机与远程协助权限");
                            popup(ui, profile, |ui| {
                                ui.label(title(&cfg.name, 14.0));
                                let mut enabled = cfg.allow_assistance;
                                if ui.checkbox(&mut enabled, "允许远程协助").changed() {
                                    self.set_assistance(enabled);
                                }
                                if ui.button("设置").clicked() {
                                    self.tab = HomeTab::Settings;
                                }
                            });
                            if icon_button(ui, Icon::Help, 36.0, "关于远联").clicked() {
                                self.ui.show_about = true;
                            }
                            let bell = icon_button(ui, Icon::Bell, 36.0, "最近通知");
                            popup(ui, bell, |ui| {
                                ui.set_width(300.0);
                                ui.label(title("最近通知", 15.0));
                                if rt.logs.is_empty() {
                                    ui.label("暂无通知");
                                }
                                for log in rt.logs.iter().rev().take(5) {
                                    ui.separator();
                                    ui.label(RichText::new(&log.message).size(13.0).color(MUTED));
                                }
                            });
                            draggable(ui, ui.available_rect_before_wrap(), maximized);
                        });
                    },
                );
            });
    }

    pub(super) fn set_assistance(&mut self, enabled: bool) {
        if let Err(e) = host_ops::set_assistance(&self.ui.host, enabled) {
            self.ui.toast(e, true);
        }
        self.show_local_password = false;
    }
}

fn menu_items(app: &mut App, ctx: &Context, ui: &mut Ui) {
    if ui.button("重新连接中继").clicked() {
        host_ops::reconnect(&app.ui.host);
    }
    if ui.button("打开配置文件夹").clicked() {
        app.ui.open_config_dir();
    }
    if ui.button("关于远联").clicked() {
        app.ui.show_about = true;
    }
    ui.separator();
    if ui.button("退出远联").clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

#[cfg(all(test, windows))]
#[test]
fn compact_navigation_click_selects_only_the_target_row() {
    let ctx = Context::default();
    let mut selected = Vec::new();
    for pressed in [None, Some(true), Some(false)] {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(1080.0, 690.0) * HOME_SCALE,
        ));
        input.viewports.get_mut(&input.viewport_id).unwrap().native_pixels_per_point = Some(2.0);
        if let Some(pressed) = pressed {
            // Physical pixel (204, 338) at Windows 200% scaling.
            let pos = Pos2::new(102.0, 169.0);
            input.events.push(egui::Event::PointerMoved(pos));
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        scale_home_input(&mut input);
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                ui.set_width(SIDEBAR_WIDTH);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add_space(130.0);
                for name in ["Remote", "Devices", "LAN"] {
                    if nav_item(ui, Icon::Monitor, name, false) {
                        selected.push(name);
                    }
                }
            });
        });
    }
    assert_eq!(selected, ["Devices"]);
}
