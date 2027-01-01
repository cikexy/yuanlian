//! Host-service operations used by the unified desktop GUI.

use std::sync::Arc;

use crate::host_config as config;
use crate::host_state::{HostCommand, HostState, generate_password};

#[derive(Debug)]
pub enum OpError {
    BadRequest(String),
    Conflict(String),
    Unavailable(String),
    Internal(String),
}

impl OpError {
    pub fn message(&self) -> &str {
        match self {
            Self::BadRequest(message)
            | Self::Conflict(message)
            | Self::Unavailable(message)
            | Self::Internal(message) => message,
        }
    }
}

pub fn terminal_style(app: &HostState, system: bool, size: u8) -> Result<(), OpError> {
    let _save = app.save_lock.lock().unwrap();
    let mut cfg = app.config.lock().unwrap();
    let mut next = cfg.clone();
    next.terminal_font_size = size.clamp(11, 26);
    next.terminal_system_font = system;
    config::save_config(&app.config_path, &next)
        .map_err(|_| OpError::Internal("无法保存终端外观".into()))?;
    *cfg = next;
    Ok(())
}

/// Local API only. Changes never grant access to a replacement certificate.
#[allow(dead_code)]
pub fn terminal_policy(
    app: &HostState,
    enabled: bool,
    grants: std::collections::BTreeMap<String, String>,
) -> Result<(), OpError> {
    let _save = app.save_lock.lock().unwrap();
    let pins = app.history.pins();
    if grants.iter().any(|(k, v)| pins.get(k) != Some(v)) {
        return Err(OpError::BadRequest("请先核对该设备证书".into()));
    }
    let mut cfg = app.config.lock().unwrap();
    let mut next = cfg.clone();
    if enabled && (!cfg.terminal_enabled || grants.iter().any(|(k,v)| cfg.terminal_peers.get(k) != Some(v))) {
        let runtime = app.runtime.lock().unwrap();
        if runtime.connected.is_some() || runtime.pending_approval.is_some() {
            return Err(OpError::BadRequest("请结束协助后在本机授权".into()));
        }
    }
    next.terminal_enabled = enabled;
    next.terminal_peers = grants;
    config::save_config(&app.config_path, &next)
        .map_err(|_| OpError::Internal("无法保存终端权限".into()))?;
    let removed = cfg
        .terminal_peers
        .keys()
        .filter(|k| next.terminal_peers.get(*k) != cfg.terminal_peers.get(*k))
        .cloned()
        .collect::<Vec<_>>();
    *cfg = next;
    drop(cfg);
    if !enabled {
        app.terminals.revoke(None)
    } else {
        for k in removed {
            app.terminals.revoke(Some(&k))
        }
    }
    if let Some(dir) = app.config_path.parent()
        && crate::audit::terminal_event(dir, "local", "终端授权变更", None).is_err()
    {
        app.log("warn", "无法写入终端授权审计");
    }
    Ok(())
}

#[allow(dead_code)]
pub fn disable_terminal(app: &HostState) {
    let mut rt = app.runtime.lock().unwrap();
    rt.terminal_disabled = rt.connected.as_ref().map(|c| c.request_id.clone());
    let id = rt.terminal_disabled.clone();
    drop(rt);
    if let Some(request) = id {
        app.terminals.end_request(&request);
    }
}

