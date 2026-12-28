use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::host_config::platform_name;
use crate::host_input::InputCmd;
use crate::host_protocol::InputEvent;
use crate::host_state::{
    APPROVAL_TIMEOUT_SECS, HostState, ConnectedInfo, HostCommand, PendingApprovalInfo, now_ms,
    password_matches,
};
use crate::protocol::PeerInfo;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const REGISTER_TIMEOUT: Duration = Duration::from_secs(15);
const FRAME_QUEUE: usize = 8;
const AUDIO_QUEUE: usize = 64;
const CTRL_QUEUE: usize = 128;
const REPLACED_BACKOFF_SECS: u64 = 60;
const MAX_BACKOFF_SECS: u64 = 30;
const MAX_PASSWORD_FAILURES: u32 = 5;

#[derive(Debug, Default)]
struct ConnEnd {
    registered: bool,
    manual: bool,
    replaced: bool,
    message: String,
}

struct ActiveSession {
    p2p: Option<crate::p2p::Signals>,
    relay_native: Arc<std::sync::atomic::AtomicBool>,
    files: Option<crate::transfer::Session>,
    visible: Arc<std::sync::atomic::AtomicBool>,
    request_id: String,
    started_at_ms: u64,
    viewer: Option<PeerInfo>,
    frames_at_start: u64,
    bytes_at_start: u64,
    capture_task: Option<JoinHandle<()>>,
    /// Dropping the handle stops the system-audio capture thread.
    audio: Option<crate::audio::CaptureHandle>,
    /// Dropping the sender ends the clipboard sync worker for this session.
    clipboard_tx: Option<std::sync::mpsc::Sender<crate::clipboard::Write>>,
    clipboard_failed: bool,
    /// Viewer 控制中心 can request switching to the next display.
    monitor_tx: Option<tokio::sync::watch::Sender<Option<usize>>>,
}

struct PendingAuth {
    request_id: String,
    failed_attempts: u32,
    approved_sent: bool,
    approval_deadline: Option<Instant>,
    /// Display identity of the requesting viewer, when the relay forwarded it.
    viewer: Option<PeerInfo>,
}

struct Connection {
    p2p_host: Option<String>,
    local_ip: std::net::IpAddr,
    state: Arc<HostState>,
    input_tx: mpsc::UnboundedSender<InputCmd>,
    ctrl_tx: mpsc::Sender<Message>,
    frame_tx: mpsc::Sender<Message>,
    audio_tx: mpsc::Sender<Message>,
    session: Option<ActiveSession>,
    pending: Option<PendingAuth>,
}

/// Supervises the connection to the relay: connect, register, serve one host
/// session at a time, and reconnect with exponential backoff when it drops.
pub async fn run(
    state: Arc<HostState>,
    mut cmd_rx: mpsc::Receiver<HostCommand>,
    mut reconnect_rx: watch::Receiver<u64>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut backoff: u64 = 1;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let _ = reconnect_rx.borrow_and_update();
        if !state.config_snapshot().allow_assistance {
            state.set_status("paused", None);
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = reconnect_rx.changed() => continue,
            }
        }
        state.set_status("connecting", None);
        let started = Instant::now();
        let end = run_connection(&state, &mut cmd_rx, &mut reconnect_rx, &mut shutdown_rx).await;

        if *shutdown_rx.borrow() {
            break;
        }
        if end.manual {
            backoff = 1;
            state.log("info", "正在重新连接中继服务器");
            continue;
        }

        let delay = if end.replaced {
            REPLACED_BACKOFF_SECS
        } else if end.registered && started.elapsed() >= Duration::from_secs(15) {
            backoff = 1;
            1
        } else {
            backoff
        };

        state.set_status("offline", Some(end.message.clone()));
        state.log("warn", format!("{}；{delay} 秒后重试连接", end.message));

        let sleep = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(sleep);
        tokio::select! {
            _ = &mut sleep => {}
            _ = reconnect_rx.changed() => {
                backoff = 1;
                continue;
            }
            _ = shutdown_rx.changed() => {
                continue;
            }
        }

        if !end.replaced {
            backoff = (backoff * 2).min(MAX_BACKOFF_SECS);
        }
    }

    let _ = state.input_tx.send(InputCmd::ReleaseAll);
    state.set_status("offline", None);
}

