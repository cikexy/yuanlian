use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Base WebSocket URL of the relay, e.g. ws://127.0.0.1:18080 or wss://remote.example.com
    pub server: String,
    pub routes: crate::routing::Routes,
    pub ticket: Option<String>,
    pub id: Option<String>,
    pub secret: Option<String>,
    pub name: String,
    pub quality: u8,
    /// Frame rate cap; hardware/CPU still limits the real capture rate.
    pub max_fps: u8,
    pub max_width: u32,
    /// Index in xcap's monitor list; None means the primary display.
    pub monitor: Option<usize>,
    pub terminal_font_size: u8,
    pub terminal_system_font: bool,
    pub terminal_enabled: bool,
    pub terminal_peers: std::collections::BTreeMap<String, String>,
    pub file_access: crate::fs_transfer::Access,
    pub allow_input: bool,
    pub allow_assistance: bool,
    pub require_approval: bool,
    pub direct:crate::p2p::Options,
    pub unattended:bool,
    /// Explicit local consent to accept a first connection after full authentication.
    pub allow_new_devices: bool,
    pub totp:bool,
    pub lock_on_disconnect:bool,
    /// Only deserialized from pre-0.15 files for one-time migration.
    #[serde(skip_serializing)]
    pub custom_password: Option<String>,
    pub verifier: Option<crate::secure::Verifier>,
    /// Share the host's system audio with the controller.
    pub send_audio: bool,
    /// Synchronize plain-text clipboard contents both ways during a session.
    pub sync_clipboard: bool,
    pub mac_keys: crate::input::MacKeys,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: "ws://127.0.0.1:18080".to_string(),
            routes: Default::default(),
            ticket: None,
            id: None,
            secret: None,
            name: default_device_name(),
            quality: 62,
            max_fps: 60,
            max_width: 1920,
            monitor: None,
            terminal_font_size: 15,
            terminal_system_font: false,
            terminal_enabled: false,
            terminal_peers: Default::default(),
            file_access: Default::default(),
            allow_input: true,
            allow_assistance: true,
            require_approval: false,
            direct:Default::default(),
            unattended:false,
            allow_new_devices: false,
            totp:false,
            lock_on_disconnect:false,
            custom_password: None,
            verifier: None,
            send_audio: true,
            sync_clipboard: true,
            mac_keys: Default::default(),
        }
    }
}

impl Config {
    pub fn needs_approval(&self, known_certificate: bool) -> bool {
        // A previous grant pins the controller certificate. Check it even for
        // legacy profiles where the extra unattended flag was never set.
        self.require_approval
            || (self.verifier.is_some() && !known_certificate
                && !(self.unattended && self.allow_new_devices))
    }

    /// Clamp settings coming from an old or hand-edited config file.
    pub fn sanitize(&mut self) {
        self.server = normalize_server(&self.server).unwrap_or_else(|_| "ws://127.0.0.1:18080".to_string());
        if self.routes.normalize(&self.server).is_err() {
            self.routes = Default::default();
        }
        self.name = device_name(&self.name).unwrap_or_else(default_device_name);
        self.terminal_font_size = self.terminal_font_size.clamp(11, 26);
        self.quality = self.quality.clamp(30, 95);
        self.max_fps = self.max_fps.clamp(5, 120);
        self.max_width = self.max_width.clamp(640, 3840);
        self.custom_password = self
            .custom_password
            .as_deref()
            .and_then(|raw| normalize_custom_password(raw).ok());
    }
}

pub const MIN_CUSTOM_PASSWORD_CHARS: usize = 4;
pub const MAX_CUSTOM_PASSWORD_CHARS: usize = 64;

/// Validates a user-supplied fixed password. Passwords are compared exactly
/// (the server never sees them); surrounding whitespace is trimmed so pasted
/// values with stray spaces still work.
pub fn normalize_custom_password(input: &str) -> std::result::Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("自定义密码不能为空".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("自定义密码不能包含控制字符".to_string());
    }
    let count = trimmed.chars().count();
    if count < MIN_CUSTOM_PASSWORD_CHARS {
        return Err(format!("自定义密码至少需要 {MIN_CUSTOM_PASSWORD_CHARS} 个字符"));
    }
    if count > MAX_CUSTOM_PASSWORD_CHARS {
        return Err(format!("自定义密码不能超过 {MAX_CUSTOM_PASSWORD_CHARS} 个字符"));
    }
    Ok(trimmed.to_string())
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("YUANLIAN_CONFIG_DIR").filter(|p| !p.is_empty()) {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("io", "yuanlian", "remote")
        .map(|dirs| dirs.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".yuanlian"))
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load_config(path: &Path) -> Config {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(mut config) => {
                config.sanitize();
                config
            }
            Err(error) => {
                eprintln!("[warn] 配置文件格式有误，将使用默认设置：{error}");
                Config::default()
            }
        },
        Err(_) => Config::default(),
    }
}