/// Local settings only. Existing sessions read the saved policy on each operation.
#[allow(dead_code)]
pub fn set_file_access(app: &HostState, rules: crate::fs_transfer::Access) -> Result<(), OpError> {
    let _guard = app.save_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = app.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = cfg.clone();
    next.file_access = rules;
    config::save_config(&app.config_path, &next)
        .map_err(|e| OpError::Internal(format!("保存文件权限失败：{e}")))?;
    *cfg = next;
    drop(cfg);
    if let Some(dir) = app.config_path.parent()
        && crate::audit::file_event(dir, "local", "文件权限已更新").is_err()
    {
        app.log("warn", "无法保存文件权限审计");
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct HostSettings {
    pub server: String,
    pub routes: crate::routing::Routes,
    pub name: String,
    pub monitor: Option<usize>,
    pub quality: u32,
    pub max_fps: u32,
    pub max_width: u32,
    pub allow_input: bool,
    pub require_approval: bool,
    pub direct: crate::p2p::Options,
    pub unattended: bool,
    pub allow_new_devices: bool,
    pub lock_on_disconnect: bool,
    /// Empty string = use a random temporary password that rotates.
    pub custom_password: String,
    pub clear_password: bool,
    pub send_audio: bool,
    pub sync_clipboard: bool,
    pub mac_keys: crate::input::MacKeys,
}

/// Validates, persists and applies settings. Returns `true` when the relay connection must reconnect.
pub fn apply_settings(app: &Arc<HostState>, payload: &HostSettings) -> Result<bool, OpError> {
    let server = config::normalize_server(&payload.server)
        .map_err(|error| OpError::BadRequest(format!("中继服务器地址无效：{error}")))?;
    let mut routes = payload.routes.clone();
    routes
        .normalize(&server)
        .map_err(|e| OpError::BadRequest(e.to_string()))?;
    let name: String = payload.name.trim().chars().take(49).collect();
    if name.is_empty() {
        return Err(OpError::BadRequest("设备名称不能为空".to_string()));
    }
    if name.chars().any(char::is_control) {
        return Err(OpError::BadRequest("设备名称中不可含控制字符".into()));
    }
    if name.chars().count() > 48 {
        return Err(OpError::BadRequest(
            "设备名称不能超过 48 个字符".to_string(),
        ));
    }
    if let Some(monitor) = payload.monitor {
        if monitor > 31 {
            return Err(OpError::BadRequest("显示器序号无效".to_string()));
        }
    }
    if !(30..=95).contains(&payload.quality) {
        return Err(OpError::BadRequest("画质需在 30 到 95 之间".to_string()));
    }
    if !(5..=120).contains(&payload.max_fps) {
        return Err(OpError::BadRequest("帧率需在 5 到 120 之间".to_string()));
    }
    if !(640..=3840).contains(&payload.max_width) {
        return Err(OpError::BadRequest(
            "最大宽度需在 640 到 3840 之间".to_string(),
        ));
    }
    let custom_password = if payload.custom_password.trim().is_empty() {
        None
    } else {
        Some(
            config::normalize_custom_password(&payload.custom_password)
                .map_err(OpError::BadRequest)?,
        )
    };

    let previous = app.config_snapshot();
    if payload.direct.port != 0 && payload.direct.port < 1024 {
        return Err(OpError::BadRequest("P2P 端口需为 0 或 1024–65535".into()));
    }
    let auth_changed = payload.unattended != previous.unattended
        || payload.allow_new_devices != previous.allow_new_devices
        || payload.require_approval != previous.require_approval;
    if (auth_changed || payload.direct != previous.direct)
        && {
            let rt = app.runtime.lock().unwrap();
            rt.connected.is_some() || rt.pending_approval.is_some()
        }
    {
        return Err(OpError::Conflict(
            "请在远程协助结束后更改授权或直连设置".into(),
        ));
    }
    let server_changed = previous.server != server;
    let name_changed = previous.name != name;
    let verifier = if let Some(p) = custom_password.as_ref() {
        Some(
            crate::secure::Verifier::new(p)
                .map_err(|_| OpError::Internal("创建密码验证信息失败".into()))?,
        )
    } else if payload.clear_password {
        None
    } else {
        previous.verifier.clone()
    };
    let changed = previous.verifier != verifier;
    let password_update = changed.then(|| {
        if verifier.is_some() {
            String::new()
        } else {
            generate_password()
        }
    });

    {
        let mut cfg = app.config.lock().unwrap_or_else(|e| e.into_inner());
        if server_changed {
            cfg.id = None;
            cfg.secret = None;
            cfg.ticket = None;
        }
        cfg.routes = routes.clone();
        cfg.server = server;
        cfg.name = name;
        cfg.monitor = payload.monitor;
        cfg.quality = payload.quality as u8;
        cfg.max_fps = payload.max_fps as u8;
        cfg.max_width = payload.max_width;
        cfg.allow_input = payload.allow_input;
        cfg.require_approval = payload.require_approval;
        cfg.lock_on_disconnect = payload.lock_on_disconnect;
        cfg.direct = payload.direct;
        cfg.unattended = payload.unattended && verifier.is_some();
        cfg.allow_new_devices = cfg.unattended && !cfg.require_approval && payload.allow_new_devices;
        cfg.verifier = verifier.clone();
        cfg.send_audio = payload.send_audio;
        cfg.sync_clipboard = payload.sync_clipboard;
        cfg.mac_keys = payload.mac_keys;
    }
    if let Err(error) = app.save_config() {
        *app.config.lock().unwrap_or_else(|e| e.into_inner()) = previous;
        return Err(OpError::Internal(format!("保存设置失败：{error}")));
    }

    if let Some(password) = password_update {
        {
            let mut rt = app.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.password = password;
        }
        if verifier.is_some() {
            app.log("info", "已启用自定义连接密码（会话结束后保持不变）");
        } else {
            app.log("info", "已恢复随机临时密码（会话结束后自动更换）");
        }
    }

    let sharing_changed = previous.sync_clipboard != payload.sync_clipboard
        || previous.send_audio != payload.send_audio;
    let reconnect = changed
        || auth_changed
        || previous.routes.backups != routes.backups
        || server_changed
        || name_changed
        || (sharing_changed
            && app
                .runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .connected
                .is_some());
    if reconnect {
        app.log("info", "设置已保存，正在重新连接中继服务器");
        app.notify_reconnect();
    } else {
        app.log("info", "设置已保存");
    }
    Ok(reconnect)
}

pub fn set_assistance(app: &Arc<HostState>, enabled: bool) -> Result<(), String> {
    let previous = app.config_snapshot().allow_assistance;
    app.config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .allow_assistance = enabled;
    if let Err(error) = app.save_config() {
        app.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow_assistance = previous;
        return Err(error);
    }
    app.notify_reconnect();
    Ok(())
}

pub fn regenerate_password(app: &Arc<HostState>) -> String {
    if app.config_snapshot().verifier.is_some() {
        app.log("info", "当前使用自定义密码，如需更换请在「设置」中修改");
        let rt = app.runtime.lock().unwrap_or_else(|e| e.into_inner());
        return rt.password.clone();
    }
    app.rotate_password("手动更换")
}

pub fn approve(
    app: &Arc<HostState>,
    request_id: &str,
    allow: bool,
    microphone: bool,
    curtain: bool,
) -> Result<(), OpError> {
    if request_id.is_empty() || request_id.len() > 128 {
        return Err(OpError::BadRequest("请求标识无效".to_string()));
    }
    let still_pending = {
        let rt = app.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.pending_approval
            .as_ref()
            .is_some_and(|p| p.request_id == request_id)
    };
    if !still_pending {
        return Err(OpError::Conflict("该连接请求已失效".to_string()));
    }
    app.host_tx
        .try_send(HostCommand::Approve {
            request_id: request_id.to_string(),
            allow,
            microphone,
            curtain,
        })
        .map_err(|_| OpError::Unavailable("处理队列已满，请稍后重试".to_string()))
}

pub fn disconnect(app: &Arc<HostState>) -> Result<(), OpError> {
    app.host_tx
        .try_send(HostCommand::Disconnect)
        .map_err(|_| OpError::Unavailable("处理队列已满，请稍后重试".to_string()))
}

pub fn reconnect(app: &Arc<HostState>) {
    app.log("info", "手动触发重新连接");
    app.notify_reconnect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_state::Runtime;
    use std::sync::Mutex;
    use tokio::sync::{mpsc, watch};

    fn test_host(initial: config::Config) -> Arc<HostState> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yuanlian-ops-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let password = initial
            .custom_password
            .clone()
            .unwrap_or_else(generate_password);
        let (host_tx, _host_rx) = mpsc::channel(4);
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (reconnect_tx, _reconnect_rx) = watch::channel(0u64);
        Arc::new(HostState {
            config_path: dir.join("config.json"),
            config: Mutex::new(initial),
            runtime: Mutex::new(Runtime::new(password)),
            host_tx,
            input_tx,
            reconnect_tx,
            history: Arc::new(crate::history::HistoryStore::load(dir.join("history.json"))),
            terminals: Default::default(),
            save_lock: Mutex::new(()),
        })
    }

    #[test]
    fn terminal_options_are_local_pinned_and_persistent() {
        let app = test_host(Default::default());
        assert!(!app.config_snapshot().terminal_enabled);
        terminal_style(&app,true,60).unwrap();
        let saved = config::load_config(&app.config_path);
        assert_eq!(saved.terminal_font_size, 26);
        assert!(saved.terminal_system_font);
        app.history.pin("test", "123456789", "approved").unwrap();
        let pins = app.history.pins();
        let mut bad = pins.clone();
        *bad.values_mut().next().unwrap() = "changed".into();
        assert!(terminal_policy(&app,true,bad).is_err());
        app.runtime.lock().unwrap().connected = Some(crate::host_state::ConnectedInfo {
            viewer: None, request_id: "current".into(), connected_at_ms: 1, microphone: false,
        });
        assert!(terminal_policy(&app,true,pins.clone()).is_err());
        disable_terminal(&app);
        assert_eq!(app.runtime.lock().unwrap().terminal_disabled.as_deref(),Some("current"));
        app.runtime.lock().unwrap().connected = None;
        terminal_policy(&app,true,pins.clone()).unwrap();
        let cfg = config::load_config(&app.config_path);
        assert!(cfg.terminal_enabled && cfg.terminal_peers == pins);
        terminal_policy(&app,false,Default::default()).unwrap();
        assert!(!config::load_config(&app.config_path).terminal_enabled);
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    fn payload(cfg: &config::Config) -> HostSettings {
        HostSettings {
            server: cfg.server.clone(),
            routes: cfg.routes.clone(),
            name: cfg.name.clone(),
            monitor: cfg.monitor,
            quality: u32::from(cfg.quality),
            max_fps: u32::from(cfg.max_fps),
            max_width: cfg.max_width,
            allow_input: cfg.allow_input,
            require_approval: cfg.require_approval,
            direct: cfg.direct,
            unattended: cfg.unattended,
            allow_new_devices: cfg.allow_new_devices,
            lock_on_disconnect: cfg.lock_on_disconnect,
            custom_password: String::new(),
            clear_password: false,
            send_audio: cfg.send_audio,
            sync_clipboard: cfg.sync_clipboard,
            mac_keys: cfg.mac_keys,
        }
    }

    #[test]
    fn direct_after_auth_is_an_explicit_local_policy() {
        let old: config::Config = serde_json::from_str(r#"{"unattended":true}"#).unwrap();
        let app = test_host(old);
        let mut p = payload(&app.config_snapshot());
        p.custom_password = "example-password".into();
        apply_settings(&app, &p).unwrap();
        let cfg = app.config_snapshot();
        assert!(cfg.needs_approval(false));
        assert!(!cfg.needs_approval(true));
        p.custom_password.clear();
        p.allow_new_devices = true;
        apply_settings(&app, &p).unwrap();
        let cfg = config::load_config(&app.config_path);
        assert!(!cfg.needs_approval(false));
        assert!(!cfg.needs_approval(true));
        p.require_approval = true;
        apply_settings(&app, &p).unwrap();
        assert!(app.config_snapshot().needs_approval(true));
        assert!(!app.config_snapshot().allow_new_devices);
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn assistance_switch_is_persistent_and_independent_of_input() {
        let app = test_host(config::Config::default());
        set_assistance(&app, false).unwrap();
        assert!(!config::load_config(&app.config_path).allow_assistance);
        assert!(app.config_snapshot().allow_input);
        set_assistance(&app, true).unwrap();
        assert!(config::load_config(&app.config_path).allow_assistance);
        std::fs::remove_dir_all(app.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn capture_omits_cursor_during_remote_control() {
        let host = test_host(config::Config::default());
        let mut settings = payload(&host.config_snapshot());
        for allow_input in [true, false, true] {
            settings.allow_input = allow_input;
            apply_settings(&host, &settings).unwrap();
            let (_, _, _, capture_cursor) = host.capture_params();
            assert_eq!(capture_cursor, !allow_input);
        }
        std::fs::remove_dir_all(host.config_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_settings_accepts_4k_120_and_audio_clipboard_flags() {
        let host = test_host(config::Config::default());
        let mut p = payload(&host.config_snapshot());
        p.max_fps = 120;
        p.max_width = 3840;
        p.quality = 90;
        p.send_audio = false;
        p.sync_clipboard = false;
        p.mac_keys.meta = crate::input::ModifierKey::Ctrl;
        assert_eq!(apply_settings(&host, &p).unwrap(), false);
        assert_eq!(config::load_config(&host.config_path).mac_keys, p.mac_keys);
        let cfg = host.config_snapshot();
        assert_eq!(cfg.max_fps, 120);
        assert_eq!(cfg.max_width, 3840);
        assert_eq!(cfg.quality, 90);
        assert!(!cfg.send_audio);
        assert!(!cfg.sync_clipboard);

        p.max_fps = 121;
        assert!(apply_settings(&host, &p).is_err());
        p.max_fps = 120;
        p.max_width = 4096;
        assert!(apply_settings(&host, &p).is_err());
        let _ = std::fs::remove_dir_all(host.config_path.parent().unwrap());
    }

    #[test]
    fn custom_password_persists_and_stops_rotation_until_cleared() {
        let host = test_host(config::Config::default());
        let original = host.runtime.lock().unwrap().password.clone();

        let mut p = payload(&host.config_snapshot());
        p.custom_password = "  my-secret-密码  ".to_string();
        apply_settings(&host, &p).unwrap();
        assert!(host.config_snapshot().verifier.is_some());
        assert!(host.runtime.lock().unwrap().password.is_empty());

        // Session end / password rotation leaves the custom password untouched.
        assert!(host.rotate_password("会话结束").is_empty());
        assert!(regenerate_password(&host).is_empty());
        let before = host.config_snapshot().verifier;
        let saved = std::fs::read_to_string(&host.config_path).unwrap();
        assert!(!saved.contains("my-secret"));
        assert_eq!(config::load_config(&host.config_path).verifier, before);
        apply_settings(&host, &payload(&host.config_snapshot())).unwrap();
        assert_eq!(host.config_snapshot().verifier, before);
        assert!(host.runtime.lock().unwrap().password.is_empty());

        // Too-short custom passwords are rejected without changing state.
        let mut bad = p.clone();
        bad.custom_password = "abc".to_string();
        assert!(apply_settings(&host, &bad).is_err());
        assert!(host.config_snapshot().verifier.is_some());

        // Clearing the field switches back to a freshly generated temporary password.
        p.custom_password = String::new();
        p.clear_password = true;
        apply_settings(&host, &p).unwrap();
        assert_eq!(host.config_snapshot().verifier, None);
        let fresh = host.runtime.lock().unwrap().password.clone();
        assert_ne!(fresh, "my-secret-密码");
        assert_ne!(fresh, original);
        // And rotation works again.
        assert_ne!(host.rotate_password("会话结束"), fresh);
        let _ = std::fs::remove_dir_all(host.config_path.parent().unwrap());
    }
}
