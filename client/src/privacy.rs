//! One local, explicit approval, one visible curtain. Never activated by
//! a controller command, unattended connection, saved setting or reconnect.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
pub struct Curtain {
    stop: Arc<AtomicBool>,
    pub ended: tokio::sync::oneshot::Receiver<()>,
}
impl Drop for Curtain {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Curtain {
    pub fn start() -> anyhow::Result<Self> {
        let (ready, rx) = std::sync::mpsc::sync_channel(1);
        let (done, ended) = tokio::sync::oneshot::channel();
        let handle = Self {
            stop: Arc::new(AtomicBool::new(false)),
            ended,
        };
        let flag = handle.stop.clone();
        std::thread::Builder::new()
            .name("yuanlian-privacy".into())
            .spawn(move || {
                run(&flag, ready);
                let _ = done.send(());
            })?;
        rx.recv_timeout(Duration::from_millis(1600))?;
        Ok(handle)
    }
}
type Ready = std::sync::mpsc::SyncSender<()>;
#[cfg(not(any(windows, target_os = "macos")))]
fn run(_: &AtomicBool, _: Ready) {}
#[cfg(target_os = "macos")]
fn run(stop: &AtomicBool, ready: Ready) {
    unsafe extern "C" {
        fn yl_curtain_open() -> bool;
        fn yl_curtain_stopped() -> bool;
        fn yl_curtain_close();
    }
    unsafe {
        if !yl_curtain_open() {
            return;
        }
        if ready.send(()).is_ok() {
            while !stop.load(Ordering::Acquire) && !yl_curtain_stopped() {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        yl_curtain_close();
    }
}

#[cfg(windows)]
use platform::run;
#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::{
        Win32::{
            Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::*,
        },
        core::w,
    };
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterHotKey(hwnd: HWND, id: i32, mods: u32, key: u32) -> i32;
        fn UnregisterHotKey(hwnd: HWND, id: i32) -> i32;
    }

    unsafe extern "system" fn draw(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            if msg == WM_PAINT {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect);
                FillRect(dc, &rect, GetStockObject(BLACK_BRUSH) as HBRUSH);
                // Place the local stop instructions on the primary display
                // even for arrangements with negative monitor coordinates.
                rect.left = -GetSystemMetrics(SM_XVIRTUALSCREEN);
                rect.top = -GetSystemMetrics(SM_YVIRTUALSCREEN);
                rect.bottom = rect.top + GetSystemMetrics(SM_CYSCREEN);
                rect.right = rect.left + GetSystemMetrics(SM_CXSCREEN);
                SetTextColor(dc, 0xffffff);
                SetBkColor(dc, 0);
                SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
                DrawTextW(
                    dc,
                    w!("远联  ·  远程协助中     按 Ctrl + Alt + F10 结束协助并恢复显示"),
                    -1,
                    &mut rect,
                    DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
                );
                EndPaint(hwnd, &ps);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }

    fn prepare(window: HWND) -> bool {
        let mut affinity = 0;
        unsafe {
            SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA) != 0
                && SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) != 0
                && GetWindowDisplayAffinity(window, &mut affinity) != 0
                && affinity == WDA_EXCLUDEFROMCAPTURE
        }
    }

    #[test]
    #[ignore = "requires a Windows compositor, never shows the test window"]
    fn hidden_curtain_affinity() {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("远联测试"),
                WS_POPUP,
                0,
                0,
                16,
                16,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!hwnd.is_null());
            let supported = prepare(hwnd);
            let visible = IsWindowVisible(hwnd);
            let err = std::io::Error::last_os_error();
            DestroyWindow(hwnd);
            assert_eq!(visible, 0);
            assert!(supported, "{err}");
        }
    }
    pub(super) fn run(stop: &AtomicBool, ready: Ready) {
        if !crate::windows_startup::supports_curtain()
            || !crate::desktop_guard::Guard::default().ready()
        {
            return;
        }
        unsafe {
            let name = w!("YuanlianPrivacyNotice");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(draw),
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return;
            }
            let window = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                name,
                w!("远联 · 远程协助中"),
                WS_POPUP,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if !window.is_null() {
                // Hotkey must be available before displaying anything.
                if RegisterHotKey(window, 1, 0x4003, 0x79) != 0 {
                    if prepare(window) && !stop.load(Ordering::Acquire) {
                        ShowWindow(window, SW_SHOWNOACTIVATE);
                        UpdateWindow(window);
                        if IsWindowVisible(window) != 0 && ready.send(()).is_ok() {
                            let mut event = MSG::default();
                            'events: while !stop.load(Ordering::Acquire) {
                                while PeekMessageW(&mut event, null_mut(), 0, 0, PM_REMOVE) != 0 {
                                    if matches!(
                                        event.message,
                                        WM_HOTKEY | WM_CLOSE | WM_DISPLAYCHANGE | WM_QUIT
                                    ) {
                                        break 'events;
                                    }
                                    DispatchMessageW(&event);
                                }
                                if IsWindowVisible(window) == 0 {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(25));
                            }
                        }
                    }
                    UnregisterHotKey(window, 1);
                }
                DestroyWindow(window);
            }
            UnregisterClassW(name, instance);
        }
    }
}
