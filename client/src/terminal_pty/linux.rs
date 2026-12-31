use super::*;
pub(super) fn desktop(uid: u32) -> Result<String> {
    // Secret Service authenticates the ordinary desktop UID. A daemon cannot
    // substitute another user's logind seat or credential store.
    ensure!(
        uid != 0 && unsafe { libc::getuid() } == uid,
        "请从已登录的普通用户桌面启动"
    );
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".to_owned());
    ensure!(!session.is_empty() && session.bytes().all(|b| b.is_ascii_alphanumeric()));
    let result = std::process::Command::new("/usr/bin/loginctl")
        .env_clear()
        .args([
            "show-session",
            &session,
            "--no-pager",
            "-p",
            "User",
            "-p",
            "Active",
            "-p",
            "Remote",
            "-p",
            "Class",
            "-p",
            "Seat",
            "-p",
            "Id",
        ])
        .output()?;
    let fields = String::from_utf8(result.stdout)?;
    let has = |k: &str| fields.lines().any(|l| l == k);
    ensure!(
        result.status.success()
            && has(&format!("User={uid}"))
            && has("Class=user")
            && has("Active=yes")
            && has("Remote=no")
            && fields
                .lines()
                .any(|l| l.starts_with("Seat=") && l.len() > 5),
        "无法确认当前登录会话"
    );
    Ok(format!(
        "{uid}:{}",
        fields
            .lines()
            .find(|l| l.starts_with("Id="))
            .context("无法核实登录会话")?
    ))
}
