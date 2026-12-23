use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange};
use egui::{Context, Id, Pos2, Rect, TextureHandle, TextureOptions, Vec2, ViewportCommand};

use crate::control::{self, Command, ConnHandle, FrameImage, State, Status};
use crate::host_capture::MonitorInfo;
use crate::host_config::Config;
use crate::host_ops::{self, HostSettings};
use crate::host_state::HostState;
use crate::input::{self, InputTracker, Mods};
use crate::keys::code_for_key;
use crate::protocol;

mod ui;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const BG: egui::Color32 = egui::Color32::from_rgb(247, 249, 252);
pub const STAGE_BG: egui::Color32 = egui::Color32::from_rgb(13, 17, 25);
pub const TOPBAR_BG: egui::Color32 = egui::Color32::from_rgb(239, 244, 250);
pub const CARD: egui::Color32 = egui::Color32::WHITE;
pub const INPUT_BG: egui::Color32 = egui::Color32::WHITE;
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(214, 222, 233);
pub const BORDER_SOFT: egui::Color32 = egui::Color32::from_rgb(229, 234, 241);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(25, 34, 51);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(74, 87, 109);
pub const DIM: egui::Color32 = egui::Color32::from_rgb(100, 114, 137);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(46, 108, 246);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(191, 46, 55);
pub const WARN: egui::Color32 = egui::Color32::from_rgb(170, 97, 0);
pub const OK: egui::Color32 = egui::Color32::from_rgb(6, 137, 92);
pub const ON_ACCENT: egui::Color32 = egui::Color32::WHITE;
pub const RED_LIGHT: egui::Color32 = DANGER;

const MAX_TEXT_INPUT: usize = 4000;

pub fn send_text_id() -> Id {
    Id::new("yuanlian_send_text")
}

pub fn password_id() -> Id {
    Id::new("yuanlian_connect_password")
}

pub struct Options {
    pub id: String,
    pub password: String,
    pub fullscreen: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HomeTab {
    Remote,
    Devices,
    History,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OverlayAction {
    None,
    Cancel,
    Retry,
    Back,
}

pub enum MonitorStatus {
    Loading,
    Loaded(usize),
    Error(String),
}

pub struct App {
    rt: tokio::runtime::Handle,

    // Local host service: makes this computer controllable.
    host: Arc<HostState>,
    name_input: String,
    server_input: String,
    monitor_input: Option<usize>,
    quality: u8,
    max_fps: u8,
    max_width: u32,
    allow_input: bool,
    require_approval: bool,
    custom_password_input: String,
    show_custom_password: bool,
    send_audio: bool,
    sync_clipboard: bool,
    autostart_enabled: bool,
    monitors: Vec<MonitorInfo>,
    monitors_status: MonitorStatus,
    monitors_rx: Option<Receiver<Result<Vec<MonitorInfo>, String>>>,

    // Controller connection: makes this computer able to control another one.
    shared: State,
    conn: Option<ConnHandle>,

    // Home / connect form
    tab: HomeTab,
    device_id: String,
    password: String,
    show_password: bool,
    show_local_password: bool,
    form_error: Option<String>,

    // Devices page (saved devices + manual add form)
    device_add_id: String,
    device_add_alias: String,
    device_form_error: Option<String>,
    device_search: String,

    // History page: two-step "clear all" confirmation expires after a few seconds.
    history_clear_armed: bool,
    history_clear_armed_at: Option<Instant>,

    // About window opened from the top-bar menu
    show_about: bool,
    favorites_only: bool,
    view_only: bool,
    remote_copy: Option<Instant>,
    show_control_center: bool,
    audio_error_shown: Option<String>,

    // Remote session
    texture: Option<TextureHandle>,
    frame_gen_seen: u64,
    stage_rect: Option<Rect>,
    was_connected: bool,
    fullscreen: bool,
    fps: f32,
    fps_frames: u32,
    fps_window_start: Instant,

    // Remote input
    input: InputTracker,
    text_focus: bool,
    text_input: String,

    toast: Option<(String, bool, Instant)>,

    // Debug helper: `YUANLIAN_SCREENSHOT=<png path>` renders the UI, saves a screenshot and exits.
    screenshot: Option<ScreenshotJob>,
}

pub struct ScreenshotJob {
    path: std::path::PathBuf,
    due: Instant,
    requested: bool,
    saved: bool,
    exit_after: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        host: Arc<HostState>,
        options: Options,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        ui::configure_style(ctx);
        match crate::fonts::install(ctx) {
            Some(path) => eprintln!("[ui] loaded CJK font: {path}"),
            None => eprintln!("[ui] warning: no CJK system font found; Chinese text may render as boxes"),
        }

        let cfg = host.config_snapshot();
        crate::autostart::refresh_if_enabled();
        let autostart_enabled = crate::autostart::is_enabled();
        let initial_tab = match std::env::var("YUANLIAN_SCREENSHOT_TAB").as_deref() {
            Ok("settings") => HomeTab::Settings,
            Ok("devices") => HomeTab::Devices,
            Ok("history") => HomeTab::History,
            _ => HomeTab::Remote,
        };
        let mut app = Self {
            rt,
            host,
            name_input: cfg.name.clone(),
            server_input: cfg.server.clone(),
            monitor_input: cfg.monitor,
            quality: cfg.quality,
            max_fps: cfg.max_fps,
            max_width: cfg.max_width,
            allow_input: cfg.allow_input,
            require_approval: cfg.require_approval,
            custom_password_input: cfg.custom_password.clone().unwrap_or_default(),
            show_custom_password: false,
            send_audio: cfg.send_audio,
            sync_clipboard: cfg.sync_clipboard,
            autostart_enabled,
            monitors: Vec::new(),
            monitors_status: MonitorStatus::Loading,
            monitors_rx: None,
            shared: control::new_state(),
            conn: None,
            tab: initial_tab,
            device_id: protocol::format_device_id(&options.id),
            password: options.password,
            show_password: false,
            show_local_password: false,
            form_error: None,
            device_add_id: String::new(),
            device_add_alias: String::new(),
            device_form_error: None,
            device_search: String::new(),
            history_clear_armed: false,
            history_clear_armed_at: None,
            show_about: false,
            favorites_only: false,
            view_only: false,
            remote_copy: None,
            show_control_center: false,
            audio_error_shown: None,
            texture: None,
            frame_gen_seen: 0,
            stage_rect: None,
            was_connected: false,
            fullscreen: options.fullscreen,
            fps: 0.0,
            fps_frames: 0,
            fps_window_start: Instant::now(),
            input: InputTracker::default(),
            text_focus: false,
            text_input: String::new(),
            toast: None,
            screenshot: ui::screenshot_job_from_env(),
        };
        app.refresh_monitors();

        // Scripted convenience: `--id` + `--password` connects right away.
        if protocol::valid_device_id(&app.device_id).is_some() && !app.password.is_empty() {
            app.begin_connect(ctx);
        }
        app
    }
    pub fn toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some((message.into(), is_error, Instant::now()));
    }