async fn run_connection(
    state: &Arc<HostState>,
    cmd_rx: &mut mpsc::Receiver<HostCommand>,
    reconnect_rx: &mut watch::Receiver<u64>,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> ConnEnd {
    let mut end = ConnEnd::default();
    let cfg = state.config_snapshot();
    let url = match crate::host_config::host_ws_url(&cfg.server) {
        Ok(url) => url,
        Err(error) => {
            end.message = format!("中继地址无效：{error}");
            return end;
        }
    };

    let mut ws: Ws = match tokio::time::timeout(CONNECT_TIMEOUT, connect_async_with_config(url.as_str(), None, true)).await {
        Ok(Ok((ws, _response))) => ws,
        Ok(Err(error)) => {
            end.message = format!("无法连接中继服务器（{url}）：{}", describe_ws_error(&error));
            return end;
        }
        Err(_) => {
            end.message = format!("连接中继服务器超时（{url}）");
            return end;
        }
    };

    // ------------------------------------------------------------ registration
    let register = json!({
        "type": "register",
        "id": cfg.id,
        "secret": cfg.secret,
        "name": cfg.name,
        "platform": platform_name(),
        "version": VERSION,
    });
    if let Err(error) = ws.send(Message::Text(register.to_string().into())).await {
        end.message = format!("发送注册信息失败：{error}");
        return end;
    }

    let deadline = tokio::time::sleep(REGISTER_TIMEOUT);
    tokio::pin!(deadline);
    let (registered_id, registered_secret) = loop {
        tokio::select! {
            _ = &mut deadline => {
                end.message = "等待中继注册响应超时".to_string();
                return end;
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    return end;
                }
            }
            incoming = ws.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue; };
                        match value.get("type").and_then(Value::as_str) {
                            Some("registered") => {
                                let Some(id) = value.get("id").and_then(Value::as_str) else {
                                    end.message = "中继注册响应缺少设备 ID".to_string();
                                    return end;
                                };
                                let Some(secret) = value.get("secret").and_then(Value::as_str) else {
                                    end.message = "中继注册响应缺少设备凭据".to_string();
                                    return end;
                                };
                                break (id.to_string(), secret.to_string());
                            }
                            Some("error") => {
                                let message = value
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("中继拒绝了注册请求");
                                end.message = format!("中继拒绝了注册请求：{message}");
                                return end;
                            }
                            _ => continue,
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = close_parts(frame.as_ref());
                        if code == Some(4001) || reason == "replaced" {
                            end.replaced = true;
                            end.message = "该设备 ID 已在另一处登录（注册连接被替换）".to_string();
                        } else {
                            end.message = format!(
                                "中继在注册阶段关闭了连接（{}{}）",
                                code_label(code),
                                reason_suffix(&reason)
                            );
                        }
                        return end;
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => {
                        end.message = format!("注册阶段连接出错：{}", describe_ws_error(&error));
                        return end;
                    }
                    None => {
                        end.message = "中继在注册阶段断开了连接".to_string();
                        return end;
                    }
                }
            }
        }
    };

    // Persist the assigned identity so the same device ID survives restarts.
    {
        let mut changed = false;
        {
            let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
            if config.id.as_deref() != Some(registered_id.as_str()) {
                config.id = Some(registered_id.clone());
                changed = true;
            }
            if config.secret.as_deref() != Some(registered_secret.as_str()) {
                config.secret = Some(registered_secret);
                changed = true;
            }
        }
        if changed {
            if let Err(error) = state.save_config() {
                state.log("warn", format!("无法保存设备凭据：{error}"));
            }
        }
    }

    end.registered = true;
    state.set_status("online", None);
    state.log("info", format!("已连接中继服务器，设备 ID：{registered_id}（{}）", cfg.server));

    // ------------------------------------------------------- writer + reader loop
    let local_ip = ws.get_ref().get_ref().local_addr().map(|a| a.ip()).unwrap_or([0; 4].into());
    let (mut sink, mut stream) = ws.split();
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Message>(CTRL_QUEUE);
    let (frame_tx, mut frame_rx) = mpsc::channel::<Message>(FRAME_QUEUE);
    let (audio_tx, mut audio_rx) = mpsc::channel::<Message>(AUDIO_QUEUE);
    let (dead_tx, mut dead_rx) = watch::channel::<Option<String>>(None);

    let writer = tokio::spawn(async move {
        let mut ctrl_open = true;
        let mut audio_open = true;
        let mut frame_open = true;
        let error: Option<String> = loop {
            // Priority: control JSON > audio > video frames. Video is dropped
            // eagerly when the socket is slow so sound stays continuous.
            let msg = tokio::select! {
                biased;
                msg = ctrl_rx.recv(), if ctrl_open => match msg {
                    Some(msg) => msg,
                    None => { ctrl_open = false; continue; }
                },
                msg = audio_rx.recv(), if audio_open => match msg {
                    Some(msg) => msg,
                    None => { audio_open = false; continue; }
                },
                msg = frame_rx.recv(), if frame_open => match msg {
                    Some(msg) => newest_queued_frame(msg, &mut frame_rx),
                    None => { frame_open = false; continue; }
                },
                else => break None,
            };
            if let Err(error) = sink.send(msg).await {
                break Some(format!("向中继发送数据失败：{error}"));
            }
        };
        let _ = sink.close().await;
        let _ = dead_tx.send(Some(error.unwrap_or_else(|| "与中继的连接已关闭".to_string())));
    });

    let mut conn = Connection {
        p2p_host: crate::p2p::domain(&url),
        local_ip,
        state: state.clone(),
        input_tx: state.input_tx.clone(),
        ctrl_tx,
        frame_tx,
        audio_tx,
        session: None,
        pending: None,
    };

    loop {
        let approval_deadline = conn.approval_deadline();
        tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            res = reconnect_rx.changed() => {
                if res.is_ok() {
                    end.manual = true;
                    break;
                }
            }
            cmd = cmd_rx.recv() => {
                if let Some(cmd) = cmd {
                    conn.handle_command(cmd);
                }
            }
            _ = sleep_until_opt(approval_deadline) => {
                conn.handle_approval_timeout();
            }
            res = dead_rx.changed() => {
                if res.is_ok() {
                    end.message = dead_rx
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| "与中继的连接已关闭".to_string());
                    break;
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(value) = serde_json::from_str::<Value>(text.as_str()) {
                            conn.handle_message(value).await;
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        conn.handle_binary(&bytes).await;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = close_parts(frame.as_ref());
                        if code == Some(4001) || reason == "replaced" {
                            end.replaced = true;
                            end.message = "该设备 ID 已在另一处登录（当前连接被替换）".to_string();
                        } else {
                            end.message = format!("中继关闭了连接（{}{}）", code_label(code), reason_suffix(&reason));
                        }
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        end.message = format!("与中继的连接出错：{}", describe_ws_error(&error));
                        break;
                    }
                    None => {
                        end.message = "中继关闭了连接".to_string();
                        break;
                    }
                }
            }
        }
    }

    conn.cleanup();
    drop(conn);
    writer.abort();
    end
}

