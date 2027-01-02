//! No OpenGL, DXGI or D3D device needed. Keep the normal app and tray code.
mod paint;
use crate::{app, host_state::HostState, windows_startup::log};
use egui::{Context, ViewportCommand, ViewportId};
use egui_winit::winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use windows_sys::Win32::Graphics::Gdi::*;

const ROOT: ViewportId = ViewportId::ROOT;
struct View {
    window: Window,
    state: egui_winit::State,
    callback: Option<Arc<egui::DeferredViewportUiCallback>>,
    close: bool,
    next: Instant,
}
impl View {
    fn new(
        ctx: &Context,
        el: &ActiveEventLoop,
        id: ViewportId,
        builder: &egui::ViewportBuilder,
    ) -> anyhow::Result<Self> {
        let window = egui_winit::create_window(ctx, el, builder)?;
        let state = egui_winit::State::new(
            ctx.clone(),
            id,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(8192),
        );
        Ok(Self {
            window,
            state,
            callback: None,
            close: false,
            next: Instant::now(),
        })
    }
    fn present(&self, w: usize, h: usize, pixels: &[u32]) {
        let Ok(handle) = self.window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as _;
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w as i32;
        info.bmiHeader.biHeight = -(h as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        // Top-down BGRA, one contiguous row per scan line; DC belongs to this UI thread.
        unsafe {
            let dc = GetDC(hwnd);
            if !dc.is_null() {
                SetDIBitsToDevice(
                    dc,
                    0,
                    0,
                    w as u32,
                    h as u32,
                    0,
                    0,
                    0,
                    h as u32,
                    pixels.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                );
                ReleaseDC(hwnd, dc);
            }
        }
    }
}
struct Desktop {
    ctx: Context,
    builder: egui::ViewportBuilder,
    startup: Option<(tokio::runtime::Handle, Arc<HostState>, app::Options)>,
    app: Option<app::App>,
    views: HashMap<ViewportId, View>,
    painter: paint::Painter,
    error: Option<anyhow::Error>,
}
impl Desktop {
    fn draw(&mut self, el: &ActiveEventLoop, id: ViewportId) -> anyhow::Result<()> {
        let ctx = &self.ctx;
        let view = self.views.get_mut(&id).unwrap();
        let mut input = view.state.take_egui_input(&view.window);
        let info = input.viewports.entry(id).or_default();
        egui_winit::update_viewport_info(info, ctx, &view.window, false);
        let closing = std::mem::take(&mut view.close);
        if closing {
            info.events.push(egui::ViewportEvent::Close);
        }
        app::ui::scale_home_input(&mut input);
        let app = self.app.as_mut().unwrap();
        let output = ctx.run(input, |ctx| {
            if id == ROOT {
                app.draw(ctx);
            } else if let Some(cb) = &view.callback {
                cb(ctx);
            }
        });
        view.state
            .handle_platform_output(&view.window, output.platform_output);
        let size = view.window.inner_size();
        let (w, h) = (size.width as usize, size.height as usize);
        let paint = w * h > 0
            && w * h <= 33_554_432
            && view.window.is_visible() != Some(false)
            && view.window.is_minimized() != Some(true);
        let scale = output.pixels_per_point;
        let shapes = if paint {
            ctx.tessellate(output.shapes, scale)
        } else {
            Vec::new()
        };
        self.painter.paint(
            if paint { w } else { 0 },
            h,
            scale,
            output.textures_delta,
            shapes,
        );
        if paint {
            view.present(w, h, &self.painter.pixels);
        }
        view.next = Instant::now() + Duration::from_millis(120);
        // egui reports all live viewports, including children of session windows.
        self.views
            .retain(|key, _| *key == ROOT || output.viewport_output.contains_key(key));
        for (key, out) in output.viewport_output {
            if !self.views.contains_key(&key) && id != ROOT && out.parent != id {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = self.views.entry(key) {
                entry.insert(View::new(ctx, el, key, &out.builder)?);
            }
            let target = self.views.get_mut(&key).unwrap();
            if out.viewport_ui_cb.is_some() {
                target.callback = out.viewport_ui_cb;
            }
            if key == id {
                let delay = out
                    .repaint_delay
                    .clamp(Duration::from_millis(15), Duration::from_millis(120));
                target.next = Instant::now() + delay;
            }
            let mut actions = Default::default();
            let mut info = egui::ViewportInfo::default();
            let cancel = out
                .commands
                .iter()
                .any(|c| matches!(c, ViewportCommand::CancelClose));
            if closing && key == id && !cancel {
                if id == ROOT {
                    el.exit();
                } else {
                    target.window.set_visible(false);
                }
            }
            if out
                .commands
                .iter()
                .any(|c| matches!(c, ViewportCommand::Close))
            {
                target.close = true;
                target.window.request_redraw();
            }
            egui_winit::process_viewport_commands(
                ctx,
                &mut info,
                out.commands,
                &target.window,
                &mut actions,
            );
            for action in actions {
                use egui_winit::ActionRequested::*;
                let event = match action {
                    Screenshot(user_data) if key == id && paint => {
                        let pixels = self
                            .painter
                            .pixels
                            .iter()
                            .map(|p| {
                                let [b, g, r, _] = p.to_le_bytes();
                                egui::Color32::from_rgb(r, g, b)
                            })
                            .collect();
                        egui::Event::Screenshot {
                            viewport_id: id,
                            user_data,
                            image: Arc::new(egui::ColorImage {
                                size: [w, h],
                                pixels,
                            }),
                        }
                    }
                    Screenshot(_) => continue,
                    Copy => egui::Event::Copy,
                    Cut => egui::Event::Cut,
                    Paste => egui::Event::Paste(target.state.clipboard_text().unwrap_or_default()),
                };
                target.state.egui_input_mut().events.push(event);
                target.window.request_redraw();
            }
        }
        if id != ROOT
            && (closing
                || self
                    .views
                    .get(&id)
                    .is_some_and(|v| v.window.is_visible() == Some(false)))
        {
            if let Some(root) = self.views.get(&ROOT) {
                root.window.request_redraw();
            }
        }
        Ok(())
    }
}
impl ApplicationHandler for Desktop {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let Some((rt, host, options)) = self.startup.take() else {
            return;
        };
        match View::new(&self.ctx, el, ROOT, &self.builder) {
            Ok(view) => {
                self.app = Some(app::App::with_window(
                    &self.ctx,
                    &view.window,
                    rt,
                    host,
                    options,
                ));
                self.views.insert(ROOT, view);
                log("GDI software UI initialized");
            }
            Err(e) => {
                self.error = Some(e);
                el.exit();
            }
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
        let Some((&id, view)) = self.views.iter_mut().find(|(_, v)| v.window.id() == window) else {
            return;
        };
        match event {
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.draw(el, id) {
                    self.error = Some(e);
                    el.exit();
                }
            }
            WindowEvent::CloseRequested => {
                view.close = true;
                view.window.request_redraw();
            }
            _ => {
                if view.state.on_window_event(&view.window, &event).repaint {
                    view.window.request_redraw();
                }
            }
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        let mut wake = now + Duration::from_millis(200);
        for view in self.views.values_mut() {
            if now >= view.next {
                view.next = now + Duration::from_millis(150);
                if view.window.is_visible() != Some(false) || view.close {
                    view.window.request_redraw();
                }
            }
            wake = wake.min(view.next);
        }
        el.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
pub fn run(
    builder: egui::ViewportBuilder,
    rt: tokio::runtime::Handle,
    host: Arc<HostState>,
    options: app::Options,
) -> anyhow::Result<()> {
    let ctx = Context::default();
    ctx.set_embed_viewports(false);
    let mut desktop = Desktop {
        ctx,
        builder,
        startup: Some((rt, host, options)),
        app: None,
        views: HashMap::new(),
        painter: Default::default(),
        error: None,
    };
    EventLoop::new()?.run_app(&mut desktop)?;
    if let Some(e) = desktop.error {
        return Err(e);
    }
    Ok(())
}
