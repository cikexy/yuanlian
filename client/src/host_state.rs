use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rand::Rng;
use rand::rngs::OsRng;
use serde::Serialize;
use tokio::sync::{mpsc, watch};

use crate::host_config::{Config, save_config};
use crate::host_input::InputCmd;

pub const PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
pub const PASSWORD_LEN: usize = 8;
pub const APPROVAL_TIMEOUT_SECS: u64 = 60;
const MAX_LOGS: usize = 40;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn generate_password() -> String {
    let mut rng = OsRng;
    (0..PASSWORD_LEN)
        .map(|_| PASSWORD_ALPHABET[rng.gen_range(0..PASSWORD_ALPHABET.len())] as char)
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub ts_ms: u64,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedInfo {
    pub microphone:bool,
    pub request_id: String,
    pub connected_at_ms: u64,
    /// Who is controlling this computer, when the relay supplied it.
    pub viewer: Option<crate::protocol::PeerInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalInfo {
    pub request_id: String,
    pub since_ms: u64,
    pub viewer: Option<crate::protocol::PeerInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    pub online: bool,
    pub online_nodes: Vec<usize>,
    pub status: String,
    pub last_error: Option<String>,
    pub password: String,
    pub connected: Option<ConnectedInfo>,
    #[serde(skip)]
    pub terminal_disabled: Option<String>,
    pub pending_approval: Option<PendingApprovalInfo>,
    #[serde(skip)]
    pub files: Option<crate::transfer::Endpoint>,
    pub logs: VecDeque<LogEntry>,
    pub frames_sent: u64,
    pub bytes_sent: u64,
    pub session_count: u64,
    /// Per-session capture overrides requested by the viewer's 控制中心 (not persisted).
    pub quality_override: Option<u8>,
    pub max_width_override: Option<u32>,
}

impl Runtime {
    pub fn new(password: String) -> Self {
        Self {
            online: false,
            online_nodes: Vec::new(),
            status: "starting".to_string(),
            last_error: None,
            password,
            connected: None,
            terminal_disabled: None,
            pending_approval: None,
            files: None,
            logs: VecDeque::new(),
            frames_sent: 0,
            bytes_sent: 0,
            session_count: 0,
            quality_override: None,
            max_width_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum HostCommand {
    Approve { request_id: String, allow: bool, microphone:bool, curtain:bool },
    StopMicrophone,
    Disconnect,
}

pub struct HostState {
    pub config_path: PathBuf,
    pub config: Mutex<Config>,
    pub runtime: Mutex<Runtime>,
    pub host_tx: mpsc::Sender<HostCommand>,
    pub input_tx: mpsc::UnboundedSender<InputCmd>,
    pub reconnect_tx: watch::Sender<u64>,
    /// Connection history and saved devices (also written by the controller task).
    pub history: std::sync::Arc<crate::history::HistoryStore>,
    pub terminals: crate::terminal::Registry,
    pub(crate) save_lock: Mutex<()>,
}

impl HostState {
    pub fn config_snapshot(&self) -> Config {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Effective capture parameters for the active session: saved host settings
    /// plus optional temporary overrides sent from the viewer's 控制中心.
    /// Returns `(max_fps, max_width, jpeg_quality, capture_cursor)`.
    pub fn capture_params(&self) -> (u32, u32, u8, bool) {
        let cfg = self.config_snapshot();
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let fps = u32::from(cfg.max_fps.clamp(5, 120));
        let max_width = rt.max_width_override.unwrap_or(cfg.max_width).clamp(640, 3840);
        let quality = rt.quality_override.unwrap_or(cfg.quality).clamp(30, 95);
        // An interactive viewer already has an immediate local pointer.
        // Keep the presenter's pointer for hosts that only allow watching.
        (fps, max_width, quality, !cfg.allow_input)
    }

    pub fn file_policy(self: &std::sync::Arc<Self>, key: String, fingerprint: String) -> crate::fs_transfer::Policy {
        let grants = self.clone();
        let audit = self.clone();
        let peer = fingerprint.clone();
        let access=self.clone();
        crate::fs_transfer::Policy {
            access:std::sync::Arc::new(move || {
                let cfg=access.config_snapshot();
                let mut rules=cfg.file_access;
                if !cfg.allow_input || !cfg.allow_assistance {
                    rules.send=false; rules.receive=false;
                }
                rules
            }),
            audit: std::sync::Arc::new(move |event| {
                audit.log("info", event);
                if let Some(dir) = audit.config_path.parent()
                    && crate::audit::file_event(dir, &peer, event).is_err()
                {
                    audit.log("warn", "无法保存文件操作审计，请检查目录权限和磁盘空间");
                }
            }),
            roots: std::sync::Arc::new(move || {
                let cfg = grants.config_snapshot();
                if !cfg.allow_input || !cfg.allow_assistance {
                    return Vec::new();
                }
                grants.history.folders(&key, &fingerprint)
            }),
        }
    }

    pub fn log(&self, level: &str, message: impl Into<String>) {
        let message = message.into();
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.logs.push_back(LogEntry { ts_ms: now_ms(), level: level.to_string(), message: message.clone() });
            while rt.logs.len() > MAX_LOGS {
                rt.logs.pop_front();
            }
        }
        println!("[{level}] {message}");
    }

    pub fn set_status(&self, status: &str, error: Option<String>) {
        let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.status = status.to_string();
        rt.online = status == "online";
        if let Some(error) = error {
            rt.last_error = Some(error);
        } else if status == "online" || status == "connecting" {
            rt.last_error = None;
        }
    }

    /// Updates the active connection password after a session ends or after
    /// repeated failures. A user-defined fixed password never rotates; the
    /// random temporary password is regenerated every time.
    pub fn rotate_password(&self, reason: &str) -> String {
        if self.config_snapshot().verifier.is_some() {
            return String::new();
        }
        let password = generate_password();
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.password = password.clone();
        }
        self.log("info", format!("临时密码已更换（{reason}）"));
        password
    }

    pub fn record_frame(&self, bytes: usize) {
        let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.frames_sent += 1;
        rt.bytes_sent += bytes as u64;
    }

    // H.264 stdout reads do not correspond to frame boundaries. Count bytes
    // here, separately from the raw frames accepted for processing.
    pub fn record_video_chunk(&self, frames: u64, bytes: usize) {
        let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.frames_sent += frames;
        rt.bytes_sent += bytes as u64;
    }

    pub fn save_config(&self) -> Result<(), String> {
        let _guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let config = self.config_snapshot();
        save_config(&self.config_path, &config).map_err(|e| e.to_string())
    }

    pub fn notify_reconnect(&self) {
        self.reconnect_tx.send_modify(|generation| {
            *generation = generation.wrapping_add(1);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_readable_and_unpredictable() {
        let a = generate_password();
        let b = generate_password();
        assert_eq!(a.len(), PASSWORD_LEN);
        assert_eq!(b.len(), PASSWORD_LEN);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| PASSWORD_ALPHABET.contains(&(c as u8))));
        assert!(!a.chars().any(|c| matches!(c, '0' | 'o' | '1' | 'l' | 'i')));
    }

}
