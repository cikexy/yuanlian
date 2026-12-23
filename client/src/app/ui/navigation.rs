use super::*;

fn item(ui: &mut Ui, glyph: &str, title: &str, active: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let p = ui.painter();
    if active || response.hovered() {
        p.rect_filled(r, 7.0, if active { Color32::from_rgb(221, 232, 252) } else { BORDER_SOFT });
    }
    if active {
        p.rect_filled(egui::Rect::from_center_size(r.left_center() + Vec2::new(2.,0.), Vec2::new(4.,21.)), 2., ACCENT);
    }
    p.text(r.left_center()+Vec2::new(30.,0.), Align2::CENTER_CENTER, glyph, FontId::proportional(20.), if active {ACCENT} else {MUTED});
    p.text(r.left_center()+Vec2::new(53.,0.), Align2::LEFT_CENTER, title, FontId::proportional(15.), if active {ACCENT} else {TEXT});
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

impl App {
    pub(super) fn ui_top_bar(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        TopBottomPanel::top("app_top_bar")
            .frame(Frame::NONE.fill(TOPBAR_BG).inner_margin(Margin::symmetric(21,10)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    brand_mark(ui, 29.0);
                    ui.label(RichText::new("远联  YuanLian").strong().size(16.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.menu_button("☰  菜单", |ui| {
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
                        ui.separator();
                        let (status, color) = if cfg.allow_assistance { host_status(rt) } else { ("已关闭被控", DIM) };
                        ui.label(RichText::new(status).size(13.).color(MUTED)).on_hover_text(&cfg.server);
                        status_dot(ui,color);
                        ui.add_space(6.);
                        ui.label(RichText::new(&cfg.name).size(13.));
                    });
                });
            });
        egui::SidePanel::left("navigation").resizable(false).exact_width(211.)
            .frame(Frame::NONE.fill(TOPBAR_BG).inner_margin(Margin::symmetric(10,14)))
            .show(ctx, |ui| {
                if item(ui,"▣","我的设备",self.tab == HomeTab::Devices && !self.favorites_only) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = false;
                }
                ui.add_space(10.);
                ui.label(RichText::new("     远程协助").size(12.5).color(DIM));
                if item(ui,"⇄","开始协助",self.tab == HomeTab::Remote) { self.tab = HomeTab::Remote; }
                if item(ui,"★","收藏设备",self.tab == HomeTab::Devices && self.favorites_only) {
                    self.tab = HomeTab::Devices;
                    self.favorites_only = true;
                }
                if item(ui,"◷","连接记录",self.tab == HomeTab::History) { self.tab = HomeTab::History; }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if item(ui,"⚙","设置与日志",self.tab == HomeTab::Settings) { self.tab = HomeTab::Settings; }
                    ui.separator();
                });
            });
    }
}