// Bound the drain so a busy capture thread cannot starve input/control/audio.
fn newest_queued_frame(mut frame: Message, queue: &mut mpsc::Receiver<Message>) -> Message {
    for _ in 1..FRAME_QUEUE {
        if matches!(&frame, Message::Binary(b) if b.starts_with(crate::native::MAGIC)) { break; }
        match queue.try_recv() {
            Ok(next) => frame = next,
            Err(_) => break,
        }
    }
    frame
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn preserve_h264_references_when_draining_jpeg_queue() {
        let (tx,mut rx)=mpsc::channel(FRAME_QUEUE);
        let first=Message::Binary(b"YLV2-0".to_vec().into());
        let next=Message::Binary(b"YLV2-1".to_vec().into());
        tx.try_send(first.clone()).unwrap();
        tx.try_send(next.clone()).unwrap();
        assert_eq!(newest_queued_frame(Message::Binary(vec![1].into()),&mut rx),first);
        assert_eq!(rx.try_recv().unwrap(),next);
    }

    #[test]
    fn slow_socket_sends_newest_waiting_frame() {
        let (tx, mut rx) = mpsc::channel(FRAME_QUEUE);
        for sequence in 0..FRAME_QUEUE {
            tx.try_send(Message::Binary(vec![sequence as u8].into())).unwrap();
        }
        let first = rx.try_recv().unwrap();
        assert_eq!(newest_queued_frame(first, &mut rx), Message::Binary(vec![(FRAME_QUEUE - 1) as u8].into()));
        assert!(rx.try_recv().is_err());
    }
}

impl Connection {
    fn send_json(&self, value: Value) {
        let text = value.to_string();
        if let Err(error) = self.ctrl_tx.try_send(Message::Text(text.into())) {
            self.state.log("warn", format!("控制消息排队失败：{error}"));
        }
    }

