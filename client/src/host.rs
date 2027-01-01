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
    APPROVAL_TIMEOUT_SECS, ConnectedInfo, HostCommand, HostState, PendingApprovalInfo, now_ms,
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
// A failed OPAQUE login may disconnect before sending the final proof.
// Count challenges across request IDs and relay reconnects.
static CHALLENGES: std::sync::Mutex<Vec<Instant>> = std::sync::Mutex::new(Vec::new());

fn protect(channel: &crate::secure::Channel, msg: Message) -> anyhow::Result<Message> {
    if let Message::Text(t) = &msg
        && t.contains("p2p_offer")
    {
        let v: Value = serde_json::from_str(t)?;
        if v["type"] == "p2p_offer" {
            let mut cert: Vec<u8> = serde_json::from_value(v["certificate"].clone())?;
            channel.bind_offer(&mut cert);
            return Ok(Message::text(
                json!({"type":"p2p_offer","requestId":v["requestId"],"certificate":cert})
                    .to_string(),
            ));
        }
    }
    channel.seal(msg)
}

#[derive(Debug, Default)]
struct ConnEnd {
    registered: bool,
    replaced: bool,
    message: String,
}

struct ActiveSession {
    curtain: Option<crate::privacy::Curtain>,
    link: crate::mux::Link,
    overview: Option<crate::overview::Capture>,
    lock_on_disconnect: bool,
    microphone: Option<crate::audio::CaptureHandle>,
    extension: Option<crate::session_ext::Session>,
    direct_rx: mpsc::Receiver<Message>,
    last_control: Instant,
    last_refresh: Option<Instant>,
    channel: Arc<crate::secure::Channel>,
    pump: JoinHandle<()>,
    ctrl: mpsc::Sender<Message>,
    p2p: Option<crate::p2p::Signals>,
    codecs: Arc<std::sync::atomic::AtomicU32>,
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
    curtain: bool,
    totp: bool,
    microphone: bool,
    resumed_peer: Option<String>,
    request_id: String,
    exchange: crate::secure::Exchange,
    credential: Option<crate::secure::Verifier>,
    temporary: String,
    approved_sent: bool,
    approval_deadline: Option<Instant>,
    /// Display identity of the requesting viewer, when the relay forwarded it.
    viewer: Option<PeerInfo>,
}

struct Connection {
    group: Arc<Group>,
    owns_slot: bool,
    writer: JoinHandle<()>,
    p2p_host: Option<String>,
    local_ip: std::net::IpAddr,
    state: Arc<HostState>,
    input_tx: mpsc::UnboundedSender<InputCmd>,
    ctrl_tx: mpsc::Sender<Message>,
    outbound: mpsc::Sender<Message>,
    session: Option<ActiveSession>,
    pending: Option<PendingAuth>,
}

// All registered sockets share one authorization slot. Losing an idle
// replica must never release input or tear down another node's session.
struct Resume {
    expires: Instant,
    password: zeroize::Zeroizing<String>,
    fingerprint: String,
    temporary: String,
}

#[derive(Default)]
struct Group {
    busy: std::sync::Mutex<bool>,
    resume: std::sync::Mutex<Option<Resume>>,
}

pub async fn run(
    state: Arc<HostState>,
    mut cmd_rx: mpsc::Receiver<HostCommand>,
    mut reconnect_rx: watch::Receiver<u64>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let _ = reconnect_rx.borrow_and_update();
        let cfg = state.config_snapshot();
        state.runtime.lock().unwrap().online_nodes.clear();
        if !cfg.allow_assistance {
            state.set_status("paused", None);
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = reconnect_rx.changed() => continue,
            }
        }
        state.set_status("connecting", None);
        let group = Arc::new(Group::default());
        let (commands, _) = tokio::sync::broadcast::channel(32);
        let workers = cfg
            .routes
            .nodes(&cfg.server)
            .into_iter()
            .enumerate()
            .map(|(index, base)| {
                run_node(&state, index, base, commands.subscribe(), group.clone())
            });
        let workers = futures_util::future::join_all(workers);
        tokio::pin!(workers);
        loop {
            tokio::select! {
                biased;
                _=shutdown_rx.changed()=>break,
                _=reconnect_rx.changed()=>break,
                _=&mut workers=>break,
                Some(cmd)=cmd_rx.recv()=>{let _=commands.send(cmd);}
            }
        }
        if *shutdown_rx.borrow()
            || shutdown_rx.has_changed().is_err()
            || reconnect_rx.has_changed().is_err()
        {
            break;
        }
    }
    state.runtime.lock().unwrap().online_nodes.clear();
    let _ = state.input_tx.send(InputCmd::ReleaseAll);
    state.set_status("offline", None);
}

