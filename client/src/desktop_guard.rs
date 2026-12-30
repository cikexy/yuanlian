//! Observe the interactive Windows desktop without opening a protected one for
//! capture or input. Never change desktop, token, session or UAC policy.
#[cfg(windows)]
use windows_sys::Win32::Foundation::HANDLE;

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> HANDLE;
    fn GetUserObjectInformationW(
        obj: HANDLE,
        index: i32,
        data: *mut u16,
        bytes: u32,
        used: *mut u32,
    ) -> i32;
    fn CloseDesktop(obj: HANDLE) -> i32;
}

#[cfg(windows)]
pub fn interactive() -> bool {
    const DESKTOP_READOBJECTS: u32 = 1;
    const UOI_NAME: i32 = 2;
    let mut name = [0u16; 64];
    let mut used = 0;
    unsafe {
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return false;
        }
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            name.as_mut_ptr(),
            size_of_val(&name) as u32,
            &mut used,
        );
        CloseDesktop(desk);
        ok != 0 && name[..8].iter().copied().eq("Default\0".encode_utf16())
    }
}
#[cfg(not(windows))]
pub fn interactive() -> bool {
    true
}

#[cfg(windows)]
pub fn connected() -> bool {
    #[link(name = "wtsapi32")]
    unsafe extern "system" {
        fn WTSQuerySessionInformationW(
            server: HANDLE,
            id: u32,
            field: i32,
            buf: *mut *mut u32,
            bytes: *mut u32,
        ) -> i32;
        fn WTSFreeMemory(p: *mut u32);
    }
    let mut buf = std::ptr::null_mut();
    let mut bytes = 0;
    unsafe {
        // WTS_CURRENT_SESSION, WTSConnectState, WTSActive.
        if WTSQuerySessionInformationW(std::ptr::null_mut(), u32::MAX, 8, &mut buf, &mut bytes) == 0
            || buf.is_null()
        {
            return false;
        }
        let active = bytes >= 4 && *buf == 0;
        WTSFreeMemory(buf);
        active
    }
}

#[derive(Default)]
pub struct Guard {
    active: bool,
    last: Option<std::time::Instant>,
}
impl Guard {
    pub fn ready(&mut self) -> bool {
        if !interactive() {
            self.last = None;
            return false;
        }
        if self
            .last
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(250))
        {
            self.last = Some(std::time::Instant::now());
            #[cfg(windows)]
            {
                self.active = connected();
            }
            #[cfg(not(windows))]
            {
                self.active = true;
            }
        }
        self.active
    }
}

#[cfg(windows)]
#[test]
#[ignore = "needs an interactive Windows desktop"]
fn reads_interactive_desktop_without_switching() {
    assert!(interactive());
    assert!(connected());
    assert!(Guard::default().ready());
}
