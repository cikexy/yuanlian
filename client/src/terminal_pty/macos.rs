use super::*;
use std::os::unix::fs::MetadataExt;
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *const std::ffi::c_void;
    fn CFRelease(obj: *const std::ffi::c_void);
}
pub(super) fn desktop(uid: u32) -> Result<String> {
    ensure!(
        uid != 0
            && unsafe { libc::getuid() } == uid
            && std::fs::metadata("/dev/console")?.uid() == uid,
        "请从当前登录用户桌面打开"
    );
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        ensure!(!session.is_null(), "当前没有图形会话");
        CFRelease(session);
    }
    ensure!(
        std::process::Command::new("/bin/launchctl")
            .env_clear()
            .args(["print", &format!("gui/{uid}")])
            .output()?
            .status
            .success(),
        "当前用户未登录"
    );
    Ok(uid.to_string())
}
