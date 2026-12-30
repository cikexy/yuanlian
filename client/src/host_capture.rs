use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use image::imageops::FilterType;
use jpeg_encoder::{ColorType, Encoder};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_tungstenite::tungstenite::Message;
use xcap::Monitor;

use crate::host_input::InputCmd;
use crate::host_protocol::{MonitorRect, build_frame};
use crate::host_state::HostState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub primary: bool,
    pub scale_factor: f32,
}

pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

pub fn list_monitors() -> std::result::Result<Vec<MonitorInfo>, String> {
    let monitors = Monitor::all().map_err(|e| format!("无法枚举显示器：{e}"))?;
    let mut out = Vec::with_capacity(monitors.len());
    for (index, monitor) in monitors.iter().enumerate() {
        let name = monitor
            .name()
            .or_else(|_| monitor.friendly_name())
            .unwrap_or_else(|_| format!("显示器 {}", index + 1));
        out.push(MonitorInfo {
            index,
            name: name.trim().to_string(),
            width: monitor.width().unwrap_or(0),
            height: monitor.height().unwrap_or(0),
            x: monitor.x().unwrap_or(0),
            y: monitor.y().unwrap_or(0),
            primary: monitor.is_primary().unwrap_or(false),
            scale_factor: monitor.scale_factor().unwrap_or(1.0),
        });
    }
    Ok(out)
}

pub fn resolve_monitor(selected: Option<usize>) -> Result<(Monitor, MonitorRect)> {
    let monitors = Monitor::all().map_err(|e| anyhow!("无法枚举显示器：{e}"))?;
    if monitors.is_empty() {
        bail!("没有检测到可捕获的显示器");
    }
    let primary_index = monitors.iter().position(|m| m.is_primary().unwrap_or(false));
    let index = selected.filter(|index| *index < monitors.len()).or(primary_index).unwrap_or(0);
    let monitor = monitors[index].clone();
    let rect = MonitorRect {
        x: monitor.x().map_err(|e| anyhow!("{e}"))?,
        y: monitor.y().map_err(|e| anyhow!("{e}"))?,
        width: monitor.width().map_err(|e| anyhow!("{e}"))?,
        height: monitor.height().map_err(|e| anyhow!("{e}"))?,
    };
    if rect.width == 0 || rect.height == 0 {
        bail!("显示器尺寸无效");
    }
    Ok((monitor, rect))
}

pub fn resolve_geometry(selected: Option<usize>) -> std::result::Result<MonitorRect, String> {
    resolve_monitor(selected).map(|(_, rect)| rect).map_err(|e| e.to_string())
}

// Keep the first intermediate preview cheap on high-DPI displays. Later
// frames use the negotiated resolution and full-quality filter.
pub(crate) fn preview(image: &image::RgbaImage, max_width: u32, quality: u8) -> Result<CapturedFrame> {
    let (w,h)=image.dimensions();
    let width=max_width.clamp(640,1280);
    if w<=width || h==0 {return encode_capture(image,width,quality.min(60));}
    let height=(u64::from(h)*u64::from(width)/u64::from(w)).max(1) as u32;
    let small=image::RgbaImage::from_fn(width,height,|x,y|{
        let sx=(u64::from(x)*u64::from(w)/u64::from(width)) as u32;
        let sy=(u64::from(y)*u64::from(h)/u64::from(height)) as u32;
        *image.get_pixel(sx,sy)
    });
    encode_capture(&small,width,quality.min(60))
}

