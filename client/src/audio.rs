//! System audio sharing: loopback capture on the controlled computer and
//! low-latency playback on the controller.
//!
//! Wire format ("YLA1", 16-byte big-endian header + little-endian i16 PCM):
//! `[0..4] "YLA1" | [4..8] seq u32 | [8..12] sample_rate u32 (48000) |`
//! `[12..14] channels u16 (2) | [14..16] reserved | interleaved stereo i16 LE`
//!
//! Host capture uses the default output device's loopback input stream
//! (CoreAudio process loopback on macOS, WASAPI loopback on Windows), so no
//! microphone permission is required. Audio is always resampled to 48 kHz
//! stereo before transmission; the controller resamples it again to whatever
//! its own playback device expects.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_tungstenite::tungstenite::Message;

use crate::host_state::HostState;

pub const MIC_MAGIC: &[u8; 4] = b"YLM1";
pub const AUDIO_MAGIC: &[u8; 4] = b"YLA1";
pub const AUDIO_HEADER_LEN: usize = 16;
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
/// One packet = 20 ms = 960 stereo frames = 1920 interleaved i16 samples.
pub const AUDIO_CHUNK_I16: usize = 1920;
/// Cap the playback queue at one second of 48 kHz stereo audio.
const MAX_QUEUED_F32: usize = 96_000;

pub fn build_audio_frame(seq: u32, pcm: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(AUDIO_HEADER_LEN + pcm.len() * 2);
    out.extend_from_slice(AUDIO_MAGIC);
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&AUDIO_SAMPLE_RATE.to_be_bytes());
    out.extend_from_slice(&AUDIO_CHANNELS.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[derive(Debug, Clone, Copy)]
pub struct AudioFrame<'a> {
    /// Raw interleaved stereo i16 little-endian samples.
    pub pcm: &'a [u8],
}

pub fn parse_audio_frame(bytes: &[u8]) -> Option<AudioFrame<'_>> {
    if bytes.len() <= AUDIO_HEADER_LEN || &bytes[..4] != AUDIO_MAGIC {
        return None;
    }
    let rate = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    let channels = u16::from_be_bytes(bytes[12..14].try_into().ok()?);
    if rate != AUDIO_SAMPLE_RATE || channels != AUDIO_CHANNELS {
        return None;
    }
    let pcm = &bytes[AUDIO_HEADER_LEN..];
    if pcm.is_empty() || pcm.len() % 4 != 0 {
        return None;
    }
    Some(AudioFrame { pcm })
}

// ---------------------------------------------------------------------------
// Host side: loopback capture
// ---------------------------------------------------------------------------

pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
}

impl CaptureHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Linear-interpolation stereo resampler from an arbitrary input rate to 48 kHz.
struct StereoResampler {
    step: f64,
    primed: bool,
    prev_l: f32,
    prev_r: f32,
    pos: f64,
}

impl StereoResampler {
    fn new(input_rate: u32) -> Self {
        let step = if input_rate == 0 {
            1.0
        } else {
            (f64::from(input_rate) / f64::from(AUDIO_SAMPLE_RATE)).max(0.01)
        };
        Self {
            step,
            primed: false,
            prev_l: 0.0,
            prev_r: 0.0,
            pos: 0.0,
        }
    }

