#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod autostart;
mod clipboard;
mod control;
mod discovery;
mod desktop_guard;
mod privacy;
mod fonts;
mod history;
mod host;
mod host_capture;
mod host_config;
mod host_input;
mod host_ops;
mod host_protocol;
mod host_state;
mod input;
mod keys;
mod lan;
#[cfg(target_os = "macos")]
mod macos_desktop;
mod native;
mod access;
mod mux;
mod session_ext;
mod terminal_pty;
mod terminal;
mod audit;
mod fs_transfer;
mod overview;
mod p2p;
mod datagram;
mod protocol;
mod routing;
mod secure;
mod ssh;
mod transfer;
#[cfg(any(windows, target_os = "macos"))]
mod tray;
mod updater;
mod vault;
#[cfg(any(target_os = "macos", all(windows, test)))]
#[cfg_attr(test, allow(dead_code))]
mod unlock;
mod video;
mod video_render;
#[cfg(windows)]
mod windows_desktop;
#[cfg(windows)]
mod windows_startup;
#[cfg(windows)]
mod windows_gdi;

use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::sync::{mpsc, watch};

use crate::host_config as config;
use crate::host_input::InputCmd;
use crate::host_state::{HostCommand, HostState, Runtime, generate_password};

struct Cli {
    server: Option<String>,
    name: Option<String>,
    id: String,
    password: String,
    fullscreen: bool,
    reset_id: bool,
    tray: bool,
}

enum Parsed {
    Run(Cli),
    Print(String),
    Error(String),
}

fn version() -> String {
    format!("yuanlian {}\n", env!("CARGO_PKG_VERSION"))
}

fn help() -> String {
    format!(
        "{}\n\
远联 原生客户端 — 同一个程序：既能接受别人远程协助本机，也能连接并控制另一台电脑。\n\
无需注册或登录；两台电脑安装同一客户端，输入对方显示的 9 位设备 ID 和连接密码即可连接。\n\
\n\
用法:\n\
  yuanlian [选项]\n\
\n\
选项:\n\
  --server <地址>    设置并保存中继服务器地址，例如 ws://127.0.0.1:18080 或 wss://remote.example.com\n\
                     （也支持 http:// / https://，会自动转换为 ws:// / wss://）\n\
  --name <名称>      设置并保存本机在对方客户端显示的名称（最多 48 个字符）\n\
  --id <设备ID>      预填要连接的对方设备 ID（可带空格）；若该设备已验证过，会自动带入本机记住的密码\n\
  --password <密码>  预填对方的连接密码；--id 命中已记住的密码或与 --password 同时提供时启动后自动连接\n\
  --fullscreen       以全屏启动\n\
  --reset-id         清除本机设备 ID 与凭据，重新注册后分配新设备 ID\n\
  -h, --help         显示此帮助\n\
  -V, --version      显示版本号\n\
\n\
环境变量:\n\
  YUANLIAN_SERVER    未指定 --server 时使用的中继服务器地址\n\
  YUANLIAN_CJK_FONT  指定中文字体文件路径（默认自动探测系统字体）\n\
\n\
示例:\n\
  yuanlian --server wss://remote.example.com\n\
  yuanlian --server ws://127.0.0.1:18080 --id 312973047 --password abcd2345\n",
        version().trim_end()
    )
}

fn parse_args(args: impl Iterator<Item = String>) -> Parsed {
    let mut server = std::env::var("YUANLIAN_SERVER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let mut name: Option<String> = None;
    let mut id = String::new();
    let mut password = String::new();
    let mut fullscreen = false;
    let mut reset_id = false;
    let mut tray = false;

    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let (flag, inline_value) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => {
                (name.to_string(), Some(value.to_string()))
            }
            _ => (arg.clone(), None),
        };
        let mut take_value = |what: &str| -> Result<String, String> {
            match inline_value.clone() {
                Some(value) => Ok(value),
                None => args
                    .next()
                    .ok_or_else(|| format!("选项 {what} 需要一个参数")),
            }
        };
        match flag.as_str() {
            "-h" | "--help" => return Parsed::Print(help()),
            "-V" | "--version" => return Parsed::Print(version()),
            "--tray" if inline_value.is_none() && cfg!(windows) => tray = true,
            "--fullscreen" => {
                if inline_value.is_some() {
                    return Parsed::Error("选项 --fullscreen 不接受参数".to_string());
                }
                fullscreen = true;
            }
            "--reset-id" => {
                if inline_value.is_some() {
                    return Parsed::Error("选项 --reset-id 不接受参数".to_string());
                }
                reset_id = true;
            }
            "--server" => match take_value("--server") {
                Ok(value) => server = Some(value),
                Err(error) => return Parsed::Error(error),
            },
            "--name" => match take_value("--name") {
                Ok(value) => name = Some(value),
                Err(error) => return Parsed::Error(error),
            },
            "--id" => match take_value("--id") {
                Ok(value) => id = value,
                Err(error) => return Parsed::Error(error),
            },
            "--password" => match take_value("--password") {
                Ok(value) => password = value,
                Err(error) => return Parsed::Error(error),
            },
            other => {
                return Parsed::Error(format!("无法识别的参数：{other}\n使用 --help 查看用法。"));
            }
        }
    }

    Parsed::Run(Cli {
        server,
        name,
        id,
        password,
        fullscreen,
        reset_id,
        tray,
    })
}

