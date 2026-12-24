use super::*;

use crate::history::SavedDevice;

const SIDEBAR_WIDTH: f32 = 248.0;
const TOPBAR_HEIGHT: f32 = 62.0;
const NAV_ROW_HEIGHT: f32 = 38.0;

fn nav_item(ui: &mut Ui, icon: Icon, label: &str, active: bool, indent: f32) -> bool {
    let width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, NAV_ROW_HEIGHT), Sense::hover());
    let r = egui::Rect::from_min_size(slot.min, Vec2::new(width, NAV_ROW_HEIGHT));
    let response = ui.interact(r, ui.id().with(("nav_item", label)), Sense::click());
    let hovered = response.hovered();
    let bg = if active {
        SIDEBAR_SELECTED
    } else if hovered {
        SIDEBAR_HOVER
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(r, 10.0, bg);
    }
    let icon_color = if active { ACCENT } else { Color32::from_rgb(92, 99, 112) };
    let center = r.left_center() + Vec2::new(indent + 22.0, 0.0);
    if matches!(icon, Icon::Start) && active {
        paint_icon(ui, icon, center, 19.0, ACCENT, Some(ON_ACCENT));
    } else {
        paint_icon(ui, icon, center, 19.0, icon_color, None);
    }
    ui.painter().text(
        r.left_center() + Vec2::new(indent + 42.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        if active {
            FontId::new(14.5, crate::fonts::semibold_family())
        } else {
            FontId::proportional(14.5)
        },
        TEXT,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn section_header(ui: &mut Ui, icon: Icon, label: &str) {
    ui.add_space(10.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let color = MUTED;
    let center_y = rect.center().y;
    paint_icon(ui, icon, rect.left_center() + Vec2::new(22.0, 0.0), 17.0, color, None);
    ui.painter().text(
        rect.left_center() + Vec2::new(42.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::new(13.0, crate::fonts::semibold_family()),
        color,
    );
    paint_icon(
        ui,
        Icon::ChevronUp,
        egui::Pos2::new(rect.right() - 16.0, center_y),
        15.0,
        DIM,
        None,
    );
}

fn saved_device_row(ui: &mut Ui, device: &SavedDevice, active: bool) -> bool {
    let width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, NAV_ROW_HEIGHT), Sense::hover());
    let r = egui::Rect::from_min_size(slot.min, Vec2::new(width, NAV_ROW_HEIGHT));
    let response = ui.interact(r, ui.id().with(("side_device", &device.id)), Sense::click());
    let hovered = response.hovered();
    if active {
        ui.painter().rect_filled(r, 10.0, SIDEBAR_SELECTED);
    } else if hovered {
        ui.painter().rect_filled(r, 10.0, SIDEBAR_HOVER);
    }
    let badge_center = r.left_center() + Vec2::new(12.0 + 12.0, 0.0);
    platform_badge_at(
        ui.painter(),
        &device.platform,
        badge_center,
        24.0,
        false,
    );
    let name = if device.display_name() == "未知设备" {
        "未命名设备"
    } else {
        device.display_name()
    };
    ui.painter().text(
        r.left_center() + Vec2::new(44.0, 0.0),
        Align2::LEFT_CENTER,
        name,
        if active {
            FontId::new(14.5, crate::fonts::semibold_family())
        } else {
            FontId::proportional(14.5)
        },
        TEXT,
    );
    if device.favorite {
        paint_icon(
            ui,
            Icon::Star,
            egui::Pos2::new(r.right() - 16.0, r.center().y),
            12.0,
            Color32::from_rgb(214, 158, 46),
            None,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn toolbar_icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(36.0, 36.0), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 10.0, TOOLBAR_HOVER);
    }
    paint_icon_at(
        ui.painter(),
        icon,
        rect.center(),
        20.0,
        if hovered { TEXT } else { MUTED },
        None,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

fn status_pill(ui: &mut Ui, label: &str, dot: Color32) -> egui::Response {
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            FontId::new(12.5, crate::fonts::semibold_family()),
            ON_ACCENT,
        )
    });
    let width = 11.0 + 7.0 + 6.0 + galley.size().x + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
    ui.painter().rect_filled(rect, 14.0, PILL_BG);
    let y = rect.center().y;
    ui.painter()
        .circle_filled(egui::Pos2::new(rect.left() + 14.5, y), 3.5, dot);
    ui.painter().galley(
        egui::Pos2::new(rect.left() + 24.0, y - galley.size().y * 0.5),
        galley,
        ON_ACCENT,
    );
    response
}

impl App {
    pub(super) fn ui_top_bar(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        // Cool grey sidebar (OpenRemote style), full window height.
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(SIDEBAR_WIDTH)
            .frame(Frame::NONE.fill(SIDEBAR_BG))
            .show(ctx, |ui| {
                // Window chrome: traffic lights + drag region.
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 46.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(14.0);
                        if let Some(action) = traffic_lights(ui, 32.0, false, false) {
                            match action {
                                TrafficAction::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
                                TrafficAction::Minimize => {
                                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                                }
                                TrafficAction::Maximize => {}
                            }
                        }
                        let drag_w = ui.available_width().max(0.0);
                        if drag_w > 1.0 {
                            let (_, drag) = ui.allocate_exact_size(
                                Vec2::new(drag_w, 46.0),
                                Sense::click_and_drag(),
                            );
                            if drag.dragged() {
                                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                            }
                        }
                    },
                );

                // Scrollable navigation sections.
                let footer_h = 50.0;
                let body_h = (ui.available_height() - footer_h).max(100.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), body_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sidebar_sections")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(8.0);
                                    ui.vertical(|ui| {
                                        ui.set_width(SIDEBAR_WIDTH - 16.0);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        section_header(ui, Icon::Devices, "我的设备");
                                        ui.add_space(2.0);
                                        let saved = self.host.history.devices();
                                        for device in &saved {
                                            let selected = self.tab == HomeTab::Remote
                                                && !self.favorites_only
                                                && protocol::valid_device_id(&self.device_id).as_deref()
                                                    == Some(device.id.as_str());
                                            if saved_device_row(ui, device, selected) {
                                                self.prefill_device(ctx, &device.id);
                                            }
                                        }
                                        if nav_item(
                                            ui,
                                            Icon::Monitor,
                                            "全部设备",
                                            self.tab == HomeTab::Devices && !self.favorites_only,
                                            0.0,
                                        ) {
                                            self.tab = HomeTab::Devices;
                                            self.favorites_only = false;
                                        }

                                        section_header(ui, Icon::Assist, "远程协助");
                                        ui.add_space(2.0);
                                        if nav_item(
                                            ui,
                                            Icon::Start,
                                            "开始协助",
                                            self.tab == HomeTab::Remote,
                                            0.0,
                                        ) {
                                            self.tab = HomeTab::Remote;
                                        }
                                        if nav_item(
                                            ui,
                                            Icon::Star,
                                            "收藏设备",
                                            self.tab == HomeTab::Devices && self.favorites_only,
                                            0.0,
                                        ) {
                                            self.tab = HomeTab::Devices;
                                            self.favorites_only = true;
                                        }
                                    });
                                });
                                ui.add_space(8.0);
                            });
                    },
                );

                // Pinned footer: settings entry.
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), footer_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.add_space(4.0);
                        let width = ui.available_width();
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::Pos2::new(rect.left() + 12.0, rect.top()),
                                Vec2::new((rect.width() - 24.0).max(0.0), 1.0),
                            ),
                            0.0,
                            BORDER_SOFT,
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.set_width(SIDEBAR_WIDTH - 16.0);
                                if nav_item(
                                    ui,
                                    Icon::Settings,
                                    "设置",
                                    self.tab == HomeTab::Settings,
                                    0.0,
                                ) {
                                    self.tab = HomeTab::Settings;
                                }
                            });
                        });
                    },
                );
            });

        // White page header: title left, page actions + black online pill right.
        TopBottomPanel::top("app_top_bar")
            .frame(Frame::NONE.fill(TOPBAR_BG))
            .show(ctx, |ui| {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    Vec2::new(width, TOPBAR_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(32.0);
                        let page_title = match self.tab {
                            HomeTab::Remote => "远程协助",
                            HomeTab::Devices if self.favorites_only => "收藏设备",
                            HomeTab::Devices => "全部设备",
                            HomeTab::Settings => "设置",
                        };
                        ui.label(title(page_title, 16.0));

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(20.0);
                            let menu = toolbar_icon_button(ui, Icon::Menu, "菜单");
                            if menu.clicked() {
                                ui.memory_mut(|m| m.toggle_popup(Id::new("app_main_menu")));
                            }
                            if ui.memory(|m| m.is_popup_open(Id::new("app_main_menu"))) {
                                egui::popup::popup_below_widget(
                                    ui,
                                    Id::new("app_main_menu"),
                                    &menu,
                                    egui::PopupCloseBehavior::CloseOnClickOutside,
                                    |ui| {
                                        ui.set_min_width(190.0);
                                        menu_items(self, ctx, ui);
                                    },
                                );
                            }
                            ui.add_space(2.0);
                            let folder = toolbar_icon_button(ui, Icon::Folder, "打开配置文件夹");
                            if folder.clicked() {
                                self.open_config_dir();
                            }
                            let info = toolbar_icon_button(ui, Icon::Info, "关于远联");
                            if info.clicked() {
                                self.show_about = true;
                            }
                            ui.add_space(4.0);
                            let (status, color) = if cfg.allow_assistance {
                                host_status(rt)
                            } else {
                                ("已关闭被控", DIM)
                            };
                            status_pill(ui, status, color).on_hover_text(&cfg.server);
                            ui.add_space(6.0);

                            // Drag the frameless window from the blank header space.
                            let drag_w = ui.available_width().max(0.0);
                            if drag_w > 1.0 {
                                let (_, drag) = ui.allocate_exact_size(
                                    Vec2::new(drag_w, TOPBAR_HEIGHT),
                                    Sense::click_and_drag(),
                                );
                                if drag.dragged() {
                                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                                }
                            }
                        });
                    },
                );
                let rect = ui.max_rect();
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::Pos2::new(rect.left(), rect.bottom() - 1.0),
                        Vec2::new(rect.width(), 1.0),
                    ),
                    0.0,
                    BORDER_SOFT,
                );
            });
    }
}

fn menu_items(app: &mut App, ctx: &Context, ui: &mut Ui) {
    if ui.button("重新连接中继").clicked() {
        host_ops::reconnect(&app.host);
        ui.close_menu();
    }
    if ui.button("打开配置文件夹").clicked() {
        app.open_config_dir();
        ui.close_menu();
    }
    if ui.button("关于远联").clicked() {
        app.show_about = true;
        ui.close_menu();
    }
    ui.separator();
    if ui.button("退出远联").clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
        ui.close_menu();
    }
}