    fn push(&mut self, l: f32, r: f32, out: &mut Vec<f32>) {
        if !self.primed {
            self.prev_l = l;
            self.prev_r = r;
            self.pos = 0.0;
            self.primed = true;
            return;
        }
        while self.pos < 1.0 {
            let t = self.pos as f32;
            out.push(self.prev_l + (l - self.prev_l) * t);
            out.push(self.prev_r + (r - self.prev_r) * t);
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.prev_l = l;
        self.prev_r = r;
    }
}

fn to_f32<T: Sample>(sample: T) -> f32
where
    f32: FromSample<T>,
{
    <f32 as Sample>::from_sample(sample)
}

fn build_capture_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    tx: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
) -> Result<(cpal::Stream, Arc<AtomicBool>)>
where
    T: SizedSample + Sample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    if channels == 0 {
        bail!("音频设备声道数无效");
    }
    let mut resampler = StereoResampler::new(config.sample_rate);
    let mut scratch: Vec<f32> = Vec::new();
    let mut pending: Vec<i16> = Vec::with_capacity(AUDIO_CHUNK_I16 * 2);
    let mut seq: u32 = 0;
    let failed = Arc::new(AtomicBool::new(false));
    let err_failed = failed.clone();

    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                if stop.load(Ordering::Relaxed) || err_failed.load(Ordering::Relaxed) {
                    return;
                }
                scratch.clear();
                for frame in data.chunks_exact(channels) {
                    let first = to_f32(frame[0]);
                    if channels == 1 {
                        resampler.push(first, first, &mut scratch);
                    } else {
                        resampler.push(first, to_f32(frame[1]), &mut scratch);
                    }
                }
                for &sample in &scratch {
                    pending.push((sample.clamp(-1.0, 1.0) * 32767.0) as i16);
                }
                while pending.len() >= AUDIO_CHUNK_I16 {
                    let bytes = build_audio_frame(seq, &pending[..AUDIO_CHUNK_I16]);
                    pending.drain(..AUDIO_CHUNK_I16);
                    seq = seq.wrapping_add(1);
                    match tx.try_send(Message::Binary(bytes.into())) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {}
                        Err(TrySendError::Closed(_)) => {
                            stop.store(true, Ordering::Relaxed);
                            pending.clear();
                            break;
                        }
                    }
                }
            },
            {
                let err_failed = failed.clone();
                move |_error| {
                    // Mark this stream as dead; the capture thread notices and
                    // retries with a fresh stream (e.g. after a device change).
                    err_failed.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .map_err(|error| anyhow!("无法打开系统声音回环采集：{error}"))?;
    Ok((stream, failed))
}

fn run_capture_thread(
    state: Arc<HostState>,
    tx: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    direct: Option<crate::mux::Link>,
) -> Result<()> {
    let mic = direct.is_some();
    let host = cpal::default_host();
    let device = if mic {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
    .ok_or_else(|| anyhow!("未找到声音设备"))?;
    let supported = if mic {
        device.default_input_config()
    } else {
        device.default_output_config()
    }?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.config();
    let (stream, failed) = match format {
        SampleFormat::F32 => {
            build_capture_stream::<f32>(&device, config, tx.clone(), stop.clone())?
        }
        SampleFormat::I16 => {
            build_capture_stream::<i16>(&device, config, tx.clone(), stop.clone())?
        }
        SampleFormat::U16 => {
            build_capture_stream::<u16>(&device, config, tx.clone(), stop.clone())?
        }
        SampleFormat::I32 => {
            build_capture_stream::<i32>(&device, config, tx.clone(), stop.clone())?
        }
        SampleFormat::U32 => {
            build_capture_stream::<u32>(&device, config, tx.clone(), stop.clone())?
        }
        SampleFormat::I8 => build_capture_stream::<i8>(&device, config, tx.clone(), stop.clone())?,
        SampleFormat::U8 => build_capture_stream::<u8>(&device, config, tx.clone(), stop.clone())?,
        SampleFormat::F64 => {
            build_capture_stream::<f64>(&device, config, tx.clone(), stop.clone())?
        }
        other => bail!("暂不支持该音频采样格式：{other:?}"),
    };
    stream
        .play()
        .map_err(|error| anyhow!("无法启动系统声音采集：{error}"))?;
    // Clears any previous "unavailable" notice on the controller (and marks
    // audio as available once the loopback stream is actually running).
    notify_audio_status(&tx, true, None);
    state.log(
        "info",
        if mic {
            "已开始向控制端共享麦克风"
        } else {
            "已开始向控制端共享本机系统声音"
        },
    );
    while !stop.load(Ordering::Relaxed)
        && !tx.is_closed()
        && !failed.load(Ordering::Relaxed)
        && direct.as_ref().is_none_or(|link| link.live())
    {
        std::thread::sleep(Duration::from_millis(60));
    }
    drop(stream);
    if failed.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        bail!("系统声音采集流出错中断，正在重试");
    }
    Ok(())
}

/// cpal captures system audio on macOS through CoreAudio process taps, which
/// are only available on macOS 14.2 and later. CoreAudio is weak-linked (see
/// `build.rs`) so older systems can still run the app for screen sharing and
/// audio playback; only host-side capture is skipped there.
#[cfg(target_os = "macos")]
fn loopback_supported_by_os() -> bool {
    let Ok(output) = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.trim().split('.');
    let major: u32 = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    let minor: u32 = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    (major, minor) >= (14, 2)
}

#[cfg(not(target_os = "macos"))]
fn loopback_supported_by_os() -> bool {
    true
}

/// Tells the controller whether this host can share system audio. The tiny
/// JSON text rides the priority audio queue ahead of PCM packets, so the
/// controller can explain "no sound" instead of silently staying silent.
/// Public wrapper so the host session can announce e.g. "系统声音共享已关闭".
pub fn announce_status(tx: &mpsc::Sender<Message>, available: bool, reason: Option<&str>) {
    notify_audio_status(tx, available, reason);
}

fn notify_audio_status(tx: &mpsc::Sender<Message>, available: bool, reason: Option<&str>) {
    let payload = match reason {
        Some(reason) => serde_json::json!({
            "type": "audio_status",
            "available": available,
            "reason": reason,
        }),
        None => serde_json::json!({"type": "audio_status", "available": available}),
    };
    let _ = tx.try_send(Message::Text(payload.to_string().into()));
}

// The local approval UI grants this for one session only. No relay path.
pub fn microphone(state: Arc<HostState>, link: crate::mux::Link, request: String) -> CaptureHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        while !flag.load(Ordering::Acquire) && !link.live() {
            std::thread::sleep(Duration::from_millis(120));
        }
        if flag.load(Ordering::Acquire) {
            return;
        }
        let (tx, mut rx) = mpsc::channel(4);
        let stopped = flag.clone();
        let capture = state.clone();
        let direct = link.clone();
        std::thread::spawn(move || {
            if let Err(e) = run_capture_thread(capture.clone(), tx, stopped, Some(direct)) {
                capture.log("warn", format!("麦克风不可用：{e}"));
            }
        });
        while link.live() && !flag.load(Ordering::Acquire) {
            match rx.blocking_recv() {
                Some(Message::Binary(p)) if p.starts_with(AUDIO_MAGIC) => {
                    let mut data = p.to_vec();
                    data[..4].copy_from_slice(MIC_MAGIC);
                    link.voice(data);
                }
                Some(_) => {}
                None => break,
            }
        }
        flag.store(true, Ordering::Release);
        if let Some(c) = &mut state.runtime.lock().unwrap().connected
            && c.request_id == request
        {
            c.microphone = false;
        }
    });
    CaptureHandle { stop }
}

