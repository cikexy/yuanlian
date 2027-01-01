use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::history::HistoryStore;
use crate::protocol::{self, PeerInfo};

pub type State = Arc<Mutex<Shared>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Connecting { title: String, detail: String },
    Connected { peer_name: String, platform: String },
    Error { title: String, detail: String },
}

impl Status {
    pub fn is_connected(&self) -> bool {
        matches!(self, Status::Connected { .. })
    }
}

pub struct FrameImage {
    pub native: Option<Arc<crate::native::Picture>>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPath {
    Relay,
    Lan,
    Quic4,
    Quic6,
}

impl VideoPath {
    pub fn direct(self) -> bool { self != Self::Relay }

    pub fn label_for(self, delivery: Option<crate::datagram::Delivery>) -> &'static str {
        if delivery.is_some_and(|d| !d.fallback && d.frames>0) {
            return match self {
                Self::Lan => "局域网直连（加密 UDP）",
                Self::Quic4 => "QUIC 数据报 · IPv4",
                Self::Quic6 => "QUIC 数据报 · IPv6",
                Self::Relay => self.label(),
            };
        }
        self.label()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Relay => "中继转发（端到端加密）",
            Self::Lan => "局域网直连（TLS）",
            Self::Quic4 => "P2P 直连（QUIC · IPv4）",
            Self::Quic6 => "P2P 直连（QUIC · IPv6）",
        }
    }
}

pub struct Shared {
    pub pin_change: Option<crate::history::PinChange>,
    pub terminal: Option<crate::terminal::Client>,
    pub view_only: bool,
    pub file_backend: Option<crate::fs_transfer::Client>,
    pub link:Option<crate::mux::Link>,
    pub relay:String,
    pub route_sample:Option<crate::routing::Sample>,
    pub switches:u32,
    pub repaint: Option<(egui::Context,egui::ViewportId)>,
    pub files: Option<crate::transfer::Endpoint>,
    pub video_path: VideoPath,
    pub lan_note: Option<&'static str>,
    pub cipher: Option<&'static str>,
    pub codec_note: Option<String>,
    pub host_version: Option<String>,
    pub video_target: Option<(u32, u32)>,
    pub status: Status,
    pub attempt: u64,
    pub frame: Option<Arc<FrameImage>>,
    /// Incremented for every decoded frame; the UI uses it to detect new frames.
    pub frame_gen: u64,
    pub rtt_ms: Option<u32>,
    /// True while remote system audio is being played locally.
    pub audio_active: bool,
    /// Local mute: received audio packets are dropped while true.
    pub audio_muted: bool,
    pub clipboard_enabled: bool,
    pub clipboard_error: bool,
    /// Set when remote audio could not start playing on this computer.
    pub audio_error: Option<String>,
    /// Set when the remote host reports it cannot capture system audio.
    pub audio_remote_error: Option<String>,
    /// Total binary bytes (video + audio) received during this attempt, for the stats panel.
    pub recv_bytes: u64,
    pub video_packets: u64,
    pub video_error: Option<String>,
    pub desktop_paused: bool,
    /// Time spent decoding the latest displayed video frame, in milliseconds.
    pub frame_latency_ms: Option<u32>,
    /// Zero-based index of the display currently shared by the host.
    pub monitor_index: u32,
    pub monitor_count:u32,
    pub screens:crate::overview::Screens,
    /// Temporary capture-quality preset chosen in 控制中心 ("auto" by default).
    pub quality_preset: String,
    /// One-shot status message from the host (shown as a toast by the UI).
    pub session_notice: Option<(bool, String)>,
}

pub fn new_state() -> State {
    Arc::new(Mutex::new(Shared {
        pin_change: None,
        relay:String::new(),route_sample:None,switches:0,
        repaint: None,
        view_only: false,
        terminal: None,
        file_backend: None,
        link:None,
        files: None,
        video_path: VideoPath::Relay,
        lan_note: None,
        cipher: None,
        codec_note: None,
        host_version: None,
        video_target: None,
        status: Status::Idle,
        attempt: 0,
        frame: None,
        frame_gen: 0,
        rtt_ms: None,
        audio_active: false,
        audio_muted: false,
        clipboard_enabled: false,
        clipboard_error: false,
        audio_error: None,
        audio_remote_error: None,
        recv_bytes: 0,
        video_packets: 0,
        video_error: None,
        desktop_paused:false,
        frame_latency_ms: None,
        monitor_index: 0,
        monitor_count:1,
        screens:Default::default(),
        quality_preset: "auto".to_string(),
        session_notice: None,
    }))
}

pub enum Command {
    Json(String),
    Binary(Vec<u8>),
    ForegroundChanged,
    Visible(bool),
    Disconnect,
}

pub struct ConnHandle {
    focus: Arc<std::sync::RwLock<u64>>,
    pub tx: mpsc::UnboundedSender<Command>,
}

impl ConnHandle {
    pub fn set_foreground(&self, active: bool) {
        self.set_workspace_focus(active, false);
    }

    // Bit 0 gates audio, bit 1 isolates clipboard. Never reuse a worker lease.
    pub fn set_workspace_focus(&self, active: bool, terminal: bool) {
        let mut revision = self.focus.write().unwrap_or_else(|e| e.into_inner());
        let flags = u64::from(!active) | (u64::from(terminal) << 1);
        if *revision & 3 != flags {
            *revision = (revision.wrapping_add(4) & !3) | flags;
            let _ = self.tx.send(Command::ForegroundChanged);
        }
    }
}

fn lock(shared: &State) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn update<F: FnOnce(&mut Shared)>(shared: &State, attempt: u64, f: F) {
    let mut guard = lock(shared);
    if guard.attempt == attempt {
        let before=guard.frame_gen;
        f(&mut guard);
        if guard.frame_gen!=before {
            let repaint=guard.repaint.clone();
            drop(guard);
            if let Some((ctx,id))=repaint {ctx.request_repaint_of(id);}
        }
    }
}

/// Everything needed to start one outgoing connection attempt.
#[derive(Clone)]
pub struct ConnectRequest {
    pub direct:crate::p2p::Options,
    pub code:zeroize::Zeroizing<String>,
    pub routes: crate::routing::Routes,
    pub server: String,
    pub id: String,
    pub password: String,
    pub sync_clipboard: bool,
    /// Identity of this computer, announced to the relay so the remote host can
    /// show who is connecting and record it in its own connection history.
    pub viewer: Option<PeerInfo>,
}

pub fn connect(
    rt: &tokio::runtime::Handle,
    shared: State,
    request: ConnectRequest,
    history: Option<Arc<HistoryStore>>,
) -> ConnHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<Command>();
    let attempt = {
        let mut guard = lock(&shared);
        guard.attempt += 1;
        guard.pin_change = None;
        guard.switches=0;
        guard.status = Status::Connecting {
            title: "正在连接…".to_string(),
            detail: "正在通过中继联系对方设备".to_string(),
        };
        guard.files = None;
        guard.terminal = None;
        guard.file_backend = None;
        guard.frame = None;
        guard.frame_gen = 0;
        guard.clipboard_enabled = false;
        guard.clipboard_error = false;
        guard.audio_error = None;
        guard.audio_remote_error = None;
        guard.rtt_ms = None;
        guard.audio_active = false;
        guard.recv_bytes = 0;
        guard.video_packets = 0;
        guard.video_path = VideoPath::Relay;
        guard.lan_note = None;
        guard.codec_note = None;
        guard.cipher = None;
        guard.host_version = None;
        guard.video_target = None;
        guard.video_error = None;
        guard.desktop_paused=false;
        guard.frame_latency_ms = None;
        guard.monitor_index = 0;
        guard.quality_preset = "auto".to_string();
        guard.session_notice = None;
        guard.attempt
    };
    let focus = Arc::new(std::sync::RwLock::new(0));
    let worker_focus = focus.clone();
    let shared_clone = shared.clone();
    rt.spawn(async move {
        run_routes(
            shared_clone,
            attempt,
            request,
            history,
            &mut rx,
            worker_focus,
        )
        .await;
    });
    ConnHandle { tx, focus }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn fail(shared: &State, attempt: u64, title: &str, detail: String) {
    update(shared, attempt, |s| {
        if !matches!(s.status, Status::Error { .. }) {
            s.status = Status::Error {
                title: title.to_string(),
                detail,
            };
        }
        s.files = None;
        s.terminal = None;
        s.file_backend = None;
        s.frame = None;
        s.audio_active = false;
        s.audio_remote_error = None;
    });
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

fn decode_video(bytes: Arc<Vec<u8>>) -> Option<image::RgbaImage> {
    let (_, _, _, jpeg) = protocol::parse_frame(&bytes)?;
    image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .ok().map(|image| image.to_rgba8())
}

async fn decode_frames<F>(shared: State, attempt: u64,
    mut frames: tokio::sync::watch::Receiver<Option<Arc<Vec<u8>>>>, decode: F)
where F: Fn(Arc<Vec<u8>>) -> Option<image::RgbaImage> + Send + Sync + 'static {
    let decode = Arc::new(decode);
    while frames.changed().await.is_ok() {
        let Some(bytes) = frames.borrow_and_update().clone() else { continue; };
        let started = std::time::Instant::now();
        let decode = decode.clone();
        let decoded = tokio::task::spawn_blocking(move || decode(bytes)).await;
        let Ok(Some(rgba)) = decoded else {
            update(&shared, attempt, |s| s.video_error = Some("收到画面数据，但解码失败".into()));
            continue;
        };
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 { continue; }
        // Always publish completed work. Discarding it whenever a newer frame
        // arrives starves the display if decoding is slower than the sender.
        // The watch channel already drops queued frames before the next decode.
        let frame = Arc::new(FrameImage { native:None, width, height, rgba: rgba.into_raw() });
        update(&shared, attempt, |s| {
            if s.status.is_connected() && !s.video_path.direct() {
                s.frame = Some(frame);
                s.frame_gen = s.frame_gen.wrapping_add(1);
                #[cfg(test)]
                crate::host::integration::coexistence::frame();
                s.frame_latency_ms = Some(started.elapsed().as_millis().min(999) as u32);
                s.video_error = None;
            }
        });
    }
}