    fn approval_deadline(&self) -> Option<Instant> {
        self.pending.as_ref().and_then(|p| p.approval_deadline)
    }

    fn clear_pending_runtime(&self) {
        let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.pending_approval = None;
    }

    async fn handle_message(&mut self, mut value: Value) {
        let msg_type = value.get("type").and_then(Value::as_str).unwrap_or("").to_string();
        match msg_type.as_str() {
            "incoming" => {
                let Some(request_id) = str_field(&value, "requestId").map(str::to_string) else {
                    return;
                };
                if self.session.is_some() {
                    return;
                }
                let viewer = parse_viewer(&value);
                self.pending = Some(PendingAuth {
                    request_id,
                    failed_attempts: 0,
                    approved_sent: false,
                    approval_deadline: None,
                    viewer: viewer.clone(),
                });
                if let Some(viewer) = &viewer {
                    self.state.log("info", format!("收到来自 {} 的连接请求，等待对方验证连接密码", describe_viewer(viewer)));
                } else {
                    self.state.log("info", "收到新的连接请求，等待对方验证连接密码");
                }
            }
            "auth" => {
                let Some(request_id) = str_field(&value, "requestId") else { return; };
                let Some(password) = str_field(&value, "password") else { return; };
                if let Some(viewer) = parse_viewer(&value) {
                    if let Some(pending) = self.pending.as_mut() {
                        pending.viewer = Some(viewer);
                    }
                }
                self.handle_auth(request_id, password);
            }
            "peer_connected" => {
                let Some(request_id) = str_field(&value, "requestId") else { return; };
                let ready = self.pending.as_ref().is_some_and(|p| {
                    p.request_id == request_id && p.approved_sent
                });
                if ready && self.session.is_none() {
                    let viewer = self.pending.take().and_then(|pending| pending.viewer);
                    let request_id = request_id.to_string();
                    self.start_session(&request_id, viewer, value["clipboard"] != false, value["files"] == true, value["nativeVideo"] == true, value["p2p"] == true);
                }
            }
            "p2p_start" | "p2p_peer" => {
                if let Some(session) = &mut self.session
                    && value["requestId"].as_str() == Some(session.request_id.as_str())
                    && let Some(signals) = &mut session.p2p {
                    signals.deliver(&value);
                }
            }
            "peer_disconnected" => {
                let Some(request_id) = str_field(&value, "requestId") else { return; };
                let matches = self.session.as_ref().is_some_and(|s| s.request_id == request_id);
                if matches {
                    self.end_session(Some("对方已断开连接"));
                }
            }
            "request_cancelled" => {
                let Some(request_id) = str_field(&value, "requestId") else { return; };
                let matches = self.pending.as_ref().is_some_and(|p| p.request_id == request_id);
                if matches {
                    self.pending = None;
                    self.clear_pending_runtime();
                    self.state.log("info", "对方已取消连接请求");
                }
            }
            "kicked" => {
                let Some(request_id) = str_field(&value, "requestId") else { return; };
                let matches = self.session.as_ref().is_some_and(|s| s.request_id == request_id);
                if matches {
                    self.end_session(Some("已断开对方的连接"));
                }
            }
            "ping" => {
                let t = value.get("t").cloned().unwrap_or(Value::Null);
                self.send_json(json!({ "type": "pong", "t": t }));
            }
            "file" => {
                if let Some(session) = &self.session {
                    if value["requestId"] == session.request_id {
                        let Some(files) = &session.files else { return; };
                        if value["data"]["op"] == "offer" {
                            let _ = self.input_tx.send(InputCmd::ReleaseAll);
                        }
                        files.receive(&mut value);
                    }
                }
            }
            "input" => {
                let Some(session) = self.session.as_mut() else { return; };
                // A remote click must not accept its own transfer request.
                if session.files.as_ref().is_some_and(|f| f.blocks_input()) { return; }
                if session.clipboard_failed && value["code"] == "KeyV" && value["action"] == "down" {
                    session.clipboard_failed = false;
                    return;
                }
                if let Ok(event) = serde_json::from_value::<InputEvent>(value) {
                    let _ = self.input_tx.send(InputCmd::Event(event));
                }
            }
            "clipboard" => {
                let Some(text) = str_field(&value, "text")
                    .and_then(crate::clipboard::sanitize_clipboard_text)
                    .map(str::to_string)
                else {
                    return;
                };
                if !self.state.config_snapshot().sync_clipboard {
                    return;
                }
                if let Some(session) = self.session.as_mut() {
                    if let Some(tx) = &session.clipboard_tx {
                        session.clipboard_failed = !crate::clipboard::apply_before_input(tx, text).await;
                        if session.clipboard_failed {
                            self.send_json(json!({"type":"clipboard_error"}));
                        }
                    }
                }
            }
            "control" => {
                if self.session.is_none() {
                    return;
                }
                match value.get("action").and_then(Value::as_str).unwrap_or("") {
                    "video_fallback" => {
                        if let Some(session) = &self.session {
                            session.relay_native.store(false, std::sync::atomic::Ordering::Release);
                        }
                    }
                    "visibility" => {
                        if let (Some(session), Some(active)) =
                            (&self.session, value["active"].as_bool())
                        {
                            session
                                .visible
                                .store(active, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    "next_monitor" => self.handle_next_monitor().await,
                    "quality" => {
                        let preset = value.get("preset").and_then(Value::as_str).unwrap_or("").to_string();
                        self.handle_quality(&preset);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Applies a binary clipboard image (YLI1) received from the controller.
    async fn handle_binary(&mut self, bytes: &[u8]) {
        if self.session.is_none() || !bytes.starts_with(crate::clipboard::IMAGE_MAGIC) {
            return;
        }
        if !self.state.config_snapshot().sync_clipboard {
            return;
        }
        let Some(image) = crate::clipboard::parse_image_frame(bytes) else {
            return;
        };
        let payload = crate::clipboard::ClipboardPayload::Image(image);
        let result = if let Some(session) = self.session.as_mut() {
            if let Some(tx) = &session.clipboard_tx {
                Some(crate::clipboard::apply_payload_before_input(tx, payload).await)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(ok) = result {
            if let Some(session) = self.session.as_mut() {
                session.clipboard_failed = !ok;
            }
            if !ok {
                self.send_json(json!({"type":"clipboard_error"}));
            }
        }
    }

    fn send_control_status(
        &self,
        ok: bool,
        message: String,
        action: &str,
        display_index: Option<usize>,
        preset: Option<&str>,
    ) {
        let mut payload = json!({
            "type": "control_status",
            "action": action,
            "ok": ok,
            "message": message,
        });
        if let Some(index) = display_index {
            payload["displayIndex"] = json!(index as u32);
        }
        if let Some(preset) = preset {
            payload["preset"] = json!(preset);
        }
        self.send_json(payload);
    }

    /// Cycles the shared display to the next monitor connected to this host.
    async fn handle_next_monitor(&mut self) {
        let listed = tokio::task::spawn_blocking(crate::host_capture::list_monitors).await;
        let monitors = match listed {
            Ok(Ok(monitors)) => monitors,
            Ok(Err(error)) => {
                self.send_control_status(false, format!("无法枚举被控端显示器：{error}"), "monitor", None, None);
                return;
            }
            Err(_) => {
                self.send_control_status(false, "无法枚举被控端显示器".to_string(), "monitor", None, None);
                return;
            }
        };
        if monitors.len() <= 1 {
            self.send_control_status(false, "被控端仅连接了一块显示屏，无法切换".to_string(), "monitor", None, None);
            return;
        }
        let Some(session) = self.session.as_mut() else { return; };
        let current = session.monitor_tx.as_ref().and_then(|tx| *tx.borrow());
        let current_index = current
            .filter(|index| *index < monitors.len())
            .unwrap_or_else(|| monitors.iter().position(|m| m.primary).unwrap_or(0));
        let next = (current_index + 1) % monitors.len();
        let sent = session
            .monitor_tx
            .as_ref()
            .is_some_and(|tx| tx.send(Some(next)).is_ok());
        if !sent {
            self.send_control_status(false, "切换显示屏失败：投屏任务已结束".to_string(), "monitor", None, None);
            return;
        }
        let monitor = &monitors[next];
        let message = format!("已切换到显示器 {}（{}×{}）", next + 1, monitor.width, monitor.height);
        self.state.log("info", message.clone());
        self.send_control_status(true, message, "monitor", Some(next), None);
    }

    /// Applies a temporary capture-quality preset requested from the viewer.
    fn handle_quality(&mut self, preset: &str) {
        let (max_width, quality, label) = match preset {
            "auto" => (None, None, "跟随被控端设置"),
            "original" => (Some(3840_u32), Some(82_u8), "清晰优先（最高 3840 px）"),
            "balanced" => (Some(1920), Some(70), "均衡（最高 1920 px）"),
            "smooth" => (Some(1280), Some(55), "省流（最高 1280 px）"),
            _ => return,
        };
        {
            let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.max_width_override = max_width;
            rt.quality_override = quality;
        }
        let message = format!("本次会话画质已切换为：{label}");
        self.state.log("info", message.clone());
        self.send_control_status(true, message, "quality", None, Some(preset));
    }

    fn handle_auth(&mut self, request_id: &str, password: &str) {
        if !self.state.config_snapshot().allow_assistance { return; }
        enum Decision {
            Ignore,
            Wrong(u32),
            NeedsApproval,
            Grant,
        }

        let decision = {
            let Some(pending) = self.pending.as_mut() else { return; };
            if pending.request_id != request_id || pending.approved_sent || pending.approval_deadline.is_some() {
                Decision::Ignore
            } else {
                let expected = {
                    let rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                    rt.password.clone()
                };
                if !password_matches(&expected, password) {
                    pending.failed_attempts = pending.failed_attempts.saturating_add(1);
                    Decision::Wrong(pending.failed_attempts)
                } else {
                    let require_approval = {
                        let cfg = self.state.config_snapshot();
                        cfg.require_approval
                    };
                    if require_approval {
                        pending.approval_deadline =
                            Some(Instant::now() + Duration::from_secs(APPROVAL_TIMEOUT_SECS));
                        Decision::NeedsApproval
                    } else {
                        pending.approved_sent = true;
                        Decision::Grant
                    }
                }
            }
        };

        match decision {
            Decision::Ignore => {}
            Decision::Wrong(attempts) => {
                self.send_json(json!({
                    "type": "auth_result",
                    "requestId": request_id,
                    "ok": false,
                    "reason": "连接密码不正确，请核对被控端显示的密码",
                }));
                self.state.log("warn", format!("对方提交的连接密码不正确（该请求第 {attempts} 次）"));
                if attempts >= MAX_PASSWORD_FAILURES {
                    self.pending = None;
                    self.clear_pending_runtime();
                    self.state.rotate_password("连续 5 次密码错误");
                }
            }
            Decision::NeedsApproval => {
                let viewer = self.pending.as_ref().and_then(|p| p.viewer.clone());
                {
                    let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                    rt.pending_approval = Some(PendingApprovalInfo {
                        request_id: request_id.to_string(),
                        since_ms: now_ms(),
                        viewer: viewer.clone(),
                    });
                }
                if let Some(viewer) = &viewer {
                    self.state.log("info", format!("{} 已通过密码验证，等待本机确认是否允许连接", describe_viewer(viewer)));
                } else {
                    self.state.log("info", "连接密码验证通过，等待本机确认是否允许连接");
                }
            }
            Decision::Grant => {
                self.send_json(json!({ "type": "auth_result", "requestId": request_id, "ok": true, "files": true, "nativeVideo": crate::native::enabled(), "p2p": self.p2p_host.is_some(), "clipboard": self.state.config_snapshot().sync_clipboard }));
                self.state.log("info", "连接密码验证通过，已允许对方连接");
            }
        }
    }

    fn handle_command(&mut self, cmd: HostCommand) {
        match cmd {
            HostCommand::Approve { request_id, allow } => self.handle_approval(&request_id, allow),
            HostCommand::Disconnect => self.handle_manual_disconnect(),
        }
    }

    fn handle_approval(&mut self, request_id: &str, allow: bool) {
        let waiting = self.pending.as_ref().is_some_and(|p| {
            p.request_id == request_id && p.approval_deadline.is_some() && !p.approved_sent
        });
        if !waiting {
            return;
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.approval_deadline = None;
            pending.approved_sent = allow;
        }
        self.clear_pending_runtime();
        if allow {
            self.send_json(json!({ "type": "auth_result", "requestId": request_id, "ok": true, "files": true, "nativeVideo": crate::native::enabled(), "p2p": self.p2p_host.is_some(), "clipboard": self.state.config_snapshot().sync_clipboard }));
            self.state.log("info", "已允许对方连接");
        } else {
            self.send_json(json!({
                "type": "auth_result",
                "requestId": request_id,
                "ok": false,
                "reason": "对方拒绝了连接请求",
            }));
            self.pending = None;
            self.state.log("info", "已拒绝对方连接");
        }
    }

    fn handle_approval_timeout(&mut self) {
        let Some(pending) = self.pending.as_ref() else { return; };
        if pending.approval_deadline.is_none() {
            return;
        }
        let request_id = pending.request_id.clone();
        self.pending = None;
        self.clear_pending_runtime();
        self.send_json(json!({
            "type": "auth_result",
            "requestId": request_id,
            "ok": false,
            "reason": "连接确认超时，请重新发起连接",
        }));
        self.state.log("warn", "连接确认超时，已自动拒绝该请求");
    }

    fn handle_manual_disconnect(&mut self) {
        if self.session.is_none() {
            return;
        }
        // The relay forwards `kicked` back, but we tear the session down right
        // away so frames stop and the password rotates immediately.
        self.send_json(json!({ "type": "kick" }));
        self.end_session(Some("本机已断开对方的连接"));
    }

    fn start_session(&mut self, request_id: &str, viewer: Option<PeerInfo>, peer_clipboard: bool, allow_files: bool, native_video: bool, p2p_enabled: bool) {
        if self.session.is_some() {
            return;
        }
        let tx = self.ctrl_tx.downgrade();
        let files = allow_files.then(|| crate::transfer::Session::start(request_id, move |msg| {
            tx.upgrade().is_some_and(|tx| tx.try_send(msg).is_ok())
        }));
        let started_at_ms = now_ms();
        let (frames_at_start, bytes_at_start) = {
            let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.pending_approval = None;
            rt.files = files.as_ref().map(|files| files.0.clone());
            rt.connected = Some(ConnectedInfo {
                request_id: request_id.to_string(),
                connected_at_ms: started_at_ms,
                viewer: viewer.clone(),
            });
            rt.session_count = rt.session_count.saturating_add(1);
            rt.quality_override = None;
            rt.max_width_override = None;
            (rt.frames_sent, rt.bytes_sent)
        };
        if let Some(viewer) = &viewer {
            self.state.log("info", format!("{} 已连接，开始传输屏幕画面", describe_viewer(viewer)));
        } else {
            self.state.log("info", "对方已连接，开始传输屏幕画面");
        }

        let cfg = self.state.config_snapshot();
        let capture_state = self.state.clone();
        let frame_tx = self.frame_tx.clone();
        let (monitor_tx, monitor_rx) = tokio::sync::watch::channel(cfg.monitor);
        let visible = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let capture_visible = visible.clone();
        let relay_native = Arc::new(std::sync::atomic::AtomicBool::new(native_video && crate::native::enabled()));
        let initial_video = relay_native.clone();
        let (p2p, attempt) = self.p2p_host.clone()
            .filter(|_| native_video && p2p_enabled)
            .map(crate::p2p::session).unzip();
        let offer = crate::lan::Host {
            local_ip: self.local_ip,
            request: request_id.to_owned(),
            control: self.ctrl_tx.clone(),
        };
        let capture_task = tokio::spawn(async move {
            crate::host_capture::run_capture(capture_state, frame_tx, monitor_rx, capture_visible, offer, initial_video, attempt)
                .await;
        });

        // System audio (loopback) is sent on its own queue so backpressure on
        // video never stalls sound. Failures are logged and never block video.
        let audio = if cfg.send_audio {
            Some(crate::audio::spawn_capture(self.state.clone(), self.audio_tx.clone()))
        } else {
            crate::audio::announce_status(
                &self.audio_tx,
                false,
                Some("对方已关闭系统声音共享"),
            );
            None
        };

        // Plain-text clipboard sync: local changes are sent as JSON through
        // the same writer queue; remote text is applied to the local clipboard.
        let clipboard_tx = if cfg.sync_clipboard && peer_clipboard {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = crate::clipboard::spawn_host_worker(self.state.clone(), self.ctrl_tx.clone(), rx);
            Some(tx)
        } else {
            None
        };

        self.session = Some(ActiveSession {
            p2p,
            relay_native,
            files,
            visible,
            request_id: request_id.to_string(),
            started_at_ms,
            viewer,
            frames_at_start,
            bytes_at_start,
            capture_task: Some(capture_task),
            audio,
            clipboard_tx,
            clipboard_failed: false,
            monitor_tx: Some(monitor_tx),
        });

        // Tell the input worker where the selected monitor lives so normalized
        // coordinates can be translated to absolute screen coordinates.
        let selected = cfg.monitor;
        let input_tx = self.input_tx.clone();
        tokio::spawn(async move {
            let rect = tokio::task::spawn_blocking(move || crate::host_capture::resolve_geometry(selected)).await;
            let rect = match rect {
                Ok(Ok(rect)) => Some(rect),
                _ => None,
            };
            let _ = input_tx.send(InputCmd::SetGeometry(rect));
        });
    }

    fn end_session(&mut self, message: Option<&str>) {
        let Some(mut session) = self.session.take() else { return; };
        if let Some(task) = session.capture_task.take() {
            task.abort();
        }
        if let Some(audio) = session.audio.take() {
            audio.stop();
        }
        session.clipboard_tx = None;
        session.monitor_tx = None;
        let _ = self.input_tx.send(InputCmd::ReleaseAll);
        let ended_at_ms = now_ms();
        let (frames_sent, bytes_sent) = {
            let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.connected = None;
            rt.files = None;
            rt.pending_approval = None;
            rt.quality_override = None;
            rt.max_width_override = None;
            (
                rt.frames_sent.saturating_sub(session.frames_at_start),
                rt.bytes_sent.saturating_sub(session.bytes_at_start),
            )
        };
        let detail = message.unwrap_or("会话已结束");
        let viewer = session.viewer.clone().unwrap_or_default();
        self.state.log(
            "info",
            format!(
                "会话已结束（{}，持续 {} 秒，发送 {} 帧 / {} KB）：{detail}",
                describe_viewer(&viewer),
                ended_at_ms.saturating_sub(session.started_at_ms) / 1000,
                frames_sent,
                bytes_sent / 1024
            ),
        );
        self.state.rotate_password("会话结束");
    }

    /// Runs on every connection exit (peer disconnect, relay drop, shutdown).
    fn cleanup(&mut self) {
        if self.session.is_some() {
            self.end_session(Some("会话因连接中断而结束"));
        }
        self.pending = None;
        let _ = self.input_tx.send(InputCmd::ReleaseAll);
        let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.connected = None;
        rt.pending_approval = None;
    }
}

fn parse_viewer(value: &Value) -> Option<PeerInfo> {
    let viewer = value.get("viewer")?;
    if viewer.is_null() {
        return None;
    }
    let info: PeerInfo = serde_json::from_value(viewer.clone()).ok()?;
    let info = info.sanitized();
    if info.id.is_empty() && info.name.is_empty() {
        None
    } else {
        Some(info)
    }
}

/// "「办公室 Mac」（ID 123 456 789 · macOS）" style label for logs and prompts.
pub fn describe_viewer(viewer: &PeerInfo) -> String {
    let name = viewer.name.trim();
    let title = if name.is_empty() { "未知设备" } else { name };
    let mut details = Vec::new();
    if !viewer.id.trim().is_empty() {
        details.push(format!("ID {}", crate::protocol::format_device_id(&viewer.id)));
    }
    if !viewer.platform.trim().is_empty() {
        details.push(crate::protocol::platform_label(&viewer.platform));
    }
    if details.is_empty() {
        format!("「{title}」")
    } else {
        format!("「{title}」（{}）", details.join(" · "))
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn close_parts(frame: Option<&CloseFrame>) -> (Option<u16>, String) {
    match frame {
        Some(frame) => (Some(u16::from(frame.code)), frame.reason.as_str().to_string()),
        None => (None, String::new()),
    }
}

fn code_label(code: Option<u16>) -> String {
    match code {
        Some(code) => format!("关闭码 {code}"),
        None => "无关闭码".to_string(),
    }
}

fn reason_suffix(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!("，原因：{reason}")
    }
}

fn describe_ws_error(error: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error as WsError;
    match error {
        WsError::Http(response) => {
            let status = response.status();
            match status.as_u16() {
                403 => "中继服务器拒绝了连接（HTTP 403）".to_string(),
                404 => "中继服务器上没有该 WebSocket 端点（HTTP 404）".to_string(),
                429 => "中继服务器限制了连接频率（HTTP 429），请稍后重试".to_string(),
                _ => format!("中继服务器返回 HTTP {}", status.as_u16()),
            }
        }
        WsError::Io(io) => format!("网络错误：{io}"),
        WsError::Url(_) => "中继地址格式无效".to_string(),
        WsError::Tls(tls) => format!("TLS 握手失败：{tls}"),
        other => other.to_string().chars().take(240).collect(),
    }
}