/// Starts system-audio loopback capture on a dedicated thread. Failures are
/// reported to the host log and to the controller, and never interrupt screen
/// sharing; transient failures (default device changes etc.) are retried.
pub fn spawn_capture(state: Arc<HostState>, tx: mpsc::Sender<Message>) -> CaptureHandle {
    let stop = Arc::new(AtomicBool::new(false));
    if !loopback_supported_by_os() {
        let reason = "被控端系统版本过低，无法采集系统声音（需要 macOS 14.2 或更新版本）";
        notify_audio_status(&tx, false, Some(reason));
        state.log(
            "warn",
            "本机 macOS 版本不支持系统声音回环采集（需要 macOS 14.2 或更新版本），本次会话仅共享画面",
        );
        return CaptureHandle { stop };
    }
    let stop_thread = stop.clone();
    let state_thread = state.clone();
    let spawned = std::thread::Builder::new()
        .name("yuanlian-audio-capture".to_string())
        .spawn(move || {
            // Keep retrying while the session lasts: the default output device
            // may be missing when the session starts, or the stream may be
            // invalidated by a device change / audio service restart. The
            // warning is logged once (and then at most every ~30 seconds) so a
            // permanently unavailable device does not flood the log.
            let mut failures = 0u32;
            while !stop_thread.load(Ordering::Relaxed) && !tx.is_closed() {
                match run_capture_thread(
                    state_thread.clone(),
                    tx.clone(),
                    stop_thread.clone(),
                    None,
                ) {
                    Ok(()) => break,
                    Err(error) => {
                        notify_audio_status(&tx, false, Some(&error.to_string()));
                        if failures == 0 || failures % 15 == 0 {
                            state_thread.log("warn", format!("无法共享系统声音：{error}"));
                        }
                        failures = failures.saturating_add(1);
                    }
                }
                for _ in 0..20 {
                    if stop_thread.load(Ordering::Relaxed) || tx.is_closed() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    if let Err(error) = spawned {
        state.log("warn", format!("无法启动系统声音采集线程：{error}"));
    }
    CaptureHandle { stop }
}

// ---------------------------------------------------------------------------
// Controller side: playback
// ---------------------------------------------------------------------------

struct PlaybackState {
    queue: Arc<Mutex<VecDeque<f32>>>,
    step: f64,
    started: bool,
    prev_l: f32,
    prev_r: f32,
    cur_l: f32,
    cur_r: f32,
    phase: f64,
}

impl PlaybackState {
    fn new(queue: Arc<Mutex<VecDeque<f32>>>, output_rate: u32) -> Self {
        let step = f64::from(AUDIO_SAMPLE_RATE) / f64::from(output_rate.max(1));
        Self {
            queue,
            step,
            started: false,
            prev_l: 0.0,
            prev_r: 0.0,
            cur_l: 0.0,
            cur_r: 0.0,
            phase: 0.0,
        }
    }

    fn next_frame(&mut self) -> Option<(f32, f32)> {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if !self.started {
            if queue.len() < 4 {
                return None;
            }
            let pl = queue.pop_front()?;
            let pr = queue.pop_front()?;
            let cl = queue.pop_front()?;
            let cr = queue.pop_front()?;
            self.prev_l = pl;
            self.prev_r = pr;
            self.cur_l = cl;
            self.cur_r = cr;
            self.phase = 0.0;
            self.started = true;
        }
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.prev_l = self.cur_l;
            self.prev_r = self.cur_r;
            if queue.len() < 2 {
                // The queue ran dry: emit the last held frame once, then reset.
                self.started = false;
                return Some((self.cur_l, self.cur_r));
            }
            self.cur_l = queue.pop_front()?;
            self.cur_r = queue.pop_front()?;
        }
        let t = self.phase as f32;
        let l = self.prev_l + (self.cur_l - self.prev_l) * t;
        let r = self.prev_r + (self.cur_r - self.prev_r) * t;
        self.phase += self.step;
        Some((l, r))
    }
}

fn fill_output<T>(state: &mut PlaybackState, out: &mut [T], channels: usize)
where
    T: SizedSample + FromSample<f32>,
{
    if channels == 0 {
        return;
    }
    for frame in out.chunks_mut(channels) {
        let (l, r) = state.next_frame().unwrap_or((0.0, 0.0));
        if channels == 1 {
            frame[0] = T::from_sample((l + r) * 0.5);
        } else {
            frame[0] = T::from_sample(l);
            frame[1] = T::from_sample(r);
            for extra in &mut frame[2..] {
                *extra = T::from_sample(0.0_f32);
            }
        }
    }
}

fn build_playback_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    queue: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
) -> std::result::Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut player = PlaybackState::new(queue, config.sample_rate);
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| {
                if stop.load(Ordering::Relaxed) {
                    for sample in data.iter_mut() {
                        *sample = T::from_sample(0.0_f32);
                    }
                    return;
                }
                fill_output(&mut player, data, channels);
            },
            |error| eprintln!("[audio] 播放流出错：{error}"),
            None,
        )
        .map_err(|error| format!("无法打开声音播放输出：{error}"))
}

