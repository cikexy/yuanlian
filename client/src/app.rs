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

pub(crate) mod ui;
mod session_window;
use session_window::SessionWindow;

// The remote desktops share our egui context, so never set the global zoom.
pub const HOME_SCALE: f32 = if cfg!(windows) { 0.85 } else { 1.0 };

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const BG: egui::Color32 = egui::Color32::from_rgb(242, 244, 247);
pub const SIDEBAR_BG: egui::Color32 = egui::Color32::from_rgb(236, 239, 244);
/// Main content surface (#FFFFFF).
pub const MAIN_BG: egui::Color32 = egui::Color32::WHITE;
pub const STAGE_BG: egui::Color32 = egui::Color32::from_rgb(13, 17, 25);
pub const CARD: egui::Color32 = egui::Color32::WHITE;
pub const INPUT_BG: egui::Color32 = CARD;
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(226, 229, 234);
pub const BORDER_SOFT: egui::Color32 = egui::Color32::from_rgb(236, 238, 241);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(22, 26, 33);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(92, 99, 112);
pub const DIM: egui::Color32 = egui::Color32::from_rgb(154, 160, 170);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(13, 112, 246);
pub const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(231, 239, 254);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(229, 72, 77);
pub const WARN: egui::Color32 = egui::Color32::from_rgb(245, 165, 36);
pub const OK: egui::Color32 = egui::Color32::from_rgb(34, 197, 94);
pub const ON_ACCENT: egui::Color32 = egui::Color32::WHITE;
/// Selected/hover fills in the sidebar and toolbars (black overlays over the grey).
pub const SIDEBAR_SELECTED: egui::Color32 = egui::Color32::from_rgb(33, 130, 251);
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
    #[cfg_attr(not(windows), allow(dead_code))]
    pub tray: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HomeTab {
    Remote,
    Lan,
    Ssh,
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

struct WindowUi {
    host: Arc<HostState>,
    toast: Option<(String, bool, Instant)>,
    show_about: bool,
    files_open: bool,
    browser:Arc<std::sync::Mutex<ui::files::Browser>>,
}

impl WindowUi {
    fn new(host: Arc<HostState>) -> Self {
        Self { host, toast: None, show_about: false, files_open: false, browser:Default::default() }
    }
    pub fn toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some((message.into(), is_error, Instant::now()));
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

}

struct RemoteWindow {
    device_id: String,
    viewport: egui::ViewportId,
    builder: egui::ViewportBuilder,
    session: Arc<std::sync::Mutex<SessionWindow>>,
}

pub struct App {
    rt: tokio::runtime::Handle,

    // Local host service: makes this computer controllable.
    ui: WindowUi,
    #[cfg(target_os = "linux")]
    identity_rx: Option<Receiver<Result<String, String>>>,
    #[cfg(target_os = "linux")]
    identity_display: Option<Result<String, String>>,
    name_input: String,
    server_input: String,
    routes: crate::routing::Routes,
    probe_rx: Option<Receiver<Vec<crate::routing::Sample>>>,
    probe_samples: Option<Vec<crate::routing::Sample>>,
    monitor_input: Option<usize>,
    quality: u8,
    max_fps: u8,
    max_width: u32,
    allow_input: bool,
    require_approval: bool,
    direct:crate::p2p::Options,
    unattended:bool,
    allow_new_devices: bool,
    access:crate::access::Form,
    lock_on_disconnect:bool,
    custom_password_input: String,
    show_custom_password: bool,
    clear_password: bool,
    send_audio: bool,
    sync_clipboard: bool,
    mac_keys: input::MacKeys,
    autostart_enabled: bool,
    updater: crate::updater::Updater,
    discovery: Option<crate::discovery::Discovery>,
    ssh: crate::ssh::Tools,
    #[cfg(any(windows, target_os = "macos"))]
    tray: Option<crate::tray::Tray>,
    monitors: Vec<MonitorInfo>,
    monitors_status: MonitorStatus,
    monitors_rx: Option<Receiver<Result<Vec<MonitorInfo>, String>>>,

    windows: Vec<RemoteWindow>,
    initial_fullscreen: bool,

    // Home / connect form
    tab: HomeTab,
    covers: Option<TextureHandle>,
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

    favorites_only: bool,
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
        Self::with_window(&cc.egui_ctx, #[cfg(any(windows,target_os="macos"))] cc, rt, host, options)
    }

    pub(crate) fn with_window(
        ctx: &egui::Context,
        #[cfg(any(windows,target_os="macos"))] cc: &dyn raw_window_handle::HasWindowHandle,
        rt: tokio::runtime::Handle,
        host: Arc<HostState>,
        options: Options,
    ) -> Self {
        ui::configure_style(ctx);
        match crate::fonts::install(ctx) {
            Some(path) => eprintln!("[ui] loaded CJK font: {path}"),
            None => eprintln!("[ui] warning: no CJK system font found; Chinese text may render as boxes"),
        }

        let cfg = host.config_snapshot();
        if std::env::var_os("YUANLIAN_SCREENSHOT").is_none()
            && std::env::var_os("YUANLIAN_CONFIG_DIR").is_none()
        {
            crate::autostart::refresh_if_enabled();
        }
        let autostart_enabled = crate::autostart::is_enabled();
        let (initial_tab, initial_favorites) = match std::env::var("YUANLIAN_SCREENSHOT_TAB").as_deref() {
            Ok("ssh") => (HomeTab::Ssh, false),
            Ok("lan") => (HomeTab::Lan, false),
            Ok("settings") => (HomeTab::Settings, false),
            Ok("devices") => (HomeTab::Devices, false),
            Ok("favorites") => (HomeTab::Devices, true),
            _ => (HomeTab::Remote, false),
        };
        #[cfg(any(windows, target_os = "macos"))]
        let tray = crate::tray::Tray::install(cc, options.tray, host.clone(), &rt);
        let mut app = Self {
            rt,
            ui: WindowUi::new(host),
            #[cfg(target_os = "linux")]
            identity_rx: None,
            #[cfg(target_os = "linux")]
            identity_display: None,
            name_input: cfg.name.clone(),
            server_input: cfg.server.clone(),
            routes: cfg.routes.clone(),
            probe_rx: None,
            probe_samples:None,
            monitor_input: cfg.monitor,
            quality: cfg.quality,
            max_fps: cfg.max_fps,
            max_width: cfg.max_width,
            allow_input: cfg.allow_input,
            require_approval: cfg.require_approval,
            access:Default::default(),
            direct:cfg.direct,
            unattended:cfg.unattended,
            allow_new_devices: cfg.allow_new_devices,
            lock_on_disconnect:cfg.lock_on_disconnect,
            custom_password_input: String::new(),
            show_custom_password: false,
            clear_password: false,
            send_audio: cfg.send_audio,
            sync_clipboard: cfg.sync_clipboard,
            mac_keys: cfg.mac_keys,
            autostart_enabled,
            updater: Default::default(),
            discovery: None,
            ssh: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            tray,
            monitors: Vec::new(),
            monitors_status: MonitorStatus::Loading,
            monitors_rx: None,
            windows: Vec::new(),
            initial_fullscreen: options.fullscreen,
            tab: initial_tab,
            covers: None,
            device_id: protocol::format_device_id(&options.id),
            password: options.password,
            show_password: false,
            show_local_password: false,
            form_error: None,
            device_add_id: String::new(),
            device_add_alias: String::new(),
            device_form_error: None,
            device_search: String::new(),
            favorites_only: initial_favorites,
            screenshot: ui::screenshot_job_from_env(),
        };
        app.refresh_monitors();
        #[cfg(target_os = "linux")]
        app.refresh_identity(ctx);

        // `--id` without `--password`: reuse the password remembered from an
        // earlier successful connection to that device.
        if app.password.is_empty() {
            if let Some(id) = protocol::valid_device_id(&app.device_id) {
                if let Some(saved) = app.ui.host.history.password_for(&id) {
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
    // Secret Service may be unavailable or locked. Keep the GUI usable even
    // then. Only the public digest is kept here, never an authentication key.
    #[cfg(target_os = "linux")]
    fn refresh_identity(&mut self, ctx: &Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.identity_rx = Some(rx);
        self.identity_display = None;
        let ctx = ctx.clone();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(crate::secure::local_fingerprint().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    #[cfg(target_os = "linux")]
    fn poll_identity(&mut self) {
        let Some(rx) = &self.identity_rx else { return };
        let result = match rx.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("无法读取设备身份，请重试".into()),
        };
        if let Err(message) = &result {
            self.ui.toast(message, true);
        }
        self.identity_display = Some(result);
        self.identity_rx = None;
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
        self.routes=cfg.routes.clone();
        self.probe_samples=None;
        self.probe_rx=None;
        self.monitor_input = cfg.monitor;
        self.quality = cfg.quality;
        self.max_fps = cfg.max_fps;
        self.max_width = cfg.max_width;
        self.allow_input = cfg.allow_input;
        self.require_approval = cfg.require_approval;
        self.direct=cfg.direct;
        self.unattended=cfg.unattended;
        self.allow_new_devices=cfg.allow_new_devices;
        self.lock_on_disconnect=cfg.lock_on_disconnect;
        self.custom_password_input.clear();
        self.clear_password = false;
        self.send_audio = cfg.send_audio;
        self.sync_clipboard = cfg.sync_clipboard;
        self.mac_keys = cfg.mac_keys;
    }

    fn save_settings(&mut self) {
        let payload = HostSettings {
            server: self.server_input.clone(),
            routes: self.routes.clone(),
            name: self.name_input.clone(),
            monitor: self.monitor_input,
            quality: u32::from(self.quality),
            max_fps: u32::from(self.max_fps),
            max_width: self.max_width,
            allow_input: self.allow_input,
            require_approval: self.require_approval,
            direct:self.direct,
            unattended:self.unattended,
            allow_new_devices:self.allow_new_devices,
            lock_on_disconnect:self.lock_on_disconnect,
            custom_password: self.custom_password_input.clone(),
            clear_password: self.clear_password,
            send_audio: self.send_audio,
            sync_clipboard: self.sync_clipboard,
            mac_keys: self.mac_keys,
        };
        match host_ops::apply_settings(&self.ui.host, &payload) {
            Ok(reconnected) => {
                let cfg = self.ui.host.config_snapshot();
                self.load_settings_form(&cfg);
                if reconnected {
                    self.ui.toast("设置已保存，本机正在重新连接中继服务器", false);
                } else {
                    self.ui.toast("设置已保存", false);
                }
            }
            Err(error) => self.ui.toast(error.message().to_string(), true),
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
            if let Some(saved) = self.ui.host.history.password_for(&id) {
                self.password = saved;
            }
        }
        let code=std::mem::take(&mut self.access.code);
        self.open_session(ctx, id, self.password.clone(), view_only,code);
    }

    fn open_session(&mut self, ctx: &Context, id: String, password: String, view_only: bool,code:zeroize::Zeroizing<String>) {
        if let Some(window) = self.windows.iter().find(|w| w.device_id == id && !w.session.lock().unwrap_or_else(|e| e.into_inner()).closed) {
            window.session.lock().unwrap_or_else(|e| e.into_inner()).retry_from_home(&password, view_only,code);
            ctx.send_viewport_cmd_to(window.viewport, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(window.viewport, ViewportCommand::Focus);
            return;
        }
        if self.ui.host.config_snapshot().id.as_deref() == Some(id.as_str()) {
            self.form_error = Some("这是本机的设备 ID，请输入另一台电脑上显示的设备 ID。".to_string());
            return;
        }
        if password.is_empty() {
            self.form_error = Some("请输入对方客户端上显示的连接密码。".to_string());
            return;
        }
        let host_cfg = self.ui.host.config_snapshot();
        let server = host_cfg.server;
        if let Err(error) = protocol::normalize_server(&server) {
            self.form_error = Some(format!("中继服务器地址无效：{error}，请到「设置」中修改。"));
            return;
        }

        let viewer = protocol::PeerInfo {
            id: host_cfg.id.clone().unwrap_or_default(),
            name: host_cfg.name.clone(),
            platform: crate::host_config::platform_name().to_string(),
        }
        .sanitized();
        let request = control::ConnectRequest {
            direct:host_cfg.direct,
            code,
            routes: host_cfg.routes,
            server,
            id: id.clone(),
            password,
            sync_clipboard: host_cfg.sync_clipboard,
            viewer: Some(viewer),
        };
        let viewport = egui::ViewportId::from_hash_of(("remote", &id, rand::random::<u64>()));
        let fullscreen = std::mem::take(&mut self.initial_fullscreen);
        let mut builder = egui::ViewportBuilder::default()
            .with_app_id("io.yuanlian.desktop.session")
            .with_icon(crate::window_icon())
            .with_title(format!("远联 · {}", protocol::format_device_id(&id)))
            .with_inner_size([960.0, 600.0]).with_min_inner_size([720.0, 480.0])
            .with_decorations(cfg!(target_os = "macos")).with_resizable(true)
            .with_fullscreen(fullscreen);
        if cfg!(target_os = "macos") {
            builder = builder.with_fullsize_content_view(true).with_titlebar_shown(false)
                .with_title_shown(false).with_titlebar_buttons_shown(false);
        }
        if cfg!(target_os = "linux") { builder = builder.with_transparent(true); }
        let session = SessionWindow::new(self.rt.clone(), self.ui.host.clone(), request, view_only, fullscreen, self.screenshot.take());
        self.windows.push(RemoteWindow { device_id: id, viewport, builder, session: Arc::new(std::sync::Mutex::new(session)) });
        ctx.request_repaint();
    }

    fn connect_saved_device(&mut self, ctx: &Context, id: &str) {
        if let Some(password) = self.ui.host.history.password_for(id) {
            self.open_session(ctx, id.to_owned(), password, false,Default::default());
            return;
        }
        self.device_id = protocol::format_device_id(id);
        self.password.clear();
        self.form_error = None;
        self.favorites_only = false;
        self.tab = HomeTab::Remote;
        ctx.memory_mut(|m| m.request_focus(password_id()));
        self.ui.toast("已填入设备 ID，请输入连接验证码", false);
    }
}
