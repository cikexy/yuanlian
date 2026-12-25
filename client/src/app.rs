use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange};
use egui::{Context, Id, Rect, TextureHandle, TextureOptions, Vec2, ViewportCommand};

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

// Palette follows the OpenRemote desktop design tokens (foundation/tokens.dart):
// light grey-blue page background, cool grey sidebar, pure white cards and
// surfaces, hairline borders, black status pills, iOS-like accent blue.
/// App/page background (#F2F4F7).
pub const BG: egui::Color32 = egui::Color32::from_rgb(242, 244, 247);
/// Sidebar surface (#E8EAEE).
pub const SIDEBAR_BG: egui::Color32 = egui::Color32::from_rgb(232, 234, 238);
/// Main content surface (#FFFFFF).
pub const MAIN_BG: egui::Color32 = egui::Color32::WHITE;
pub const STAGE_BG: egui::Color32 = egui::Color32::from_rgb(13, 17, 25);
/// Header/session toolbar surface (white; session bar tints it softly).
pub const TOPBAR_BG: egui::Color32 = egui::Color32::WHITE;
pub const SURFACE_MUTED: egui::Color32 = egui::Color32::from_rgb(246, 247, 249);
pub const CARD: egui::Color32 = egui::Color32::WHITE;
pub const INPUT_BG: egui::Color32 = SURFACE_MUTED;
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(226, 229, 234);
pub const BORDER_SOFT: egui::Color32 = egui::Color32::from_rgb(236, 238, 241);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(22, 24, 29);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(92, 99, 112);
pub const DIM: egui::Color32 = egui::Color32::from_rgb(154, 160, 170);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(51, 120, 246);
pub const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(231, 239, 254);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(229, 72, 77);
pub const WARN: egui::Color32 = egui::Color32::from_rgb(245, 165, 36);
pub const OK: egui::Color32 = egui::Color32::from_rgb(34, 197, 94);
pub const ON_ACCENT: egui::Color32 = egui::Color32::WHITE;
pub const PILL_BG: egui::Color32 = egui::Color32::from_rgb(22, 24, 29);
/// Selected/hover fills in the sidebar and toolbars (black overlays over the grey).
pub const SIDEBAR_SELECTED: egui::Color32 = egui::Color32::from_rgb(213, 216, 221);
pub const SIDEBAR_HOVER: egui::Color32 = egui::Color32::from_rgb(223, 226, 231);
pub const TOOLBAR_HOVER: egui::Color32 = egui::Color32::from_rgb(239, 241, 244);
pub const SESSION_BAR_BG: egui::Color32 = egui::Color32::from_rgb(243, 243, 244);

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
    Settings,
}