fn run_playback_thread(
    queue: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
) -> std::result::Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "未找到默认声音输出设备".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("无法读取默认播放设备配置：{error}"))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.config();
    let stream = match format {
        SampleFormat::F32 => build_playback_stream::<f32>(&device, config, queue, stop)?,
        SampleFormat::I16 => build_playback_stream::<i16>(&device, config, queue, stop)?,
        SampleFormat::U16 => build_playback_stream::<u16>(&device, config, queue, stop)?,
        SampleFormat::I32 => build_playback_stream::<i32>(&device, config, queue, stop)?,
        SampleFormat::U32 => build_playback_stream::<u32>(&device, config, queue, stop)?,
        SampleFormat::I8 => build_playback_stream::<i8>(&device, config, queue, stop)?,
        SampleFormat::U8 => build_playback_stream::<u8>(&device, config, queue, stop)?,
        SampleFormat::F64 => build_playback_stream::<f64>(&device, config, queue, stop)?,
        other => return Err(format!("暂不支持该播放采样格式：{other:?}")),
    };
    stream
        .play()
        .map_err(|error| format!("无法开始播放系统声音：{error}"))?;
    Ok(stream)
}

/// Plays remote system audio through the local default output device.
pub struct AudioPlayer {
    queue: Arc<Mutex<VecDeque<f32>>>,
    stop: Arc<AtomicBool>,
}

