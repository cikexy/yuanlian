//! Auto-start at login.
//!
//! * **macOS** — registers a per-user LaunchAgent (`~/Library/LaunchAgents/io.yuanlian.desktop.plist`)
//!   in the GUI domain with `launchctl bootstrap`; the job runs once at login (`RunAtLoad`).
//!   When the app lives inside a `.app` bundle the job runs `/usr/bin/open -g <bundle>` so
//!   macOS reuses the single app instance and opens it in the background.
//! * **Windows** — writes the current user's `Run` registry value (`HKCU\...\Run\YuanLian`),
//!   which the installer also sets when the "start with Windows" component is selected.
//! * **Linux** — writes an XDG autostart entry (`~/.config/autostart/io.yuanlian.desktop.desktop`).

use std::path::{Path, PathBuf};

pub const LAUNCH_AGENT_LABEL: &str = "io.yuanlian.desktop";
pub const LAUNCH_AGENT_FILE: &str = "io.yuanlian.desktop.plist";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const LINUX_DESKTOP_FILE: &str = "io.yuanlian.desktop.desktop";
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub const WINDOWS_RUN_VALUE: &str = "YuanLian";
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const WINDOWS_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchTarget {
    /// Running from `.../YuanLian.app/Contents/MacOS/yuanlian`.
    AppBundle(PathBuf),
    /// Running a standalone binary (development builds, zip extraction).
    Binary(PathBuf),
}

pub fn supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"))
}

/// Detects whether the executable is inside a macOS `.app` bundle.
pub fn launch_target_for_exe(exe: &Path) -> LaunchTarget {
    let macos_dir = exe.parent();
    let in_macos = macos_dir.and_then(|p| p.file_name()).is_some_and(|n| n == "MacOS");
    if in_macos {
        if let Some(contents) = macos_dir.and_then(|p| p.parent()) {
            if contents.file_name().is_some_and(|n| n == "Contents") {
                if let Some(bundle) = contents.parent() {
                    let is_app = bundle
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
                    if is_app {
                        return LaunchTarget::AppBundle(bundle.to_path_buf());
                    }
                }
            }
        }
    }
    LaunchTarget::Binary(exe.to_path_buf())
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders the LaunchAgent property list. Pure function so it can be tested
/// and linted with `plutil` on any machine.
pub fn render_plist(label: &str, target: &LaunchTarget) -> String {
    let args = match target {
        LaunchTarget::AppBundle(bundle) => [
            "/usr/bin/open".to_string(),
            "-g".to_string(),
            bundle.to_string_lossy().into_owned(),
        ]
        .into_iter()
        .map(|arg| format!("\t\t<string>{}</string>", xml_escape(&arg)))
        .collect::<Vec<_>>()
        .join("\n"),
        LaunchTarget::Binary(exe) => format!("\t\t<string>{}</string>", xml_escape(&exe.to_string_lossy())),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{args}
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<false/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        label = xml_escape(label),
    )
}

/// Quotes an executable path for the XDG `Exec=` key and Windows `reg /d`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn quote_exec(path: &str, escape: impl Fn(&str) -> String) -> String {
    format!("\"{}\"", escape(path))
}

/// Escapes a path for the XDG desktop entry `Exec` value.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn desktop_exec_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '`' => out.push_str("\\`"),
            '$' => out.push_str("\\$"),
            '%' => out.push_str("%%"),
            other => out.push(other),
        }
    }
    out
}

/// Renders the Linux XDG autostart entry for the given executable.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn render_linux_desktop(exe: &Path) -> String {
    let exec = quote_exec(&exe.to_string_lossy(), desktop_exec_escape);
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=远联\n\
Name[en]=远联\n\
Comment=Remote desktop assistance\n\
Exec={exec}\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n\
Categories=Network;RemoteAccess;\n"
    )
}

/// Path of the macOS LaunchAgent plist.
#[cfg(target_os = "macos")]
pub fn plist_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library").join("LaunchAgents").join(LAUNCH_AGENT_FILE))
}

