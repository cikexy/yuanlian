//! Auxiliary displays are read-only previews. Coordinate mapping and input
//! stay with the selected high-rate desktop. Never send previews to a relay.
use crate::mux::Link;
use egui::{Context, TextureHandle, Vec2, ViewportBuilder, ViewportId};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
pub const MAGIC: &[u8; 4] = b"YLO1";
const MAX: usize = 8;

pub struct Capture(Arc<AtomicBool>);
impl Drop for Capture {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
impl Capture {
    pub fn start(link: Link) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        std::thread::spawn(move || {
            let mut guard = crate::desktop_guard::Guard::default();
            while !stop.load(Ordering::Acquire) && link.live() {
                if !guard.ready() {
                    std::thread::sleep(Duration::from_millis(160));
                    continue;
                }
                let Ok(displays) = xcap::Monitor::all() else {
                    break;
                };
                if displays.len() < 2 {
                    break;
                }
                for (i, screen) in displays.iter().take(MAX).enumerate() {
                    if stop.load(Ordering::Acquire) || !link.live() {
                        return;
                    }
                    if guard.ready()
                        && let Ok(pixels) = screen.capture_image()
                        && let Ok(img) = crate::host_capture::preview(&pixels, 960, 56)
                        && img.height <= 2048
                        && img.jpeg.len() <= 1024 * 1024
                    {
                        let mut packet = MAGIC.to_vec();
                        packet.push(i as u8);
                        packet.extend_from_slice(&img.jpeg);
                        link.preview(packet);
                    }
                    std::thread::sleep(Duration::from_millis(24));
                }
                std::thread::sleep(Duration::from_millis(225));
            }
        });
        Self(stopped)
    }
}

#[derive(Default, Clone)]
pub struct Screens(Arc<Mutex<[Option<egui::ColorImage>; MAX]>>);
impl Screens {
    pub fn decoder(&self) -> tokio::sync::mpsc::Sender<Vec<u8>> {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(MAX);
        let output = self.clone();
        std::thread::spawn(move || {
            while let Some(data) = rx.blocking_recv() {
                if let Some((i, image)) = decode(&data) {
                    output.0.lock().unwrap()[i] = Some(image);
                }
            }
        });
        tx
    }
}
fn decode(bytes: &[u8]) -> Option<(usize, egui::ColorImage)> {
    let i = *bytes.get(4)? as usize;
    if i >= MAX || bytes.len() > 1024 * 1024 + 5 {
        return None;
    }
    let source = &bytes[5..];
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(source), image::ImageFormat::Jpeg);
    let (w, h) = reader.into_dimensions().ok()?;
    if w > 960 || h > 2048 {
        return None;
    }
    let image = image::load_from_memory_with_format(source, image::ImageFormat::Jpeg)
        .ok()?
        .to_rgb8();
    Some((
        i,
        egui::ColorImage::from_rgb([w as usize, h as usize], &image),
    ))
}

#[derive(Default)]
pub struct Windows {
    pub active: bool,
    split: Arc<AtomicBool>,
    closed: Arc<std::sync::atomic::AtomicUsize>,
    textures: [Option<TextureHandle>; MAX],
    started: bool,
}
impl Windows {
    pub fn draw(&mut self, ctx: &Context, count: u32, screens: Screens) -> Option<bool> {
        let count = (count as usize).min(MAX);
        let split = self.split.load(Ordering::Acquire);
        let n = if split { count } else { 1 };
        if count < 2 || self.closed.load(Ordering::Acquire) == (1 << n) - 1 {
            self.active = false;
        }
        let change = (self.started != self.active).then_some(self.active);
        self.started = self.active;
        if !self.active {
            self.closed.store(0, Ordering::Release);
            self.split.store(false, Ordering::Release);
            self.textures = Default::default();
            *screens.0.lock().unwrap() = Default::default();
            return change;
        }
        for (i, slot) in screens.0.lock().unwrap().iter_mut().enumerate().take(count) {
            if let Some(image) = slot.take() {
                if let Some(tex) = &mut self.textures[i] {
                    tex.set(image, Default::default());
                } else {
                    self.textures[i] =
                        Some(ctx.load_texture(format!("overview-{i}"), image, Default::default()));
                }
            }
        }
        let parent = ctx.viewport_id();
        for index in 0..n {
            if self.closed.load(Ordering::Acquire) & (1 << index) != 0 {
                continue;
            }
            let closed = self.closed.clone();
            let mode = self.split.clone();
            let range = if split { index..index + 1 } else { 0..count };
            let images = self.textures.clone();
            let title = if split {
                format!("远联 · 显示器 {} · 只读", index + 1)
            } else {
                "远联 · 多屏拼接 · 只读".to_string()
            };
            let viewport = ViewportId::from_hash_of((parent, "overview", split, index));
            ctx.show_viewport_deferred(
                viewport,
                ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size(if split { [680., 420.] } else { [1024., 600.] }),
                move |ctx, _| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        closed.fetch_or(1 << index, Ordering::AcqRel);
                        ctx.request_repaint_of(parent);
                        return;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .button(if split {
                                    "合并显示"
                                } else {
                                    "每屏独立窗口"
                                })
                                .clicked()
                            {
                                closed.store(0, Ordering::Release);
                                mode.store(!split, Ordering::Release);
                                ctx.request_repaint_of(parent);
                            }
                            ui.label("实时预览 · 键鼠操作在主控窗口完成");
                        });
                        let cols = if split {
                            1
                        } else if count > 4 {
                            3
                        } else {
                            2
                        };
                        let rows = range.len().div_ceil(cols);
                        let space = ui.available_size();
                        let size = Vec2::new(
                            (space.x / cols as f32 - 8.).max(1.),
                            (space.y / rows as f32 - 6.).max(1.),
                        );
                        let origin = ui.cursor().min;
                        for (j, i) in range.clone().enumerate() {
                            let pos = origin
                                + Vec2::new(
                                    (j % cols) as f32 * (size.x + 8.),
                                    (j / cols) as f32 * (size.y + 6.),
                                );
                            let rect = egui::Rect::from_min_size(pos, size);
                            ui.painter().rect_filled(rect, 5., crate::app::STAGE_BG);
                            if let Some(t) = &images[i] {
                                let scale = size / t.size_vec2();
                                let fit = egui::Rect::from_center_size(
                                    rect.center(),
                                    t.size_vec2() * scale.x.min(scale.y),
                                );
                                ui.painter().image(
                                    t.id(),
                                    fit,
                                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                                    egui::Color32::WHITE,
                                );
                            }
                            let tag = egui::Rect::from_min_size(
                                pos + Vec2::splat(6.),
                                Vec2::new(78., 24.),
                            );
                            ui.painter()
                                .rect_filled(tag, 5., egui::Color32::from_black_alpha(165));
                            ui.painter().text(
                                tag.center(),
                                egui::Align2::CENTER_CENTER,
                                format!("显示器 {}", i + 1),
                                egui::FontId::proportional(13.),
                                egui::Color32::WHITE,
                            );
                        }
                    });
                    ctx.request_repaint_after(Duration::from_millis(150));
                },
            );
        }
        change
    }
}
