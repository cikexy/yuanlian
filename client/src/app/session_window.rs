use super::*;

pub(super) struct SessionWindow {
    pub(super) terminal: ui::terminal::Workspace,
    pub(super) overview:crate::overview::Windows,
    pub(super) ui: WindowUi,
    rt: tokio::runtime::Handle,
    request: control::ConnectRequest,
    pub(super) closed: bool,
    pub(super) minimized: bool,
    pub(super) shared: State,
    pub(super) conn: Option<ConnHandle>,
    pub(super) view_only: bool,
    pub(super) remote_copy: Option<Instant>,
    pub(super) show_control_center: bool,
    pub(super) control_submenu: Option<ControlSubmenu>,
    pub(super) show_net_stats: bool,
    pub(super) control_menu_rect: Option<Rect>,
    pub(super) control_submenu_rect: Option<Rect>,
    pub(super) stats_popup_rect: Option<Rect>,
    pub(super) audio_error_shown: Option<String>,
    pub(super) audio_silent_warned: bool,

    // Remote session
    pub(super) renderer: crate::video_render::Renderer,
    pub(super) connect_started: Instant,
    pub(super) first_frame_ms: Option<u64>,
    pub(super) texture: Option<TextureHandle>,
    pub(super) frame_gen_seen: u64,
    pub(super) stage_rect: Option<Rect>,
    pub(super) was_connected: bool,
    pub(super) fullscreen: bool,
    pub(super) floating: ui::floating::Floating,
    pub(super) fingerprint_checked: bool,
    pub(super) fps: f32,
    pub(super) decoded_fps: f32,
    fps_generation: u64,
    pub(super) fps_frames: u32,
    pub(super) fps_window_start: Instant,
    pub(super) session_started: Option<Instant>,
    pub(super) bandwidth_mbps: f32,
    pub(super) bw_bytes_seen: u64,
    pub(super) bw_window_start: Instant,

    // Remote input
    pub(super) input: InputTracker,
    pub(super) text_focus: bool,
    pub(super) text_input: String,

    pub(super) screenshot: Option<ScreenshotJob>,
    pub(super) screenshot_open: Option<String>,
    pub(super) screenshot_size: Option<Vec2>,
    pub(super) screenshot_connected_applied: bool,
    pub(super) screenshot_control: Option<String>,
    pub(super) screenshot_control_applied: bool,
}