#[cfg(not(target_os = "macos"))]
pub fn plist_path() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "linux")]
pub fn linux_desktop_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("autostart").join(LINUX_DESKTOP_FILE))
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn linux_desktop_path() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "windows")]
fn windows_reg(arguments: &str) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(std::path::Path::new(&std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32/reg.exe"))
        .raw_arg(arguments)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map_err(|error| format!("无法执行 reg.exe：{error}"))
}

#[cfg(target_os = "windows")]
fn windows_is_enabled() -> bool {
    windows_reg(&format!("query \"{WINDOWS_RUN_KEY}\" /v \"{WINDOWS_RUN_VALUE}\""))
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn windows_current_value() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法获取程序路径：{error}"))?;
    let text = exe.to_string_lossy();
    if text.contains('"') {
        return Err("程序路径包含引号，无法写入启动项".to_string());
    }
    Ok(format!("\"{text}\" --tray"))
}

/// Whether the platform login-start entry is currently installed for this user.
pub fn is_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        plist_path().is_some_and(|path| path.is_file())
    }
    #[cfg(target_os = "windows")]
    {
        windows_is_enabled()
    }
    #[cfg(target_os = "linux")]
    {
        linux_desktop_path().is_some_and(|path| path.is_file())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// Human-readable status for the settings page.
pub fn status_text() -> String {
    if !supported() {
        return "当前系统暂不支持在客户端内注册开机启动".to_string();
    }
    if !is_enabled() {
        return "未开启".to_string();
    }
    if cfg!(target_os = "macos") {
        "已注册为登录启动服务（LaunchAgent · 下次登录自动启动）".to_string()
    } else if cfg!(target_os = "windows") {
        "已写入当前用户的 Windows 启动项（注册表 Run · 下次登录自动启动）".to_string()
    } else {
        "已写入 XDG 自启动项（~/.config/autostart · 下次登录桌面时自动启动）".to_string()
    }
}

#[cfg(target_os = "macos")]
fn current_uid() -> Result<String, String> {
    let output = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_err(|error| format!("无法获取当前用户 UID：{error}"))?;
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() && !uid.is_empty() {
        Ok(uid)
    } else {
        Err("无法获取当前用户 UID".to_string())
    }
}

#[cfg(target_os = "macos")]
fn write_plist(target: &LaunchTarget) -> Result<PathBuf, String> {
    let path = plist_path().ok_or_else(|| "无法确定当前用户的主目录".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建 LaunchAgents 目录：{error}"))?;
    }
    let content = render_plist(LAUNCH_AGENT_LABEL, target);
    let tmp = path.with_extension("plist.tmp");
    std::fs::write(&tmp, content).map_err(|error| format!("无法写入启动服务配置：{error}"))?;
    std::fs::rename(&tmp, &path).map_err(|error| format!("无法保存启动服务配置：{error}"))?;
    Ok(path)
}

#[cfg(target_os = "macos")]
fn set_enabled_macos(enabled: bool) -> Result<(), String> {
    let uid = current_uid()?;
    let domain = format!("gui/{uid}");
    let service = format!("{domain}/{LAUNCH_AGENT_LABEL}");
    if enabled {
        let exe = std::env::current_exe().map_err(|error| format!("无法获取程序路径：{error}"))?;
        let target = launch_target_for_exe(&exe);
        let path = write_plist(&target)?;
        let path_text = path.to_string_lossy().into_owned();
        let is_bundle = matches!(target, LaunchTarget::AppBundle(_));
        if is_bundle {
            let _ = std::process::Command::new("launchctl").args(["bootout", &service]).output();
        }
        let _ = std::process::Command::new("launchctl").args(["enable", &service]).output();
        if is_bundle {
            // Load the job into the current GUI session. `open -g` reuses the
            // already running bundle instance instead of opening a second copy.
            // Failures are non-fatal: the plist is still picked up at next login.
            match std::process::Command::new("launchctl")
                .args(["bootstrap", &domain, &path_text])
                .output()
            {
                Ok(output) if output.status.success() => {}
                Ok(output) => eprintln!(
                    "[autostart] launchctl bootstrap 未成功：{}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                Err(error) => eprintln!("[autostart] 无法执行 launchctl：{error}"),
            }
        }
        Ok(())
    } else {
        let _ = std::process::Command::new("launchctl").args(["bootout", &service]).output();
        if let Some(path) = plist_path() {
            if path.exists() {
                std::fs::remove_file(&path).map_err(|error| format!("无法移除启动服务配置：{error}"))?;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn set_enabled_windows(enabled: bool) -> Result<(), String> {
    if enabled {
        let value = windows_current_value()?;
        let output = windows_reg(&format!(
            "add \"{WINDOWS_RUN_KEY}\" /v \"{WINDOWS_RUN_VALUE}\" /t REG_SZ /d \"{}\" /f",
            value.replace('"', "\\\"")
        ))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "写入 Windows 启动项失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    } else {
        let output = windows_reg(&format!(
            "delete \"{WINDOWS_RUN_KEY}\" /v \"{WINDOWS_RUN_VALUE}\" /f"
        ))?;
        if output.status.success() || !windows_is_enabled() {
            Ok(())
        } else {
            Err(format!(
                "移除 Windows 启动项失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
}

#[cfg(target_os = "linux")]
fn write_linux_desktop(exe: &Path) -> Result<PathBuf, String> {
    let path = linux_desktop_path().ok_or_else(|| "无法确定当前用户的主目录".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("无法创建自启动目录：{error}"))?;
    }
    let tmp = path.with_extension("desktop.tmp");
    std::fs::write(&tmp, render_linux_desktop(exe))
        .map_err(|error| format!("无法写入自启动项：{error}"))?;
    std::fs::rename(&tmp, &path).map_err(|error| format!("无法保存自启动项：{error}"))?;
    Ok(path)
}

#[cfg(target_os = "linux")]
fn set_enabled_linux(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|error| format!("无法获取程序路径：{error}"))?;
        write_linux_desktop(&exe)?;
        Ok(())
    } else if let Some(path) = linux_desktop_path() {
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| format!("无法移除自启动项：{error}"))?;
        }
        Ok(())
    } else {
        Ok(())
    }
}

/// Registers or unregisters the login-start entry for the current user.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        set_enabled_macos(enabled)
    }
    #[cfg(target_os = "windows")]
    {
        set_enabled_windows(enabled)
    }
    #[cfg(target_os = "linux")]
    {
        set_enabled_linux(enabled)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = enabled;
        Err("当前系统暂不支持在客户端内注册开机启动".to_string())
    }
}

/// If the user already enabled auto-start, keep the entry pointing at the
/// currently running executable (the app may have been moved or updated).
pub fn refresh_if_enabled() {
    #[cfg(target_os = "macos")]
    {
        let Some(path) = plist_path() else { return; };
        if !path.is_file() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return; };
        let target = launch_target_for_exe(&exe);
        let content = render_plist(LAUNCH_AGENT_LABEL, &target);
        let unchanged = std::fs::read_to_string(&path).is_ok_and(|existing| existing == content);
        if !unchanged {
            if let Err(error) = write_plist(&target) {
                eprintln!("[autostart] 刷新启动服务配置失败：{error}");
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if windows_is_enabled() {
            if let Err(error) = set_enabled_windows(true) {
                eprintln!("[autostart] 刷新 Windows 启动项失败：{error}");
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let Some(path) = linux_desktop_path() else { return; };
        if !path.is_file() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return; };
        let content = render_linux_desktop(&exe);
        let unchanged = std::fs::read_to_string(&path).is_ok_and(|existing| existing == content);
        if !unchanged {
            if let Err(error) = write_linux_desktop(&exe) {
                eprintln!("[autostart] 刷新自启动项失败：{error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_app_bundles_and_plain_binaries() {
        assert_eq!(
            launch_target_for_exe(Path::new("/Applications/YuanLian.app/Contents/MacOS/yuanlian")),
            LaunchTarget::AppBundle(PathBuf::from("/Applications/YuanLian.app"))
        );
        assert_eq!(
            launch_target_for_exe(Path::new("/Users/me/dist/YuanLian.app/Contents/MacOS/yuanlian")),
            LaunchTarget::AppBundle(PathBuf::from("/Users/me/dist/YuanLian.app"))
        );
        assert_eq!(
            launch_target_for_exe(Path::new("/Users/me/yuanlian/client/target/release/yuanlian")),
            LaunchTarget::Binary(PathBuf::from("/Users/me/yuanlian/client/target/release/yuanlian"))
        );
        // A directory that merely happens to be named MacOS is not a bundle.
        assert_eq!(
            launch_target_for_exe(Path::new("/tmp/MacOS/yuanlian")),
            LaunchTarget::Binary(PathBuf::from("/tmp/MacOS/yuanlian"))
        );
    }

    #[test]
    fn plist_uses_open_for_bundles_and_escapes_xml() {
        let bundle = LaunchTarget::AppBundle(PathBuf::from("/Applications/远联 & Co/YuanLian.app"));
        let plist = render_plist(LAUNCH_AGENT_LABEL, &bundle);
        assert!(plist.contains("<key>Label</key>"));
        assert!(plist.contains("<string>io.yuanlian.desktop</string>"));
        assert!(plist.contains("<string>/usr/bin/open</string>"));
        assert!(plist.contains("<string>-g</string>"));
        assert!(plist.contains("<string>/Applications/远联 &amp; Co/YuanLian.app</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("<false/>"));

        let binary = LaunchTarget::Binary(PathBuf::from("/tmp/a<b>/yuanlian"));
        let plist = render_plist(LAUNCH_AGENT_LABEL, &binary);
        assert!(plist.contains("<string>/tmp/a&lt;b&gt;/yuanlian</string>"));
        assert!(!plist.contains("/usr/bin/open"));
    }

    #[test]
    fn renders_linux_desktop_entry_with_quoted_exec() {
        let entry = render_linux_desktop(Path::new("/opt/远联 YuanLian/yuanlian"));
        assert!(entry.contains("[Desktop Entry]"));
        assert!(entry.contains("Name=远联"));
        assert!(entry.contains("Exec=\"/opt/远联 YuanLian/yuanlian\""));
        assert!(entry.contains("Terminal=false"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
        // Special characters in Exec are escaped per the desktop entry spec.
        let tricky = render_linux_desktop(Path::new("/tmp/a\"b$c%20d"));
        assert!(tricky.contains("Exec=\"/tmp/a\\\"b\\$c%%20d\""));
    }
}
