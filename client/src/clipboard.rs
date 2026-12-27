//! Clipboard synchronization during a remote session: plain text and screenshots/images.
//!
//! One background thread per session owns an `arboard::Clipboard`. Text is
//! polled quickly (80 ms) and images more slowly (700 ms, since reading a full
//! RGBA image on every tick is expensive). Echo loops are avoided by remembering
//! the last text/image seen or written; content written from the remote side
//! never gets sent back.

use std::borrow::Cow;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arboard::{Clipboard, ImageData};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use serde_json::json;
use tokio::sync::mpsc as tokio_mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::host_state::HostState;

/// Maximum clipboard text length in characters, matching the relay limit.
pub const MAX_CLIPBOARD_CHARS: usize = 32 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(80);
const IMAGE_POLL_INTERVAL: Duration = Duration::from_millis(700);

/// Binary clipboard image frame: `[4B "YLI1"][u32 BE width][u32 BE height][PNG bytes...]`.
pub const IMAGE_MAGIC: &[u8; 4] = b"YLI1";
pub const MAX_IMAGE_DIMENSION: u32 = 8192;
pub const MAX_IMAGE_PIXELS: u64 = 16_777_216;
/// Keep frames comfortably below the relay's 32 MB WebSocket ceiling.
pub const MAX_IMAGE_FRAME_BYTES: usize = 24 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels, row-major.
    pub rgba: Vec<u8>,
}

impl ClipboardImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let pixels = u64::from(width) * u64::from(height);
        if width == 0
            || height == 0
            || width > MAX_IMAGE_DIMENSION
            || height > MAX_IMAGE_DIMENSION
            || pixels > MAX_IMAGE_PIXELS
            || rgba.len() as u64 != pixels * 4
        {
            return None;
        }
        Some(Self { width, height, rgba })
    }

    /// FNV-1a digest used only to detect a changed clipboard image without
    /// re-encoding or sending it again.
    pub fn digest(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self.width.to_le_bytes().into_iter().chain(self.height.to_le_bytes()).chain(self.rgba.iter().copied()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
}

/// Encodes an RGBA image as a YLI1 PNG frame. Returns `None` when the image is
/// too large or PNG encoding fails.
pub fn build_image_frame(image: &ClipboardImage) -> Option<Vec<u8>> {
    let valid = ClipboardImage::new(image.width, image.height, image.rgba.clone())?;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&valid.rgba, valid.width, valid.height, ExtendedColorType::Rgba8)
        .ok()?;
    if png.is_empty() || png.len() + 12 > MAX_IMAGE_FRAME_BYTES {
        return None;
    }
    let mut frame = Vec::with_capacity(12 + png.len());
    frame.extend_from_slice(IMAGE_MAGIC);
    frame.extend_from_slice(&valid.width.to_be_bytes());
    frame.extend_from_slice(&valid.height.to_be_bytes());
    frame.extend_from_slice(&png);
    Some(frame)
}

