use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Base WebSocket URL of the relay, e.g. ws://127.0.0.1:18080 or wss://remote.example.com
    pub server: String,
    pub id: Option<String>,
    pub secret: Option<String>,
    pub name: String,
    pub quality: u8,
    pub max_fps: u8,
    pub max_width: u32,
    /// Index in xcap's monitor list; None means the primary display.
    pub monitor: Option<usize>,
    pub allow_input: bool,
    pub require_approval: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: "ws://127.0.0.1:18080".to_string(),
            id: None,
            secret: None,
            name: default_device_name(),
            quality: 62,
            max_fps: 15,
            max_width: 1600,
            monitor: None,
            allow_input: true,
            require_approval: false,
        }
    }
}

impl Config {
    /// Clamp settings coming from an old or hand-edited config file.
    pub fn sanitize(&mut self) {
        self.server = normalize_server(&self.server).unwrap_or_else(|_| "ws://127.0.0.1:18080".to_string());
        let name = self.name.trim();
        self.name = if name.is_empty() { default_device_name() } else { name.chars().take(48).collect() };
        self.quality = self.quality.clamp(30, 95);
        self.max_fps = self.max_fps.clamp(5, 30);
        self.max_width = self.max_width.clamp(640, 3840);
    }
}

pub fn config_dir() -> PathBuf {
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

pub fn default_device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output() {
            if output.status.success() {
                let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(48).collect();
            }
        }
    }
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(48).collect();
        }
    }
    "我的电脑".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_server_urls() {
        assert_eq!(normalize_server("https://remote.example.com/").unwrap(), "wss://remote.example.com");
        assert_eq!(normalize_server("http://127.0.0.1:8080").unwrap(), "ws://127.0.0.1:18080");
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
            ..Config::default()
        };
        config.sanitize();
        assert_eq!(config.server, "wss://x.example");
        assert_eq!(config.quality, 95);
        assert_eq!(config.max_fps, 5);
        assert_eq!(config.max_width, 640);
        assert!(!config.name.is_empty());
    }
}
