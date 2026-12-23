//! Plain-text clipboard synchronization during a remote session.
//!
//! One background thread per session owns an `arboard::Clipboard`, polls the
//! local clipboard for changes and applies remote text. Echo loops are avoided
//! by remembering the last text seen or written; text written from the remote
//! side never gets sent back.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use arboard::Clipboard;
use serde_json::json;
use tokio::sync::mpsc as tokio_mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::host_state::HostState;

/// Maximum clipboard text length in characters, matching the relay limit.
pub const MAX_CLIPBOARD_CHARS: usize = 32 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(80);

pub struct Write {
    pub text: String,
    pub completed: Option<tokio::sync::oneshot::Sender<bool>>,
}

impl From<String> for Write {
    fn from(text: String) -> Self {
        Self { text, completed: None }
    }
}

// Do not let the next keyboard message overtake a queued clipboard write.
pub async fn apply_before_input(tx: &std::sync::mpsc::Sender<Write>, text: String) -> bool {
    let (done, result) = tokio::sync::oneshot::channel();
    tx.send(Write { text, completed: Some(done) }).is_ok()
        && matches!(tokio::time::timeout(Duration::from_millis(500), result).await, Ok(Ok(true)))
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

fn read_local(clipboard: &mut Clipboard) -> Option<String> {
    match clipboard.get_text() {
        Ok(text) if sanitize_clipboard_text(&text).is_some() => Some(text.replace("\r\n", "\n")),
        _ => None,
    }
}

/// Spawns the clipboard worker for a session.
///
/// * `commands` receives remote text that should be placed on the local clipboard.
/// * `on_local_change` is called whenever the local clipboard changes to new text
///   that did not originate from `commands`.
/// * Dropping the command sender ends the worker (at the next timeout tick).
pub fn spawn_worker<F, E>(
    commands: Receiver<Write>,
    mut on_local_change: F,
    mut on_error: E,
) -> Option<std::thread::JoinHandle<()>>
where
    F: FnMut(String) + Send + 'static,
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
            let mut last: Option<String> = read_local(&mut clipboard);
            loop {
                match commands.recv_timeout(POLL_INTERVAL) {
                    Ok(Write { text, completed }) => {
                        let remote = text.replace("\r\n", "\n");
                        // Another application may have changed the clipboard since our last poll.
                        let mut applied = read_local(&mut clipboard).as_ref() == Some(&remote);
                        for delay in [0, 10, 30, 60] {
                            if applied || completed.as_ref().is_some_and(|c| c.is_closed()) { break; }
                            std::thread::sleep(Duration::from_millis(delay));
                            applied = clipboard.set_text(remote.clone()).is_ok();
                        }
                        if applied { last = Some(remote); }
                        else { on_error("剪贴板被占用，写入失败，请重试".to_owned()); }
                        if let Some(done) = completed { let _ = done.send(applied); }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(current) = read_local(&mut clipboard) {
                            if last.as_deref() != Some(current.as_str()) {
                                last = Some(current.clone());
                                on_local_change(current);
                            }
                        } else if matches!(clipboard.get_text(), Err(arboard::Error::ContentNotAvailable)) {
                            last = None;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok()
}

/// Host-side clipboard worker: sends local clipboard changes to the paired
/// controller over the relay JSON channel.
pub fn spawn_host_worker(
    state: Arc<HostState>,
    ctrl_tx: tokio_mpsc::Sender<Message>,
    commands: Receiver<Write>,
) -> Option<std::thread::JoinHandle<()>> {
    let error_state = state.clone();
    let outgoing_tx = ctrl_tx.clone();
    spawn_worker(
        commands,
        move |text| {
            if state.config.lock().unwrap_or_else(|e| e.into_inner()).sync_clipboard {
                let _ = outgoing_tx.blocking_send(Message::Text(clipboard_message(&text).into()));
            }
        },
        move |error| error_state.log("warn", format!("剪贴板同步异常：{error}")),
    )
}

/// Controller-side clipboard worker: forwards local clipboard changes to the
/// host via the session's controller-to-host JSON channel.
pub fn spawn_control_worker(
    out_tx: tokio_mpsc::UnboundedSender<Message>,
    commands: Receiver<Write>,
) -> Option<std::thread::JoinHandle<()>> {
    // A worker must never keep the WebSocket writer alive after a remote close.
    let out_tx = out_tx.downgrade();
    spawn_worker(
        commands,
        move |text| {
            if let Some(tx) = out_tx.upgrade() {
                let _ = tx.send(Message::Text(clipboard_message(&text).into()));
            }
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
        assert!(sanitize_clipboard_text(&"字".repeat(MAX_CLIPBOARD_CHARS)).is_some());
        assert!(sanitize_clipboard_text(&"字".repeat(MAX_CLIPBOARD_CHARS + 1)).is_none());
    }

    /// Real clipboard smoke test (macOS/Windows/Linux desktop). It preserves
    /// and restores the current clipboard text.
    /// Run explicitly with: cargo test real_clipboard -- --ignored --nocapture
    #[test]
    #[ignore = "requires a desktop clipboard"]
    fn real_clipboard_worker_applies_remote_and_reports_local() {
        let mut clipboard = Clipboard::new().expect("clipboard unavailable");
        let saved = clipboard.get_text().ok();
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<Write>();
        let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
        let worker = spawn_worker(
            cmd_rx,
            move |text| {
                let _ = out_tx.send(text);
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
        assert_eq!(reported, "远联-local-marker");
        std::thread::sleep(Duration::from_millis(500));
        assert!(out_rx.try_recv().is_err(), "local text was reported twice");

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
                assert_eq!(write.text, "测试\nabc");
                write.completed.unwrap().send(ok).unwrap();
            }
        });
        assert!(apply_before_input(&tx, "测试\nabc".into()).await);
        assert!(!apply_before_input(&tx, "测试\nabc".into()).await);
        worker.join().unwrap();
        assert!(!apply_before_input(&tx, "已断开".into()).await);
    }
}