/// Validates and decodes a YLI1 clipboard image frame.
pub fn parse_image_frame(bytes: &[u8]) -> Option<ClipboardImage> {
    if bytes.len() <= 12 || bytes.len() > MAX_IMAGE_FRAME_BYTES || &bytes[..4] != IMAGE_MAGIC {
        return None;
    }
    let width = u32::from_be_bytes(bytes[4..8].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
        || pixels > MAX_IMAGE_PIXELS
    {
        return None;
    }
    let decoded = image::load_from_memory_with_format(&bytes[12..], image::ImageFormat::Png).ok()?;
    let rgba = decoded.to_rgba8();
    if rgba.width() != width || rgba.height() != height {
        return None;
    }
    ClipboardImage::new(width, height, rgba.into_raw())
}

/// Validates text arriving from the remote side or before sending.
pub fn sanitize_clipboard_text(input: &str) -> Option<&str> {
    if input.is_empty() || input.contains('\0') || input.chars().count() > MAX_CLIPBOARD_CHARS {
        None
    } else {
        Some(input)
    }
}

pub fn clipboard_message(text: &str) -> String {
    json!({ "type": "clipboard", "text": text }).to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardPayload {
    Text(String),
    Image(ClipboardImage),
}

pub struct Write {
    pub payload: ClipboardPayload,
    pub completed: Option<tokio::sync::oneshot::Sender<bool>>,
}

impl From<String> for Write {
    fn from(text: String) -> Self {
        Self { payload: ClipboardPayload::Text(text), completed: None }
    }
}

impl From<ClipboardImage> for Write {
    fn from(image: ClipboardImage) -> Self {
        Self { payload: ClipboardPayload::Image(image), completed: None }
    }
}

/// Queues a remote clipboard value and waits until the worker has written it,
/// so a following paste keystroke is not processed before the data is ready.
pub async fn apply_payload_before_input(tx: &std::sync::mpsc::Sender<Write>, payload: ClipboardPayload) -> bool {
    let (done, result) = tokio::sync::oneshot::channel();
    tx.send(Write { payload, completed: Some(done) }).is_ok()
        && matches!(tokio::time::timeout(Duration::from_millis(500), result).await, Ok(Ok(true)))
}

pub async fn apply_before_input(tx: &std::sync::mpsc::Sender<Write>, text: String) -> bool {
    apply_payload_before_input(tx, ClipboardPayload::Text(text)).await
}

fn read_local_text(clipboard: &mut Clipboard) -> Option<String> {
    match clipboard.get_text() {
        Ok(text) if sanitize_clipboard_text(&text).is_some() => Some(text.replace("\r\n", "\n")),
        _ => None,
    }
}

fn read_local_image(clipboard: &mut Clipboard) -> Option<ClipboardImage> {
    let image = clipboard.get_image().ok()?;
    let width = u32::try_from(image.width).ok()?;
    let height = u32::try_from(image.height).ok()?;
    ClipboardImage::new(width, height, image.bytes.into_owned())
}

fn write_text_with_retry(
    clipboard: &mut Clipboard,
    remote: &str,
    completed: &Option<tokio::sync::oneshot::Sender<bool>>,
) -> bool {
    // Another application may have changed the clipboard since our last poll.
    let mut applied = read_local_text(clipboard).as_deref() == Some(remote);
    for delay in [0u64, 10, 30, 60] {
        if applied || completed.as_ref().is_some_and(|c| c.is_closed()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
        applied = clipboard.set_text(remote.to_string()).is_ok();
    }
    applied
}

fn write_image_with_retry(
    clipboard: &mut Clipboard,
    image: &ClipboardImage,
    completed: &Option<tokio::sync::oneshot::Sender<bool>>,
) -> bool {
    let mut applied = false;
    for delay in [0u64, 10, 30, 60] {
        if applied || completed.as_ref().is_some_and(|c| c.is_closed()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
        applied = clipboard
            .set_image(ImageData {
                width: image.width as usize,
                height: image.height as usize,
                bytes: Cow::Borrowed(&image.rgba),
            })
            .is_ok();
    }
    applied
}

fn payload_to_message(payload: ClipboardPayload) -> Result<Message, String> {
    match payload {
        ClipboardPayload::Text(text) => Ok(Message::Text(clipboard_message(&text).into())),
        ClipboardPayload::Image(image) => build_image_frame(&image)
            .map(|frame| Message::Binary(frame.into()))
            .ok_or_else(|| "截图过大或编码失败，未发送图片剪贴板".to_string()),
    }
}

/// Reads the local clipboard image right now (used when the user presses paste
/// with an image on the clipboard) and encodes it as a YLI1 frame.
pub fn local_image_frame() -> Option<Vec<u8>> {
    let mut clipboard = Clipboard::new().ok()?;
    let image = read_local_image(&mut clipboard)?;
    build_image_frame(&image)
}

/// Spawns the clipboard worker for a session.
///
/// * `commands` receives remote text/images that should be placed on the local clipboard.
/// * `on_local_change` is called whenever the local clipboard changes to new
///   content that did not originate from `commands`.
/// * Dropping the command sender ends the worker (at the next timeout tick).
pub type ClipboardLease = (std::sync::Arc<std::sync::RwLock<u64>>, u64);

pub fn spawn_worker<F, E>(
    commands: Receiver<Write>,
    lease: Option<ClipboardLease>,
    mut on_local_change: F,
    mut on_error: E,
) -> Option<std::thread::JoinHandle<()>>
where
    F: FnMut(ClipboardPayload) + Send + 'static,
    E: FnMut(String) + Send + 'static,
{
    std::thread::Builder::new()
        .name("yuanlian-clipboard".to_string())
        .spawn(move || {
            let mut clipboard = match Clipboard::new() {
                Ok(clipboard) => clipboard,
                Err(error) => {
                    on_error(format!("本机剪贴板不可用：{error}"));
                    return;
                }
            };
            let mut last_text: Option<String> = read_local_text(&mut clipboard);
            let mut last_image: Option<u64> = if last_text.is_none() {
                read_local_image(&mut clipboard).map(|image| image.digest())
            } else {
                None
            };
            let mut next_image_poll = Instant::now() + IMAGE_POLL_INTERVAL;
            loop {
                let event = commands.recv_timeout(POLL_INTERVAL);
                // A focus change waits for an in-progress clipboard operation to finish.
                let revision = lease
                    .as_ref()
                    .map(|(focus, _)| focus.read().unwrap_or_else(|e| e.into_inner()));
                if let (Some(current), Some((_, expected))) = (&revision, &lease) {
                    if **current != *expected {
                        break;
                    }
                }
                match event {
                    Ok(Write { payload, completed }) => {
                        let label = match &payload {
                            ClipboardPayload::Text(_) => "文本",
                            ClipboardPayload::Image(_) => "图片",
                        };
                        let ok = match &payload {
                            ClipboardPayload::Text(remote) => {
                                last_text.as_deref() == Some(remote.as_str())
                                    || write_text_with_retry(&mut clipboard, remote, &completed)
                            }
                            ClipboardPayload::Image(image) => {
                                last_image == Some(image.digest())
                                    || write_image_with_retry(&mut clipboard, image, &completed)
                            }
                        };
                        if ok {
                            match payload {
                                ClipboardPayload::Text(text) => {
                                    last_text = Some(text);
                                    last_image = None;
                                }
                                ClipboardPayload::Image(image) => {
                                    last_image = Some(image.digest());
                                    last_text = None;
                                    next_image_poll = Instant::now() + IMAGE_POLL_INTERVAL;
                                }
                            }
                        } else {
                            on_error(format!("写入本机剪贴板{label}失败，请重试"));
                        }
                        if let Some(done) = completed {
                            let _ = done.send(ok);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(current) = read_local_text(&mut clipboard) {
                            if last_text.as_deref() != Some(current.as_str()) {
                                last_text = Some(current.clone());
                                last_image = None;
                                on_local_change(ClipboardPayload::Text(current));
                            }
                        } else {
                            last_text = None;
                            let now = Instant::now();
                            if now >= next_image_poll {
                                next_image_poll = now + IMAGE_POLL_INTERVAL;
                                if let Some(image) = read_local_image(&mut clipboard) {
                                    let digest = image.digest();
                                    if last_image != Some(digest) {
                                        last_image = Some(digest);
                                        on_local_change(ClipboardPayload::Image(image));
                                    }
                                } else {
                                    last_image = None;
                                }
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok()
}

/// Host-side clipboard worker: sends local clipboard changes to the paired
/// controller over the relay (text as JSON, images as YLI1 binary).
pub fn spawn_host_worker(
    state: Arc<HostState>,
    ctrl_tx: tokio_mpsc::Sender<Message>,
    commands: Receiver<Write>,
) -> Option<std::thread::JoinHandle<()>> {
    let error_state = state.clone();
    let outgoing_tx = ctrl_tx.clone();
    let state_thread = state.clone();
    spawn_worker(
        commands,
        None,
        move |payload| {
            if !state_thread.config.lock().unwrap_or_else(|e| e.into_inner()).sync_clipboard {
                return;
            }
            match payload_to_message(payload) {
                Ok(message) => {
                    let _ = outgoing_tx.blocking_send(message);
                }
                Err(error) => state_thread.log("warn", format!("剪贴板同步异常：{error}")),
            }
        },
        move |error| error_state.log("warn", format!("剪贴板同步异常：{error}")),
    )
}

/// Controller-side clipboard worker: forwards local clipboard changes to the
/// host via the session's controller-to-host channel.
pub fn spawn_control_worker(
    out_tx: tokio_mpsc::UnboundedSender<Message>,
    commands: Receiver<Write>,
    lease: ClipboardLease,
) -> Option<std::thread::JoinHandle<()>> {
    // A worker must never keep the WebSocket writer alive after a remote close.
    let out_tx = out_tx.downgrade();
    spawn_worker(
        commands,
        Some(lease),
        move |payload| match payload_to_message(payload) {
            Ok(message) => {
                if let Some(tx) = out_tx.upgrade() {
                    let _ = tx.send(message);
                }
            }
            Err(error) => eprintln!("[clipboard] {error}"),
        },
        |error| eprintln!("[clipboard] {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_text_limits() {
        assert_eq!(sanitize_clipboard_text("hello"), Some("hello"));
        assert_eq!(sanitize_clipboard_text(""), None);
        assert_eq!(sanitize_clipboard_text("a\0b"), None);
        assert!(sanitize_clipboard_text(&"字".repeat(MAX_CLIPBOARD_CHARS)).is_some());
        assert!(sanitize_clipboard_text(&"字".repeat(MAX_CLIPBOARD_CHARS + 1)).is_none());
    }

    #[test]
    fn image_frame_roundtrip_and_limits() {
        let (width, height) = (32u32, 24u32);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[(x * 7) as u8, (y * 9) as u8, ((x + y) * 3) as u8, if x == y { 0 } else { 255 }]);
            }
        }
        let image = ClipboardImage::new(width, height, rgba).unwrap();
        let frame = build_image_frame(&image).expect("encode");
        assert_eq!(&frame[..4], IMAGE_MAGIC);
        let decoded = parse_image_frame(&frame).expect("decode");
        assert_eq!((decoded.width, decoded.height), (width, height));
        assert_eq!(decoded.rgba, image.rgba);
        assert_eq!(decoded.digest(), image.digest());

        // Magic, truncation, dimension mismatch and oversized buffers are rejected.
        let mut bad = frame.clone();
        bad[0] = b'X';
        assert!(parse_image_frame(&bad).is_none());
        assert!(parse_image_frame(&frame[..12]).is_none());
        let mut bad_dims = frame.clone();
        bad_dims[4..8].copy_from_slice(&64u32.to_be_bytes());
        assert!(parse_image_frame(&bad_dims).is_none());
        assert!(build_image_frame(&ClipboardImage { width: MAX_IMAGE_DIMENSION + 1, height: 1, rgba: vec![] }).is_none());
        assert!(ClipboardImage::new(2, 2, vec![0; 15]).is_none());
    }

    /// Real clipboard smoke test (macOS/Windows/Linux desktop). It preserves
    /// and restores the current clipboard content.
    /// Run explicitly with: cargo test clipboard::tests::real_clipboard_worker -- --ignored --exact --nocapture
    #[test]
    #[ignore = "requires a desktop clipboard"]
    fn real_clipboard_worker_applies_remote_and_reports_local() {
        let mut clipboard = Clipboard::new().expect("clipboard unavailable");
        let saved = clipboard.get_text().ok();
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<Write>();
        let (out_tx, out_rx) = std::sync::mpsc::channel::<ClipboardPayload>();
        let worker = spawn_worker(
            cmd_rx,
            None,
            move |payload| {
                let _ = out_tx.send(payload);
            },
            |error| eprintln!("[clipboard-test] error: {error}"),
        )
        .expect("worker thread");

        // Remote text is written to the local clipboard and not echoed back.
        cmd_tx.send("远联-remote-marker".to_string().into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if clipboard.get_text().ok().as_deref() == Some("远联-remote-marker") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "remote text was not applied");
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(out_rx.try_recv().is_err(), "remote text was echoed back");

        // A local clipboard change is reported exactly once.
        clipboard.set_text("远联-local-marker").unwrap();
        let reported = out_rx.recv_timeout(Duration::from_secs(3)).expect("local change not reported");
        assert_eq!(reported, ClipboardPayload::Text("远联-local-marker".to_string()));
        std::thread::sleep(Duration::from_millis(500));
        assert!(out_rx.try_recv().is_err(), "local text was reported twice");

        // Remote image is applied to the local clipboard without echoing back.
        let image = ClipboardImage::new(16, 16, vec![0x80; 16 * 16 * 4]).unwrap();
        cmd_tx.send(image.clone().into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            if clipboard
                .get_image()
                .ok()
                .is_some_and(|img| img.width == 16 && img.height == 16 && img.bytes.as_ref() == image.rgba.as_slice())
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "remote image was not applied");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(900));
        assert!(out_rx.try_recv().is_err(), "remote image was echoed back");

        // A local image change is reported once as an image payload (polled at a slower cadence).
        let local_rgba = vec![0x5Au8; 16 * 16 * 4];
        clipboard
            .set_image(ImageData {
                width: 16,
                height: 16,
                bytes: Cow::Borrowed(&local_rgba),
            })
            .unwrap();
        let reported = out_rx.recv_timeout(Duration::from_secs(4)).expect("local image not reported");
        assert_eq!(
            reported,
            ClipboardPayload::Image(ClipboardImage::new(16, 16, local_rgba).unwrap())
        );
        std::thread::sleep(Duration::from_millis(900));
        assert!(out_rx.try_recv().is_err(), "local image was reported twice");

        drop(cmd_tx);
        let _ = worker.join();
        if let Some(saved) = saved {
            let _ = clipboard.set_text(saved);
        } else {
            let _ = clipboard.clear();
        }
    }

    #[test]
    fn clipboard_message_is_typed_json() {
        let value: serde_json::Value = serde_json::from_str(&clipboard_message("中文\nline2")).unwrap();
        assert_eq!(value["type"], "clipboard");
        assert_eq!(value["text"], "中文\nline2");
    }

    #[tokio::test]
    async fn paste_waits_for_write_and_propagates_failure() {
        let (tx, rx) = std::sync::mpsc::channel::<Write>();
        let worker = std::thread::spawn(move || {
            for ok in [true, false] {
                let write = rx.recv().unwrap();
                assert_eq!(write.payload, ClipboardPayload::Text("测试\nabc".to_string()));
                write.completed.unwrap().send(ok).unwrap();
            }
        });
        assert!(apply_before_input(&tx, "测试\nabc".into()).await);
        assert!(!apply_before_input(&tx, "测试\nabc".into()).await);
        worker.join().unwrap();
        assert!(!apply_before_input(&tx, "已断开".into()).await);
    }
}