    pub fn refresh_monitors(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.monitors_rx = Some(rx);
        self.monitors_status = MonitorStatus::Loading;
        std::thread::spawn(move || {
            let _ = tx.send(crate::host_capture::list_monitors());
        });
    }

    fn poll_monitors(&mut self) {
        let Some(rx) = &self.monitors_rx else { return; };
        match rx.try_recv() {
            Ok(Ok(monitors)) => {
                let count = monitors.len();
                self.monitors = monitors;
                self.monitors_status = MonitorStatus::Loaded(count);
                self.monitors_rx = None;
            }
            Ok(Err(error)) => {
                self.monitors_status = MonitorStatus::Error(error);
                self.monitors_rx = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.monitors_status = MonitorStatus::Error("枚举显示器失败".to_string());
                self.monitors_rx = None;
            }
        }
    }

    fn load_settings_form(&mut self, cfg: &Config) {
        self.name_input = cfg.name.clone();
        self.server_input = cfg.server.clone();
        self.monitor_input = cfg.monitor;
        self.quality = cfg.quality;
        self.max_fps = cfg.max_fps;
        self.max_width = cfg.max_width;
        self.allow_input = cfg.allow_input;
        self.require_approval = cfg.require_approval;
        self.custom_password_input = cfg.custom_password.clone().unwrap_or_default();
        self.send_audio = cfg.send_audio;
        self.sync_clipboard = cfg.sync_clipboard;
    }

    fn save_settings(&mut self) {
        let payload = HostSettings {
            server: self.server_input.clone(),
            name: self.name_input.clone(),
            monitor: self.monitor_input,
            quality: u32::from(self.quality),
            max_fps: u32::from(self.max_fps),
            max_width: self.max_width,
            allow_input: self.allow_input,
            require_approval: self.require_approval,
            custom_password: self.custom_password_input.clone(),
            send_audio: self.send_audio,
            sync_clipboard: self.sync_clipboard,
        };
        match host_ops::apply_settings(&self.host, &payload) {
            Ok(reconnected) => {
                let cfg = self.host.config_snapshot();
                self.load_settings_form(&cfg);
                if reconnected {
                    self.toast("设置已保存，本机正在重新连接中继服务器", false);
                } else {
                    self.toast("设置已保存", false);
                }
            }
            Err(error) => self.toast(error.message().to_string(), true),
        }
    }

    // -----------------------------------------------------------------------
    // Controller connection
    // -----------------------------------------------------------------------

    fn send_msgs(&self, msgs: &[String]) {
        let Some(conn) = &self.conn else { return; };
        for msg in msgs {
            let _ = conn.tx.send(Command::Json(msg.clone()));
        }
    }

    fn send_binary(&self, bytes: Vec<u8>) {
        if let Some(conn) = &self.conn {
            let _ = conn.tx.send(Command::Binary(bytes));
        }
    }