/// Category submenus inside the in-session "控制中心" dropdown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlSubmenu {
    Display,
    Quality,
    Window,
    Sound,
    Peripherals,
    Tools,
    More,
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

    // About window opened from the top-bar menu
    show_about: bool,
    favorites_only: bool,
    view_only: bool,
    remote_copy: Option<Instant>,
    show_control_center: bool,
    control_submenu: Option<ControlSubmenu>,
    show_net_stats: bool,
    control_menu_rect: Option<Rect>,
    control_submenu_rect: Option<Rect>,
    stats_popup_rect: Option<Rect>,
    audio_error_shown: Option<String>,
    audio_silent_warned: bool,

    // Remote session
    texture: Option<TextureHandle>,
    frame_gen_seen: u64,
    stage_rect: Option<Rect>,
    was_connected: bool,
    fullscreen: bool,
    fps: f32,
    fps_frames: u32,
    fps_window_start: Instant,
    session_started: Option<Instant>,
    bandwidth_mbps: f32,
    bw_bytes_seen: u64,
    bw_window_start: Instant,
    /// True once the window has been switched to the free/resizable session size mode.
    window_session_mode: bool,

    // Remote input
    input: InputTracker,
    text_focus: bool,
    text_input: String,

    toast: Option<(String, bool, Instant)>,

    // Debug helper: `YUANLIAN_SCREENSHOT=<png path>` renders the UI, saves a screenshot and exits.
    screenshot: Option<ScreenshotJob>,
    screenshot_open: Option<String>,
    screenshot_size: Option<Vec2>,
    screenshot_connected_applied: bool,
    screenshot_control: Option<String>,
    screenshot_control_applied: bool,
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
        let (initial_tab, initial_favorites) = match std::env::var("YUANLIAN_SCREENSHOT_TAB").as_deref() {
            Ok("settings") => (HomeTab::Settings, false),
            Ok("devices") => (HomeTab::Devices, false),
            Ok("favorites") => (HomeTab::Devices, true),
            _ => (HomeTab::Remote, false),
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
            show_local_password: true,
            form_error: None,
            device_add_id: String::new(),
            device_add_alias: String::new(),
            device_form_error: None,
            device_search: String::new(),
            show_about: false,
            favorites_only: initial_favorites,
            view_only: false,
            remote_copy: None,
            show_control_center: false,
            control_submenu: None,
            show_net_stats: false,
            control_menu_rect: None,
            control_submenu_rect: None,
            stats_popup_rect: None,
            audio_error_shown: None,
            audio_silent_warned: false,
            texture: None,
            frame_gen_seen: 0,
            stage_rect: None,
            was_connected: false,
            fullscreen: options.fullscreen,
            fps: 0.0,
            fps_frames: 0,
            fps_window_start: Instant::now(),
            session_started: None,
            bandwidth_mbps: 0.0,
            bw_bytes_seen: 0,
            bw_window_start: Instant::now(),
            window_session_mode: false,
            input: InputTracker::default(),
            text_focus: false,
            text_input: String::new(),
            toast: None,
            screenshot: ui::screenshot_job_from_env(),
            screenshot_open: std::env::var("YUANLIAN_SCREENSHOT_OPEN").ok(),
            screenshot_size: std::env::var("YUANLIAN_SCREENSHOT_SIZE").ok().and_then(|value| {
                let (w, h) = value.split_once('x')?;
                Some(Vec2::new(w.trim().parse().ok()?, h.trim().parse().ok()?))
            }),
            screenshot_connected_applied: false,
            screenshot_control: std::env::var("YUANLIAN_SCREENSHOT_CONTROL").ok(),
            screenshot_control_applied: false,
        };
        app.refresh_monitors();

        // `--id` without `--password`: reuse the password remembered from an
        // earlier successful connection to that device.
        if app.password.is_empty() {
            if let Some(id) = protocol::valid_device_id(&app.device_id) {
                if let Some(saved) = app.host.history.password_for(&id) {
                    app.password = saved;
                }
            }
        }
        // Scripted convenience: `--id` with a password (given or remembered) connects right away.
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
        self.bandwidth_mbps = 0.0;
        self.bw_bytes_seen = 0;
        self.bw_window_start = Instant::now();
    }

    /// Samples received bytes once per second for the network-details panel.
    fn update_bandwidth(&mut self) {
        let recv = self.shared.lock().unwrap_or_else(|e| e.into_inner()).recv_bytes;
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

    fn begin_connect(&mut self, ctx: &Context) {
        self.begin_connect_with(ctx, false);
    }

    /// Starts an outgoing session; `view_only` connects without sending any
    /// remote keyboard/mouse/text input (观看模式).
    fn begin_connect_with(&mut self, ctx: &Context, view_only: bool) {
        self.form_error = None;
        let Some(id) = protocol::valid_device_id(&self.device_id) else {
            self.form_error = Some("请输入 9 位数字设备 ID（首位不能为 0）。".to_string());
            return;
        };
        if self.password.is_empty() {
            if let Some(saved) = self.host.history.password_for(&id) {
                self.password = saved;
            }
        }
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
        self.view_only = view_only;
        self.remote_copy = None;
        self.show_control_center = false;
        self.control_submenu = None;
        self.show_net_stats = false;
        self.control_menu_rect = None;
        self.control_submenu_rect = None;
        self.stats_popup_rect = None;
        self.audio_error_shown = None;
        self.audio_silent_warned = false;
        self.session_started = None;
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
    /// The device ID and password stay filled in so reconnecting needs one click.
    fn leave_session(&mut self, ctx: &Context, notify_disconnect: bool, _clear_password: bool) {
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
        self.control_submenu = None;
        self.show_net_stats = false;
        self.control_menu_rect = None;
        self.control_submenu_rect = None;
        self.stats_popup_rect = None;
        self.audio_error_shown = None;
        self.audio_silent_warned = false;
        self.session_started = None;
        self.tab = HomeTab::Remote;
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        self.reset_metrics();
        ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
    }

    /// Fills the remote device ID on the home tab and, when this computer has
    /// connected to it before, the remembered password as well.
    pub(super) fn prefill_device(&mut self, ctx: &Context, id: &str) {
        self.device_id = protocol::format_device_id(id);
        let saved = protocol::valid_device_id(&self.device_id)
            .and_then(|device_id| self.host.history.password_for(&device_id));
        let remembered = saved.is_some();
        self.password = saved.unwrap_or_default();
        self.form_error = None;
        self.favorites_only = false;
        self.tab = HomeTab::Remote;
        if remembered {
            ctx.memory_mut(|m| m.surrender_focus(password_id()));
            self.toast("已填入设备 ID 和记住的验证码", false);
        } else {
            ctx.memory_mut(|m| m.request_focus(password_id()));
            self.toast("已填入设备 ID，请输入连接验证码", false);
        }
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

    /// Sends a whitelisted 控制中心 command to the controlled host.
    fn send_host_control(&self, action: &str, preset: Option<&str>) {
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

    /// Switches the native window between the fixed home size (1080×690,
/// non-resizable, no maximize button) and the freely resizable session window.
fn apply_session_window_mode(ctx: &Context, active: bool) {
    if active {
        ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::new(
            f32::INFINITY,
            f32::INFINITY,
        )));
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(720.0, 480.0)));
        ctx.send_viewport_cmd(ViewportCommand::EnableButtons {
            close: true,
            minimized: true,
            maximize: true,
        });
        ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
    } else {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::new(1080.0, 690.0)));
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(1080.0, 690.0)));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(1080.0, 690.0)));
        ctx.send_viewport_cmd(ViewportCommand::EnableButtons {
            close: true,
            minimized: true,
            maximize: false,
        });
        ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
    }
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
