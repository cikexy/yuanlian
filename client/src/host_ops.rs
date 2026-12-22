//! Host-service operations used by the unified desktop GUI.

use std::sync::Arc;

use crate::host_config as config;
use crate::host_state::{HostCommand, HostState};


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

#[derive(Debug, Clone)]
pub struct HostSettings {
    pub server: String,
    pub name: String,
    pub monitor: Option<usize>,
    pub quality: u32,
    pub max_fps: u32,
    pub max_width: u32,
    pub allow_input: bool,
    pub require_approval: bool,
}

/// Validates, persists and applies settings. Returns `true` when the relay connection must reconnect.
pub fn apply_settings(app: &Arc<HostState>, payload: &HostSettings) -> Result<bool, OpError> {
    let server = config::normalize_server(&payload.server)
        .map_err(|error| OpError::BadRequest(format!("中继服务器地址无效：{error}")))?;
    let name: String = payload.name.trim().chars().take(49).collect();
    if name.is_empty() {
        return Err(OpError::BadRequest("设备名称不能为空".to_string()));
    }
    if name.chars().count() > 48 {
        return Err(OpError::BadRequest("设备名称不能超过 48 个字符".to_string()));
    }
    if let Some(monitor) = payload.monitor {
        if monitor > 31 {
            return Err(OpError::BadRequest("显示器序号无效".to_string()));
        }
    }
    if !(30..=95).contains(&payload.quality) {
        return Err(OpError::BadRequest("画质需在 30 到 95 之间".to_string()));
    }
    if !(5..=30).contains(&payload.max_fps) {
        return Err(OpError::BadRequest("帧率需在 5 到 30 之间".to_string()));
    }
    if !(640..=3840).contains(&payload.max_width) {
        return Err(OpError::BadRequest("最大宽度需在 640 到 3840 之间".to_string()));
    }

    let previous = app.config_snapshot();
    let server_changed = previous.server != server;
    let name_changed = previous.name != name;
    {
        let mut cfg = app.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.server = server;
        cfg.name = name;
        cfg.monitor = payload.monitor;
        cfg.quality = payload.quality as u8;
        cfg.max_fps = payload.max_fps as u8;
        cfg.max_width = payload.max_width;
        cfg.allow_input = payload.allow_input;
        cfg.require_approval = payload.require_approval;
    }
    if let Err(error) = app.save_config() {
        *app.config.lock().unwrap_or_else(|e| e.into_inner()) = previous;
        return Err(OpError::Internal(format!("保存设置失败：{error}")));
    }

    let reconnect = server_changed || name_changed;
    if reconnect {
        app.log("info", "设置已保存，正在重新连接中继服务器");
        app.notify_reconnect();
    } else {
        app.log("info", "设置已保存");
    }
    Ok(reconnect)
}

pub fn regenerate_password(app: &Arc<HostState>) -> String {
    app.rotate_password("手动更换")
}

pub fn approve(app: &Arc<HostState>, request_id: &str, allow: bool) -> Result<(), OpError> {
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