fn show_native(shared:&State,attempt:u64,p:Arc<crate::native::Picture>,path: VideoPath) {
    let direct = path.direct();
    update(shared,attempt,|s|{
        if !s.status.is_connected() || (!direct && s.video_path.direct()){return;}
        if direct {s.recv_bytes=s.recv_bytes.saturating_add(p.bytes as u64);}
        s.video_path=path;
        s.frame_latency_ms=Some(p.stats.decode_us/1000);
        s.frame=Some(Arc::new(FrameImage{width:p.w,height:p.h,rgba:vec![],native:Some(p)}));
        s.frame_gen=s.frame_gen.wrapping_add(1);
        s.video_packets=s.video_packets.saturating_add(1);
        s.video_error=None;
    });
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct RouteAttempt {
    node: usize,
    resume: Option<zeroize::Zeroizing<String>>,
    retry: bool,
    visible: bool,
}

impl RouteAttempt {
    fn resume_from(&mut self, channel: &std::sync::OnceLock<Arc<crate::secure::Channel>>) {
        self.resume = channel
            .get()
            .map(|c| zeroize::Zeroizing::new(c.resume_password()));
        self.retry = self.resume.is_some();
    }
}

async fn run_routes(
    shared: State,
    attempt: u64,
    request: ConnectRequest,
    history: Option<Arc<HistoryStore>>,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    focus: Arc<std::sync::RwLock<u64>>,
) {
    let nodes = request.routes.nodes(&request.server);
    let auto = request.routes.auto();
    let mut excluded = Vec::new();
    let mut attempt = attempt;
    let mut route = RouteAttempt {
        node: 0,
        resume: None,
        retry: false,
        visible: true,
    };
    loop {
        if rx.is_closed() || lock(&shared).attempt != attempt {
            return;
        }
        let samples = if auto {
            crate::routing::race(&nodes, Some(&request.id), true).await
        } else {
            Vec::new()
        };
        let fixed = request.routes.fixed.filter(|n| *n < nodes.len());
        let best = samples.iter().find(|s| !excluded.contains(&s.node));
        let Some(node) = fixed
            .or_else(|| best.map(|s| s.node))
            .or_else(|| (0..nodes.len()).find(|n| !excluded.contains(n)))
        else {
            fail(
                &shared,
                attempt,
                "线路中断",
                "可用中继均已尝试，请检查网络后重新连接。".into(),
            );
            return;
        };
        route.node = node;
        route.retry = false;
        update(&shared, attempt, |s| {
            s.relay = nodes[node].clone();
            s.route_sample = best.cloned();
            s.status = Status::Connecting {
                title: if route.resume.is_some() {
                    "正在切换线路…"
                } else {
                    "正在连接…"
                }
                .into(),
                detail: format!("正在联系中继 {}", node + 1),
            };
        });
        // Don't send input queued while the old link was unavailable.
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Command::Disconnect => {
                    update(&shared, attempt, |s| s.status = Status::Idle);
                    return;
                }
                Command::Visible(v) => route.visible = v,
                _ => {}
            }
        }
        if rx.is_closed() {
            return;
        }
        run_attempt(
            shared.clone(),
            attempt,
            request.clone(),
            history.clone(),
            rx,
            focus.clone(),
            &mut route,
            &nodes,
        )
        .await;
        if !auto || !route.retry || rx.is_closed() || lock(&shared).attempt != attempt {
            return;
        }
        if lock(&shared).status.is_connected() {
            excluded.clear();
            update(&shared, attempt, |s| s.switches += 1);
        }
        excluded.push(node);
        if excluded.len() == nodes.len() {
            fail(
                &shared,
                attempt,
                "线路中断",
                "没有其他可用中继，请检查网络后重试。".into(),
            );
            return;
        }
        update(&shared, attempt, |s| {
            s.status = Status::Connecting {
                title: "正在切换线路…".into(),
                detail: "正在重新检测其他中继".into(),
            };
            s.frame = None;
            s.files = None;
            s.terminal = None;
            s.file_backend = None;
            s.audio_active = false;
            s.video_path = VideoPath::Relay;
            s.desktop_paused=false;
            s.cipher = None;
            s.rtt_ms = None;
            s.video_target = None;
            s.lan_note = None;
            s.video_packets = 0;
            s.video_error = None;
            // Invalidate callbacks belonging to the previous decoder and direct path.
            s.attempt += 1;
            attempt = s.attempt;
        });
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn run_attempt(
    shared: State,
    attempt: u64,
    request: ConnectRequest,
    history_store: Option<Arc<HistoryStore>>,
    cmd_rx: &mut mpsc::UnboundedReceiver<Command>,
    focus: Arc<std::sync::RwLock<u64>>,
    route: &mut RouteAttempt,
    nodes:&[String],
) {
    let ConnectRequest { direct:direct_options,code,server, routes, id, password: original_password, sync_clipboard, viewer } = request;
    let password=route.resume.as_deref().unwrap_or(&original_password);
    let resuming=route.resume.is_some();
    let url = match protocol::control_ws_url(&nodes[route.node], &id) {
        Ok(url) => format!("{url}&e2ee=1"),
        Err(error) => {
            let detail = format!("中继服务器地址无效：{error}");
            fail(&shared, attempt, "无法建立连接", detail);
            return;
        }
    };

    update(&shared, attempt, |s| {
        s.status = Status::Connecting {
            title: "正在连接…".to_string(),
            detail: "正在连接中继服务器".to_string(),
        };
    });

    route.retry=routes.auto();
    let mut capabilities=tokio::task::spawn_blocking(crate::native::codec::decoders);
    let ws = match tokio::time::timeout(Duration::from_secs(if routes.auto(){4}else{12}), tokio_tungstenite::connect_async_with_config(url.as_str(), None, true)).await {
        Err(_) => {
            let detail = "连接中继服务器超时，请检查网络或服务器地址。".to_string();
            fail(&shared, attempt, "无法建立连接", detail);
            return;
        }
        Ok(Err(error)) => {
            let detail = describe_connect_error(&error.to_string(), &url);
            fail(&shared, attempt, "无法建立连接", detail);
            return;
        }
        Ok(Ok((ws, _))) => ws,
    };

    route.retry=false;
    if cmd_rx.is_closed() {return;}
    // The user may have cancelled while the handshake was in flight.
    {
        let active = {
            let guard = lock(&shared);
            guard.attempt == attempt && matches!(guard.status, Status::Connecting { .. })
        };
        if !active {
            let mut ws = ws;
            let _ = ws.close(None).await;
            return;
        }
    }

    update(&shared, attempt, |s| {
        if matches!(s.status, Status::Connecting { .. }) {
            s.status = Status::Connecting {
                title: "正在连接…".to_string(),
                detail: "已连接中继，正在等待对方响应".to_string(),
            };
        }
    });

    let local_ip = ws.get_ref().get_ref().local_addr().map(|a| a.ip()).ok();
    let mut files: Option<crate::transfer::Session> = None;
    let mut request_id = None;
    let mut lan_task: Option<AbortOnDrop<()>> = None;
    let mut p2p_host = crate::p2p::domain(&url);
    let mut signals: Option<crate::p2p::Signals> = None;
    let mut offers = 0;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
    let (signal_tx,mut signal_rx)=mpsc::unbounded_channel::<Message>();
    let mut exchange:Option<crate::secure::Exchange>=None;
    let channel=Arc::new(std::sync::OnceLock::<Arc<crate::secure::Channel>>::new());
    let (link,mut direct_rx)=crate::mux::Link::new();
    let (ext_tx,mut ext_rx)=mpsc::channel::<Message>(2);
    let mut extension:Option<crate::session_ext::Session>=None;
    let router=link.clone();
    let encryption=channel.clone();
    let writer = tokio::spawn(async move {
        loop {
            let message=tokio::select!{
                biased;
                Some(signal)=signal_rx.recv()=>signal,
                msg=out_rx.recv()=>match msg{
                    Some(close @ Message::Close(_))=>close,
                    Some(msg)=>{
                        let Some(c)=encryption.get() else {break};
                        let Some(msg)=router.route(msg).await else {continue};
                        let Ok(wire)=c.seal(msg) else {break};
                        wire
                    }
                    None=>break,
                },
                Some(msg)=ext_rx.recv()=>{
                    let Some(c)=encryption.get() else {break};
                    let Ok(wire)=c.seal(msg) else {break};
                    wire
                }
            };
            let closing=message.is_close();
            if sink.send(message).await.is_err() || closing {
                break;
            }
        }
        let _ = sink.close().await;
    });

    // Video decoding runs on its own task and always picks up the newest
    // frame, so JPEG decoding at 4K / high frame rates never blocks incoming
    // audio packets or clipboard messages on the WebSocket reader.
    let (frame_tx, frame_rx) = tokio::sync::watch::channel(None);
    let _decoder = AbortOnDrop(tokio::spawn(decode_frames(
        shared.clone(), attempt, frame_rx, decode_video,
    )));

    let mut handshake_id=String::new();
    let mut connected = false;
    let mut previews=None;
    let mut mic:Option<crate::audio::AudioPlayer>=None;
    let mut mic_failed=false;
    let mut audio: Option<crate::audio::AudioPlayer> = None;
    let mut audio_failed = false;
    let mut audio_retry_at: Option<std::time::Instant> = None;
    let mut audio_last_error: Option<String> = None;
    let mut relay_native=false;
    let mut hw_input:Option<crate::native::Input>=None;
    let mut hw_output=tokio::sync::watch::channel(None).1;
    let fallback=|reason: &str|{
        update(&shared, attempt, |s| s.codec_note = Some(reason.to_owned()));
        let msg=json!({"type":"control","action":"video_fallback"});
        let _=out_tx.send(Message::Text(msg.to_string().into()));
    };
    let mut visible=route.visible;
    let mut last_pong=tokio::time::Instant::now();
    let mut allow_resume=false;
    let mut allow_switch=false;
    let mut monitor=crate::routing::Monitor::default();
    let (measure_tx,mut measure_rx)=mpsc::channel(1);
    let _sampler=routes.auto().then(||{
        let nodes=nodes.to_vec();
        let id=id.clone();
        AbortOnDrop(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                let results=crate::routing::race(&nodes,Some(&id),false).await;
                if measure_tx.send(results).await.is_err(){break;}
            }
        }))
    });

    let mut auth_deadline=tokio::time::Instant::now()+Duration::from_secs(6);
    let focus_revision = || *focus.read().unwrap_or_else(|e| e.into_inner());
    let start_clipboard = |revision| {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::clipboard::spawn_control_worker(out_tx.clone(), rx, (focus.clone(), revision));
        tx
    };
    let mut clipboard_tx: Option<std::sync::mpsc::Sender<crate::clipboard::Write>> = None;
    let mut ping_timer = tokio::time::interval(Duration::from_millis(2500));
    ping_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ping_timer.tick().await;

    loop {
        tokio::select! {
            result=hw_output.changed(), if hw_input.is_some()=> {
                if result.is_err() {
                    if let Some(input)=hw_input.take() {fallback(input.failure());}
                    relay_native=false;
                } else if let Some(p)=hw_output.borrow_and_update().clone(){
                    show_native(&shared,attempt,p,VideoPath::Relay);
                }
            }
            command = cmd_rx.recv() => {
                match command {
                    Some(Command::ForegroundChanged) => {
                        let revision = focus_revision();
                        let active = revision % 2 == 0;
                        clipboard_tx = None;
                        if !active {
                            audio = None;
                            mic=None;
                            update(&shared, attempt, |s| s.audio_active = false);
                        }
                        if connected {
                            if revision & 3 == 0 && lock(&shared).clipboard_enabled {
                                clipboard_tx = Some(start_clipboard(revision));
                            }
                        }
                    }
                    Some(Command::Visible(active)) => {
                        visible = active;
                        route.visible = active;
                        if connected {
                            let msg = json!({"type":"control","action":"visibility","active":active});
                            let _ = out_tx.send(Message::Text(msg.to_string().into()));
                        }
                    }
                    Some(Command::Json(_) | Command::Binary(_)) if !connected => continue,
                    Some(Command::Json(text)) => {
                        let _ = out_tx.send(Message::Text(text.into()));
                    }
                    Some(Command::Binary(bytes)) => {
                        let _ = out_tx.send(Message::Binary(bytes.into()));
                    }
                    _ => {
                        // User cancelled or disconnected.
                        drop(files.take());
                        let _ = out_tx.send(Message::Close(None));
                        drop(out_tx);
                        let _ = tokio::time::timeout(Duration::from_millis(600), writer).await;
                        update(&shared, attempt, |s| {
                            if !matches!(s.status, Status::Error { .. }) {
                                s.status = Status::Idle;
                            }
                            s.files = None;
                            s.terminal = None;
                            s.file_backend = None;
                            s.frame = None;
                            s.rtt_ms = None;
                            s.audio_active = false;
                            s.audio_error = None;
                            s.audio_remote_error = None;
                        });
                        return;
                    }
                }
            }
            (incoming,via_quic)=async{
                tokio::select!{
                    m=stream.next()=>(m,false),
                    Some(m)=direct_rx.recv()=>(Some(Ok(m)),true),
                }
            }=>{
                let Some(incoming) = incoming else {
                    if allow_resume {
                        route.resume_from(&channel);
                        writer.abort();return;
                    }
                    route.retry=routes.auto() && !connected && exchange.is_none();
                    finish_closed(&shared, attempt, None, false);
                    drop(out_tx);
                    let _ = tokio::time::timeout(Duration::from_millis(500),writer).await;
                    return;
                };
                let encrypted=via_quic || matches!(incoming,Ok(Message::Binary(_)));
                let incoming=match incoming {
                    Ok(Message::Binary(bytes)) if !via_quic=>{
                        let Some(c)=channel.get() else {fail(&shared,attempt,"连接被阻止",crate::secure::UPGRADE.into());return;};
                        match c.open(&bytes){
                            Ok(msg)=>Ok(msg),
                            Err(_)=>{fail(&shared,attempt,"已断开","收到无法验证的会话数据".into());return;}
                        }
                    }
                    other=>other
                };
                match incoming {
                    Err(error) => {
                        if allow_resume {
                            route.resume_from(&channel);
                            writer.abort();return;
                        }
                        route.retry=routes.auto() && !connected && exchange.is_none();
                        finish_closed(&shared, attempt, None, true);
                        eprintln!("[net] ws error: {error}");
                        drop(out_tx);
                        let _ = tokio::time::timeout(Duration::from_millis(500),writer).await;
                        return;
                    }
                    Ok(Message::Binary(bytes)) => {
                        if !connected {
                            continue;
                        }
                        if bytes.starts_with(crate::session_ext::MAGIC) {
                            if !via_quic && let Some(ext)=&extension { ext.receive(&bytes); }
                            continue;
                        }
                        if via_quic && bytes.starts_with(crate::transfer::MAGIC){
                            if let Some(session)=&files{session.receive_chunk(&bytes);}
                            continue;
                        }
                        if via_quic && bytes.starts_with(crate::overview::MAGIC){
                            if bytes.len()<=1024*1024+5 {
                                let tx=previews.get_or_insert_with(||lock(&shared).screens.decoder());
                                let _=tx.try_send(bytes.to_vec());
                            }
                            continue;
                        }
                        if !visible && !bytes.starts_with(crate::clipboard::IMAGE_MAGIC) { continue; }
                        let len = bytes.len() as u64;
                        update(&shared, attempt, |s| {
                            if s.status.is_connected() {
                                s.recv_bytes = s.recv_bytes.saturating_add(len);
                            }
                        });
                        if via_quic && bytes.starts_with(crate::audio::MIC_MAGIC){
                            if focus_revision()%2!=0 || lock(&shared).audio_muted || mic_failed{continue;}
                            if mic.is_none(){mic=crate::audio::AudioPlayer::start().ok();mic_failed=mic.is_none();}
                            if let Some(p)=&mic{
                                let mut data=bytes.to_vec();
                                data[..4].copy_from_slice(crate::audio::AUDIO_MAGIC);
                                p.push_frame(&data);
                            }
                        }else if bytes.starts_with(crate::audio::AUDIO_MAGIC) {
                            #[cfg(test)]
                            if crate::host::integration::coexistence::audio(&bytes) { continue; }
                            if focus_revision() % 2 != 0 { continue; }
                            // Retry opening the local output device every 3 s so
                            // a missing/changed output device recovers mid-session.
                            let may_retry = audio_retry_at
                                .is_none_or(|at| at.elapsed() >= Duration::from_secs(3));
                            if audio.is_none() && (!audio_failed || may_retry) {
                                match crate::audio::AudioPlayer::start() {
                                    Ok(player) => {
                                        audio_failed = false;
                                        audio_retry_at = None;
                                        audio_last_error = None;
                                        eprintln!("[audio] 已启动远程系统声音播放");
                                        audio = Some(player);
                                        update(&shared, attempt, |s| {
                                            if s.status.is_connected() {
                                                s.audio_active = true;
                                                s.audio_error = None;
                                            }
                                        });
                                    }
                                    Err(error) => {
                                        audio_failed = true;
                                        audio_retry_at = Some(std::time::Instant::now());
                                        if audio_last_error.as_deref() != Some(error.as_str()) {
                                            eprintln!("[audio] 无法播放远程系统声音：{error}");
                                        }
                                        audio_last_error = Some(error.clone());
                                        let message = error.clone();
                                        update(&shared, attempt, |s| s.audio_error = Some(message));
                                    }
                                }
                            }
                            if let Some(player) = &audio {
                                let muted = lock(&shared).audio_muted;
                                if !muted {
                                    player.push_frame(&bytes);
                                }
                            }
                        } else if bytes.starts_with(crate::clipboard::IMAGE_MAGIC) {
                            // Clipboard image from the host: apply it locally.
                            if let Some(tx) = &clipboard_tx {
                                if let Some(image) = crate::clipboard::parse_image_frame(&bytes) {
                                    let payload = crate::clipboard::ClipboardPayload::Image(image);
                                    if !crate::clipboard::apply_payload_before_input(tx, payload).await {
                                        update(&shared, attempt, |s| s.clipboard_error = true);
                                    }
                                }
                            }
                        } else {
                            // Compatibility frames on the reliable QUIC lane
                            // replace the failed datagram decoder, including H.264.
                            if via_quic {update(&shared,attempt,|s|s.video_path=VideoPath::Relay);}
                            // Decoder handles gaps by resuming on the next IDR.
                            if bytes.starts_with(crate::native::MAGIC) {
                                if !relay_native || lock(&shared).video_path.direct() {continue;}
                                let input=hw_input.get_or_insert_with(||{
                                    let (tx,rx)=crate::native::worker(false,Some(out_tx.downgrade()));
                                    hw_output=rx;
                                    tx
                                });
                                if let Err(reason) = input.relay(&bytes) {
                                    fallback(if reason == "视频解码中断" {input.failure()} else {reason});
                                    relay_native=false;
                                    hw_input=None;
                                }
                                continue;
                            }
                            hw_input=None;
                            // Keep only the newest pending frame for the decoder.
                            if lock(&shared).video_path.direct() {continue;}
                            update(&shared, attempt, |s| s.video_packets = s.video_packets.saturating_add(1));
                            let _ = frame_tx.send(Some(Arc::new(bytes.to_vec())));
                        }
                    }
                    Ok(Message::Text(text)) => {
                        let Ok(mut value) = serde_json::from_str::<Value>(text.as_str()) else { continue; };
                        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
                        let signal=matches!(kind,"requesting"|"auth"|"connected"|"auth_result"|"p2p_start"|"p2p_peer"|"error");
                        if encrypted==signal || (!encrypted && connected && !matches!(kind,"p2p_start"|"p2p_peer"|"error")) {continue;}
                        match kind {
                            "yl_ext" if connected => {
                                if let Some(ext)=&extension { ext.signal(value, via_quic); }
                            }
                            "requesting" if exchange.is_none() && !connected => {
                                auth_deadline=tokio::time::Instant::now()+Duration::from_secs(95);
                                if value["e2ee"]!=1 {fail(&shared,attempt,"需要升级",crate::secure::UPGRADE.into());return;}
                                handshake_id=value["requestId"].as_str().unwrap_or("").to_owned();
                                let mut identity=json!(viewer);
                                if resuming {identity["routeResume"]=json!(true);}
                                identity["clipboard"]=json!(sync_clipboard);
                                identity["videoDatagrams"]=json!(crate::datagram::enabled());
                                identity["videoCodecs"]=json!(tokio::time::timeout(Duration::from_millis(400), &mut capabilities).await.ok().and_then(|v|v.ok()).unwrap_or(0));
                                match crate::secure::Exchange::viewer(&id,&handshake_id,identity,&password) {
                                    Ok((x,data))=>{
                                        exchange=Some(x);
                                        let auth=json!({"type":"auth","requestId":handshake_id,"data":data,"files":true,"nativeVideo":crate::native::enabled(),"mux":true,"p2p":p2p_host.is_some(),"clipboard":sync_clipboard});
                                        let _=signal_tx.send(Message::text(auth.to_string()));
                                        update(&shared,attempt,|s|s.status=Status::Connecting{title:"正在验证设备…".into(),detail:"正在核对设备身份并建立端到端加密连接".into()});
                                    }
                                    Err(e)=>{fail(&shared,attempt,"设备验证失败",e.to_string());return;}
                                }
                            }
                            "auth" if !connected && value["requestId"]==handshake_id=>{
                                let Some(x)=exchange.as_mut() else {continue;};
                                match x.step_with_code(value["data"].as_str().unwrap_or(""),None,&password,if resuming{""}else{&code}){
                                    Ok(Some(data))=>{
                                        let _=signal_tx.send(Message::text(json!({"type":"auth","requestId":handshake_id,"data":data}).to_string()));
                                    }
                                    _=>{fail(&shared,attempt,"验证失败","密码错误或设备身份不匹配，已停止连接".into());return;}
                                }
                            }
                            "connected" if !connected => {
                                let Some(c)=exchange.take().and_then(|x|x.channel) else {
                                    fail(&shared,attempt,"未通过安全验证",crate::secure::UPGRADE.into());return;
                                };
                                if value["requestId"]!=handshake_id || value["host"]["id"]!=id || c.verify(&value["proof"],value["host"]["name"].as_str().unwrap_or(""),value["host"]["platform"].as_str().unwrap_or("")).is_err() {
                                    fail(&shared,attempt,"未通过安全验证","设备身份或授权信息不匹配".into());return;
                                }
                                if let Some(store)=&history_store && let Err(e)=store.pin(&server,&id,&c.fingerprint){
                                    let key=format!("{server} · {id}");
                                    if let Some(previous)=store.pins().remove(&key).filter(|p|p!=&c.fingerprint) {
                                        let presented=c.fingerprint.clone();
                                        let detail=format!("设备 {id} 的证书已更换，连接已暂停。\n请与对方「设置 → 设备身份」中的 SHA-256 逐位核对。更新后该设备原有的文件夹授权会撤销。\n{}\n{}",&presented[..32],&presented[32..]);
                                        update(&shared,attempt,|s| s.pin_change=Some(crate::history::PinChange{key,previous,presented}));
                                        fail(&shared,attempt,"请核对新证书",detail);
                                    } else {
                                        fail(&shared,attempt,"无法保存设备身份",e.to_string());
                                    }
                                    return;
                                }
                                update(&shared,attempt,|s|{s.cipher=Some(c.cipher);s.link=Some(link.clone());});
                                let _=channel.set(c);
                                connected = true;
                                last_pong=tokio::time::Instant::now();
                                relay_native=crate::native::enabled() && value["nativeVideo"]==true;
                                if value["p2p"] != true { p2p_host = None; }
                                request_id = value["requestId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
                                if let Some(id) = request_id.as_ref().filter(|_| value["files"] == true) {
                                    if history_store.is_some() && let Some(session) = channel.get() {
                                        let writable = !lock(&shared).view_only;
                                        let ext = crate::session_ext::Session::with_terminal(
                                            id,
                                            &link,
                                            ext_tx.clone(),
                                            &session.fingerprint,
                                            None,
                                            None,
                                            writable,
                                        );
                                        update(&shared, attempt, |s| {
                                            s.file_backend = Some(ext.client.clone());
                                            s.terminal = writable.then(|| ext.terminal.clone());
                                        });
                                        extension=Some(ext);
                                    }
                                    files = Some(crate::transfer::Session::direct(id,link.clone(),&channel.get().unwrap().fingerprint));
                                }
                                let clipboard_enabled = sync_clipboard && value["clipboard"] != false;
                                let host = value.get("host");
                                let peer_name = host
                                    .and_then(|h| h.get("name"))
                                    .and_then(Value::as_str)
                                    .filter(|name| !name.trim().is_empty())
                                    .unwrap_or("远程设备")
                                    .to_string();
                                let platform = host
                                    .and_then(|h| h.get("platform"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                let host_id = host
                                    .and_then(|h| h.get("id"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| id.clone());
                                // Save the device (for "我的设备") and remember the
                                // verified password so next time needs no retyping.
                                if let Some(store) = &history_store {
                                    store.connected(&host_id, &peer_name, &platform);
                                    if !resuming {store.remember_password(&host_id, password);}
                                }
                                update(&shared, attempt, |s| {
                                    s.files = files.as_ref().map(|f| f.0.clone());
                                    s.codec_note = Some((if !crate::native::enabled() {
                                        "本机硬解未启用"
                                    } else if value["nativeVideo"].is_null() {
                                        "中继未报告原生视频支持"
                                    } else if !relay_native {
                                        "对方未启用原生视频"
                                    } else {
                                        "已协商，等待视频"
                                    }).to_owned());
                                    s.lan_note = Some("未收到直连邀请");
                                    s.status = Status::Connected { peer_name, platform };
                                    s.rtt_ms = None;
                                    s.audio_active = false;
                                    s.audio_muted = false;
                                    s.audio_error = None;
                                    s.audio_remote_error = None;
                                    s.clipboard_enabled = clipboard_enabled;
                                    s.monitor_index = 0;
                                    s.monitor_count = 1;
                                    s.quality_preset = "auto".to_string();
                                    s.session_notice = None;
                                });
                                let revision = focus_revision();
                                if revision & 3 == 0 {
                                    if clipboard_enabled { clipboard_tx = Some(start_clipboard(revision)); }
                                }
                                if !visible {
                                    let msg = json!({"type":"control","action":"visibility","active":false});
                                    let _ = out_tx.send(Message::Text(msg.to_string().into()));
                                }
                                let _ = out_tx.send(Message::Text(
                                    json!({"type": "ping", "t": now_ms()}).to_string().into(),
                                ));
                            }
                            "file" if via_quic && connected && request_id.is_some()
                                && request_id.as_deref() == value["requestId"].as_str() => {
                                if let Some(channel) = &files { channel.receive(&mut value); }
                            }
                            "video_status" if connected && request_id.is_some()
                                && request_id.as_deref() == value["requestId"].as_str() => {
                                update(&shared, attempt, |s| {
                                    match value["reason"].as_str(){
                                        Some("desktop_paused")=>s.desktop_paused=true,
                                        Some("desktop_resumed"|"rate")=>s.desktop_paused=false,
                                        _=>{}
                                    }
                                    if let Some(v) = value["version"].as_str().filter(|v| !v.is_empty() && v.len() <= 20 && v.bytes().all(|c| c.is_ascii_digit() || c == b'.')) {
                                        s.host_version = Some(v.to_owned());
                                    }
                                    if let (Some(fps @ 5..=120), Some(bps @ 500_000..=80_000_000)) =
                                        (value["targetFps"].as_u64(), value["targetBps"].as_u64()) {
                                        s.video_target = Some((fps as u32, bps as u32));
                                    }
                                    if let Some(note) = crate::native::status_label(&value["reason"]) {
                                        s.video_target = None;
                                        s.codec_note = Some(note.to_owned());
                                    }
                                    if s.lan_note == Some("未收到直连邀请") {
                                        s.lan_note = match value["lan"].as_str() {
                                            Some("ipv6") => Some("对方使用 IPv6 连接中继"),
                                            Some("not_private") => Some("对方未使用内网 IPv4"),
                                            Some("setup_failed") => Some("对方直连初始化失败"),
                                            Some("timeout") => Some("对方等待直连超时"),
                                            _ => s.lan_note,
                                        };
                                    }
                                });
                            }
                            "p2p_start" if connected && p2p_host.is_some()
                                && request_id.is_some() && request_id.as_deref() == value["requestId"].as_str() => {
                                if lock(&shared).video_path.direct() {continue;}
                                let c=channel.get().unwrap();
                                let Ok(cert)=serde_json::from_value::<Vec<u8>>(value["certificate"].take()) else {continue;};
                                let Ok(cert)=c.check_offer(cert) else {continue;};
                                let certificate=json!(cert);
                                if let Some(mut previous) = lan_task.take() {
                                    previous.0.abort();
                                    let _ = (&mut previous.0).await;
                                }
                                let (mut tx, attempt_p2p) = crate::p2p::session(p2p_host.take().unwrap(),c.token(),direct_options);
                                tx.deliver(&value);
                                signals = Some(tx);

                                let session = shared.clone();
                                update(&session, attempt, |s| {
                                    s.video_path = VideoPath::Relay;
                                    s.lan_note = Some("正在尝试跨网 P2P");
                                });
                                let feedback=Some(out_tx.downgrade());
                                let direct=link.clone();
                                lan_task = Some(AbortOnDrop(tokio::spawn(async move {
                                    let _ = crate::p2p::receive(attempt_p2p, certificate, feedback, &direct, |p, v6| {
                                        let path = if v6 { VideoPath::Quic6 } else { VideoPath::Quic4 };
                                        show_native(&session, attempt, p, path);
                                    }).await;
                                    update(&session, attempt, |s| {
                                        s.lan_note = Some(if s.video_path.direct() {
                                            "P2P 已断开，恢复中继"
                                        } else { "P2P 未连通，继续中继" });
                                        s.video_path = VideoPath::Relay;
                                    });
                                })));
                            }
                            "p2p_peer" if connected && request_id.is_some()
                                && request_id.as_deref() == value["requestId"].as_str() => {
                                if let Some(tx) = &mut signals { tx.deliver(&value); }
                            }
                            "lan_video" if connected && signals.is_none() && offers < 8 && request_id.is_some()
                                && request_id.as_deref() == value["requestId"].as_str() => {
                                let ip = local_ip.unwrap_or([0;4].into());
                                offers += 1;
                                if let Some(mut previous) = lan_task.take() {
                                    previous.0.abort();
                                    let _ = (&mut previous.0).await;
                                    update(&shared, attempt, |s| s.video_path = VideoPath::Relay);
                                }
                                let session = shared.clone();
                                let offer = value["offer"].clone();
                                update(&shared,attempt,|s|s.lan_note=Some("正在尝试直连"));
                                let feedback=Some(out_tx.downgrade());
                                let direct=link.clone();
                                lan_task = Some(AbortOnDrop(tokio::spawn(async move {
                                    let result = crate::lan::receive(ip, offer, &direct, feedback, |decoded| {
                                        let (width, height) = decoded.image.dimensions();
                                        let image = Arc::new(FrameImage {native:None,width, height, rgba: decoded.image.into_raw()});
                                        update(&session, attempt, |s| {
                                            if !s.status.is_connected() {return;}
                                            s.video_path = VideoPath::Lan;
                                            s.frame = Some(image);
                                            s.frame_gen = s.frame_gen.wrapping_add(1);
                                            s.frame_latency_ms = decoded.decode_ms;
                                            s.video_packets = s.video_packets.saturating_add(1);
                                            s.recv_bytes = s.recv_bytes.saturating_add(decoded.bytes as u64);
                                            s.video_error = None;
                                        });
                                    }, |p|show_native(&session,attempt,p,VideoPath::Lan)).await;
                                    update(&session, attempt, |s| {
                                        s.lan_note = Some(if s.video_path.direct() {
                                            "直连已断开"
                                        } else {
                                            match result.err().map(|e| e.to_string()).as_deref() {
                                                Some("no local network") => "本机无可用内网 IPv4",
                                                Some("different subnet") => "没有共同的局域网网段",
                                                Some("no verified LAN path") => "连接或证书验证失败",
                                                Some("LAN timeout") => "直连握手超时",
                                                Some("hardware decode stopped") => "直连硬解中断",
                                                _ => "直连未建立",
                                            }
                                        });
                                        s.video_path = VideoPath::Relay;
                                    });
                                })));
                            }
                            "displays" if connected=>{
                                update(&shared,attempt,|s|{
                                    s.monitor_count=value["count"].as_u64().unwrap_or(1).clamp(1,32) as u32;
                                    s.monitor_index=value["index"].as_u64().unwrap_or(0).min(s.monitor_count as u64-1) as u32;
                                });
                            }
                            "route_ready" if connected=>{
                                allow_resume=routes.auto();
                                allow_switch=allow_resume && value["approval"]==false;
                            }
                            "pong" => {
                                #[cfg(test)]
                                crate::host::integration::coexistence::pong(&value["t"]);
                                last_pong=tokio::time::Instant::now();
                                if let Some(t) = value.get("t").and_then(Value::as_f64) {
                                    let rtt = ((now_ms() - t).max(0.0).round() as u32).min(9999);
                                    update(&shared, attempt, |s| s.rtt_ms = Some(rtt));
                                }
                            }
                            "audio_status" => {
                                let available = value.get("available").and_then(Value::as_bool).unwrap_or(true);
                                let reason = value
                                    .get("reason")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .chars()
                                    .filter(|ch| !ch.is_control())
                                    .take(160)
                                    .collect::<String>();
                                update(&shared, attempt, |s| {
                                    s.audio_remote_error = if available { None } else { Some(reason) };
                                });
                            }
                            "clipboard_error" => update(&shared, attempt, |s| s.clipboard_error = true),
                            "control_status" => {
                                let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(true);
                                let message: String = value
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .chars()
                                    .filter(|ch| !ch.is_control())
                                    .take(160)
                                    .collect();
                                let display_index = value
                                    .get("displayIndex")
                                    .and_then(Value::as_u64)
                                    .map(|index| index.min(31) as u32);
                                let preset = value
                                    .get("preset")
                                    .and_then(Value::as_str)
                                    .filter(|preset| matches!(*preset, "auto" | "original" | "balanced" | "smooth"))
                                    .map(str::to_string);
                                if !message.is_empty() {
                                    eprintln!("[control] {message}");
                                }
                                update(&shared, attempt, |s| {
                                    if let Some(index) = display_index {
                                        s.monitor_index = index;
                                    }
                                    if let Some(preset) = preset {
                                        s.quality_preset = preset;
                                    }
                                    if !message.is_empty() {
                                        s.session_notice = Some((ok, message));
                                    }
                                });
                            }
                            "clipboard" => {
                                if let Some(text) = value
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .and_then(crate::clipboard::sanitize_clipboard_text)
                                {
                                    if let Some(tx) = &clipboard_tx {
                                        if !crate::clipboard::apply_before_input(tx, text.to_string()).await {
                                            update(&shared, attempt, |s| s.clipboard_error = true);
                                        }
                                    }
                                }
                            }
                            "auth_result" => {
                                let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
                                if !ok {
                                    let detail = value
                                        .get("reason")
                                        .and_then(Value::as_str)
                                        .filter(|reason| !reason.trim().is_empty())
                                        .unwrap_or("连接密码错误，请向对方确认后重试。")
                                        .to_string();
                                    fail(&shared, attempt, "密码不正确", detail);
                                    let _ = out_tx.send(Message::Close(None));
                                    drop(out_tx);
                                    let _ = tokio::time::timeout(Duration::from_millis(600), writer).await;
                                    return;
                                }
                            }
                            "error" => {
                                let code = value.get("code").and_then(Value::as_str).unwrap_or("");
                                let message = value.get("message").and_then(Value::as_str).unwrap_or("").trim().to_string();
                                if code=="host_offline" && allow_resume {
                                    route.resume_from(&channel);
                                    writer.abort();return;
                                }
                                route.retry=routes.auto() && code=="host_offline" && !connected && exchange.is_none();
                                let title = protocol::error_title(code);
                                let detail = if message.is_empty() {
                                    default_detail_for_code(code).to_string()
                                } else {
                                    message
                                };
                                fail(&shared, attempt, title, detail);
                                let _ = out_tx.send(Message::Close(None));
                                drop(out_tx);
                                let _ = tokio::time::timeout(Duration::from_millis(600), writer).await;
                                return;
                            }
                            _ => {}
                        }
                    }
                    Ok(Message::Close(frame)) => {
                        let close = frame.map(|f| (u16::from(f.code), f.reason.to_string()));
                        if allow_resume && close.as_ref().is_none_or(|(code,_)|matches!(code,1001|1006|1011|1012|1013)) {
                            route.resume_from(&channel);
                            writer.abort();return;
                        }
                        finish_closed(&shared, attempt, close, false);
                        drop(out_tx);
                        let _ = tokio::time::timeout(Duration::from_millis(500),writer).await;
                        return;
                    }
                    Ok(_) => {}
                }
            }
            _=tokio::time::sleep_until(auth_deadline), if routes.auto() && !connected=>{
                route.retry=exchange.is_none();
                fail(&shared,attempt,"连接超时","中继或被控端没有响应".into());
                writer.abort();return;
            }
            Some(samples)=measure_rx.recv(), if routes.auto()=>{
                let sample=samples.iter().find(|s|s.node==route.node).cloned();
                update(&shared,attempt,|s|s.route_sample=sample);
                let transferring=files.as_ref().is_some_and(|f|{let p=f.0.status();p.active || p.pending.is_some()});
                if !allow_switch || transferring || link.live() || lock(&shared).video_path.direct(){
                    monitor=Default::default();
                }else if monitor.better(route.node,&samples).is_some() {
                    route.resume_from(&channel);
                    let _=signal_tx.send(Message::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame{
                        code:4011.into(),reason:"route_change".into()
                    })));
                    let _=tokio::time::timeout(Duration::from_millis(500),writer).await;
                    return;
                }
            }
            _ = ping_timer.tick(), if connected => {
                if allow_resume && last_pong.elapsed()>Duration::from_secs(12) {
                    route.resume_from(&channel);
                    writer.abort();return;
                }
                let _ = out_tx.send(Message::Text(json!({"type": "ping", "t": now_ms()}).to_string().into()));
            }
        }
    }
}

fn default_detail_for_code(code: &str) -> &'static str {
    match code {
        "invalid_id" => "设备 ID 格式不正确或不存在，请核对后重试。",
        "host_offline" => "对方设备当前不在线，请确认对方已打开远联客户端。",
        "host_busy" => "该设备正在被其他人控制，请稍后再试。",
        "auth_failed" => "连接密码错误次数过多，请稍后重新连接。",
        "auth_timeout" => "等待验证或确认超时，请重新连接。",
        "disconnected_by_host" => "对方已结束本次会话。",
        "host_reconnected" => "对方设备重新连接了中继，请重新建立会话。",
        _ => "无法建立远程会话，请稍后重试。",
    }
}