impl AudioPlayer {
    /// Opens the default output device. The caller must keep the returned
    /// value alive for the duration of the session; dropping it stops playback.
    pub fn start() -> std::result::Result<Self, String> {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<std::result::Result<(), String>>();
        let queue_thread = queue.clone();
        let stop_thread = stop.clone();
        #[cfg(target_os = "windows")]
        let spawned = std::thread::Builder::new()
            .name("yuanlian-audio-playback".to_string())
            .spawn(move || {
                // Windows playback path used by v0.6.0 (which worked on real
                // Windows machines): WinMM waveOut first, cpal/WASAPI fallback
                // when waveOut cannot be opened.
                let winmm_error =
                    match winmm::run(queue_thread.clone(), stop_thread.clone(), ready_tx.clone()) {
                        Ok(()) => return,
                        Err(error) => error,
                    };
                if stop_thread.load(Ordering::Relaxed) {
                    return;
                }
                eprintln!("[audio] WinMM 播放不可用（{winmm_error}），尝试 WASAPI 播放");
                match run_playback_thread(queue_thread, stop_thread.clone()) {
                    Ok(stream) => {
                        let _ = ready_tx.send(Ok(()));
                        while !stop_thread.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(60));
                        }
                        drop(stream);
                    }
                    Err(wasapi_error) => {
                        let _ = ready_tx.send(Err(format!("{winmm_error}；{wasapi_error}")));
                    }
                }
            });
        #[cfg(not(target_os = "windows"))]
        let spawned = std::thread::Builder::new()
            .name("yuanlian-audio-playback".to_string())
            .spawn(
                move || match run_playback_thread(queue_thread, stop_thread.clone()) {
                    Ok(stream) => {
                        let _ = ready_tx.send(Ok(()));
                        while !stop_thread.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(60));
                        }
                        drop(stream);
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                },
            );
        if let Err(error) = spawned {
            return Err(format!("无法启动声音播放线程：{error}"));
        }
        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self { queue, stop }),
            Ok(Err(error)) => Err(error),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err("启动声音播放超时".to_string())
            }
        }
    }

    /// Queues one YLA1 packet. Returns false for malformed/non-audio data.
    pub fn push_frame(&self, bytes: &[u8]) -> bool {
        let Some(frame) = parse_audio_frame(bytes) else {
            return false;
        };
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        for chunk in frame.pcm.chunks_exact(4) {
            let l = f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / 32768.0;
            let r = f32::from(i16::from_le_bytes([chunk[2], chunk[3]])) / 32768.0;
            queue.push_back(l);
            queue.push_back(r);
        }
        if queue.len() > MAX_QUEUED_F32 {
            let excess = queue.len() - MAX_QUEUED_F32;
            queue.drain(..excess);
        }
        true
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Windows playback through WinMM `waveOut` instead of WASAPI. The PCM stream
/// is always 48 kHz stereo 16-bit, which every Windows audio device accepts via
/// the system format converter. This avoids silent WASAPI/COM failures on some
/// Windows machines while still keeping cpal for capture and macOS/Linux playback.
#[cfg(target_os = "windows")]
mod winmm {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::ptr;

    type Handle = *mut c_void;
    const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
    const WAVE_FORMAT_PCM: u16 = 1;
    const WHDR_DONE: u32 = 0x0000_0001;
    const CALLBACK_NULL: usize = 0;
    const BUFFER_COUNT: usize = 3;
    /// 20 ms at 48 kHz: keeps latency low while giving WinMM enough slack.
    const FRAMES_PER_BUFFER: usize = 960;

    #[repr(C, packed(1))]
    struct WaveFormatEx {
        format_tag: u16,
        channels: u16,
        samples_per_sec: u32,
        avg_bytes_per_sec: u32,
        block_align: u16,
        bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        dw_loops: u32,
        lp_next: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveOutOpen(
            phwo: *mut Handle,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn waveOutPrepareHeader(hwo: Handle, pwhdr: *mut WaveHdr, cbwhdr: u32) -> u32;
        fn waveOutWrite(hwo: Handle, pwhdr: *mut WaveHdr, cbwhdr: u32) -> u32;
        fn waveOutReset(hwo: Handle) -> u32;
        fn waveOutUnprepareHeader(hwo: Handle, pwhdr: *mut WaveHdr, cbwhdr: u32) -> u32;
        fn waveOutClose(hwo: Handle) -> u32;
    }

    fn error_text(code: u32) -> &'static str {
        match code {
            2 => "音频设备无效",
            4 => "音频设备已被占用",
            5 => "音频句柄无效",
            6 => "音频设备不支持该格式",
            7 => "内存不足",
            8 => "没有可用的音频输出设备",
            32 => "音频驱动未安装",
            _ => "WinMM 播放失败",
        }
    }

    struct Buffer {
        samples: Vec<i16>,
        hdr: Box<WaveHdr>,
        in_flight: bool,
    }

    impl Buffer {
        fn new() -> Self {
            let samples = vec![0i16; FRAMES_PER_BUFFER * 2];
            let hdr = Box::new(WaveHdr {
                lp_data: samples.as_ptr() as *mut u8,
                dw_buffer_length: (samples.len() * std::mem::size_of::<i16>()) as u32,
                dw_bytes_recorded: 0,
                dw_user: 0,
                dw_flags: 0,
                dw_loops: 0,
                lp_next: ptr::null_mut(),
                reserved: 0,
            });
            Self {
                samples,
                hdr,
                in_flight: false,
            }
        }
    }

    pub(super) fn run(
        queue: Arc<Mutex<VecDeque<f32>>>,
        stop: Arc<AtomicBool>,
        ready_tx: std::sync::mpsc::Sender<std::result::Result<(), String>>,
    ) -> std::result::Result<(), String> {
        let mut ready_sent = false;
        let result = run_inner(queue, stop, &mut ready_sent, &ready_tx);
        if let Err(error) = result {
            if !ready_sent {
                // The caller may fall back to WASAPI; do not report failure yet.
                return Err(error);
            }
            eprintln!("[audio] WinMM 声音播放中断：{error}");
            return Err(error);
        }
        Ok(())
    }

    fn run_inner(
        queue: Arc<Mutex<VecDeque<f32>>>,
        stop: Arc<AtomicBool>,
        ready_sent: &mut bool,
        ready_tx: &std::sync::mpsc::Sender<std::result::Result<(), String>>,
    ) -> std::result::Result<(), String> {
        let format = WaveFormatEx {
            format_tag: WAVE_FORMAT_PCM,
            channels: 2,
            samples_per_sec: AUDIO_SAMPLE_RATE,
            avg_bytes_per_sec: AUDIO_SAMPLE_RATE * 4,
            block_align: 4,
            bits_per_sample: 16,
            cb_size: 0,
        };
        let mut handle: Handle = ptr::null_mut();
        let opened = unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, CALLBACK_NULL, 0, 0) };
        if opened != 0 {
            return Err(format!(
                "无法打开 Windows 声音输出：{}（{opened}）",
                error_text(opened)
            ));
        }

        let mut buffers: Vec<Buffer> = (0..BUFFER_COUNT).map(|_| Buffer::new()).collect();
        let header_size = std::mem::size_of::<WaveHdr>() as u32;
        for buffer in buffers.iter_mut() {
            let prepared =
                unsafe { waveOutPrepareHeader(handle, buffer.hdr.as_mut(), header_size) };
            if prepared != 0 {
                cleanup(handle, &mut buffers[..]);
                return Err(format!(
                    "准备 Windows 声音缓冲区失败：{}（{prepared}）",
                    error_text(prepared)
                ));
            }
        }
        *ready_sent = true;
        let _ = ready_tx.send(Ok(()));

        let mut state = PlaybackState::new(queue, AUDIO_SAMPLE_RATE);
        let mut result = Ok(());
        while !stop.load(Ordering::Relaxed) {
            let mut wrote_any = false;
            for buffer in buffers.iter_mut() {
                if buffer.in_flight {
                    if buffer.hdr.dw_flags & WHDR_DONE == 0 {
                        continue;
                    }
                    buffer.in_flight = false;
                }
                for frame in 0..FRAMES_PER_BUFFER {
                    let (l, r) = state.next_frame().unwrap_or((0.0, 0.0));
                    buffer.samples[frame * 2] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                    buffer.samples[frame * 2 + 1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
                let written = unsafe { waveOutWrite(handle, buffer.hdr.as_mut(), header_size) };
                if written != 0 {
                    result = Err(format!(
                        "向 Windows 声音设备写入失败：{}（{written}）",
                        error_text(written)
                    ));
                    break;
                }
                buffer.in_flight = true;
                wrote_any = true;
            }
            if result.is_err() {
                break;
            }
            if !wrote_any {
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        cleanup(handle, &mut buffers);
        result
    }

    fn cleanup(handle: Handle, buffers: &mut [Buffer]) {
        unsafe {
            waveOutReset(handle);
            let header_size = std::mem::size_of::<WaveHdr>() as u32;
            for buffer in buffers.iter_mut() {
                if buffer.hdr.dw_flags != 0 {
                    waveOutUnprepareHeader(handle, buffer.hdr.as_mut(), header_size);
                }
            }
            waveOutClose(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_frame_roundtrip_and_validation() {
        let pcm: Vec<i16> = (0..AUDIO_CHUNK_I16)
            .map(|i| (i as i16).wrapping_mul(31))
            .collect();
        let bytes = build_audio_frame(7, &pcm);
        assert_eq!(&bytes[..4], b"YLA1");
        assert_eq!(u32::from_be_bytes(bytes[4..8].try_into().unwrap()), 7);
        let frame = parse_audio_frame(&bytes).unwrap();
        assert_eq!(frame.pcm.len(), AUDIO_CHUNK_I16 * 2);
        assert_eq!(i16::from_le_bytes([frame.pcm[0], frame.pcm[1]]), 0);
        let second = i16::from_le_bytes([frame.pcm[2], frame.pcm[3]]);
        assert_eq!(second, 31);

        assert!(parse_audio_frame(b"YLA1").is_none());
        assert!(parse_audio_frame(&bytes[..AUDIO_HEADER_LEN]).is_none());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(parse_audio_frame(&bad_magic).is_none());
        let mut bad_rate = bytes.clone();
        bad_rate[8..12].copy_from_slice(&44_100u32.to_be_bytes());
        assert!(parse_audio_frame(&bad_rate).is_none());
        // Truncated PCM (not a multiple of 4 bytes per stereo frame).
        assert!(parse_audio_frame(&bytes[..bytes.len() - 1]).is_none());
    }

    #[test]
    fn resampler_preserves_48k_and_upsamples_24k() {
        let mut direct = StereoResampler::new(48_000);
        let mut out = Vec::new();
        for i in 0..10 {
            direct.push(i as f32, -(i as f32), &mut out);
        }
        // First frame primes the interpolator, then each frame yields one output frame.
        assert_eq!(out.len(), 18);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[1], 0.0);
        assert_eq!(out[2], 1.0);
        assert_eq!(out[3], -1.0);

        let mut up = StereoResampler::new(24_000);
        let mut out = Vec::new();
        for i in 0..10 {
            up.push(i as f32, 0.0, &mut out);
        }
        // 24k -> 48k produces roughly two output frames per input frame
        // (9 interpolated frames after priming = 18 stereo floats).
        assert_eq!(out.len(), 36);
        assert_eq!(out[0], 0.0);
        assert!((out[2] - 0.5).abs() < 1e-6);
        assert!((out[4] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn playback_state_interpolates_and_goes_silent_when_empty() {
        let queue = Arc::new(Mutex::new(VecDeque::from(vec![
            0.0, 0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0,
        ])));
        let mut state = PlaybackState::new(queue, 48_000);
        let first = state.next_frame().unwrap();
        assert_eq!(first, (0.0, 0.0));
        let second = state.next_frame().unwrap();
        assert_eq!(second, (1.0, -1.0));
        let third = state.next_frame().unwrap();
        assert_eq!(third, (2.0, -2.0));
        let fourth = state.next_frame().unwrap();
        assert_eq!(fourth, (3.0, -3.0));
        // Only one frame (2 floats) left: not enough to advance, so silence.
        assert!(state.next_frame().is_none());
    }

    /// Real hardware smoke test: plays a 440 Hz tone through the default
    /// output device while capturing the same device's loopback stream, then
    /// checks that non-silent YLA1 packets come out of `spawn_capture`.
    /// Run explicitly with: cargo test real_loopback -- --ignored --nocapture
    #[test]
    #[ignore = "requires a real audio output device"]
    fn real_loopback_capture_hears_played_tone() {
        use crate::host_config::Config;
        use crate::host_state::Runtime;
        use std::sync::Mutex;
        use std::time::Instant;

        let (host_tx, _host_rx) = mpsc::channel(1);
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (reconnect_tx, _reconnect_rx) = tokio::sync::watch::channel(0u64);
        let state = Arc::new(HostState {
            config_path: std::path::PathBuf::from("/tmp/yuanlian-audio-test/config.json"),
            config: Mutex::new(Config::default()),
            runtime: Mutex::new(Runtime::new("test".to_string())),
            host_tx,
            input_tx,
            reconnect_tx,
            history: Arc::new(crate::history::HistoryStore::load(
                std::path::PathBuf::from("/tmp/yuanlian-audio-test/history.json"),
            )),
            terminals: Default::default(),
            save_lock: Mutex::new(()),
        });

        let (tx, mut rx) = mpsc::channel::<Message>(64);
        let capture = spawn_capture(state, tx);
        // Give the loopback stream time to start before making sound.
        std::thread::sleep(Duration::from_millis(250));

        let player = match AudioPlayer::start() {
            Ok(player) => player,
            Err(error) => {
                capture.stop();
                panic!("cannot start playback: {error}");
            }
        };
        let pcm: Vec<i16> = (0..AUDIO_CHUNK_I16)
            .map(|i| {
                let n = i / 2;
                let phase = (n as f32) * 440.0 * std::f32::consts::TAU / AUDIO_SAMPLE_RATE as f32;
                (phase.sin() * 0.3 * 32767.0) as i16
            })
            .collect();
        let producer = std::thread::spawn(move || {
            for seq in 0..30u32 {
                player.push_frame(&build_audio_frame(seq, &pcm));
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(120));
        });

        let mut frames = 0usize;
        let mut peak = 0f32;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && frames < 40 {
            match rx.try_recv() {
                Ok(Message::Binary(bytes)) => {
                    if let Some(frame) = parse_audio_frame(&bytes) {
                        frames += 1;
                        for pair in frame.pcm.chunks_exact(4) {
                            let l = i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0;
                            let r = i16::from_le_bytes([pair[2], pair[3]]) as f32 / 32768.0;
                            peak = peak.max(l.abs()).max(r.abs());
                        }
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
        producer.join().unwrap();
        capture.stop();
        assert!(frames >= 5, "expected loopback audio frames, got {frames}");
        assert!(peak > 0.02, "loopback captured only silence (peak={peak})");
        eprintln!("[audio-test] frames={frames} peak={peak:.3}");
    }

    #[test]
    fn playback_state_resamples_to_44k() {
        let mut samples = Vec::new();
        for i in 0..2000 {
            let v = (i as f32 * 0.05).sin();
            samples.push(v);
            samples.push(v);
        }
        let queue = Arc::new(Mutex::new(VecDeque::from(samples)));
        let mut state = PlaybackState::new(queue, 44_100);
        let mut produced = 0;
        let mut sum = 0.0f32;
        while let Some((l, r)) = state.next_frame() {
            assert!((l - r).abs() < 1e-9);
            sum += l;
            produced += 1;
        }
        // 2000 input frames at 48k -> ~1837 output frames at 44.1k (minus priming).
        assert!(produced > 1700 && produced < 1950, "produced={produced}");
        assert!(sum.is_finite());
    }
}