struct HostStart {
    state: Arc<HostState>,
    shutdown_tx: watch::Sender<bool>,
}

/// Loads/saves config, creates the local host service (this computer as a controllable
/// device) and starts its tokio task. The same process also acts as a controller in the GUI.
fn start_host(cli: &Cli, rt: &tokio::runtime::Handle) -> Result<HostStart> {
    let config_path = config::config_path();
    let mut cfg = config::load_config(&config_path);
    let mut needs_save = false;
    if let Some(old) = cfg.custom_password.take() {
        cfg.verifier = Some(secure::Verifier::new(&old)?);
        needs_save = true;
    }

    if cli.reset_id && (cfg.id.is_some() || cfg.secret.is_some()) {
        cfg.ticket = None;
        cfg.id = None;
        cfg.secret = None;
        needs_save = true;
        println!("[info] 已清除本机设备 ID，重新注册后将分配新的 ID");
    }
    if let Some(server) = cli.server.as_deref() {
        let server = config::normalize_server(server)?;
        if server != cfg.server {
            cfg.id = None;
            cfg.secret = None;
            cfg.ticket = None;
            cfg.routes = Default::default();
            cfg.server = server;
            needs_save = true;
        }
    }
    if let Some(name) = cli.name.as_deref() {
        let name: String = name.trim().chars().take(49).collect();
        if name.is_empty() {
            bail!("设备名称不能为空");
        }
        if name.chars().count() > 48 {
            bail!("设备名称不能超过 48 个字符");
        }
        if name != cfg.name {
            cfg.name = name;
            needs_save = true;
        }
    }
    if needs_save {
        config::save_config(&config_path, &cfg)
            .with_context(|| format!("无法保存配置文件 {}", config_path.display()))?;
    }

    let (host_tx, host_rx) = mpsc::channel::<HostCommand>(32);
    let (input_tx, input_rx) = mpsc::unbounded_channel::<InputCmd>();
    let (reconnect_tx, reconnect_rx) = watch::channel(0u64);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let initial_password = if cfg.verifier.is_some() {
        String::new()
    } else {
        generate_password()
    };
    let history_path = config_path
        .parent()
        .map(|dir| dir.join("history.json"))
        .unwrap_or_else(|| std::path::PathBuf::from("history.json"));
    let history = Arc::new(history::HistoryStore::load(history_path));
    let state = Arc::new(HostState {
        config_path: config_path.clone(),
        config: Mutex::new(cfg.clone()),
        runtime: Mutex::new(Runtime::new(initial_password)),
        host_tx,
        input_tx,
        reconnect_tx,
        history,
        terminals: Default::default(),
        save_lock: Mutex::new(()),
    });

    println!(
        "远联 客户端 v{}（{}）",
        env!("CARGO_PKG_VERSION"),
        config::platform_name()
    );
    println!("中继服务器：{}", cfg.server);
    println!("本机名称：{}", cfg.name);
    println!(
        "配置目录：{}",
        config_path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    );

    host_input::spawn_input_worker(state.clone(), input_rx);
    state.log(
        "info",
        format!(
            "本机服务已启动，设备 ID：{}",
            cfg.id.as_deref().unwrap_or("（等待中继分配）")
        ),
    );

    rt.spawn(host::run(state.clone(), host_rx, reconnect_rx, shutdown_rx));
    Ok(HostStart { state, shutdown_tx })
}

// eframe also sets NSApplication.applicationIconImage from the root viewport.
// Keep the full-bleed status item artwork separate from the inset Dock icon.
#[cfg(any(target_os = "macos", test))]
const DOCK_ICON: &[u8] = include_bytes!("../assets/dock.png");

fn window_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        #[cfg(target_os = "macos")]
        let png = DOCK_ICON;
        #[cfg(not(target_os = "macos"))]
        let png = include_bytes!("../assets/window.png");
        let image = image::load_from_memory(png)
            .expect("bundled window icon")
            .into_rgba8();
        Arc::new(egui::IconData {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    })
    .clone()
}