pub(crate) fn encode_capture(rgba: &image::RgbaImage, max_width: u32, quality: u8) -> Result<CapturedFrame> {
    let (src_w, src_h) = rgba.dimensions();
    if src_w == 0 || src_h == 0 {
        bail!("屏幕捕获返回了空图像");
    }

    let max_width = max_width.clamp(640, 3840);
    let scale = (f64::from(max_width) / f64::from(src_w)).min(1.0);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(1);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(1);

    let resized;
    let pixels = if dst_w != src_w || dst_h != src_h {
        resized = image::imageops::resize(rgba, dst_w, dst_h, FilterType::Triangle);
        &resized
    } else {
        rgba
    };

    let mut jpeg = Vec::with_capacity((dst_w as usize * dst_h as usize / 8).max(4096));
    let encoder = Encoder::new(&mut jpeg, quality.clamp(30, 95));
    encoder.encode(pixels.as_raw(), dst_w as u16, dst_h as u16, ColorType::Rgba)?;

    Ok(CapturedFrame { width: dst_w, height: dst_h, jpeg })
}

#[cfg(test)]
mod performance_checks {
    use super::*;

    #[test]
    fn initial_preview_bounds_size_and_preserves_aspect() {
        let src=image::RgbaImage::new(1600,900);
        let frame=preview(&src,1920,75).unwrap();
        assert_eq!((frame.width,frame.height),(1280,720));
        let frame=preview(&src,960,75).unwrap();
        assert_eq!((frame.width,frame.height),(960,540));
    }

    #[test]
    #[ignore = "manual codec timing comparison; excludes capture and network"]
    fn codec_timing() {
        for (width, height) in [(1920, 1080), (3840, 2160)] {
            let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
                image::Rgba([(x % 251) as u8, (y % 251) as u8, ((x ^ y) % 251) as u8, 255])
            });
            let mut encode_ms = 0.0;
            let mut decode_ms = 0.0;
            let mut size = 0;
            for _ in 0..3 {
                let input = pixels.clone();
                let start = Instant::now();
                let frame = encode_capture(&input, width, 82).unwrap();
                encode_ms += start.elapsed().as_secs_f64() * 1000.0;
                size = frame.jpeg.len();
                let start = Instant::now();
                let decoded = image::load_from_memory_with_format(&frame.jpeg, image::ImageFormat::Jpeg).unwrap().to_rgba8();
                decode_ms += start.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(decoded.dimensions(), (width, height));
            }
            println!("{width}x{height}: encode {:.1} ms, decode {:.1} ms, JPEG {size} bytes (3-frame mean)", encode_ms / 3.0, decode_ms / 3.0);
        }
    }
}

