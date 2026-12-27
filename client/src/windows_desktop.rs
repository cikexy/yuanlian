//! Windows integration lives on the existing winit event thread. The optional
//! LocalService helper only publishes read-only network and resume signals.
use crate::host_state::HostState;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CALLBACK: u32 = WM_APP + 301;
const SHOW: u32 = WM_APP + 302;
const HIDE: u32 = WM_APP + 303;
const MARK: *const u16 = w!("io.yuanlian.desktop.tray");
static READY: AtomicBool = AtomicBool::new(false);
static SETTINGS: AtomicBool = AtomicBool::new(false);
static TASKBAR: AtomicU32 = AtomicU32::new(0);

pub fn activate_existing(quiet: bool) -> bool {
    unsafe {
        let h = FindWindowW(null(), w!("远联"));
        if h.is_null() || GetPropW(h, MARK).is_null() {
            return false;
        }
        quiet || PostMessageW(h, SHOW, 0, 0) != 0
    }
}

fn notify(h: HWND, action: u32) -> bool {
    unsafe {
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            ..Default::default()
        };
        if action == NIM_ADD {
            icon.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
            icon.uCallbackMessage = CALLBACK;
            icon.hIcon = LoadIconW(GetModuleHandleW(null()), 1usize as *const u16);
            if icon.hIcon.is_null() {
                return false;
            }
            for (out, c) in icon
                .szTip
                .iter_mut()
                .zip("远联 · 点击打开，右键查看菜单".encode_utf16())
            {
                *out = c;
            }
        }
        Shell_NotifyIconW(action, &icon) != 0
    }
}

fn show(h: HWND) {
    unsafe {
        ShowWindow(
            h,
            if IsIconic(h) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(h);
    }
}

fn menu(h: HWND) {
    unsafe {
        let m = CreatePopupMenu();
        if m.is_null() {
            return;
        }
        AppendMenuW(m, MF_STRING, 1, w!("打开远联"));
        AppendMenuW(m, MF_STRING, 2, w!("设置"));
        AppendMenuW(m, MF_STRING, 3, w!("隐藏到托盘"));
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        AppendMenuW(m, MF_STRING, 4, w!("退出远联"));
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        SetForegroundWindow(h);
        let choice = TrackPopupMenu(m, TPM_RIGHTBUTTON | TPM_RETURNCMD, p.x, p.y, 0, h, null());
        DestroyMenu(m);
        PostMessageW(h, WM_NULL, 0, 0);
        match choice {
            1 => show(h),
            2 => {
                SETTINGS.store(true, Ordering::Release);
                show(h);
            }
            3 => {
                PostMessageW(h, HIDE, 0, 0);
            }
            4 => {
                show(h);
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            _ => {}
        }
    }
}

// No App pointers cross this callback: a modal menu can reenter the message loop.
unsafe extern "system" fn procedure(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            SHOW => {
                show(h);
                return 0;
            }
            HIDE if READY.load(Ordering::Acquire) => {
                ShowWindow(h, SW_HIDE);
                return 0;
            }
            CALLBACK if wp == 1 => {
                match lp as u32 {
                    WM_LBUTTONUP => show(h),
                    WM_RBUTTONUP => menu(h),
                    _ => {}
                }
                return 0;
            }
            WM_NCDESTROY => {
                READY.store(false, Ordering::Release);
                notify(h, NIM_DELETE);
                RemovePropW(h, MARK);
                RemoveWindowSubclass(h, Some(procedure), 1);
            }
            _ if msg != 0 && msg == TASKBAR.load(Ordering::Relaxed) => {
                let ok = notify(h, NIM_ADD);
                READY.store(ok, Ordering::Release);
                if !ok {
                    show(h);
                }
            }
            _ => {}
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

pub struct Tray {
    hwnd: usize,
    watcher: tokio::task::JoinHandle<()>,
    start_hidden: bool,
}

impl Tray {
    pub fn install(
        cc: &eframe::CreationContext<'_>,
        start_hidden: bool,
        host: Arc<HostState>,
        rt: &tokio::runtime::Handle,
    ) -> Option<Self> {
        if std::env::var_os("YUANLIAN_SCREENSHOT").is_some() {
            return None;
        }
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = handle.hwnd.get() as usize;
        unsafe {
            let h = hwnd as HWND;
            TASKBAR.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            if SetWindowSubclass(h, Some(procedure), 1, 0) == 0 {
                return None;
            }
            if !notify(h, NIM_ADD) {
                RemoveWindowSubclass(h, Some(procedure), 1);
                return None;
            }
            if std::env::var_os("YUANLIAN_CONFIG_DIR").is_none() {
                SetPropW(h, MARK, h);
            }
            READY.store(true, Ordering::Release);
        }
        // Surface approvals and new active sessions even if rendering is suspended.
        let watcher = rt.spawn(async move {
            let mut seen = None;
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let current = {
                    let state = host.runtime.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .pending_approval
                        .as_ref()
                        .map(|a| a.request_id.clone())
                        .or_else(|| state.connected.as_ref().map(|a| a.request_id.clone()))
                };
                if current.is_some() && current != seen {
                    unsafe {
                        PostMessageW(hwnd as HWND, SHOW, 0, 0);
                    }
                }
                seen = current;
            }
        });
        Some(Self {
            hwnd,
            watcher,
            start_hidden,
        })
    }

    pub fn hide(&self) -> bool {
        READY.load(Ordering::Acquire) && unsafe { PostMessageW(self.hwnd as HWND, HIDE, 0, 0) != 0 }
    }

    pub fn poll(&mut self) -> bool {
        if std::mem::take(&mut self.start_hidden) {
            self.hide();
        }
        SETTINGS.swap(false, Ordering::AcqRel)
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        self.watcher.abort();
        if READY.swap(false, Ordering::AcqRel) {
            notify(self.hwnd as HWND, NIM_DELETE);
        }
    }
}

fn signal(name: *const u16) -> Option<bool> {
    unsafe {
        let event = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name);
        if event.is_null() {
            return None;
        }
        let set = WaitForSingleObject(event, 0);
        CloseHandle(event);
        match set {
            WAIT_OBJECT_0 => Some(true),
            WAIT_TIMEOUT => Some(false),
            _ => None,
        }
    }
}

pub fn helper_online() -> Option<bool> {
    signal(w!("Global\\YuanLian.Network.v1"))
}
pub async fn watch_helper(host: Arc<HostState>) {
    let mut previous = None;
    let mut waking = false;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let online = helper_online();
        let resume = online.is_some() && signal(w!("Global\\YuanLian.Resume.v1")) == Some(true);
        let recovered = online == Some(true) && (previous == Some(false) || (resume && !waking));
        previous = online;
        waking = resume;
        if recovered && host.config_snapshot().allow_assistance {
            let idle = {
                let s = host.runtime.lock().unwrap_or_else(|e| e.into_inner());
                s.connected.is_none() && s.pending_approval.is_none() && s.status != "connecting"
            };
            if idle {
                host.notify_reconnect();
            }
        }
    }
}
