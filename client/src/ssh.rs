//! Explicit, user-entered OpenSSH destinations. Never execute remote text from
//! the relay, an announcement, or a device name. Only local TCP forwards.
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    net::{Ipv6Addr, TcpListener},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Tools {
    pub host: String,
    pub user: String,
    pub port: String,
    pub local: String,
    pub remote: String,
    pub mappings: Vec<Mapping>,
    pub error: Option<String>,
}

pub struct Mapping {
    pub label: String,
    pub local: u16,
    child: Child,
    diagnostic: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    started: Instant,
}

fn port(value: &str) -> Result<u16> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()),
        "请填写数字端口"
    );
    value
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .context("端口范围为 1 到 65535")
}

fn executable() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32")
            .join("OpenSSH")
            .join("ssh.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin/ssh")
    }
}

impl Tools {
    fn destination(&self) -> Result<(String, u16)> {
        let host = self.host.trim();
        let user = self.user.trim();
        ensure!(
            !user.is_empty()
                && user.len() <= 64
                && !user.starts_with('-')
                && user
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "请填写有效的 SSH 用户名"
        );
        ensure!(
            host.parse::<Ipv6Addr>().is_ok()
                || (host.len() <= 253
                    && host.split('.').all(|part| !part.is_empty()
                        && part.len() <= 63
                        && !part.starts_with('-')
                        && !part.ends_with('-')
                        && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))),
            "请填写主机名或 IP 地址，不含协议或端口"
        );
        let p = if self.port.trim().is_empty() {
            22
        } else {
            port(&self.port)?
        };
        Ok((format!("{user}@{host}"), p))
    }

    pub fn terminal(&self) -> Result<()> {
        let (dest, p) = self.destination()?;
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut cmd = Command::new(executable());
            cmd.creation_flags(0x00000010); // New, interactive console.
            cmd.args(["-p", &p.to_string(), &dest]);
            cmd
        };
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let (user, host) = dest.split_once('@').unwrap();
            let address = if host.contains(':') {
                format!("[{host}]")
            } else {
                host.to_owned()
            };
            let mut cmd = Command::new("/usr/bin/open");
            cmd.args(["-a", "Terminal", &format!("ssh://{user}@{address}:{p}")]);
            cmd
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut cmd = {
            let mut cmd = Command::new("x-terminal-emulator");
            cmd.arg("-e")
                .arg(executable())
                .args(["-p", &p.to_string(), &dest]);
            cmd
        };
        let mut child = cmd
            .spawn()
            .context("无法启动终端，请检查系统终端与 OpenSSH 客户端")?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    fn forward(&self) -> Result<(u16, String, Vec<String>)> {
        let (dest, p) = self.destination()?;
        let local = port(&self.local)?;
        let remote = port(&self.remote)?;
        let spec = format!("127.0.0.1:{local}:127.0.0.1:{remote}");
        let label = format!("127.0.0.1:{local}  →  {dest}  ·  127.0.0.1:{remote}");
        let args = [
            "-NT",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oExitOnForwardFailure=yes",
            "-oGatewayPorts=no",
            "-oControlPath=none",
            "-F",
            "none",
            "-oConnectTimeout=12",
            "-oServerAliveInterval=20",
            "-oServerAliveCountMax=2",
            "-p",
            &p.to_string(),
            "-L",
            &spec,
            &dest,
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        Ok((local, label, args))
    }

    pub fn start(&mut self) -> Result<()> {
        let (local, label, args) = self.forward()?;
        ensure!(self.mappings.len() < 12, "最多同时开启 12 个端口映射");
        ensure!(
            !self.mappings.iter().any(|m| m.local == local),
            "该本地端口已在映射中"
        );
        drop(TcpListener::bind(("127.0.0.1", local)).context("本地端口已占用或无权使用")?);
        let mut cmd = Command::new(executable());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("无法启动系统 SSH 客户端")?;
        // Keep draining stderr even when the main window is hidden. A full
        // pipe would otherwise stall the forwarded connections.
        let diagnostic = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let data = diagnostic.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 1024];
                while let Ok(n) = stderr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut out = data.lock().unwrap_or_else(|e| e.into_inner());
                    let space = 1024 - out.len();
                    out.extend_from_slice(&buf[..n.min(space)]);
                }
            });
        }
        self.mappings.push(Mapping {
            diagnostic,
            label,
            local,
            child,
            started: Instant::now(),
        });
        Ok(())
    }

    pub fn poll(&mut self) {
        self.mappings.retain_mut(|m| match m.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) => {
                let bytes = m.diagnostic.lock().unwrap_or_else(|e| e.into_inner());
                let msg = String::from_utf8_lossy(&bytes);
                self.error = Some(format!("端口 {} 的映射已结束。{}", m.local, msg.trim()));
                false
            }
            Err(e) => {
                self.error = Some(e.to_string());
                false
            }
        })
    }
}

impl Mapping {
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_forward_only_and_no_shell_arguments() {
        let mut t = Tools {
            host: "lab.example".into(),
            user: "alice".into(),
            local: "18080".into(),
            remote: "8080".into(),
            ..Default::default()
        };
        let (_, _, args) = t.forward().unwrap();
        assert!(
            args.windows(2)
                .any(|p| p == ["-L", "127.0.0.1:18080:127.0.0.1:8080"])
        );
        assert!(args.contains(&"-oStrictHostKeyChecking=yes".to_string()));
        for bad in [
            "-oProxyCommand=x",
            "@name",
            "foo bar",
            "ssh://site",
            "host:22",
            "",
        ] {
            t.host = bad.into();
            assert!(t.destination().is_err());
        }
        t.host = "::1".into();
        assert!(t.destination().is_ok());
        for bad in ["0", "65536", "-1", "80:90", ""] {
            assert!(port(bad).is_err());
        }
        t.user = "-V".into();
        assert!(t.destination().is_err());
    }
}
