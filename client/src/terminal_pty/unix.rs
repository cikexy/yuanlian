#[cfg(target_os = "linux")]
use super::linux::desktop;
#[cfg(target_os = "macos")]
use super::macos::desktop;
use super::*;
use std::{
    os::unix::{
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
        process::CommandExt,
    },
    process::{Child, Command},
};
pub fn identity() -> Result<String> {
    desktop(unsafe { libc::geteuid() })
}
fn winsize(s: Size) -> libc::winsize {
    libc::winsize {
        ws_row: s.rows,
        ws_col: s.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}
pub struct Process {
    child: Child,
    master: File,
    stopped: bool,
}
impl Process {
    pub fn resize(&mut self, s: Size) -> Result<()> {
        ensure!(
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &winsize(s)) } == 0,
            "调整窗口失败"
        );
        Ok(())
    }
    pub fn status(&mut self) -> Result<Option<i32>> {
        use std::os::unix::process::ExitStatusExt;
        Ok(self
            .child
            .try_wait()?
            .map(|s| s.code().unwrap_or_else(|| -s.signal().unwrap_or(1))))
    }
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        let pid = self.child.id() as i32;
        // Address only the session created by setsid, never a PID from the peer.
        unsafe {
            let fg = libc::tcgetpgrp(self.master.as_raw_fd());
            if fg > 1 && libc::getsid(fg) == pid {
                libc::kill(-fg, libc::SIGKILL);
            }
            if libc::getsid(pid) == pid {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.stop()
    }
}
pub fn spawn(size: Size) -> Result<Pty> {
    let login = identity()?;
    let exe = std::env::var_os("SHELL")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/bin/bash", "/bin/zsh", "/bin/sh"].map(PathBuf::from))
        .filter(|p| p.is_absolute())
        .filter_map(|p| p.canonicalize().ok())
        .find(|p| {
            p.metadata().is_ok_and(|m| {
                m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
            })
        })
        .context("未找到可信的登录 shell")?;
    let shell = exe.file_name().unwrap().to_string_lossy().into_owned();
    let home = std::env::var_os("HOME").context("缺少用户目录")?;
    let (mut m, mut s) = (-1, -1);
    let (master, slave) = unsafe {
        ensure!(
            libc::openpty(
                &mut m,
                &mut s,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut winsize(size)
            ) == 0,
            "无法建立 PTY"
        );
        let pair = (File::from_raw_fd(m), File::from_raw_fd(s));
        for fd in [m, s] {
            ensure!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0);
        }
        pair
    };
    let mut command = Command::new(exe);
    command
        .env_clear()
        .current_dir(&home)
        .env("HOME", home)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env(
            "LANG",
            if cfg!(target_os = "macos") {
                "en_US.UTF-8"
            } else {
                "C.UTF-8"
            },
        );
    for k in ["USER", "LOGNAME"] {
        if let Some(v) = std::env::var_os(k) {
            command.env(k, v);
        }
    }
    command
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    let reader = master.try_clone()?;
    let writer = master.try_clone()?;
    // Only async-signal-safe operations between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    Ok(Pty {
        reader,
        writer,
        process: Process {
            child,
            master,
            stopped: false,
        },
        shell,
        login,
    })
}
