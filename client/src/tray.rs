use crate::host_state::HostState;
use std::{sync::Arc, time::Duration};

#[cfg(target_os = "macos")]
pub use crate::macos_desktop::Tray;
#[cfg(windows)]
pub use crate::windows_desktop::Tray;

// Hidden windows may stop receiving paint events. Wake the native window on
// a new incoming request without waiting for the next egui frame.
pub fn watch_requests(
    rt: &tokio::runtime::Handle,
    host: Arc<HostState>,
    show: impl Fn() + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    rt.spawn(async move {
        let mut seen = None;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let current = {
                let state = host.runtime.lock().unwrap_or_else(|e| e.into_inner());
                let request = state
                    .pending_approval
                    .as_ref()
                    .map(|a| a.request_id.clone())
                    .or_else(|| state.connected.as_ref().map(|a| a.request_id.clone()));
                let pending = state.files.as_ref().and_then(|f| f.status().pending);
                request.map(|id| (id, pending))
            };
            if current.as_ref().is_some_and(|(id, file)| {
                seen.as_ref().is_none_or(|(last, previous)| {
                    last != id || (file.is_some() && file != previous)
                })
            }) {
                show();
            }
            seen = current;
        }
    })
}
