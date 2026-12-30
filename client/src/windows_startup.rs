//! Select a renderer BEFORE winit creates its process-wide event loop.
//! RDP and server installations often provide only the legacy WGL driver.
use eframe::{egui_wgpu::WgpuSetup, wgpu};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Glow,
    DirectX,
    Warp,
    Gdi,
}

fn pick(setting: &str, remote: bool, server: bool, build: u32) -> Mode {
    // An earlier workaround recommended forcing WARP. It still requires
    // DX12, so honor legacy "warp" settings with CPU rendering on 1607.
    if (server || remote) && build <= 14393 && matches!(setting, "" | "warp") {
        return Mode::Gdi;
    }
    match setting {
        "gdi" | "cpu" => Mode::Gdi,
        "glow" => Mode::Glow,
        "warp" => Mode::Warp,
        "dx12" => Mode::DirectX,
        _ if remote || server => Mode::DirectX,
        _ => Mode::Glow,
    }
}

#[repr(C)]
#[derive(Default)]
struct Version {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    service: [[u16; 32]; 4],
    sp_major: u16,
    sp_minor: u16,
    suite: u16,
    product: u8,
    reserved: u8,
}
#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut Version) -> i32;
}

static MODE: OnceLock<Mode> = OnceLock::new();
static LOG: OnceLock<PathBuf> = OnceLock::new();
pub fn log(event: &str) {
    let path = LOG.get_or_init(|| {
        let dir = crate::host_config::config_dir();
        if fs::create_dir_all(&dir).is_ok() {
            dir.join("startup.log")
        } else {
            std::env::temp_dir().join("yuanlian-startup.log")
        }
    });
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {event}", chrono::Local::now().format("%F %T"));
    }
}
pub fn supports_curtain()->bool{
    let mut v=Version{size:size_of::<Version>() as u32,..Default::default()};
    unsafe {RtlGetVersion(&mut v)==0 && v.build>=19041 && GetSystemMetrics(SM_REMOTESESSION)==0}
}
pub fn init() {
    let mut v = Version {
        size: size_of::<Version>() as u32,
        ..Default::default()
    };
    let server = unsafe { RtlGetVersion(&mut v) == 0 } && matches!(v.product, 2 | 3);
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
        || std::env::var("SESSIONNAME").is_ok_and(|s| s.to_ascii_uppercase().starts_with("RDP-"));
    let setting = std::env::var("YUANLIAN_RENDERER").unwrap_or_default();
    // Server 2016 RDP can lack even a DX12 WARP adapter. Avoid creating
    // a graphics context or swap chain on this path.
    let mode = pick(&setting, remote, server, v.build);
    let _ = MODE.set(mode);
    log(&format!(
        "v{} Windows build={} server={server} rdp={remote} renderer={mode:?}",
        env!("CARGO_PKG_VERSION"),
        v.build
    ));
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        // Do not persist arbitrary panic payloads, CLI arguments or device secrets.
        if let Some(where_) = panic.location() {
            log(&format!(
                "panic at {}:{}",
                where_.file().rsplit(['/', '\\']).next().unwrap_or("?"),
                where_.line()
            ));
        }
        original(panic);
    }));
}
pub fn gdi() -> bool {
    MODE.get() == Some(&Mode::Gdi)
}
pub fn compatible() -> bool {
    matches!(MODE.get(), Some(Mode::DirectX | Mode::Warp | Mode::Gdi))
}
pub fn configure(options: &mut eframe::NativeOptions) {
    options.renderer = eframe::Renderer::Glow;
    if !compatible() || gdi() {
        return;
    }
    options.renderer = eframe::Renderer::Wgpu;
    let WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup else {
        return;
    };
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    setup
        .instance_descriptor
        .backend_options
        .dx12
        .shader_compiler = wgpu::Dx12Compiler::Fxc;
    setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
        let force = MODE.get() == Some(&Mode::Warp);
        let selected = adapters
            .iter()
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .filter(|a| !force || a.get_info().device_type == wgpu::DeviceType::Cpu)
            .min_by_key(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
            .ok_or_else(|| "未找到可用的 DirectX 显示设备或 Windows 软件渲染器".to_string())?;
        let info = selected.get_info();
        log(&format!(
            "DX12 adapter={} type={:?}",
            info.name, info.device_type
        ));
        Ok(selected.clone())
    }));
}
pub fn report(error: &str, quiet: bool) {
    log("startup failed");
    if quiet {
        return;
    }
    let path = LOG
        .get()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let text = format!("远联无法启动。\n{error}\n\n启动日志位于 {path}");
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide.as_ptr(),
            w!("远联 · 启动失败"),
            MB_OK | MB_ICONERROR,
        );
    }
}
#[test]
fn detects_remote_and_server() {
    assert_eq!(pick("", true, false, 26200), Mode::DirectX);
    assert_eq!(pick("", false, true, 26200), Mode::DirectX);
    assert_eq!(pick("", false, false, 26200), Mode::Glow);
    assert_eq!(pick("warp", false, false, 26200), Mode::Warp);
    assert_eq!(pick("glow", true, true, 26200), Mode::Glow);
    assert_eq!(pick("", true, true, 14393), Mode::Gdi);
    assert_eq!(pick("warp", true, true, 14393), Mode::Gdi);
    assert_eq!(pick("gdi", false, false, 26200), Mode::Gdi);
    assert_eq!(size_of::<Version>(), 284);
}