impl SessionWindow {
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        host: Arc<HostState>,
        request: control::ConnectRequest,
        view_only: bool,
        fullscreen: bool,
        screenshot: Option<ScreenshotJob>,
    ) -> Self {
        let mut session = Self {
            terminal: Default::default(),
            overview:Default::default(),
            ui: WindowUi::new(host),
            rt,
            request,
            closed: false,
            minimized: false,
            shared: control::new_state(),
            conn: None,
            screenshot,
            view_only,
            remote_copy: None,
            show_control_center: false,
            control_submenu: None,
            show_net_stats: false,
            control_menu_rect: None,
            control_submenu_rect: None,
            stats_popup_rect: None,
            audio_error_shown: None,
            audio_silent_warned: false,
            renderer: Default::default(),
            connect_started: Instant::now(),
            first_frame_ms: None,
            texture: None,
            frame_gen_seen: 0,
            stage_rect: None,
            was_connected: false,
            fullscreen,
            floating: Default::default(),
            fingerprint_checked: false,
            fps: 0.0,
            fps_frames: 0,
            decoded_fps: 0.0,
            fps_generation: 0,
            fps_window_start: Instant::now(),
            session_started: None,
            bandwidth_mbps: 0.0,
            bw_bytes_seen: 0,
            bw_window_start: Instant::now(),
            input: InputTracker::default(),
            text_focus: false,
            text_input: String::new(),
            screenshot_open: std::env::var("YUANLIAN_SCREENSHOT_OPEN").ok(),
            screenshot_size: std::env::var("YUANLIAN_SCREENSHOT_SIZE")
                .ok()
                .and_then(|value| {
                    let (w, h) = value.split_once('x')?;
                    Some(Vec2::new(w.trim().parse().ok()?, h.trim().parse().ok()?))
                }),
            screenshot_connected_applied: false,
            screenshot_control: std::env::var("YUANLIAN_SCREENSHOT_CONTROL").ok(),
            screenshot_control_applied: false,
        };
        session.reconnect();
        session
    }

    pub(super) fn retry_from_home(&mut self, password: &str, view_only: bool,code:zeroize::Zeroizing<String>) {
        if matches!(
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).status,
            Status::Error { .. }
        ) {
            self.request.password = password.to_owned();
            self.request.code=code;
            self.view_only = view_only;
            self.reconnect();
        }
    }

    pub(super) fn reconnect(&mut self) {
        self.fingerprint_checked = false;
        self.disconnect();
        self.closed = false;
        self.shared = control::new_state();
        self.shared.lock().unwrap().view_only = self.view_only;
        let cfg=self.ui.host.config_snapshot();
        if cfg.server==self.request.server {self.request.routes=cfg.routes;self.request.direct=cfg.direct;}
        self.conn = Some(control::connect(
            &self.rt,
            self.shared.clone(),
            self.request.clone(),
            Some(self.ui.host.history.clone()),
        ));
        self.request.code=Default::default();
        self.minimized = false;
        self.frame_gen_seen = 0;
        self.texture = None;
        self.renderer.picture = None;
        self.first_frame_ms = None;
        self.connect_started = Instant::now();
        self.stage_rect = None;
        self.session_started = None;
        self.audio_error_shown = None;
        self.audio_silent_warned = false;
        self.reset_metrics();
    }

    pub(super) fn disconnect(&mut self) {
        let mut out = Vec::new();
        self.input.release_all(&mut out);
        self.send_msgs(&out);
        if let Some(conn) = self.conn.take() {
            conn.set_foreground(false);
            let _ = conn.tx.send(Command::Disconnect);
        }
    }

    pub(super) fn close(&mut self, ctx: &Context) {
        // A hidden root may not repaint for seconds. Hide this native viewport
        // now rather than waiting for the root to drop its deferred callback.
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        if self.closed { return; }
        self.disconnect();
        self.closed = true;
        self.shared.lock().unwrap_or_else(|e|e.into_inner()).repaint=None;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    pub(super) fn send_msgs(&self, msgs: &[String]) {
        let Some(conn) = &self.conn else {
            return;
        };
        for msg in msgs {
            let _ = conn.tx.send(Command::Json(msg.clone()));
        }
    }

    pub(super) fn send_binary(&self, bytes: Vec<u8>) {
        if let Some(conn) = &self.conn {
            let _ = conn.tx.send(Command::Binary(bytes));
        }
    }

    pub(super) fn reset_metrics(&mut self) {
        self.fps = 0.0;
        self.decoded_fps = 0.0;
        self.fps_generation = self.frame_gen_seen;
        self.fps_frames = 0;
        self.fps_window_start = Instant::now();
        self.bandwidth_mbps = 0.0;
        self.bw_bytes_seen = 0;
        self.bw_window_start = Instant::now();
    }

    /// Samples received bytes once per second for the network-details panel.
    pub(super) fn update_bandwidth(&mut self) {
        let recv = self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recv_bytes;
        if recv < self.bw_bytes_seen {
            self.bw_bytes_seen = recv;
        }
        let elapsed = self.bw_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let delta = recv.saturating_sub(self.bw_bytes_seen);
            self.bandwidth_mbps = delta as f32 * 8.0 / elapsed.as_secs_f32() / 1_000_000.0;
            self.bw_bytes_seen = recv;
            self.bw_window_start = Instant::now();
        }
    }

    pub(super) fn send_text(&mut self) {
        if self.text_input.trim().is_empty() {
            return;
        }
        let payload = serde_json::json!({
            "type": "input",
            "kind": "text",
            "text": self.text_input,
        })
        .to_string();
        if let Some(conn) = &self.conn {
            let _ = conn.tx.send(Command::Json(payload));
        }
        self.text_input.clear();
    }

    /// Sends a whitelisted 控制中心 command to the controlled host.
    pub(super) fn send_host_control(&self, action: &str, preset: Option<&str>) {
        let mut payload = serde_json::json!({
            "type": "control",
            "action": action,
        });
        if let Some(preset) = preset {
            payload["preset"] = serde_json::json!(preset);
        }
        if let Some(conn) = &self.conn {
            let _ = conn.tx.send(Command::Json(payload.to_string()));
        }
    }

    pub(super) fn apply_frame(&mut self, ctx: &Context, frame: Arc<FrameImage>) {
        self.first_frame_ms.get_or_insert_with(|| self.connect_started.elapsed().as_millis() as u64);
        self.fps_frames = self.fps_frames.saturating_add(1);
        self.renderer.picture = None;
        let image = if let Some(p) = &frame.native {
            if self.renderer.available() {
                self.texture = None;
                self.renderer.picture = Some(p.clone());
                return;
            }
            crate::video_render::rgb(p)
        } else {
            egui::ColorImage::from_rgba_premultiplied([frame.width as usize, frame.height as usize], &frame.rgba)
        };
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("remote_frame", image, TextureOptions::LINEAR));
            }
        }

    }

    pub(super) fn update_fps(&mut self) {
        let elapsed = self.fps_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            // Count published and presented frames over the same interval.
            self.decoded_fps = self.frame_gen_seen.wrapping_sub(self.fps_generation) as f32 / elapsed.as_secs_f32();
            self.fps_generation = self.frame_gen_seen;
            self.fps = self.fps_frames as f32 / elapsed.as_secs_f32();
            self.fps_frames = 0;
            self.fps_window_start = Instant::now();
        }
    }
}