async fn run_node(
    state: &Arc<HostState>,
    index: usize,
    base: String,
    mut commands: tokio::sync::broadcast::Receiver<HostCommand>,
    group: Arc<Group>,
) {
    let mut backoff = 1;
    loop {
        if index == 0 {
            let mut slot = group.resume.lock().unwrap();
            if slot.as_ref().is_some_and(|r| r.expires <= Instant::now()) {
                slot.take();
            }
        }
        if index != 0 && state.config_snapshot().ticket.is_none() {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        let started = Instant::now();
        let end = run_connection(state, &mut commands, &base, index, group.clone()).await;
        let delay = if end.replaced {
            REPLACED_BACKOFF_SECS
        } else if end.registered && started.elapsed() >= Duration::from_secs(15) {
            backoff = 1;
            1
        } else {
            backoff
        };
        {
            let mut rt = state.runtime.lock().unwrap();
            rt.online_nodes.retain(|i| *i != index);
            if rt.online_nodes.is_empty() {
                rt.online = false;
                rt.status = "offline".into();
                rt.last_error = Some(end.message.clone());
            }
        }
        state.log(
            "warn",
            format!("中继 {}：{}；{delay} 秒后重试", index + 1, end.message),
        );
        tokio::time::sleep(Duration::from_secs(delay)).await;
        if !end.replaced {
            backoff = (backoff * 2).min(MAX_BACKOFF_SECS);
        }
    }
}

async fn run_connection(
    state: &Arc<HostState>,
    cmd_rx: &mut tokio::sync::broadcast::Receiver<HostCommand>,
    base: &str,
    index: usize,
    group: Arc<Group>,
) -> ConnEnd {
    let mut end = ConnEnd::default();
    let cfg = state.config_snapshot();
    let url = if index == 0 {
        match crate::host_config::host_ws_url(base) {
            Ok(url) => url,
            Err(error) => {
                end.message = format!("中继地址无效：{error}");
                return end;
            }
        }
    } else {
        format!("{base}/ws/replica")
    };

    let mut ws: Ws = match tokio::time::timeout(
        CONNECT_TIMEOUT,
        connect_async_with_config(url.as_str(), None, true),
    )
    .await
    {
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
    let mut register = json!({
        "type": "register",
        "e2ee": 1,
        "id": cfg.id,
        "name": cfg.name,
        "platform": platform_name(),
        "version": VERSION,
    });
    if index == 0 {
        register["secret"] = json!(cfg.secret);
    } else {
        register["ticket"] = json!(cfg.ticket);
    }
    if let Err(error) = ws.send(Message::Text(register.to_string().into())).await {
        end.message = format!("发送注册信息失败：{error}");
        return end;
    }

    let deadline = tokio::time::sleep(REGISTER_TIMEOUT);
    tokio::pin!(deadline);
    let (registered_id, registered_secret, ticket) = loop {
        tokio::select! {
            _ = &mut deadline => {
                end.message = "等待中继注册响应超时".to_string();
                return end;
            }
            incoming = ws.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else { continue; };
                        match value.get("type").and_then(Value::as_str) {
                            Some("registered") => {
                                if value["e2ee"] != 1 {end.message=crate::secure::UPGRADE.into();return end;}
                                let Some(id) = value.get("id").and_then(Value::as_str) else {
                                    end.message = "中继注册响应缺少设备 ID".to_string();
                                    return end;
                                };
                                if index!=0 {
                                    if value["replica"]!=true || cfg.id.as_deref()!=Some(id) {
                                        end.message="备用中继设备 ID 不匹配".into();
                                        return end;
                                    }
                                    break (id.to_string(),String::new(),None);
                                }
                                let Some(secret) = value.get("secret").and_then(Value::as_str) else {
                                    end.message = "中继注册响应缺少设备凭据".to_string();
                                    return end;
                                };
                                let ticket=value["ticket"].as_str().filter(|s|s.len()==43).map(str::to_owned);
                                break (id.to_string(), secret.to_string(),ticket);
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
    if index == 0 {
        let mut changed = false;
        let mut refresh = false;
        {
            let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
            if config.server != base {
                end.message = "主中继已更换".into();
                return end;
            }
            if config.ticket != ticket || config.id.as_deref() != Some(&registered_id) {
                refresh = config.ticket.is_some() && !config.routes.backups.is_empty();
                config.ticket = ticket;
                changed = true;
            }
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
        if refresh {
            state.notify_reconnect();
        }
    }

    end.registered = true;
    state.runtime.lock().unwrap().online_nodes.push(index);
    state.set_status("online", None);
    state.log(
        "info",
        format!("已连接中继服务器，设备 ID：{registered_id}（{}）", base),
    );

    // ------------------------------------------------------- writer + reader loop
    let local_ip = ws
        .get_ref()
        .get_ref()
        .local_addr()
        .map(|a| a.ip())
        .unwrap_or([0; 4].into());
    let (mut sink, mut stream) = ws.split();
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Message>(CTRL_QUEUE);
    let (outbound, mut encrypted) = mpsc::channel::<Message>(2);
    let (dead_tx, mut dead_rx) = watch::channel::<Option<String>>(None);
    let writer = tokio::spawn(async move {
        let error: Option<String> = loop {
            let msg = tokio::select! {
                biased;
                Some(m)=ctrl_rx.recv()=>m,
                Some(m)=encrypted.recv()=>m,
                else=>break None,
            };
            if let Err(error) = sink.send(msg).await {
                break Some(format!("向中继发送数据失败：{error}"));
            }
        };
        let _ = sink.close().await;
        let _ = dead_tx.send(Some(
            error.unwrap_or_else(|| "与中继的连接已关闭".to_string()),
        ));
    });

    let mut conn = Connection {
        group,
        owns_slot: false,
        writer,
        p2p_host: crate::p2p::domain(&url),
        local_ip,
        state: state.clone(),
        input_tx: state.input_tx.clone(),
        ctrl_tx,
        outbound,
        session: None,
        pending: None,
    };

    let mut heartbeat = tokio::time::interval(Duration::from_secs(3));
    let mut last_response = Instant::now();
    loop {
        if conn.owns_slot && conn.session.is_none() && conn.pending.is_none() {
            conn.release_slot();
        }
        let approval_deadline = conn.approval_deadline();
        let (curtain, direct) = match conn.session.as_mut() {
            Some(s) => (s.curtain.as_mut(), Some(&mut s.direct_rx)),
            None => (None, None),
        };
        tokio::select! {
            biased;
            _=heartbeat.tick(), if !cfg.routes.backups.is_empty()=>{
                if index==0 {
                    let mut slot=conn.group.resume.lock().unwrap();
                    if slot.as_ref().is_some_and(|r|r.expires<=Instant::now()) {slot.take();}
                }
                if conn.session.as_ref().is_some_and(|session| session.last_control.elapsed()>Duration::from_secs(10))
                    || last_response.elapsed()>Duration::from_secs(9) {
                    end.message="中继心跳超时".into();
                    break;
                }
                let _=conn.ctrl_tx.try_send(Message::Ping(Default::default()));
            }
            _=async {
                match curtain{
                    Some(c)=>{ let _=(&mut c.ended).await; }
                    None=>std::future::pending::<()>().await,
                }
            }=>conn.handle_manual_disconnect(),
            Ok(cmd) = cmd_rx.recv() => {
                if conn.owns_slot {conn.handle_command(cmd);}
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
            Some(msg)=async{
                match direct{
                    Some(rx)=>rx.recv().await,
                    None=>std::future::pending().await,
                }
            }=>{
                if let Some(session)=&mut conn.session {session.last_control=Instant::now();}
                match msg{
                    Message::Text(t)=>{
                        if let Ok(v)=serde_json::from_str::<Value>(&t)
                            && matches!(v["type"].as_str(),Some("control"|"input"|"file"|"clipboard"|"ping"|"yl_ext")){
                            if v["type"]=="yl_ext" {
                                if let Some(ext)=conn.session.as_ref().and_then(|s|s.extension.as_ref()){ext.signal(v,true);}
                                continue;
                            }
                            conn.handle_message(v).await;
                        }
                    }
                    Message::Binary(b) if b.starts_with(crate::transfer::MAGIC)=>{
                        if let Some(files)=conn.session.as_ref().and_then(|s|s.files.as_ref()){files.receive_chunk(&b);}
                    }
                    Message::Close(_)=>{let _=conn.input_tx.send(InputCmd::ReleaseAll);}
                    Message::Binary(b)=>conn.handle_binary(&b).await,
                    _=>{}
                }
            }
            incoming = stream.next() => {
                last_response=Instant::now();
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(value) = serde_json::from_str::<Value>(text.as_str()) {
                            if matches!(value["type"].as_str(),Some("incoming"|"auth"|"peer_connected"|"peer_disconnected"|"request_cancelled"|"kicked"|"p2p_start"|"p2p_peer")) {
                                conn.handle_message(value).await;
                            }
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        let Some(session)=conn.session.as_mut() else {continue};
                        session.last_control=Instant::now();
                        match session.channel.open(&bytes){
                            Ok(Message::Binary(data)) if data.starts_with(crate::session_ext::MAGIC)=>{
                                if let Some(ext)=&session.extension {ext.receive(&data);}
                            }
                            Ok(Message::Binary(data))=>conn.handle_binary(&data).await,
                            Ok(Message::Text(t))=>{
                                if let Ok(v)=serde_json::from_str::<Value>(&t)
                                    && matches!(v["type"].as_str(),Some("control"|"input"|"clipboard"|"ping"|"yl_ext")) {
                                    if v["type"]=="yl_ext" {
                                        if let Some(ext)=&session.extension {ext.signal(v,false);}
                                        continue;
                                    }
                                    conn.handle_message(v).await;
                                }
                            }
                            _=>{end.message="会话数据验证失败，已断开连接".into();break;}
                        }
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

    if !end.replaced {
        conn.interrupt();
    }
    end
}

// Bound the drain so a busy capture thread cannot starve input/control/audio.
fn newest_queued_frame(mut frame: Message, queue: &mut mpsc::Receiver<Message>) -> Message {
    for _ in 1..FRAME_QUEUE {
        if matches!(&frame, Message::Binary(b) if b.starts_with(crate::native::MAGIC)) {
            break;
        }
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
        let (tx, mut rx) = mpsc::channel(FRAME_QUEUE);
        let first = Message::Binary(b"YLV2-0".to_vec().into());
        let next = Message::Binary(b"YLV2-1".to_vec().into());
        tx.try_send(first.clone()).unwrap();
        tx.try_send(next.clone()).unwrap();
        assert_eq!(
            newest_queued_frame(Message::Binary(vec![1].into()), &mut rx),
            first
        );
        assert_eq!(rx.try_recv().unwrap(), next);
    }

    #[test]
    fn slow_socket_sends_newest_waiting_frame() {
        let (tx, mut rx) = mpsc::channel(FRAME_QUEUE);
        for sequence in 0..FRAME_QUEUE {
            tx.try_send(Message::Binary(vec![sequence as u8].into()))
                .unwrap();
        }
        let first = rx.try_recv().unwrap();
        assert_eq!(
            newest_queued_frame(first, &mut rx),
            Message::Binary(vec![(FRAME_QUEUE - 1) as u8].into())
        );
        assert!(rx.try_recv().is_err());
    }
}

impl Connection {
    fn send_json(&self, value: Value) {
        let text = value.to_string();
        let tx = match value["type"].as_str() {
            Some("auth_result" | "auth" | "kick") => &self.ctrl_tx,
            _ => {
                let Some(s) = &self.session else { return };
                &s.ctrl
            }
        };
        if let Err(error) = tx.try_send(Message::Text(text.into())) {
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
        let msg_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match msg_type.as_str() {
            "incoming" => {
                let Some(request_id) = str_field(&value, "requestId").map(str::to_string) else {
                    return;
                };
                if self.session.is_some() {
                    return;
                }
                if self.pending.is_some() {
                    return;
                }
                {
                    let mut busy = self.group.busy.lock().unwrap();
                    if *busy {
                        self.send_json(json!({"type":"auth_result","requestId":request_id,"ok":false,"reason":"另一条线路正在连接该设备"}));
                        return;
                    }
                    *busy = true;
                    self.owns_slot = true;
                }
                let cfg = self.state.config_snapshot();
                let exchange = match crate::secure::Exchange::host(
                    cfg.id.as_deref().unwrap_or(""),
                    &request_id,
                ) {
                    Ok(x) => x,
                    Err(e) => {
                        self.reject(&request_id, &e.to_string());
                        return;
                    }
                };
                self.pending = Some(PendingAuth {
                    totp: cfg.totp,
                    microphone: false,
                    curtain: false,
                    resumed_peer: None,
                    request_id,
                    exchange,
                    credential: cfg.verifier,
                    temporary: self.state.runtime.lock().unwrap().password.clone(),
                    approved_sent: false,
                    approval_deadline: None,
                    viewer: None,
                });
            }
            "auth" => {
                let Some(id) = str_field(&value, "requestId") else {
                    return;
                };
                let Some(p) = self.pending.as_ref() else {
                    return;
                };
                if p.request_id != id || p.approved_sent || p.approval_deadline.is_some() {
                    return;
                }
                match self.authenticate(value["data"].as_str().unwrap_or(""), value["step"] == 1) {
                    Ok(Some(data)) => {
                        self.send_json(json!({"type":"auth","requestId":id,"data":data}))
                    }
                    Ok(None) => self.handle_auth(id),
                    Err(e) => {
                        self.pending = None;
                        self.reject(id, &e.to_string());
                    }
                }
            }
            "peer_connected" => {
                let Some(request_id) = str_field(&value, "requestId") else {
                    return;
                };
                let ready = self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.request_id == request_id && p.approved_sent);
                if ready && self.session.is_none() {
                    let pending = self.pending.take().unwrap();
                    if !self.current(&pending) {
                        self.send_json(json!({"type":"kick"}));
                        return;
                    }
                    let Some(channel) = pending.exchange.channel else {
                        return;
                    };
                    let peer_clipboard =
                        pending.exchange.viewer["clipboard"] == true && value["clipboard"] == true;
                    let codecs = (pending.exchange.viewer["videoCodecs"].as_u64().unwrap_or(0)
                        as u32)
                        & crate::native::codec::local_mask();
                    let viewer = pending.viewer;
                    let request_id = request_id.to_string();
                    self.start_session(
                        channel,
                        &request_id,
                        viewer,
                        peer_clipboard,
                        codecs,
                        pending.exchange.viewer["videoDatagrams"] == true
                            && crate::datagram::enabled(),
                        value["files"] == true,
                        value["nativeVideo"] == true,
                        value["p2p"] == true,
                        pending.microphone,
                        pending.curtain,
                    );
                }
            }
            "p2p_start" | "p2p_peer" => {
                if let Some(session) = &mut self.session
                    && value["requestId"].as_str() == Some(session.request_id.as_str())
                    && let Some(signals) = &mut session.p2p
                {
                    signals.deliver(&value);
                }
            }
            "peer_disconnected" => {
                let Some(request_id) = str_field(&value, "requestId") else {
                    return;
                };
                let matches = self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.request_id == request_id);
                if matches {
                    if value["interrupted"] == true {
                        self.interrupt();
                    } else {
                        self.end_session(Some("对方已断开连接"));
                    }
                }
            }
            "request_cancelled" => {
                let Some(request_id) = str_field(&value, "requestId") else {
                    return;
                };
                let matches = self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.request_id == request_id);
                if matches {
                    self.pending = None;
                    self.clear_pending_runtime();
                    self.state.log("info", "对方已取消连接请求");
                }
            }
            "kicked" => {
                let Some(request_id) = str_field(&value, "requestId") else {
                    return;
                };
                let matches = self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.request_id == request_id);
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
                        let Some(files) = &session.files else {
                            return;
                        };
                        if value["data"]["op"] == "offer" {
                            let _ = self.input_tx.send(InputCmd::ReleaseAll);
                        }
                        files.receive(&mut value);
                    }
                }
            }
            "input" => {
                let Some(session) = self.session.as_mut() else {
                    return;
                };
                // A remote click must not accept its own transfer request.
                if session.files.as_ref().is_some_and(|f| f.blocks_input()) {
                    return;
                }
                if session.clipboard_failed && value["code"] == "KeyV" && value["action"] == "down"
                {
                    session.clipboard_failed = false;
                    return;
                }
                if let Ok(event) = serde_json::from_value::<InputEvent>(value) {
                    if matches!(&event,InputEvent::Text{text} if text.is_empty() || text.chars().count()>4096)
                    {
                        return;
                    }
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
                        session.clipboard_failed =
                            !crate::clipboard::apply_before_input(tx, text).await;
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
                    "request_keyframe" => {
                        if let Some(session) = &mut self.session
                            && session
                                .last_refresh
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
                        {
                            session.last_refresh = Some(Instant::now());
                            session.codecs.fetch_or(
                                crate::native::REFRESH,
                                std::sync::atomic::Ordering::AcqRel,
                            );
                        }
                    }
                    "codec_fallback" => {
                        if let Some(session) = &self.session {
                            session
                                .codecs
                                .store(0, std::sync::atomic::Ordering::Release);
                        }
                    }
                    "video_fallback" => {
                        if let Some(session) = &self.session {
                            session
                                .relay_native
                                .store(false, std::sync::atomic::Ordering::Release);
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
                    "overview" => {
                        if let Some(s) = &mut self.session {
                            if value["preset"] == "on" && s.link.live() {
                                if s.overview.is_none() {
                                    s.overview =
                                        Some(crate::overview::Capture::start(s.link.clone()));
                                }
                            } else {
                                s.overview = None;
                            }
                        }
                    }
                    "next_monitor" => self.handle_monitor(None).await,
                    "select_monitor" => {
                        if let Some(index) = value["preset"]
                            .as_str()
                            .and_then(|s| s.parse::<usize>().ok())
                        {
                            self.handle_monitor(Some(index)).await;
                        }
                    }
                    "quality" => {
                        let preset = value
                            .get("preset")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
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
    async fn handle_monitor(&mut self, requested: Option<usize>) {
        let listed = tokio::task::spawn_blocking(crate::host_capture::list_monitors).await;
        let monitors = match listed {
            Ok(Ok(monitors)) => monitors,
            Ok(Err(error)) => {
                self.send_control_status(
                    false,
                    format!("无法枚举被控端显示器：{error}"),
                    "monitor",
                    None,
                    None,
                );
                return;
            }
            Err(_) => {
                self.send_control_status(
                    false,
                    "无法枚举被控端显示器".to_string(),
                    "monitor",
                    None,
                    None,
                );
                return;
            }
        };
        if monitors.len() <= 1 {
            self.send_control_status(
                false,
                "被控端仅连接了一块显示屏，无法切换".to_string(),
                "monitor",
                None,
                None,
            );
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let current = session.monitor_tx.as_ref().and_then(|tx| *tx.borrow());
        let current_index = current
            .filter(|index| *index < monitors.len())
            .unwrap_or_else(|| monitors.iter().position(|m| m.primary).unwrap_or(0));
        let next = requested.unwrap_or_else(|| (current_index + 1) % monitors.len());
        if next >= monitors.len() || next == current_index {
            return;
        }
        let sent = session
            .monitor_tx
            .as_ref()
            .is_some_and(|tx| tx.send(Some(next)).is_ok());
        if !sent {
            self.send_control_status(
                false,
                "切换显示屏失败：投屏任务已结束".to_string(),
                "monitor",
                None,
                None,
            );
            return;
        }
        let monitor = &monitors[next];
        let message = format!(
            "已切换到显示器 {}（{}×{}）",
            next + 1,
            monitor.width,
            monitor.height
        );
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

    fn reject(&self, id: &str, reason: &str) {
        self.state.log("warn", format!("安全验证失败：{reason}"));
        self.send_json(json!({"type":"auth_result","requestId":id,"ok":false,"reason":"连接验证失败，请检查密码、设备证书或稍后重试"}));
    }

    fn current(&self, p: &PendingAuth) -> bool {
        let cfg = self.state.config_snapshot();
        cfg.allow_assistance
            && p.totp == cfg.totp
            && p.credential == cfg.verifier
            && p.temporary == self.state.runtime.lock().unwrap().password
    }

    fn authenticate(&mut self, data: &str, first: bool) -> anyhow::Result<Option<String>> {
        let p = self.pending.as_ref().unwrap();
        anyhow::ensure!(self.current(p), "密码或授权状态已变化");
        let p = self.pending.as_mut().unwrap();
        let temporary;
        let verifier = if first {
            let mut attempts = CHALLENGES.lock().unwrap();
            attempts.retain(|t| t.elapsed() < Duration::from_secs(60));
            anyhow::ensure!(attempts.len() < 5, "尝试次数过多，请稍后重试");
            attempts.push(Instant::now());
            drop(attempts);
            let resume = serde_json::from_str::<Value>(data)
                .ok()
                .is_some_and(|msg| msg[2]["routeResume"] == true);
            if resume {
                let slot = self.group.resume.lock().unwrap();
                let r = slot
                    .as_ref()
                    .filter(|r| r.expires > Instant::now() && r.temporary == p.temporary)
                    .ok_or_else(|| anyhow::anyhow!("线路恢复请求已过期"))?;
                temporary = crate::secure::Verifier::new(&r.password)?;
                p.resumed_peer = Some(r.fingerprint.clone());
                Some(&temporary)
            } else if let Some(v) = &p.credential {
                Some(v)
            } else {
                temporary = crate::secure::Verifier::new(&p.temporary)?;
                Some(&temporary)
            }
        } else {
            None
        };
        let out = p.exchange.step(data, verifier, "")?;
        if out.is_none() {
            let channel = p.exchange.channel.as_ref().unwrap();
            if let Some(fp) = &p.resumed_peer {
                anyhow::ensure!(fp == &channel.fingerprint, "恢复连接的设备证书不匹配");
            }
            self.group.resume.lock().unwrap().take();
            p.viewer = parse_viewer(&json!({"viewer":p.exchange.viewer}));
            if let Some(peer) = &p.viewer
                && !peer.id.is_empty()
            {
                self.state.history.check_pin(
                    &self.state.config_snapshot().server,
                    &peer.id,
                    &channel.fingerprint,
                )?;
            }
            let last = serde_json::from_str::<Value>(data)?;
            let code = if let Some(cipher) = last[1].as_str() {
                let msg = channel.open(&data_encoding::BASE64.decode(cipher.as_bytes())?)?;
                zeroize::Zeroizing::new(msg.to_text()?.to_string())
            } else {
                Default::default()
            };
            if p.totp && p.resumed_peer.is_none() {
                crate::access::verify(&self.state, &code)?;
            }
            CHALLENGES.lock().unwrap().clear();
        }
        Ok(out)
    }

    fn grant(&mut self, request_id: &str) {
        let Some(p) = &self.pending else {
            return;
        };
        if !self.current(p) {
            self.pending = None;
            self.reject(request_id, "密码已更换");
            return;
        }
        let Some(channel) = p.exchange.channel.as_ref() else {
            return;
        };
        if let Some(peer) = &p.viewer
            && !peer.id.is_empty()
            && let Err(e) = self.state.history.pin(
                &self.state.config_snapshot().server,
                &peer.id,
                &channel.fingerprint,
            )
        {
            self.pending = None;
            self.reject(request_id, &e.to_string());
            return;
        }
        let cfg = self.state.config_snapshot();
        self.send_json(json!({"type":"auth_result","requestId":request_id,"ok":true,"proof":channel.approval(&cfg.name,platform_name()),
            "files":true,"nativeVideo":crate::native::enabled(),"mux":true,"p2p":self.p2p_host.is_some(),"clipboard":self.state.config_snapshot().sync_clipboard}));
    }

    fn handle_auth(&mut self, request_id: &str) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let cfg = self.state.config_snapshot();
        // Only grant() pins new controllers, after local authorization.
        let trusted = pending.viewer.as_ref().is_some_and(|peer| {
            !peer.id.is_empty()
                && pending.exchange.channel.as_ref().is_some_and(|channel| {
                    self.state
                        .history
                        .pins()
                        .get(&format!("{} · {}", cfg.server, peer.id))
                        == Some(&channel.fingerprint)
                })
        });
        if cfg.needs_approval(trusted) {
            pending.approval_deadline =
                Some(Instant::now() + Duration::from_secs(APPROVAL_TIMEOUT_SECS));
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
                self.state.log(
                    "info",
                    format!(
                        "{} 已通过密码验证，等待本机确认是否允许连接",
                        describe_viewer(viewer)
                    ),
                );
            } else {
                self.state
                    .log("info", "连接密码验证通过，等待本机确认是否允许连接");
            }
        } else {
            pending.approved_sent = true;
            self.grant(request_id);
        }
    }

    fn handle_command(&mut self, cmd: HostCommand) {
        match cmd {
            HostCommand::Approve {
                request_id,
                allow,
                microphone,
                curtain,
            } => self.handle_approval(&request_id, allow, microphone, curtain),
            HostCommand::StopMicrophone => {
                if let Some(session) = &mut self.session {
                    session.microphone.take();
                }
                if let Some(c) = &mut self.state.runtime.lock().unwrap().connected {
                    c.microphone = false;
                }
            }
            HostCommand::Disconnect => self.handle_manual_disconnect(),
        }
    }

    fn handle_approval(&mut self, request_id: &str, allow: bool, microphone: bool, curtain: bool) {
        let waiting = self.pending.as_ref().is_some_and(|p| {
            p.request_id == request_id && p.approval_deadline.is_some() && !p.approved_sent
        });
        if !waiting {
            return;
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.approval_deadline = None;
            pending.approved_sent = allow;
            pending.microphone = allow && microphone;
            pending.curtain = allow && curtain;
        }
        self.clear_pending_runtime();
        if allow {
            self.grant(request_id);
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
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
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

    fn start_session(
        &mut self,
        channel: Arc<crate::secure::Channel>,
        request_id: &str,
        viewer: Option<PeerInfo>,
        peer_clipboard: bool,
        codec_mask: u32,
        datagrams: bool,
        allow_files: bool,
        native_video: bool,
        p2p_enabled: bool,
        microphone: bool,
        curtain: bool,
    ) {
        if self.session.is_some() {
            return;
        }
        let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Message>(CTRL_QUEUE);
        let curtain = if curtain {
            match crate::privacy::Curtain::start() {
                Ok(screen) => Some(screen),
                Err(_) => {
                    self.state.log(
                        "warn",
                        "隐私遮罩无法启动，已取消连接。请检查系统支持和结束快捷键是否被占用",
                    );
                    self.send_json(json!({"type":"kick"}));
                    self.state.rotate_password("隐私模式未就绪");
                    return;
                }
            }
        } else {
            None
        };
        let (frame_tx, mut frame_rx) = mpsc::channel::<Message>(FRAME_QUEUE);
        let (audio_tx, mut audio_rx) = mpsc::channel::<Message>(AUDIO_QUEUE);

        let (link, direct_rx) = crate::mux::Link::new();
        let (ext_tx,mut ext_rx)=mpsc::channel::<Message>(2);
        let router = link.clone();
        let encryption = channel.clone();
        let outbound = self.outbound.clone();
        let pump = tokio::spawn(async move {
            let mut ctrl_open = true;
            let mut audio_open = true;
            let mut frame_open = true;
            loop {
                // Priority: control JSON > audio > video frames. Video is dropped
                // eagerly when the socket is slow so sound stays continuous.
                let mut extension = false;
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
                    Some(msg)=ext_rx.recv()=>{extension=true;msg},
                    else => break,
                };
                let Some(msg) = (if extension {Some(msg)} else {router.route(msg).await}) else {
                    continue;
                };
                let wire = match protect(&encryption, msg) {
                    Ok(wire) => wire,
                    Err(_) => {
                        let _ = outbound.send(Message::Close(None)).await;
                        break;
                    }
                };
                if outbound.send(wire).await.is_err() {
                    break;
                }
            }
        });

        let cfg = self.state.config_snapshot();
        let extension = viewer.as_ref()
            .filter(|v| allow_files && cfg.allow_input && !v.id.is_empty())
            .map(|v| {
                let key = format!("{} · {}", cfg.server, v.id);
                let permit = crate::terminal::Permit {
                    app: Arc::downgrade(&self.state),
                    key: key.clone(),
                    fingerprint: channel.fingerprint.clone(),
                    request: request_id.into(),
                };
                let policy = self.state.file_policy(key, channel.fingerprint.clone());
                crate::session_ext::Session::with_terminal(
                    request_id,
                    &link,
                    ext_tx,
                    &channel.fingerprint,
                    Some(policy),
                    Some(permit),
                    true,
                )
            });
        let files = allow_files.then(|| {
            let roots = viewer.as_ref().filter(|v|cfg.allow_input && !v.id.is_empty())
                .map(|v|self.state.history.folders(&format!("{} · {}",cfg.server,v.id), &channel.fingerprint))
                .unwrap_or_default();
            let id = viewer.as_ref().map_or("", |v| v.id.as_str());
            let policy = self.state.file_policy(format!("{} · {}", cfg.server, id), channel.fingerprint.clone());
            crate::transfer::Session::host(request_id, link.clone(), &channel.fingerprint, roots, policy)
        });
        let started_at_ms = now_ms();
        let (frames_at_start, bytes_at_start) = {
            let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.pending_approval = None;
            rt.files = files.as_ref().map(|files| files.0.clone());
            rt.connected = Some(ConnectedInfo {
                microphone,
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
            self.state.log(
                "info",
                format!("{} 已连接，开始传输屏幕画面", describe_viewer(viewer)),
            );
        } else {
            self.state.log("info", "对方已连接，开始传输屏幕画面");
        }

        let capture_state = self.state.clone();

        let (monitor_tx, monitor_rx) = tokio::sync::watch::channel(cfg.monitor);
        let visible = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let capture_visible = visible.clone();
        let relay_native = Arc::new(std::sync::atomic::AtomicBool::new(
            native_video && crate::native::enabled(),
        ));
        let codecs = Arc::new(std::sync::atomic::AtomicU32::new(if native_video {
            codec_mask
        } else {
            0
        }));
        let capture_codecs = codecs.clone();
        let initial_video = relay_native.clone();
        let (p2p, attempt) = self
            .p2p_host
            .clone()
            .filter(|_| p2p_enabled)
            .map(|host| crate::p2p::session(host, channel.token(), cfg.direct))
            .unzip();
        let live_link = link.clone();
        let mic_link = link.clone();
        let offer = crate::lan::Host {
            datagrams,
            local_ip: self.local_ip,
            request: request_id.to_owned(),
            control: ctrl_tx.clone(),
        };
        #[cfg(test)]
        if capture_state.config_path.ends_with("mix.json") && capture_state.config_snapshot().name == "loopback-e2ee-test" {
            integration::coexistence::register(link.clone(), frame_tx.clone(), audio_tx.clone());
        }
        let capture_task = tokio::spawn(async move {
            #[cfg(test)]
            if capture_state.config_snapshot().name == "loopback-e2ee-test" {
                let frame = crate::host_protocol::build_frame(
                    32,
                    24,
                    1,
                    include_bytes!("testdata/sample.jpg"),
                );
                let _ = frame_tx.send(Message::binary(frame)).await;
                if std::env::var_os("YUANLIAN_TEST_LAN").is_some()
                    || std::env::var_os("YUANLIAN_TEST_WAN").is_some()
                {
                    offer
                        .serve(
                            watch::Sender::new(None),
                            capture_state,
                            watch::Sender::new(None),
                            attempt,
                            link,
                        )
                        .await;
                }
                return;
            }
            crate::host_capture::run_capture(
                capture_state,
                frame_tx,
                monitor_rx,
                capture_visible,
                offer,
                initial_video,
                capture_codecs,
                attempt,
                link,
            )
            .await;
        });

        // System audio (loopback) is sent on its own queue so backpressure on
        // video never stalls sound. Failures are logged and never block video.
        let audio = if cfg.send_audio {
            Some(crate::audio::spawn_capture(
                self.state.clone(),
                audio_tx.clone(),
            ))
        } else {
            crate::audio::announce_status(&audio_tx, false, Some("对方已关闭系统声音共享"));
            None
        };

        // Plain-text clipboard sync: local changes are sent as JSON through
        // the same writer queue; remote text is applied to the local clipboard.
        let clipboard_tx = if cfg.sync_clipboard && peer_clipboard {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = crate::clipboard::spawn_host_worker(self.state.clone(), ctrl_tx.clone(), rx);
            Some(tx)
        } else {
            None
        };

        if !cfg.routes.backups.is_empty() {
            let _ = ctrl_tx.try_send(Message::text(
                json!({"type":"route_ready","approval":cfg.require_approval||cfg.totp}).to_string(),
            ));
        }
        let microphone = microphone
            .then(|| crate::audio::microphone(self.state.clone(), mic_link, request_id.to_owned()));
        self.session = Some(ActiveSession {
            curtain,
            extension,
            link: live_link,
            overview: None,
            lock_on_disconnect: cfg.lock_on_disconnect,
            microphone,
            direct_rx,
            last_control: Instant::now(),
            last_refresh: None,
            channel,
            pump,
            ctrl: ctrl_tx,
            p2p,
            relay_native,
            codecs,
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
        let displays = self.session.as_ref().unwrap().ctrl.clone();
        let input_tx = self.input_tx.clone();
        tokio::spawn(async move {
            let rect = tokio::task::spawn_blocking(move || {
                crate::host_capture::resolve_geometry(selected)
            })
            .await;
            let rect = match rect {
                Ok(Ok(rect)) => Some(rect),
                _ => None,
            };
            let _ = input_tx.send(InputCmd::SetGeometry(rect));
            if let Ok(Ok(list)) =
                tokio::task::spawn_blocking(crate::host_capture::list_monitors).await
            {
                let index = selected
                    .or_else(|| list.iter().position(|m| m.primary))
                    .unwrap_or(0);
                let _ = displays.try_send(Message::text(
                    json!({"type":"displays","count":list.len(),"index":index}).to_string(),
                ));
            }
        });
    }

    fn end_session(&mut self, message: Option<&str>) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        session.pump.abort();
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
        if session.lock_on_disconnect {
            request_lock(&self.state);
        }
    }

    fn interrupt(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session.curtain.is_some() || self.state.config_snapshot().routes.backups.is_empty() {
            return;
        }
        let password = zeroize::Zeroizing::new(session.channel.resume_password());
        let fingerprint = session.channel.fingerprint.clone();
        self.end_session(Some("线路中断，等待对方切换中继"));
        let temporary = self.state.runtime.lock().unwrap().password.clone();
        *self.group.resume.lock().unwrap() = Some(Resume {
            expires: Instant::now() + Duration::from_secs(20),
            password,
            fingerprint,
            temporary,
        });
    }

    fn release_slot(&mut self) {
        *self.group.busy.lock().unwrap() = false;
        self.owns_slot = false;
    }
}

fn request_lock(state: &HostState) {
    #[cfg(windows)]
    let ok = {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn LockWorkStation() -> i32;
        }
        // Schedules the OS lock for this interactive desktop only.
        unsafe { LockWorkStation() != 0 }
    };
    #[cfg(target_os="macos")]
    let ok=std::process::Command::new("/usr/bin/osascript").args(["-e",r#"tell application "System Events" to keystroke "q" using {control down, command down}"#]).status().is_ok_and(|s|s.success());
    #[cfg(not(any(windows, target_os = "macos")))]
    let ok = false;
    if !ok {
        state.log("warn", "系统未接受锁屏请求，请手动锁屏并检查权限");
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.writer.abort();
        if !self.owns_slot {
            return;
        }
        self.release_slot();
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
    let title = if name.is_empty() {
        "未知设备"
    } else {
        name
    };
    let mut details = Vec::new();
    if !viewer.id.trim().is_empty() {
        details.push(format!(
            "ID {}",
            crate::protocol::format_device_id(&viewer.id)
        ));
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
        Some(frame) => (
            Some(u16::from(frame.code)),
            frame.reason.as_str().to_string(),
        ),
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

#[cfg(test)]
pub(crate) mod integration;
