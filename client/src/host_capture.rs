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

pub fn capture_frame(monitor: &Monitor, max_width: u32, quality: u8) -> Result<CapturedFrame> {
    let rgba = monitor.capture_image().map_err(|e| anyhow!("{e}"))?;
    let (src_w, src_h) = rgba.dimensions();
    if src_w == 0 || src_h == 0 {
        bail!("屏幕捕获返回了空图像");
    }

    let max_width = max_width.clamp(640, 3840);
    let scale = (f64::from(max_width) / f64::from(src_w)).min(1.0);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(1);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(1);

    let rgb = if dst_w != src_w || dst_h != src_h {
        let resized = image::imageops::resize(&rgba, dst_w, dst_h, FilterType::Triangle);
        image::DynamicImage::ImageRgba8(resized).to_rgb8()
    } else {
        image::DynamicImage::ImageRgba8(rgba).to_rgb8()
    };

    let mut jpeg = Vec::with_capacity((dst_w as usize * dst_h as usize / 8).max(4096));
    let encoder = Encoder::new(&mut jpeg, quality.clamp(30, 95));
    encoder.encode(rgb.as_raw(), dst_w as u16, dst_h as u16, ColorType::Rgb)?;

    Ok(CapturedFrame { width: dst_w, height: dst_h, jpeg })
}

/// Continuously captures the selected display, encodes JPEG frames and pushes
/// them into the WebSocket writer queue. Runs until the session task is
/// aborted; a stop flag then lets the long-lived capture thread exit.
pub async fn run_capture(
    state: Arc<HostState>,
    tx: mpsc::Sender<Message>,
    monitor_rx: tokio::sync::watch::Receiver<Option<usize>>,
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
    let _ = tokio::task::spawn_blocking(move || capture_loop(state, tx, stop, monitor_rx)).await;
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
) {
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

    while !stop.load(Ordering::Relaxed) && !tx.is_closed() {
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
        let (fps, max_width, quality) = state.capture_params();
        let frame_started = Instant::now();

        match capture_frame(&monitor, max_width, quality) {
            Ok(frame) => {
                if consecutive_failures > 0 {
                    state.log("info", "屏幕捕获已恢复");
                }
                consecutive_failures = 0;
                let bytes = build_frame(frame.width, frame.height, seq, &frame.jpeg);
                seq = seq.wrapping_add(1);
                let len = bytes.len();
                match tx.try_send(Message::Binary(bytes.into())) {
                    Ok(()) => state.record_frame(len),
                    Err(TrySendError::Full(_)) => { /* drop frame under backpressure */ }
                    Err(TrySendError::Closed(_)) => break,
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
                sleep_interruptible(Duration::from_millis(800), &stop);
            }
        }
    }
}