fn finish_closed(shared: &State, attempt: u64, close: Option<(u16, String)>, transport_error: bool) {
    let mut guard = lock(shared);
    if guard.attempt != attempt {
        return;
    }
    let was_connected = match &guard.status {
        Status::Connected { .. } => true,
        Status::Connecting { .. } => false,
        // Idle means the user closed the session; Error was already reported.
        Status::Idle | Status::Error { .. } => return,
    };
    let title = if was_connected { "连接已断开" } else { "无法建立连接" };
    let detail = close_description(close.as_ref(), was_connected, transport_error);
    guard.status = Status::Error {
        title: title.to_string(),
        detail,
    };
    guard.files = None;
    guard.terminal = None;
    guard.file_backend = None;
    guard.frame = None;
    guard.audio_active = false;
    guard.audio_remote_error = None;
}

fn close_description(close: Option<&(u16, String)>, was_connected: bool, transport_error: bool) -> String {
    if let Some((code, reason)) = close {
        let reason = reason.trim();
        if let Some(text) = protocol::close_reason_text(reason) {
            return text.to_string();
        }
        if *code == 4001 || reason == "replaced" {
            return "连接已被新的连接替换。".to_string();
        }
        if *code == 1006 {
            return "连接意外中断。请检查网络，或确认服务端是否可访问。".to_string();
        }
        if *code == 1001 {
            return "中继服务正在重启，请稍后重试。".to_string();
        }
        if !reason.is_empty() {
            return reason.to_string();
        }
    }
    if transport_error {
        "连接意外中断。请检查网络，或确认服务端是否可访问。".to_string()
    } else if was_connected {
        "与对方或中继服务的连接已中断。".to_string()
    } else {
        "连接被中断，请确认网络与对方设备状态后重试。".to_string()
    }
}

