//! PR 0 fixture. Build as an example so the real, non-cfg(test) vault is used.
//! Run only via scripts/test-linux-vault.sh in a disposable Linux environment.
#![allow(dead_code)]
#[cfg(target_os = "linux")]
#[path = "../src/secure.rs"]
mod secure;
#[cfg(target_os = "linux")]
#[path = "../src/vault.rs"]
mod vault;

#[cfg(target_os = "linux")]
mod host_config {
    pub fn config_dir() -> std::path::PathBuf {
        std::env::var_os("YUANLIAN_CONFIG_DIR")
            .map(Into::into)
            .unwrap_or_else(std::env::temp_dir)
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::{env, fs, process::Command};
    use zeroize::Zeroizing;
    let dir = host_config::config_dir();
    let home = std::path::PathBuf::from(env::var_os("HOME").unwrap());
    ensure!(
        env::var("YL_DISPOSABLE_VAULT").as_deref() == Ok("1")
            && home.join(".yl-disposable").is_file()
            && dir.starts_with(&home)
    );
    let id = vault::account(&dir, "identity-v1");
    let common = "yuanlian-test-shared-name";
    match env::args().nth(1).as_deref() {
        Some("fingerprint") => println!("{}", secure::local_fingerprint()?),
        Some("crud") => {
            let password = vault::account(&dir, "123456789");
            let otp = vault::account(&dir, "totp-v1");
            ensure!(vault::get(&password)?.is_none());
            vault::put(&password, Some("测试密码"))?;
            vault::put(&otp, Some("test-only"))?;
            ensure!(vault::get(&password)?.as_deref() == Some("测试密码"));
            vault::put(&password, Some("changed"))?;
            ensure!(vault::get(&password)?.as_deref() == Some("changed"));
            ensure!(vault::get(&otp)?.as_deref() == Some("test-only"));
            for k in [&password, &otp] {
                vault::put(k, None)?;
                vault::put(k, None)?;
                ensure!(vault::get(k)?.is_none());
            }
        }
        Some("seed") => vault::put(common, Some("only-A"))?,
        Some("isolate") => {
            ensure!(vault::get(common)?.is_none());
            vault::put(common, Some("only-B"))?;
            ensure!(vault::get(common)?.as_deref() == Some("only-B"));
            vault::put(common, None)?;
        }
        Some("check") => {
            ensure!(vault::get(common)?.as_deref() == Some("only-A"));
            vault::put(common, None)?;
        }
        Some("restore") => {
            let fp = secure::local_fingerprint()?;
            let saved = Zeroizing::new(vault::get(&id)?.context("no identity")?);
            vault::put(&id, None)?;
            ensure!(
                secure::local_fingerprint()
                    .unwrap_err()
                    .to_string()
                    .contains("阻止自动换证")
            );
            ensure!(vault::get(&id)?.is_none());
            vault::put(&id, Some(&saved))?;
            ensure!(secure::local_fingerprint()? == fp);
            ensure!(fs::read(dir.join("identity-v1.sha256"))? == fp.as_bytes());
        }
        Some("invalid") => {
            use secret_service::{EncryptionType, blocking::SecretService};
            let ss = SecretService::connect(EncryptionType::Dh)?;
            let collection = ss.get_default_collection()?;
            let uid = unsafe { libc::getuid() }.to_string();
            let attrs = std::collections::HashMap::from([
                ("application", "io.yuanlian.remote"),
                ("uid", uid.as_str()),
                ("account", common),
            ]);
            let duplicate = collection.create_item(
                "duplicate test",
                attrs,
                b"duplicate",
                false,
                "text/plain",
            )?;
            ensure!(vault::get(common).unwrap_err().to_string().contains("重复"));
            ensure!(vault::put(common, None).is_err());
            duplicate.delete()?;
            ensure!(vault::get(common)?.as_deref() == Some("only-A"));
            let attrs = std::collections::HashMap::from([
                ("application", "io.yuanlian.remote"),
                ("uid", uid.as_str()),
                ("account", "test-damaged"),
            ]);
            let bad = collection.create_item(
                "invalid test",
                attrs,
                &[0xff],
                false,
                "application/octet-stream",
            )?;
            ensure!(
                vault::get("test-damaged")
                    .unwrap_err()
                    .to_string()
                    .contains("损坏")
            );
            bad.delete()?;
        }
        Some("locked") => {
            use secret_service::{EncryptionType, blocking::SecretService};
            let ss = SecretService::connect(EncryptionType::Dh)?;
            ss.get_default_collection()?.lock()?;
            ensure!(
                secure::local_fingerprint()
                    .unwrap_err()
                    .to_string()
                    .contains("锁定")
            );
        }
        Some("loopback") => {
            use std::net::TcpListener;
            let relay = TcpListener::bind(("127.0.0.1", 0))?;
            let port = relay.local_addr()?.port().to_string();
            let start = |role: &str| -> anyhow::Result<_> {
                Ok(Command::new(env::current_exe()?)
                    .args([role, &port])
                    .env("YUANLIAN_CONFIG_DIR", home.join(role))
                    .spawn()?)
            };
            let mut host = start("host")?;
            let (mut left, _) = relay.accept()?;
            let mut viewer = start("viewer")?;
            let (mut right, _) = relay.accept()?;
            for i in 0..7 {
                let (source, dest) = if i % 2 == 0 {
                    (&mut right, &mut left)
                } else {
                    (&mut left, &mut right)
                };
                let frame = recv(source)?;
                send(dest, &frame)?;
            }
            ensure!(host.wait()?.success() && viewer.wait()?.success());
            let read = |role: &str| fs::read_to_string(home.join(role).join("identity-v1.sha256"));
            let pair = format!("{} {}", read("host")?, read("viewer")?);
            ensure!(read("host")? != read("viewer")?);
            println!("{pair}");
        }
        Some(role @ ("host" | "viewer")) => {
            use secure::{Exchange, Verifier};
            use tokio_tungstenite::tungstenite::Message;
            let port: u16 = env::args().nth(2).context("port")?.parse()?;
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
            let password = "ephemeral fixture";
            let channel = if role == "host" {
                let verifier = Verifier::new(password)?;
                let mut x = Exchange::host("123456789", "loopback")?;
                for i in 0..3 {
                    let input = String::from_utf8(recv(&mut s)?)?;
                    let out = x.step(&input, Some(&verifier), "")?;
                    if i == 2 {
                        ensure!(out.is_none());
                    } else {
                        send(&mut s, out.context("host handshake")?.as_bytes())?;
                    }
                }
                x.channel.unwrap()
            } else {
                let (mut x, hello) = Exchange::viewer(
                    "123456789",
                    "loopback",
                    serde_json::json!({"id":"test"}),
                    password,
                )?;
                send(&mut s, hello.as_bytes())?;
                for _ in 0..2 {
                    let input = String::from_utf8(recv(&mut s)?)?;
                    let out = x
                        .step(&input, None, password)?
                        .context("viewer handshake")?;
                    send(&mut s, out.as_bytes())?;
                }
                x.channel.unwrap()
            };
            let peer = if role == "host" { "viewer" } else { "host" };
            ensure!(
                channel.fingerprint
                    == fs::read_to_string(home.join(peer).join("identity-v1.sha256"))?
            );
            if role == "host" {
                let proof = channel.approval("fixture", "linux");
                send(&mut s, &channel.seal(Message::text(proof))?.into_data())?;
                ensure!(channel.open(&recv(&mut s)?)? == Message::text("ok"));
            } else {
                let proof = channel.open(&recv(&mut s)?)?.into_text()?;
                channel.verify(&serde_json::json!(proof.as_str()), "fixture", "linux")?;
                send(&mut s, &channel.seal(Message::text("ok"))?.into_data())?;
            }
        }
        _ => anyhow::bail!("missing fixture operation"),
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn recv(socket: &mut std::net::TcpStream) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let mut len = [0; 4];
    socket.read_exact(&mut len)?;
    let n = u32::from_be_bytes(len) as usize;
    anyhow::ensure!(n <= 65536);
    let mut bytes = vec![0; n];
    socket.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn send(socket: &mut std::net::TcpStream, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    socket.write_all(&(bytes.len() as u32).to_be_bytes())?;
    socket.write_all(bytes)?;
    Ok(())
}