#[test]
fn dock_icon_matches_bundle_and_keeps_transparent_margins() {
    let bundle = include_bytes!("../assets/AppIcon.icns");
    assert!(
        bundle
            .windows(DOCK_ICON.len())
            .any(|bytes| bytes == DOCK_ICON)
    );
    let image = image::load_from_memory(DOCK_ICON).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (512, 512));
    for (x, y, pixel) in image.enumerate_pixels() {
        if !(51..461).contains(&x) || !(51..461).contains(&y) {
            assert_eq!(pixel[3], 0);
        }
    }
    assert_eq!(image.get_pixel(51, 256)[3], 255);
    assert_eq!(image.get_pixel(460, 256)[3], 255);
    #[cfg(target_os = "macos")]
    assert_eq!(&window_icon().rgba, image.as_raw());
    #[cfg(not(target_os = "macos"))]
    assert_eq!(window_icon().width, 64);
}

fn run(cli: Cli) -> Result<()> {
    #[cfg(target_os = "linux")]
    vault::linux::check_desktop()?;
    #[cfg(windows)]
    windows_startup::init();
    #[cfg(windows)]
    if (std::env::args_os().len() == 1 || cli.tray)
        && std::env::var_os("YUANLIAN_CONFIG_DIR").is_none()
        && windows_desktop::activate_existing(cli.tray)
    {
        windows_startup::log("requested activation of existing window");
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yuanlian-core")
        .enable_all()
        .build()?;
    let rt = runtime.handle().clone();
    #[cfg(windows)]
    windows_startup::log("loading configuration");
    #[cfg(not(target_os = "macos"))]
    let started = start_host(&cli, &rt)?;
    #[cfg(windows)]
    rt.spawn(windows_desktop::watch_helper(started.state.clone()));
    #[cfg(not(target_os = "macos"))]
    let host_state = started.state.clone();
    #[cfg(not(target_os = "macos"))]
    let shutdown_tx = started.shutdown_tx.clone();

    // Session windows have their own viewport and sizing constraints.
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("远联")
        .with_icon(window_icon())
        .with_app_id("io.yuanlian.desktop")
        .with_decorations(cfg!(target_os = "macos"))
        .with_inner_size(egui::vec2(1080.0, 690.0) * app::HOME_SCALE)
        .with_min_inner_size(egui::vec2(940.0, 580.0) * app::HOME_SCALE)
        .with_resizable(true)
        .with_maximize_button(true)
        .with_transparent(cfg!(target_os = "linux"))
        .with_fullscreen(cli.fullscreen && cli.id.is_empty());
    #[cfg(target_os = "macos")]
    {
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_titlebar_buttons_shown(false)
            .with_title_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    #[cfg(windows)]
    let options = {
        let mut opts = options;
        windows_startup::configure(&mut opts);
        windows_startup::log("creating UI");
        opts
    };
    #[cfg(not(target_os = "macos"))]
    let app_options = app::Options {
        id: cli.id,
        password: cli.password,
        fullscreen: cli.fullscreen,
        tray: cli.tray,
    };

    #[cfg(windows)]
    if windows_startup::gdi() {
        let result=windows_gdi::run(options.viewport,rt,host_state,app_options);
        let _=shutdown_tx.send(true);
        runtime.shutdown_timeout(Duration::from_secs(2));
        return result;
    }
    #[cfg(target_os = "macos")]
    let result = eframe::run_native(
        "远联",
        options,
        Box::new(move |cc| Ok(Box::new(unlock::Startup::new(&cc.egui_ctx, cli, rt)))),
    );
    #[cfg(not(target_os = "macos"))]
    let result = eframe::run_native(
        "远联",
        options,
        Box::new(move |cc| {
            let app = app::App::new(cc, rt, host_state, app_options);
            #[cfg(windows)]
            windows_startup::log("UI initialized");
            Ok(Box::new(app))
        }),
    );

    #[cfg(not(target_os = "macos"))]
    let _ = shutdown_tx.send(true);
    runtime.shutdown_timeout(Duration::from_secs(2));
    result.map_err(|error| {
        #[cfg(windows)]
        windows_startup::log(&format!("renderer error: {error}"));
        anyhow::anyhow!("图形界面启动失败：{error}")
    })
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Parsed::Print(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Parsed::Error(error) => {
            eprintln!("错误：{error}");
            ExitCode::from(2)
        }
        Parsed::Run(cli) => {
            #[cfg(windows)]
            let quiet = cli.tray;
            #[cfg(windows)]
            let result = std::panic::catch_unwind(|| run(cli))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("程序异常退出，请检查启动日志。")));
            #[cfg(not(windows))]
            let result = run(cli);
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("错误：{error}");
                    #[cfg(windows)]
                    windows_startup::report(&format!("{error:#}"), quiet);
                    ExitCode::FAILURE
                }
            }
        }
    }
}
