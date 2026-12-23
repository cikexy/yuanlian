use super::*;

fn item(ui: &mut Ui, glyph: &str, title: &str, active: bool, indent: f32) -> bool {
    let width = (ui.available_width() - indent).max(0.0);
    let (slot, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
    let r = egui::Rect::from_min_size(slot.min + Vec2::new(indent, 0.0), Vec2::new(width, 42.0));
    let response = ui.interact(r, ui.id().with(("nav_item", title)), Sense::click());
    let p = ui.painter();
    if active || response.hovered() {
        p.rect_filled(r, 6.0, if active { Color32::from_rgb(223, 233, 252) } else { Color32::from_rgb(232, 238, 247) });
    }
    if active {
        p.rect_filled(
            egui::Rect::from_min_size(r.min + Vec2::new(0.0, 11.0), Vec2::new(3.0, 20.0)),
            1.5,
            ACCENT,
        );
    }
    p.text(
        r.left_center() + Vec2::new(25.0, 0.0),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(18.0),
        if active { ACCENT } else { Color32::from_rgb(89, 102, 123) },
    );
    p.text(
        r.left_center() + Vec2::new(46.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(if indent > 0.0 { 14.0 } else { 15.0 }),
        if active { ACCENT } else { TEXT },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn section_row(ui: &mut Ui, glyph: &str, title: &str) {
    let (slot, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
    let p = ui.painter();
    p.text(
        slot.left_center() + Vec2::new(25.0, 0.0),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(17.0),
        Color32::from_rgb(89, 102, 123),
    );
    p.text(
        slot.left_center() + Vec2::new(46.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.5),
        TEXT,
    );
    p.text(
        slot.right_center() - Vec2::new(14.0, -1.0),
        Align2::CENTER_CENTER,
        "⌃",
        FontId::proportional(15.0),
        DIM,
    );
}

impl App {
    pub(super) fn ui_top_bar(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        // 左侧导航占据整个窗口高度（UU 远程风格），右侧顶部只放状态与菜单。
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(214.0)
            .frame(
                Frame::NONE
                    .fill(TOPBAR_BG)
                    .inner_margin(Margin {
                        left: 8,
                        right: 8,
                        top: 14,
                        bottom: 12,
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    brand_mark(ui, 28.0);
                    ui.add_space(2.0);
                    ui.label(RichText::new("远联").size(17.0).strong().color(TEXT));
                    ui.label(RichText::new("YUANLIAN").size(9.5).color(DIM));
                });
                ui.add_space(16.0);
                ui.separator();
                ui.add_space(8.0);

                if item(ui, "▣", "我的设备", self.tab == HomeTab::Devices && !self.favorites_only, 0.0) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = false;
                }
                ui.add_space(6.0);
                section_row(ui, "⌗", "远程协助");
                if item(ui, "⇄", "开始协助", self.tab == HomeTab::Remote, 12.0) {
                    self.tab = HomeTab::Remote;
                }
                if item(ui, "★", "收藏设备", self.tab == HomeTab::Devices && self.favorites_only, 12.0) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = true;
                }
                if item(ui, "◷", "连接记录", self.tab == HomeTab::History, 12.0) {
                    self.tab = HomeTab::History;
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if item(ui, "⚙", "设置", self.tab == HomeTab::Settings, 0.0) {
                        self.tab = HomeTab::Settings;
                    }
                    ui.add_space(4.0);
                    ui.separator();
                });
            });

        TopBottomPanel::top("app_top_bar")
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(20, 11)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.menu_button(RichText::new("☰  菜单").size(13.0).color(TEXT), |ui| {
                            ui.set_min_width(175.0);
                            if ui.button("重新连接中继").clicked() {
                                host_ops::reconnect(&self.host);
                                ui.close_menu();
                            }
                            if ui.button("打开配置文件夹").clicked() {
                                self.open_config_dir();
                                ui.close_menu();
                            }
                            if ui.button("关于远联").clicked() {
                                self.show_about = true;
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("退出远联").clicked() {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                                ui.close_menu();
                            }
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        let (status, color) = if cfg.allow_assistance {
                            host_status(rt)
                        } else {
                            ("已关闭被控", DIM)
                        };
                        Frame::NONE
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                            .corner_radius(12)
                            .inner_margin(Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    status_dot(ui, color);
                                    ui.label(RichText::new(status).size(12.0).color(MUTED));
                                });
                            })
                            .response
                            .on_hover_text(&cfg.server);
                        ui.label(RichText::new(&cfg.name).size(13.0).color(TEXT));
                    });
                });
            });
    }
}
