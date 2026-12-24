use super::*;

const NAV_HEIGHT: f32 = 44.0;

fn item(ui: &mut Ui, icon: Icon, title: &str, active: bool, indent: f32) -> bool {
    let width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, NAV_HEIGHT), Sense::hover());
    let r = egui::Rect::from_min_size(slot.min, Vec2::new(width, NAV_HEIGHT));
    let response = ui.interact(r, ui.id().with(("nav_item", title)), Sense::click());
    let hovered = response.hovered();
    let pill = Color32::from_rgb(226, 234, 247);
    let bg = if active {
        pill
    } else if hovered {
        Color32::from_rgb(232, 238, 248)
    } else {
        BG
    };
    let icon_color = if active { ACCENT } else { Color32::from_rgb(86, 99, 122) };
    let text_color = if active { TEXT } else { Color32::from_rgb(45, 55, 72) };
    {
        let p = ui.painter();
        if active {
            p.rect_filled(r, 8.0, pill);
            // Blue indicator bar hugging the left edge, like UU Remote.
            p.rect_filled(
                egui::Rect::from_min_size(r.min + Vec2::new(-8.0, 11.0), Vec2::new(3.0, NAV_HEIGHT - 22.0)),
                1.5,
                ACCENT,
            );
        } else if hovered {
            p.rect_filled(r, 8.0, bg);
        }
    }
    let center = r.left_center() + Vec2::new(indent + 28.0, 0.0);
    if matches!(icon, Icon::Start) {
        if active {
            // Selected "play" icon: accent square with a white triangle.
            paint_icon(ui, icon, center, 19.0, ACCENT, Some(ON_ACCENT));
        } else {
            // Unselected: outlined square with a play triangle.
            paint_icon(ui, icon, center, 19.0, icon_color, None);
        }
    } else {
        paint_icon(ui, icon, center, 19.0, icon_color, Some(bg));
    }
    ui.painter().text(
        r.left_center() + Vec2::new(indent + 48.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        if active {
            FontId::new(15.0, crate::fonts::semibold_family())
        } else {
            FontId::proportional(15.0)
        },
        text_color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn section_row(ui: &mut Ui, icon: Icon, title: &str) {
    let width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::hover());
    let color = Color32::from_rgb(86, 99, 122);
    paint_icon(ui, icon, slot.left_center() + Vec2::new(28.0, 0.0), 19.0, color, Some(BG));
    ui.painter().text(
        slot.left_center() + Vec2::new(48.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(15.0),
        Color32::from_rgb(45, 55, 72),
    );
    paint_icon(
        ui,
        Icon::ChevronUp,
        slot.right_center() - Vec2::new(16.0, 0.0),
        13.0,
        DIM,
        Some(BG),
    );
}

/// Height shared by every control in the top bar so the relay-status pill
/// and its neighbouring menu button line up and have the same size.
const TOPBAR_CONTROL_HEIGHT: f32 = 34.0;

fn topbar_status_pill(ui: &mut Ui, label: &str, color: Color32) -> egui::Response {
    let font = FontId::proportional(12.0);
    let galley = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font, MUTED));
    let dot = 8.0;
    let dot_gap = 6.0;
    let pad_x = 12.0;
    let width = (pad_x * 2.0 + dot + dot_gap + galley.size().x).max(62.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, TOPBAR_CONTROL_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, CARD);
    painter.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
    let content_w = dot + dot_gap + galley.size().x;
    let start = rect.center().x - content_w * 0.5;
    painter.circle_filled(Pos2::new(start + dot * 0.5, rect.center().y), 3.5, color);
    painter.galley(
        Pos2::new(start + dot + dot_gap, rect.center().y - galley.size().y * 0.5),
        galley,
        MUTED,
    );
    response
}

fn topbar_icon_button(ui: &mut Ui, icon: Icon) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(36.0, TOPBAR_CONTROL_HEIGHT),
        Sense::click(),
    );
    let hovered = response.hovered();
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, if hovered { ACCENT_SOFT } else { CARD });
    painter.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0_f32, if hovered { ACCENT } else { BORDER }),
        StrokeKind::Inside,
    );
    paint_icon_at(painter, icon, rect.center(), 16.0, if hovered { ACCENT } else { MUTED }, None);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    pub(super) fn ui_top_bar(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        // Left navigation spans the whole window height; the window background
        // shows through so the main panel can appear as a rounded sheet on top.
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(206.0)
            .frame(
                Frame::NONE
                    .fill(BG)
                    .inner_margin(Margin {
                        left: 10,
                        right: 8,
                        top: 14,
                        bottom: 12,
                    }),
            )
            .show(ctx, |ui| {
                ui.add_space(8.0);
                if item(ui, Icon::Devices, "我的设备", self.tab == HomeTab::Devices && !self.favorites_only, 0.0) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = false;
                }
                ui.add_space(4.0);
                section_row(ui, Icon::Assist, "远程协助");
                ui.add_space(2.0);
                if item(ui, Icon::Start, "开始协助", self.tab == HomeTab::Remote, 12.0) {
                    self.tab = HomeTab::Remote;
                }
                ui.add_space(4.0);
                if item(ui, Icon::Star, "收藏设备", self.tab == HomeTab::Devices && self.favorites_only, 12.0) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = true;
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if item(ui, Icon::Settings, "设置", self.tab == HomeTab::Settings, 0.0) {
                        self.tab = HomeTab::Settings;
                    }
                });
            });

        // Slim header over the main area: device name, relay status and menu.
        TopBottomPanel::top("app_top_bar")
            .frame(Frame::NONE.fill(BG).inner_margin(Margin {
                left: 8,
                right: 14,
                top: 12,
                bottom: 8,
            }))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Frameless window controls on the custom title bar.
                        if window_control_button(ui, Icon::WindowClose, TOPBAR_CONTROL_HEIGHT).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if window_control_button(ui, Icon::WindowMinimize, TOPBAR_CONTROL_HEIGHT).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }
                        ui.add_space(2.0);
                        // Menu button (icon-only, UU-style); same height as the status pill.
                        let menu = topbar_icon_button(ui, Icon::Menu).on_hover_text("菜单");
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
                                    ui.set_min_width(180.0);
                                    menu_items(self, ctx, ui);
                                },
                            );
                        }
                        ui.add_space(6.0);
                        let (status, color) = if cfg.allow_assistance {
                            host_status(rt)
                        } else {
                            ("已关闭被控", DIM)
                        };
                        topbar_status_pill(ui, status, color).on_hover_text(&cfg.server);
                        ui.add_space(4.0);
                        ui.label(RichText::new(&cfg.name).size(13.5).color(TEXT));
                        // Empty title-bar space drags the frameless window.
                        let drag_w = ui.available_width().max(0.0);
                        if drag_w > 1.0 {
                            let (_, drag) = ui.allocate_exact_size(
                                Vec2::new(drag_w, TOPBAR_CONTROL_HEIGHT),
                                Sense::click_and_drag(),
                            );
                            if drag.dragged() {
                                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                            }
                        }
                    });
                });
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