fn describe_connect_error(error: &str, url: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("connection refused") || lower.contains("os error 61") || lower.contains("10061") {
        format!("无法连接中继服务器（{url}），请确认服务端已启动且地址正确。")
    } else if lower.contains("dns") || lower.contains("failed to lookup") || lower.contains("nodename") {
        format!("无法解析中继服务器地址（{url}），请检查域名是否正确。")
    } else if lower.contains("certificate") || lower.contains("tls") || lower.contains("handshake") {
        format!("TLS 握手失败（{url}）：{error}")
    } else if error.contains("403") {
        "中继服务器拒绝了连接（403）。".to_string()
    } else if error.contains("404") {
        "中继服务器不支持客户端连接（404），请确认地址与版本。".to_string()
    } else if error.contains("429") {
        "连接过于频繁（429），请稍后再试。".to_string()
    } else {
        format!("无法连接中继服务器（{url}）：{error}")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::{SinkExt, Stream, StreamExt};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    use super::*;

    type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
    type WireError = tokio_tungstenite::tungstenite::Error;
    struct TestPeer {
        ws: Socket,
        auth: Value,
        channel: Option<Arc<crate::secure::Channel>>,
    }
    impl Stream for TestPeer {
        type Item=Result<Message,WireError>;
        fn poll_next(mut self:std::pin::Pin<&mut Self>,cx:&mut std::task::Context<'_>)->std::task::Poll<Option<Self::Item>>{
            use std::task::Poll;
            match std::pin::Pin::new(&mut self.ws).poll_next(cx){
                Poll::Ready(Some(Ok(Message::Binary(b))))=>Poll::Ready(Some(Ok(self.channel.as_ref().unwrap().open(&b).unwrap()))),
                Poll::Ready(Some(Ok(Message::Text(t))))=>{
                    assert!(self.channel.is_none(),"application data was sent in plaintext");
                    let msg:Value=serde_json::from_str(&t).unwrap();
                    if msg["type"]=="auth" {self.auth=msg;}
                    Poll::Ready(Some(Ok(Message::Text(t))))
                }
                other=>other
            }
        }
    }
    impl TestPeer {
        async fn close(&mut self,frame:Option<CloseFrame>)->Result<(),WireError>{self.ws.close(frame).await}
        async fn send(&mut self,msg:Message)->Result<(),WireError>{
            if let Some(c)=&self.channel{return self.ws.send(c.seal(msg).unwrap()).await;}
            if let Message::Text(t)=&msg {
                let mut v:Value=serde_json::from_str(t).unwrap();
                if v["type"]=="requesting"{v["e2ee"]=json!(1);return self.ws.send(Message::text(v.to_string())).await;}
                if v["type"]=="connected" {
                    let req=v["requestId"].as_str().unwrap_or("dual").to_owned();
                    let id=v["host"]["id"].as_str().unwrap_or("123456789").to_owned();
                    if self.auth.is_null(){
                        self.ws.send(Message::text(json!({"type":"requesting","requestId":req,"e2ee":1}).to_string())).await?;
                        let _=next_text(self).await;
                    }
                    let p=match req.as_str(){"req-7"=>"pw-secret","dual"=>"test-only",_=>"pw"};
                    let verifier=crate::secure::Verifier::new(p).unwrap();
                    let mut x=crate::secure::Exchange::host(&id,&req).unwrap();
                    let mut data=self.auth["data"].as_str().unwrap().to_owned();
                    while let Some(out)=x.step(&data,Some(&verifier),"").unwrap(){
                        self.ws.send(Message::text(json!({"type":"auth","requestId":req,"data":out}).to_string())).await?;
                        let reply:Value=serde_json::from_str(&next_text(&mut self.ws).await).unwrap();
                        data=reply["data"].as_str().unwrap().to_owned();
                    }
                    self.channel=x.channel;
                    v["proof"]=json!(self.channel.as_ref().unwrap().approval(v["host"]["name"].as_str().unwrap_or(""),v["host"]["platform"].as_str().unwrap_or("")));
                    v["requestId"]=json!(req);
                    v["host"]["id"]=json!(id);
                    return self.ws.send(Message::text(v.to_string())).await;
                }
            }
            self.ws.send(msg).await
        }
    }
    #[test]
    fn terminal_focus_invalidates_clipboard_but_not_audio() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let h = ConnHandle { focus: Default::default(), tx };
        let rev = || *h.focus.read().unwrap();
        let initial = rev();
        h.set_workspace_focus(true, true);
        assert_ne!(rev(), initial);
        assert_eq!(rev() & 3, 2);
        let blocked = rev();
        h.set_workspace_focus(true, true);
        assert_eq!(rev(), blocked);
        h.set_workspace_focus(false, true);
        assert_eq!(rev() & 3, 3);
        h.set_workspace_focus(true, false);
        assert_eq!(rev() & 3, 0);
        assert_ne!(rev(), initial);
    }

    async fn test_peer(stream:tokio::net::TcpStream)->TestPeer{
        TestPeer{ws:tokio_tungstenite::accept_async(stream).await.unwrap(),auth:Value::Null,channel:None}
    }

    async fn wait_until(state: &State, what: &str, pred: impl Fn(&Shared) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            if pred(&state.lock().unwrap_or_else(|e| e.into_inner())) {
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("timed out waiting for {what}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn next_text<S>(ws: &mut S) -> String
    where
        S: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(8), ws.next())
                .await
                .expect("timed out waiting for a websocket message")
                .expect("websocket closed unexpectedly")
                .expect("websocket error");
            match message {
                Message::Text(text) => return text.to_string(),
                Message::Ping(_) | Message::Pong(_) => continue,
                other => panic!("unexpected websocket message: {other:?}"),
            }
        }
    }

    async fn drain_until_close<S>(ws: &mut S)
    where
        S: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        loop {
            match tokio::time::timeout(Duration::from_secs(8), ws.next()).await {
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => return,
                Ok(Some(Ok(_))) => {}
            }
        }
    }

    async fn connect_test(addr: std::net::SocketAddr, password: &str) -> (State, ConnHandle) {
        let state = new_state();
        let handle = tokio::runtime::Handle::current();
        let conn = connect(
            &handle,
            state.clone(),
            ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                routes: Default::default(),
                server: format!("http://{addr}"),
                id: "123456789".to_string(),
                password: password.to_string(),
                sync_clipboard: false,
                viewer: None,
            },
            None,
        );
        (state, conn)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn video_status_belongs_to_the_active_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(json!({"type":"requesting","requestId":"current"}).to_string().into())).await.unwrap();
            let _auth = next_text(&mut ws).await;
            for msg in [
                json!({"type":"connected","requestId":"current","nativeVideo":true}),
                json!({"type":"video_status","requestId":"old","lan":"ipv6","version":"0.0.1"}),
                json!({"type":"video_status","requestId":"current","lan":"not_private","version":"0.12.2","reason":"capture"}),
            ] {
                ws.send(Message::Text(msg.to_string().into())).await.unwrap();
            }
            drain_until_close(&mut ws).await;
        });
        let (state, conn) = connect_test(addr, "pw").await;
        wait_until(&state, "host diagnostics", |s| s.host_version.as_deref()==Some("0.12.2")).await;
        assert_eq!(lock(&state).lan_note, Some("对方未使用内网 IPv4"));
        assert_eq!(lock(&state).codec_note.as_deref(), Some("对方原生采集超时"));
        let _ = conn.tx.send(Command::Disconnect);
        server.await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_pause_requires_current_session_and_recovers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (proceed,wait)=tokio::sync::oneshot::channel();
        let server=tokio::spawn(async move{
            let (stream,_)=listener.accept().await.unwrap();
            let mut ws=test_peer(stream).await;
            ws.send(Message::text(json!({"type":"requesting","requestId":"live"}).to_string())).await.unwrap();
            let _=next_text(&mut ws).await;
            for msg in [
                json!({"type":"connected","requestId":"live"}),
                json!({"type":"video_status","requestId":"live","reason":"desktop_paused"}),
                json!({"type":"video_status","requestId":"old","reason":"desktop_resumed"}),
                json!({"type":"pong","t":now_ms()}),
            ]{ws.send(Message::text(msg.to_string())).await.unwrap();}
            wait.await.unwrap();
            ws.send(Message::text(json!({"type":"video_status","requestId":"live","reason":"desktop_resumed"}).to_string())).await.unwrap();
            drain_until_close(&mut ws).await;
        });
        let (state,conn)=connect_test(addr,"pw").await;
        wait_until(&state,"pause notice",|s|s.rtt_ms.is_some()).await;
        assert!(lock(&state).desktop_paused);
        proceed.send(()).unwrap();
        wait_until(&state,"resume notice",|s|!s.desktop_paused && s.status.is_connected()).await;
        let _=conn.tx.send(Command::Disconnect);
        server.await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejects_even_current_session_files_over_relay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(json!({"type":"requesting","requestId":"new"}).to_string().into())).await.unwrap();
            let auth: Value = serde_json::from_str(&next_text(&mut ws).await).unwrap();
            assert_eq!(auth["files"], true);
            for msg in [
                json!({"type":"connected","requestId":"new","files":true}),
                json!({"type":"file","requestId":"old","data":{"op":"offer","id":1,"name":"old.txt","size":1}}),
                json!({"type":"file","requestId":"new","data":{"op":"offer","id":2,"name":"new.txt","size":1}}),
            ] {
                ws.send(Message::Text(msg.to_string().into())).await.unwrap();
            }
            ws.send(Message::text(json!({"type":"pong","t":now_ms()}).to_string())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            ws.close(None).await.unwrap();
        });
        let (state, _conn) = connect_test(addr, "pw").await;
        wait_until(&state, "processed pong", |s|s.rtt_ms.is_some()).await;
        assert!(lock(&state).files.as_ref().is_some_and(|f|f.status().pending.is_none() && !f.direct()));
        server.await.unwrap();
        wait_until(&state, "release closed file channel", |s|s.files.is_none()).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn continuous_frames_during_decode_do_not_starve_display() {
        let state = new_state();
        lock(&state).status = Status::Connected { peer_name: "test".into(), platform: "".into() };
        let (tx, rx) = tokio::sync::watch::channel(None);
        let frame = Arc::new(crate::host_protocol::build_frame(
            32, 24, 1, include_bytes!("testdata/sample.jpg"),
        ));
        tx.send(Some(frame.clone())).unwrap();
        let count = std::sync::atomic::AtomicUsize::new(0);
        let task = AbortOnDrop(tokio::spawn(decode_frames(state.clone(), 0, rx, move |bytes| {
            if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 32 { return None; }
            let decoded = decode_video(bytes);
            // Deterministically place a newer frame in the queue before each
            // completed decode is published (a fast sender / slow decoder).
            tx.send(Some(frame.clone())).unwrap();
            decoded
        })));
        wait_until(&state, "frames displayed while newer frames keep arriving", |s| s.frame_gen == 32).await;
        assert_eq!(lock(&state).frame.as_ref().unwrap().width, 32);
        drop(task);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn minimizing_one_window_pauses_only_its_frames() {
        // A slow handshake or opening the second window can span a heartbeat.
        // Bound the entire wait and verify the first non-heartbeat in order.
        async fn expect_visibility(peer: &mut TestPeer, active: bool) {
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let msg: Value = serde_json::from_str(&next_text(peer).await).unwrap();
                    if msg["type"] == "ping" {
                        assert!(msg["t"].is_number());
                        continue;
                    }
                    assert_eq!(msg, json!({"type":"control","action":"visibility","active":active}));
                    break;
                }
            }).await.expect("timed out waiting for window visibility");
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = listener.local_addr().unwrap();
        let open = |id: &str| {
            let state = new_state();
            let connection = connect(
                &tokio::runtime::Handle::current(),
                state.clone(),
                ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                    routes: Default::default(),
                    server: format!("http://{relay}"),
                    id: id.to_owned(),
                    password: "test-only".into(),
                    sync_clipboard: false,
                    viewer: None,
                },
                None,
            );
            (state, connection)
        };
        let (first, a) = open("123456789");
        let mut peer_a = test_peer(listener.accept().await.unwrap().0).await;
        let paired = Message::Text(json!({"type":"connected"}).to_string().into());
        peer_a.send(paired.clone()).await.unwrap();
        let first_ping: Value = serde_json::from_str(&next_text(&mut peer_a).await).unwrap();
        assert_eq!(first_ping["type"], "ping");
        a.set_foreground(false);
        // Switching OS focus leaves an unminimized desktop drawing live frames.
        let frame = crate::host_protocol::build_frame(32, 24, 1, include_bytes!("testdata/sample.jpg"));
        peer_a.send(Message::Binary(frame.clone().into())).await.unwrap();
        wait_until(&first, "visible unfocused desktop", |s| s.frame_gen == 1).await;
        a.tx.send(Command::Visible(false)).unwrap();
        expect_visibility(&mut peer_a, false).await;

        let (second, b) = open("987654321");
        let mut peer_b = test_peer(listener.accept().await.unwrap().0).await;
        peer_b.send(Message::text(json!({"type":"connected","host":{"id":"987654321"}}).to_string())).await.unwrap();
        wait_until(&second, "second session", |s| s.status.is_connected()).await;
        peer_a
            .send(Message::Binary(frame.clone().into()))
            .await
            .unwrap();
        peer_a
            .send(Message::Text(
                json!({"type":"pong","t":now_ms()}).to_string().into(),
            ))
            .await
            .unwrap();
        wait_until(&first, "background socket remains live", |s| {
            s.rtt_ms.is_some()
        })
        .await;
        assert_eq!(lock(&first).frame_gen, 1);
        peer_b
            .send(Message::Binary(frame.clone().into()))
            .await
            .unwrap();
        wait_until(&second, "foreground frame", |s| s.frame_gen > 0).await;

        b.tx.send(Command::Disconnect).unwrap();
        wait_until(&second, "closed second session", |s| {
            matches!(s.status, Status::Idle)
        })
        .await;
        a.set_foreground(true);
        a.tx.send(Command::Visible(true)).unwrap();
        expect_visibility(&mut peer_a, true).await;
        peer_a.send(Message::Binary(frame.into())).await.unwrap();
        wait_until(&first, "resumed first session", |s| {
            s.frame_gen > 1 && s.status.is_connected()
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relay_handshake_input_frame_and_disconnect() {
        const SAMPLE_JPEG: &[u8] = include_bytes!("testdata/sample.jpg");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;

            ws.send(Message::Text(
                json!({"type": "requesting", "requestId": "req-7"}).to_string().into(),
            ))
            .await
            .unwrap();
            let auth: Value = serde_json::from_str(&next_text(&mut ws).await).unwrap();
            assert_eq!(auth["type"], "auth");
            assert_eq!(auth["requestId"], "req-7");
            assert!(auth.get("password").is_none());
            assert!(!auth.to_string().contains("pw-secret"));

            ws.send(Message::Text(
                json!({
                    "type": "connected",
                    "requestId": "req-7",
                    "host": {"name": "测试主机", "platform": "macos"}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            let mut got_ping = false;
            let mut got_input = false;
            while !(got_ping && got_input) {
                let value: Value = serde_json::from_str(&next_text(&mut ws).await).unwrap();
                match value["type"].as_str().unwrap_or("") {
                    "ping" => {
                        got_ping = true;
                        ws.send(Message::Text(
                            json!({"type": "pong", "t": value["t"]}).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    }
                    "input" => {
                        assert_eq!(value["kind"], "key");
                        assert_eq!(value["code"], "KeyA");
                        assert_eq!(value["action"], "down");
                        got_input = true;
                    }
                    other => panic!("unexpected client message: {other}"),
                }
            }

            let mut frame = Vec::new();
            frame.extend_from_slice(b"YLF1");
            frame.extend_from_slice(&32u32.to_be_bytes());
            frame.extend_from_slice(&24u32.to_be_bytes());
            frame.extend_from_slice(&5u32.to_be_bytes());
            frame.extend_from_slice(SAMPLE_JPEG);
            ws.send(Message::Binary(frame.into())).await.unwrap();

            // Host-side audio capture status: unavailable first, then recovered.
            ws.send(Message::Text(
                json!({"type": "audio_status", "available": false, "reason": "未找到默认声音输出设备"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
            ws.send(Message::Text(
                json!({"type": "audio_status", "available": true}).to_string().into(),
            ))
            .await
            .unwrap();

            // The client should close the socket cleanly after Command::Disconnect.
            drain_until_close(&mut ws).await;
        });

        let (state, conn) = connect_test(addr, "pw-secret").await;
        wait_until(&state, "connected status with host info", |s| {
            matches!(
                &s.status,
                Status::Connected { peer_name, platform } if peer_name == "测试主机" && platform == "macos"
            )
        })
        .await;
        wait_until(&state, "rtt from pong", |s| s.rtt_ms.is_some()).await;

        conn.tx
            .send(Command::Json(
                json!({"type": "input", "kind": "key", "code": "KeyA", "action": "down"}).to_string(),
            ))
            .unwrap();
        wait_until(&state, "decoded frame", |s| {
            s.frame_gen >= 1
                && s.frame
                    .as_ref()
                    .is_some_and(|f| f.width == 32 && f.height == 24 && f.rgba.len() == 32 * 24 * 4)
        })
        .await;
        wait_until(&state, "host audio unavailable", |s| {
            s.audio_remote_error.as_deref() == Some("未找到默认声音输出设备")
        })
        .await;
        wait_until(&state, "host audio recovered", |s| s.audio_remote_error.is_none()).await;

        conn.tx.send(Command::Disconnect).unwrap();
        wait_until(&state, "idle after disconnect", |s| matches!(s.status, Status::Idle)).await;
        {
            let guard = state.lock().unwrap();
            assert!(guard.frame.is_none());
            assert!(guard.rtt_ms.is_none());
        }
        tokio::time::timeout(Duration::from_secs(8), server)
            .await
            .expect("server task timed out")
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reports_wrong_password() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(
                json!({"type": "requesting", "requestId": "req-1"}).to_string().into(),
            ))
            .await
            .unwrap();
            let auth: Value = serde_json::from_str(&next_text(&mut ws).await).unwrap();
            assert_eq!(auth["type"], "auth");
            ws.send(Message::Text(
                json!({"type": "auth_result", "ok": false, "reason": "连接密码不正确，请核对对方客户端上显示的密码"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            drain_until_close(&mut ws).await;
        });

        let (state, _conn) = connect_test(addr, "bad").await;
        wait_until(&state, "password error", |s| {
            matches!(
                &s.status,
                Status::Error { title, detail }
                    if title == "密码不正确" && detail == "连接密码不正确，请核对对方客户端上显示的密码"
            )
        })
        .await;
        tokio::time::timeout(Duration::from_secs(8), server)
            .await
            .expect("server task timed out")
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn maps_error_and_close_frames() {
        // 1) Structured error message with a known code.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(
                json!({"type": "error", "code": "host_offline", "message": "被控设备已离线"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            drain_until_close(&mut ws).await;
        });
        let (state, _conn) = connect_test(addr, "pw").await;
        wait_until(&state, "host offline error", |s| {
            matches!(
                &s.status,
                Status::Error { title, detail } if title == "设备不在线" && detail == "被控设备已离线"
            )
        })
        .await;
        tokio::time::timeout(Duration::from_secs(8), server)
            .await
            .expect("server task timed out")
            .unwrap();

        // 2) Unknown error code falls back to the timeout copy from the server.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(json!({"type": "error", "code": "invalid_id"}).to_string().into()))
                .await
                .unwrap();
            drain_until_close(&mut ws).await;
        });
        let (state, _conn) = connect_test(addr, "pw").await;
        wait_until(&state, "invalid id error", |s| {
            matches!(
                &s.status,
                Status::Error { title, detail }
                    if title == "设备 ID 不正确" && detail.contains("设备 ID 格式不正确")
            )
        })
        .await;
        tokio::time::timeout(Duration::from_secs(8), server)
            .await
            .expect("server task timed out")
            .unwrap();

        // 3) Close frame: known reason and 1001 relay restart.
        for (frame, expected_detail) in [
            (
                CloseFrame { code: CloseCode::Normal, reason: "disconnected_by_host".into() },
                "对方已断开本次会话。",
            ),
            (
                CloseFrame { code: CloseCode::Away, reason: "server_shutdown".into() },
                "中继服务正在重启，请稍后重试。",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = test_peer(stream).await;
                let _ = ws.send(Message::Close(Some(frame))).await;
                drain_until_close(&mut ws).await;
            });
            let (state, _conn) = connect_test(addr, "pw").await;
            wait_until(&state, expected_detail, |s| {
                matches!(
                    &s.status,
                    Status::Error { title, detail }
                        if title == "无法建立连接" && detail == expected_detail
                )
            })
            .await;
            tokio::time::timeout(Duration::from_secs(8), server)
                .await
                .expect("server task timed out")
                .unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saves_device_and_remembers_password_after_connect() {
        use crate::history::HistoryStore;

        let dir = std::env::temp_dir().join(format!("yuanlian-control-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(HistoryStore::load(dir.join("history.json")));

        // 1) Successful session: hello is sent, host info updates the record.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(json!({"type": "requesting", "requestId": "req-h"}).to_string().into()))
                .await
                .unwrap();
            let first:Value=serde_json::from_str(&next_text(&mut ws).await).unwrap();
            let identity:Value=serde_json::from_str(first["data"].as_str().unwrap()).unwrap();
            assert_eq!(identity[2]["id"],"952897884");
            assert_eq!(identity[2]["name"],"家里的 Mac");
            assert_eq!(identity[2]["platform"],"macos");
            ws.send(Message::Text(
                json!({
                    "type": "connected",
                    "requestId": "req-h",
                    "host": {"id": "123456789", "name": "办公室 Mac", "platform": "macos"}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
            drain_until_close(&mut ws).await;
        });

        let state = new_state();
        let handle = tokio::runtime::Handle::current();
        let conn = connect(
            &handle,
            state.clone(),
            ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                routes: Default::default(),
                server: format!("http://{addr}"),
                id: "123456789".to_string(),
                password: "pw".to_string(),
                sync_clipboard: false,
                viewer: Some(crate::protocol::PeerInfo {
                    id: "952897884".to_string(),
                    name: "家里的 Mac".to_string(),
                    platform: "macos".to_string(),
                }),
            },
            Some(store.clone()),
        );
        wait_until(&state, "connected", |s| s.status.is_connected()).await;
        conn.tx.send(Command::Disconnect).unwrap();
        wait_until(&state, "idle", |s| matches!(s.status, Status::Idle)).await;
        tokio::time::timeout(Duration::from_secs(8), server).await.unwrap().unwrap();

        let devices = store.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "123456789");
        assert_eq!(devices[0].name, "办公室 Mac");
        assert_eq!(devices[0].connect_count, 1);
        // The verified password is remembered for the next connection.
        assert_eq!(store.password_for("123456789").as_deref(), Some("pw"));

        // 2) Failed attempt (host offline): the device list and the remembered
        //    password are left untouched.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(
                json!({"type": "error", "code": "host_offline", "message": "被控设备不在线"}).to_string().into(),
            ))
            .await
            .unwrap();
            drain_until_close(&mut ws).await;
        });
        let state = new_state();
        let _conn = connect(
            &handle,
            state.clone(),
            ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                routes: Default::default(),
                server: format!("http://{addr}"),
                id: "222333444".to_string(),
                password: "pw".to_string(),
                sync_clipboard: false,
                viewer: None,
            },
            Some(store.clone()),
        );
        wait_until(&state, "error status", |s| matches!(s.status, Status::Error { .. })).await;
        tokio::time::timeout(Duration::from_secs(8), server).await.unwrap().unwrap();

        assert_eq!(store.devices().len(), 1);
        assert_eq!(store.password_for("222333444"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a desktop clipboard"]
    async fn real_clipboard_roundtrip_with_relay() {
        use arboard::Clipboard;

        let mut clipboard = Clipboard::new().expect("clipboard unavailable");
        let saved = clipboard.get_text().ok();
        let token = format!("yuanlian-clip-{}", std::process::id());
        let local_text = format!("{token}-out");
        let remote_text = format!("{token}-from-remote");
        let expected_out = local_text.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let remote_expected = remote_text.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(
                json!({"type": "requesting", "requestId": "req-clip"}).to_string().into(),
            ))
            .await
            .unwrap();
            let first:Value=serde_json::from_str(&next_text(&mut ws).await).unwrap();
            assert_eq!(first["type"],"auth");
            assert_eq!(first["clipboard"],true);
            ws.send(Message::Text(
                json!({
                    "type": "connected",
                    "requestId": "req-clip",
                    "clipboard": true,
                    "host": {"id": "123456789", "name": "测试主机", "platform": "macos"}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // A local copy on the controller is sent to the remote host.
            let outgoing = expected_out.clone();
            let started = std::time::Instant::now();
            loop {
                let value: Value = serde_json::from_str(&next_text(&mut ws).await).unwrap();
                if value["type"] == "clipboard" {
                    assert_eq!(value["text"], outgoing);
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(5), "local copy was not forwarded");
            }

            // Remote clipboard is applied locally and must not be echoed back.
            ws.send(Message::Text(
                json!({"type": "clipboard", "text": remote_expected}).to_string().into(),
            ))
            .await
            .unwrap();
            let echo = tokio::time::timeout(Duration::from_millis(700), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Text(text))) => {
                            let value: Value = serde_json::from_str(text.as_str()).unwrap();
                            if value["type"] == "clipboard" {
                                break Some(value);
                            }
                        }
                        Some(Ok(_)) => {}
                        // The viewer may finish the test and disconnect; that is not an echo.
                        _ => break None,
                    }
                }
            })
            .await;
            match echo {
                Ok(Some(value)) => panic!("remote clipboard was echoed back: {value:?}"),
                Ok(None) | Err(_) => {}
            }
        });

        let state = new_state();
        let handle = tokio::runtime::Handle::current();
        let conn = connect(
            &handle,
            state.clone(),
            ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                routes: Default::default(),
                server: format!("http://{addr}"),
                id: "123456789".to_string(),
                password: "pw".to_string(),
                sync_clipboard: true,
                viewer: Some(PeerInfo {
                    id: "987654321".to_string(),
                    name: "测试控端".to_string(),
                    platform: "windows".to_string(),
                }),
            },
            None,
        );
        wait_until(&state, "connected with clipboard", |s| {
            s.status.is_connected() && s.clipboard_enabled
        })
        .await;

        clipboard.set_text(local_text).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if clipboard.get_text().ok().as_deref() == Some(remote_text.as_str()) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "remote clipboard was not applied locally");
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(!state.lock().unwrap().clipboard_error);
        conn.tx.send(Command::Disconnect).unwrap();
        tokio::time::timeout(Duration::from_secs(8), server).await.unwrap().unwrap();
        if let Some(saved) = saved {
            let _ = clipboard.set_text(saved);
        } else {
            let _ = clipboard.clear();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a desktop clipboard"]
    async fn real_clipboard_image_roundtrip_with_relay() {
        use arboard::{Clipboard, ImageData};
        use std::borrow::Cow;

        let mut clipboard = Clipboard::new().expect("clipboard unavailable");
        let saved = clipboard.get_text().ok();
        let token = (std::process::id() as u8).wrapping_mul(37);
        let mut remote_rgba = vec![0u8; 16 * 16 * 4];
        for (i, px) in remote_rgba.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[(i as u8).wrapping_mul(3), token, 180, 255]);
        }
        let remote_image = crate::clipboard::ClipboardImage::new(16, 16, remote_rgba.clone()).unwrap();
        let remote_frame = crate::clipboard::build_image_frame(&remote_image).expect("encode remote image");
        let expected_digest = remote_image.digest();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = test_peer(stream).await;
            ws.send(Message::Text(json!({"type": "requesting", "requestId": "req-img"}).to_string().into()))
                .await
                .unwrap();
            let first:Value=serde_json::from_str(&next_text(&mut ws).await).unwrap();
            assert_eq!(first["type"],"auth");
            assert_eq!(first["clipboard"],true);
            ws.send(Message::Text(
                json!({
                    "type": "connected",
                    "requestId": "req-img",
                    "clipboard": true,
                    "host": {"id": "123456789", "name": "图片测试", "platform": "macos"}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Binary(remote_frame.into())).await.unwrap();

            // The remote image must not be echoed back.
            let echoed = tokio::time::timeout(Duration::from_millis(600), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Binary(bytes))) if bytes.starts_with(crate::clipboard::IMAGE_MAGIC) => {
                            break true;
                        }
                        Some(Ok(_)) => {}
                        _ => break false,
                    }
                }
            })
            .await;
            assert!(!matches!(echoed, Ok(true)), "remote image was echoed back");

            // A local image copy is forwarded to the host as a YLI1 frame.
            let outgoing = tokio::time::timeout(Duration::from_secs(6), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Binary(bytes))) if bytes.starts_with(crate::clipboard::IMAGE_MAGIC) => {
                            break Some(bytes.to_vec());
                        }
                        Some(Ok(_)) => {}
                        _ => break None,
                    }
                }
            })
            .await
            .expect("timed out waiting for outgoing image")
            .expect("connection closed before outgoing image");
            let parsed = crate::clipboard::parse_image_frame(&outgoing).expect("valid outgoing image");
            assert_eq!((parsed.width, parsed.height), (16, 16));
            assert_eq!(parsed.rgba.len(), 16 * 16 * 4);
            drain_until_close(&mut ws).await;
        });

        let state = new_state();
        let handle = tokio::runtime::Handle::current();
        let conn = connect(
            &handle,
            state.clone(),
            ConnectRequest {
                direct:Default::default(),
                code:Default::default(),
                routes: Default::default(),
                server: format!("http://{addr}"),
                id: "123456789".to_string(),
                password: "pw".to_string(),
                sync_clipboard: true,
                viewer: Some(PeerInfo {
                    id: "987654321".to_string(),
                    name: "图片控端".to_string(),
                    platform: "windows".to_string(),
                }),
            },
            None,
        );
        wait_until(&state, "connected with clipboard", |s| s.status.is_connected() && s.clipboard_enabled).await;

        // Remote frame is applied to the local clipboard and not surfaced as a video frame.
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let applied = clipboard.get_image().ok().is_some_and(|img| {
                img.width == 16
                    && img.height == 16
                    && crate::clipboard::ClipboardImage::new(img.width as u32, img.height as u32, img.bytes.into_owned())
                        .is_some_and(|local| local.digest() == expected_digest)
            });
            if applied {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "remote image was not applied");
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(state.lock().unwrap().frame.is_none(), "image frame must not be decoded as video");

        let mut local_rgba = vec![0u8; 16 * 16 * 4];
        for (i, px) in local_rgba.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[250, (i as u8).wrapping_mul(5), 20, 255]);
        }
        clipboard
            .set_image(ImageData { width: 16, height: 16, bytes: Cow::Borrowed(&local_rgba) })
            .unwrap();
        tokio::time::sleep(Duration::from_millis(1400)).await;
        conn.tx.send(Command::Disconnect).unwrap();
        tokio::time::timeout(Duration::from_secs(8), server).await.unwrap().unwrap();
        if let Some(saved) = saved {
            let _ = clipboard.set_text(saved);
        } else {
            let _ = clipboard.clear();
        }
    }
}