/// Continuously captures the selected display, encodes JPEG frames and pushes
/// them into the WebSocket writer queue. Runs until the session task is
/// aborted; a stop flag then lets the long-lived capture thread exit.
pub async fn run_capture(
    state: Arc<HostState>,
    tx: mpsc::Sender<Message>,
    monitor_rx: tokio::sync::watch::Receiver<Option<usize>>,
    visible: Arc<AtomicBool>,
    offer: crate::lan::Host,
    relay_native: Arc<AtomicBool>,
    codecs: Arc<std::sync::atomic::AtomicU32>,
    p2p: Option<crate::p2p::Attempt>,
    link: crate::mux::Link,
) {
    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let _guard = StopOnDrop(stop.clone());
    // A single long-lived blocking thread owns xcap::Monitor (not Send on
    // Windows) and avoids per-frame spawn_blocking overhead at 60–120 fps.
    let direct = tokio::sync::watch::Sender::new(None);
    let (route, native_rx) = tokio::sync::watch::channel(None);
    let control = offer.control.clone();
    let request = offer.request.clone();
    let report = move |reason: &str, target: Option<(u32, u32)>| {
        let status = serde_json::json!({
            "type": "video_status", "requestId": request,
            "version": env!("CARGO_PKG_VERSION"), "reason": reason,
            "targetFps": target.map(|v| v.0), "targetBps": target.map(|v| v.1),
        });
        let message=Message::Text(status.to_string().into());
        if reason=="desktop_resumed" {
            // Only the capture thread sends this transition. Retry if the control
            // queue is temporarily full so JPEG sessions don't retain the pause.
            let mut msg=message;
            for _ in 0..50 {
                match control.try_send(msg){
                    Err(TrySendError::Full(m))=>msg=m,
                    _=>return,
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }else{
            let _=control.try_send(message);
        }
    };
    report("starting", None);
    #[cfg(test)]
    if state.config_snapshot().name=="loopback-video-test" && std::env::var_os("YUANLIAN_TEST_LAN").is_none() {
        // Exercise the encrypted relay only. Do not open a LAN listener.
        let _=tokio::task::spawn_blocking(move || capture_loop(state,tx,stop,monitor_rx,visible,direct,
            crate::native::Pipeline::new(native_rx,relay_native,codecs),report)).await;
        return;
    }
    // A peer without native video still gets JPEG, files and controls over QUIC.
    // Never switch its capture pipeline to a codec it did not negotiate.
    let route = if relay_native.load(Ordering::Acquire) { route }
        else { tokio::sync::watch::Sender::new(None) };
    let connection = offer.serve(direct.clone(), state.clone(), route, p2p, link);
    let mut capture = tokio::task::spawn_blocking(move || capture_loop(state, tx, stop, monitor_rx, visible, direct, crate::native::Pipeline::new(native_rx, relay_native, codecs), report));
    tokio::select! {
        _ = &mut capture => {}
        _ = connection => { let _ = capture.await; }
    }
}

fn sleep_interruptible(duration: Duration, stop: &AtomicBool) {
    let deadline = Instant::now() + duration;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline - now;
        // Short slices keep session end responsive even at low frame rates.
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn capture_loop(
    state: Arc<HostState>,
    tx: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    mut monitor_rx: tokio::sync::watch::Receiver<Option<usize>>,
    visible: Arc<AtomicBool>,
    direct: crate::lan::Frames,
    mut pipeline: crate::native::Pipeline,
    report: impl Fn(&str, Option<(u32, u32)>),
) {
    let mut guard=crate::desktop_guard::Guard::default();
    let mut paused=false;
    let mut last_notice=Instant::now();
    while !guard.ready(){
        if stop.load(Ordering::Relaxed)||tx.is_closed(){return;}
        if !paused || last_notice.elapsed()>=Duration::from_secs(1){
            report("desktop_paused",None);
            last_notice=Instant::now();
            paused=true;
        }
        sleep_interruptible(Duration::from_millis(160),&stop);
    }
    let selected = state.config_snapshot().monitor;
    let mut monitor = match resolve_monitor(selected) {
        Ok((monitor, _)) => monitor,
        Err(error) => {
            state.log("warn", format!("无法开始屏幕捕获：{error}"));
            return;
        }
    };
    let _ = monitor_rx.borrow_and_update();

    let mut seq: u32 = 0;
    let mut consecutive_failures: u32 = 0;
    let mut last_target = None;

    while !stop.load(Ordering::Relaxed) && !tx.is_closed() {
        if !guard.ready() {
            if !paused {
                pipeline.suspend();
                let _=direct.send(None);
                let _=state.input_tx.send(InputCmd::ReleaseAll);
                state.log("info","交互桌面不可用，已暂停画面和键鼠");
            }
            if !paused || last_notice.elapsed()>=Duration::from_secs(1){
                report("desktop_paused",None);
                last_notice=Instant::now();
            }
            paused=true;
            sleep_interruptible(Duration::from_millis(160),&stop);
            continue;
        }
        if paused {
            let selection=*monitor_rx.borrow_and_update();
            let Ok((next,rect))=resolve_monitor(selection) else {
                sleep_interruptible(Duration::from_millis(250),&stop);
                continue;
            };
            monitor=next;
            let _=state.input_tx.send(InputCmd::SetGeometry(Some(rect)));
            paused=false;
            seq=0;
            consecutive_failures=0;
            last_target=None;
            report("desktop_resumed",None);
            state.log("info","交互桌面已恢复，重新开始采集");
        }
        if !visible.load(Ordering::Relaxed) {
            sleep_interruptible(Duration::from_millis(80), &stop);
            continue;
        }
        // The viewer's 控制中心 can ask the host to switch to the next display.
        if monitor_rx.has_changed().unwrap_or(false) {
            let selection = *monitor_rx.borrow_and_update();
            match resolve_monitor(selection) {
                Ok((next_monitor, rect)) => {
                    monitor = next_monitor;
                    let _ = state.input_tx.send(InputCmd::SetGeometry(Some(rect)));
                    state.log("info", "已按控制中心请求切换共享显示器");
                }
                Err(error) => state.log("warn", format!("切换共享显示器失败：{error}")),
            }
        }
        let (fps, max_width, quality, capture_cursor) = state.capture_params();
        let frame_started = Instant::now();

        // Deliver a compatible preview before opening a hardware session.
        if seq != 0 || consecutive_failures > 0 {
            if let Ok(display) = monitor.id() {
                let settings = crate::native::Settings {
                    display, width: max_width, quality, fps,
                    capture_cursor: cfg!(target_os = "macos") && capture_cursor,
                };
                match pipeline.capture(settings, !direct.is_closed(), &tx,
                    |n| state.record_frame(n)) {
                    Ok(true) => {
                        let target = pipeline.target();
                        if target != last_target {
                            report("rate", target);
                            last_target = target;
                        }
                        let limit = target.map_or(fps, |v| v.0);
                        // At full rate SCK itself paces capture. Under pressure,
                        // let it replace stale surfaces before encoding again.
                        if !cfg!(target_os = "macos") || limit < fps {
                            let wait = Duration::from_secs_f64(1.0 / limit as f64).saturating_sub(frame_started.elapsed());
                            sleep_interruptible(wait, &stop);
                        }
                        continue;
                    }
                    Err(e) => {
                        last_target = None;
                        report(crate::native::failure_code(&e), None);
                        state.log("warn", format!("原生视频已回退：{e}"));
                    }
                    Ok(false) => {}
                }
            }
        }
        let captured = monitor.capture_image().map_err(|e| anyhow!("{e}")).and_then(|pixels| {
            // A subscriber exists only after the authenticated connection is ready.
            // Dropping it immediately returns capture to the normal relay path.
            if seq == 0 && consecutive_failures == 0 {
                return preview(&pixels,max_width,quality).map(Some);
            }
            if !direct.is_closed() {
                let raw = crate::lan::Raw { pixels, max_width, quality, fps };
                let _ = direct.send(Some(Arc::new(raw)));
                return Ok(None);
            }
            encode_capture(&pixels, max_width, quality).map(Some)
        });
        match captured {
            Ok(frame) => {
                if consecutive_failures > 0 {
                    state.log("info", "屏幕捕获已恢复");
                }
                consecutive_failures = 0;
                if let Some(frame) = frame {
                    let bytes = build_frame(frame.width, frame.height, seq, &frame.jpeg);
                    seq = seq.wrapping_add(1);
                    let len = bytes.len();
                    match tx.try_send(Message::Binary(bytes.into())) {
                        Ok(()) => state.record_frame(len),
                        Err(TrySendError::Full(_)) => {}
                        Err(TrySendError::Closed(_)) => break,
                    }
                }
                let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
                let elapsed = frame_started.elapsed();
                if elapsed < interval {
                    sleep_interruptible(interval - elapsed, &stop);
                }
            }
            Err(error) => {
                consecutive_failures = consecutive_failures.saturating_add(1);
                if consecutive_failures == 1 || consecutive_failures % 100 == 0 {
                    state.log(
                        "warn",
                        format!("屏幕捕获失败（第 {consecutive_failures} 次）：{error}。请检查屏幕录制权限。"),
                    );
                }
                sleep_interruptible(Duration::from_millis(if seq==0 && consecutive_failures==1 {16} else {800}), &stop);
            }
        }
    }
}