    fn current_attempt(&self) -> u64 {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).attempt
    }

    fn reset_metrics(&mut self) {
        self.fps = 0.0;
        self.fps_frames = 0;
        self.fps_window_start = Instant::now();
    }

    fn begin_connect(&mut self, ctx: &Context) {
        self.form_error = None;
        let Some(id) = protocol::valid_device_id(&self.device_id) else {
            self.form_error = Some("请输入 9 位数字设备 ID（首位不能为 0）。".to_string());
            return;
        };
        if self.host.config_snapshot().id.as_deref() == Some(id.as_str()) {
            self.form_error = Some("这是本机的设备 ID，请输入另一台电脑上显示的设备 ID。".to_string());
            return;
        }
        if self.password.is_empty() {
            self.form_error = Some("请输入对方客户端上显示的连接密码。".to_string());
            return;
        }
        let host_cfg = self.host.config_snapshot();
        let server = host_cfg.server;
        if let Err(error) = protocol::normalize_server(&server) {
            self.form_error = Some(format!("中继服务器地址无效：{error}，请到「设置」中修改。"));
            return;
        }

        // Dropping the previous sender makes its network task close the old socket.
        self.view_only = false;
        self.remote_copy = None;
        self.show_control_center = false;
        self.audio_error_shown = None;
        self.conn = None;
        let mut stale = Vec::new();
        self.input.release_all(&mut stale);
        self.input.reset();
        self.text_input.clear();
        self.text_focus = false;
        ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
        self.texture = None;
        self.stage_rect = None;
        self.was_connected = false;
        self.frame_gen_seen = 0;
        self.reset_metrics();

        let viewer = protocol::PeerInfo {
            id: host_cfg.id.clone().unwrap_or_default(),
            name: host_cfg.name.clone(),
            platform: crate::host_config::platform_name().to_string(),
        }
        .sanitized();
        let request = control::ConnectRequest {
            server,
            id,
            password: self.password.clone(),
            sync_clipboard: host_cfg.sync_clipboard,
            viewer: Some(viewer),
        };
        let handle = control::connect(&self.rt, self.shared.clone(), request, Some(self.host.history.clone()));
        self.conn = Some(handle);
    }

    /// Leaves the remote session: releases remote inputs, closes the socket and returns home.
    fn leave_session(&mut self, ctx: &Context, notify_disconnect: bool, clear_password: bool) {
        let mut out = Vec::new();
        self.input.release_all(&mut out);
        self.send_msgs(&out);
        if notify_disconnect {
            if let Some(conn) = &self.conn {
                let _ = conn.tx.send(Command::Disconnect);
            }
        }
        self.conn = None;
        self.input.reset();
        let attempt = self.current_attempt();
        control::set_idle_if_current(&self.shared, attempt);
        self.texture = None;
        self.stage_rect = None;
        self.was_connected = false;
        self.text_focus = false;
        self.text_input.clear();
        self.form_error = None;
        self.show_control_center = false;
        self.audio_error_shown = None;
        self.tab = HomeTab::Remote;
        if clear_password {
            self.password.clear();
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        self.reset_metrics();
        ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
    }

    /// Fills the remote device ID on the home tab and focuses the password box.
    pub(super) fn prefill_device(&mut self, ctx: &Context, id: &str, note: &str) {
        self.device_id = protocol::format_device_id(id);
        self.password.clear();
        self.form_error = None;
        self.tab = HomeTab::Remote;
        ctx.memory_mut(|m| m.request_focus(password_id()));
        self.toast(note, false);
    }

    pub(super) fn open_config_dir(&mut self) {
        let dir = match self.host.config_path.parent() {
            Some(dir) => dir.to_path_buf(),
            None => return,
        };
        let result = if cfg!(target_os = "macos") {
            std::process::Command::new("open").arg(&dir).spawn()
        } else if cfg!(target_os = "windows") {
            std::process::Command::new("explorer").arg(&dir).spawn()
        } else {
            std::process::Command::new("xdg-open").arg(&dir).spawn()
        };
        match result {
            Ok(_) => self.toast(format!("已打开配置文件夹：{}", dir.display()), false),
            Err(error) => self.toast(format!("无法打开配置文件夹：{error}"), true),
        }
    }

    fn send_text(&mut self) {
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

    fn apply_frame(&mut self, ctx: &Context, frame: Arc<FrameImage>) {
        let size = [frame.width as usize, frame.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &frame.rgba);
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                self.texture = Some(ctx.load_texture("remote_frame", image, TextureOptions::LINEAR));
            }
        }
        if self.fps_frames == 0 {
            self.fps_window_start = Instant::now();
        }
        self.fps_frames = self.fps_frames.saturating_add(1);
    }

    fn update_fps(&mut self) {
        let elapsed = self.fps_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.fps = self.fps_frames as f32 / elapsed.as_secs_f32();
            self.fps_frames = 0;
            self.fps_window_start = Instant::now();
        }
    }
}