pub fn save_config(path: &Path, config: &Config) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("无法创建配置目录 {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(config)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).with_context(|| format!("无法写入 {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).with_context(|| format!("无法保存 {}", path.display()))?;
    Ok(())
}

/// Accepts ws://, wss://, http:// and https:// and returns a normalized ws(s):// base URL.
pub fn normalize_server(input: &str) -> Result<String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("中继地址不能为空");
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        bail!("中继地址需要以 ws://、wss://、http:// 或 https:// 开头");
    };
    let rest = normalized
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    if rest.is_empty() || rest.starts_with('/') {
        bail!("中继地址缺少主机名");
    }
    if normalized.chars().any(|c| c.is_whitespace()) {
        bail!("中继地址不能包含空格");
    }
    Ok(normalized)
}

pub fn host_ws_url(server: &str) -> Result<String> {
    Ok(format!("{}/ws/agent", normalize_server(server)?))
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    }
}

// System-provided names must satisfy the same limits as the settings form.
fn device_name(raw: &str) -> Option<String> {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let short: String = clean.trim().chars().take(48).collect();
    let name = short.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

pub fn default_device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output() {
            if output.status.success() {
                if let Some(name) = device_name(&String::from_utf8_lossy(&output.stdout)) {
                    return name;
                }
            }
        }
    }
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            if let Some(name) = device_name(&value) {
                return name;
            }
        }
    }
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        if let Some(name) = device_name(&name) {
            return name;
        }
    }
    "我的电脑".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_device_names_fit_settings_without_splitting_unicode() {
        let first = "远联".repeat(24);
        assert_eq!(device_name(&format!("  {first} excess\n")), Some(first));
        assert_eq!(device_name(" \tMac\n mini "), Some("Mac mini".into()));
        assert_eq!(device_name(" \n\t "), None);
        let name = Config::default().name;
        assert!((1..=48).contains(&name.chars().count()));
        assert!(!name.chars().any(char::is_control));
    }

    #[test]
    fn normalizes_server_urls() {
        assert_eq!(normalize_server("https://remote.example.com/").unwrap(), "wss://remote.example.com");
        assert_eq!(normalize_server("http://127.0.0.1:18080").unwrap(), "ws://127.0.0.1:18080");
        assert_eq!(normalize_server(" wss://a.example.com/base/ ").unwrap(), "wss://a.example.com/base");
        assert!(normalize_server("remote.example.com").is_err());
        assert!(normalize_server("wss://").is_err());
        assert!(normalize_server("ws://bad host").is_err());
    }

    #[test]
    fn sanitizes_ranges() {
        let mut config = Config {
            server: "https://x.example".into(),
            name: "  ".into(),
            quality: 250,
            max_fps: 1,
            max_width: 100,
            custom_password: Some("  12  ".into()),
            ..Config::default()
        };
        config.sanitize();
        assert_eq!(config.server, "wss://x.example");
        assert_eq!(config.quality, 95);
        assert_eq!(config.max_fps, 5);
        assert_eq!(config.max_width, 640);
        assert!(!config.name.is_empty());
        // Too short after trimming: falls back to rotating random passwords.
        assert_eq!(config.custom_password, None);
    }

    #[test]
    fn allows_high_frame_rates_and_validates_custom_passwords() {
        let mut config = Config { max_fps: 200, max_width: 7680, custom_password: Some("  my pass  ".into()), ..Config::default() };
        config.sanitize();
        assert_eq!(config.max_fps, 120);
        assert_eq!(config.max_width, 3840);
        assert_eq!(config.custom_password.as_deref(), Some("my pass"));

        assert_eq!(normalize_custom_password("  abcd  ").unwrap(), "abcd");
        assert_eq!(normalize_custom_password("中文密码123").unwrap(), "中文密码123");
        assert!(normalize_custom_password("   ").is_err());
        assert!(normalize_custom_password("abc").is_err());
        assert!(normalize_custom_password("a\nb").is_err());
        assert!(normalize_custom_password(&"x".repeat(65)).is_err());
        assert!(normalize_custom_password(&"x".repeat(64)).is_ok());
        assert!(Config::default().send_audio);
        assert!(Config::default().sync_clipboard);
    }
}
