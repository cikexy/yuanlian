use super::*;
use crate::history::SavedDevice;

impl App {
    // Never block the home window behind a busy session's render loop.
    pub(super) fn connection_label(&self, id: &str) -> Option<&'static str> {
        let window = self.windows.iter().find(|w| w.device_id == id)?;
        let session = window.session.try_lock().ok()?;
        let state = session.shared.try_lock().ok()?;
        if session.closed || !state.status.is_connected() {
            return None;
        }
        Some(match state.video_path {
            control::VideoPath::Lan => "局域网直连",
            control::VideoPath::Relay => "中继传输",
            _ => "P2P 直连",
        })
    }

    pub(super) fn frequent_devices(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            ui.label(title("常用设备", 23.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if dashboard::link_button(ui, "全部设备  ›").clicked() {
                    self.open_devices();
                }
            });
        });
        ui.add_space(5.0);
        let devices = self.ui.host.history.devices();
        let width = (ui.available_width() - 20.0) / 3.0;
        let height = (width * 0.55).min(160.0);
        if !devices.is_empty() && self.covers.is_none() {
            let image =
                image::load_from_memory(include_bytes!("../../../assets/device-covers.png"))
                    .expect("bundled device covers")
                    .into_rgba8();
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            self.covers = Some(ctx.load_texture("device-covers", pixels, TextureOptions::LINEAR));
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for (index, device) in devices.iter().take(3).enumerate() {
                ui.push_id(&device.id, |ui| {
                    self.device_tile(ui, ctx, device, index, width, height)
                });
            }
            if devices.len() < 3 {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(width, height + 50.0), Sense::click());
                let ink = if resp.hovered() { ACCENT } else { MUTED };
                ui.painter().rect(
                    rect,
                    9.0,
                    if resp.hovered() { ACCENT_SOFT } else { BG },
                    Stroke::new(1.0_f32, BORDER),
                    StrokeKind::Inside,
                );
                let c = rect.center() - Vec2::new(0.0, 16.0);
                for dir in [Vec2::X, Vec2::Y] {
                    ui.painter()
                        .line_segment([c - dir * 10.0, c + dir * 10.0], Stroke::new(2.0_f32, ink));
                }
                ui.painter().text(
                    rect.center() + Vec2::new(0.0, 18.0),
                    Align2::CENTER_CENTER,
                    "添加设备",
                    FontId::proportional(16.0),
                    ink,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.open_devices();
                }
            }
        });
    }

    fn open_devices(&mut self) {
        self.tab = HomeTab::Devices;
        self.favorites_only = false;
        self.device_search.clear();
    }

    fn device_tile(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        device: &SavedDevice,
        index: usize,
        width: f32,
        height: f32,
    ) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + 50.0), Sense::hover());
        let photo = Rect::from_min_size(rect.min, Vec2::new(width, height));
        let footer = Rect::from_min_max(photo.left_bottom(), rect.max);
        let menu_rect = Rect::from_center_size(
            footer.right_center() - Vec2::new(25.0, 0.0),
            Vec2::splat(34.0),
        );
        let click = ui
            .interact(photo, ui.id().with("photo"), Sense::click())
            .union(ui.interact(
                Rect::from_min_max(footer.min, Pos2::new(menu_rect.left(), footer.bottom())),
                ui.id().with("name"),
                Sense::click(),
            ));
        let status = self.connection_label(&device.id);
        let tip = format!(
            "{}  ·  {}\n{}，点击{}",
            device.display_name(),
            protocol::format_device_id(&device.id),
            status.unwrap_or("未连接"),
            if status.is_some() {
                "返回窗口"
            } else {
                "连接"
            }
        );
        let click = click
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        let painter = ui.painter();
        if let Some(tex) = &self.covers {
            // Three side-by-side landscapes. Crop around each horizon with a texel gutter.
            let x = index as f32 / 3.0;
            let y = [0.409, 0.405, 0.402][index];
            let dy = height / width * if index == 0 { 0.38 } else { 0.25 };
            let uv = Rect::from_min_max(
                Pos2::new(x + 0.001, y - dy),
                Pos2::new(x + 1.0 / 3.0 - 0.001, y + dy),
            );
            egui::Image::from_texture(tex)
                .uv(uv)
                .corner_radius(CornerRadius {
                    nw: 9,
                    ne: 9,
                    sw: 0,
                    se: 0,
                })
                .paint_at(ui, photo);
        }
        painter.rect_stroke(
            rect,
            9.0,
            Stroke::new(1.0_f32, if click.hovered() { ACCENT } else { BORDER }),
            StrokeKind::Inside,
        );
        let center = footer.left_center();
        platform_symbol(
            painter,
            &device.platform,
            center + Vec2::new(26.0, 0.0),
            30.0,
            CARD,
            if device.platform == "windows" {
                ACCENT
            } else {
                MUTED
            },
        );
        let name = if device.display_name() == "未知设备" {
            protocol::format_device_id(&device.id)
        } else {
            device.display_name().to_owned()
        };
        let mut job =
            egui::text::LayoutJob::simple_singleline(name, FontId::proportional(16.5), TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 114.0);
        let galley = painter.layout_job(job);
        painter.galley(
            center + Vec2::new(46.0, -galley.size().y / 2.0),
            galley,
            TEXT,
        );
        painter.circle_filled(
            footer.right_center() - Vec2::new(56.0, 0.0),
            4.5,
            if status.is_some() { OK } else { DIM },
        );
        let menu = ui
            .interact(menu_rect, ui.id().with("more"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        paint_icon(
            ui,
            Icon::More,
            menu_rect.center(),
            20.0,
            if menu.hovered() { ACCENT } else { MUTED },
            None,
        );
        navigation::popup(ui, menu, |ui| {
            if ui.button("连接设备").clicked() {
                self.connect_saved_device(ctx, &device.id);
            }
            if ui
                .button(if device.favorite {
                    "取消收藏"
                } else {
                    "收藏设备"
                })
                .clicked()
            {
                self.ui.host.history.toggle_favorite(&device.id);
            }
            if ui.button("复制设备 ID").clicked() {
                ctx.copy_text(protocol::format_device_id(&device.id));
                self.ui.toast("设备 ID 已复制", false);
            }
        });
        if click.clicked() {
            self.connect_saved_device(ctx, &device.id);
        }
    }
}
