//! The status item and its NSWindow stay on the AppKit event thread.
use crate::host_state::HostState;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::c_void, sync::Arc};

unsafe extern "C" {
    fn yl_tray_install(view: *mut c_void, icon: *const u8, len: usize) -> bool;
    fn yl_tray_hide() -> bool;
    fn yl_tray_take_settings() -> bool;
    fn yl_tray_show_async();
    fn yl_tray_remove();
}

pub struct Tray {
    watcher: tokio::task::JoinHandle<()>,
}

impl Tray {
    pub fn install(
        cc: &eframe::CreationContext<'_>,
        _start_hidden: bool,
        host: Arc<HostState>,
        rt: &tokio::runtime::Handle,
    ) -> Option<Self> {
        if std::env::var_os("YUANLIAN_SCREENSHOT").is_some() {
            return None;
        }
        let RawWindowHandle::AppKit(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let icon = include_bytes!("../assets/window.png");
        // The view belongs to the root viewport. AppKit keeps a weak reference
        // to its window and copies the icon before returning.
        if !unsafe { yl_tray_install(handle.ns_view.as_ptr(), icon.as_ptr(), icon.len()) } {
            return None;
        }
        let watcher = crate::tray::watch_requests(rt, host, || unsafe { yl_tray_show_async() });
        Some(Self { watcher })
    }

    pub fn hide(&self) -> bool {
        unsafe { yl_tray_hide() }
    }

    pub fn poll(&mut self) -> bool {
        unsafe { yl_tray_take_settings() }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.watcher.abort();
        unsafe { yl_tray_remove() }
    }
}
