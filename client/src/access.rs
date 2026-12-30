//! Opt-in, local enrollment. TOTP travels only in the established TLS channel.
use crate::host_state::HostState;
use anyhow::{Context, Result, ensure};
use data_encoding::BASE32_NOPAD;
use ring::hmac;
use std::sync::Mutex;
use zeroize::Zeroizing;
static TRANSACTION: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub struct Form {
    pub seed: Zeroizing<String>,
    pub verify: Zeroizing<String>,
    pub code: Zeroizing<String>,
    pub mac: String,
    pub folder_inputs: std::collections::HashMap<String, String>,
}

fn code(secret: &[u8], step: u64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let bytes = tag.as_ref();
    let at = (bytes[19] & 15) as usize;
    let num = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", num % 1_000_000)
}
fn advance(seed: &str, last: u64, supplied: &str, step: u64) -> Result<u64> {
    ensure!(
        supplied.len() == 6 && supplied.bytes().all(|b| b.is_ascii_digit()),
        "请输入 6 位动态码"
    );
    let secret = Zeroizing::new(BASE32_NOPAD.decode(seed.as_bytes())?);
    ensure!(secret.len() == 20);
    [step, step.saturating_sub(1)]
        .into_iter()
        .find(|&s| s > last && code(&secret, s) == supplied)
        .context("动态码无效或已用过，请等待下一组")
}
fn step() -> u64 {
    crate::host_state::now_ms() / 30_000
}
fn key(state: &HostState) -> String {
    crate::vault::account(&state.config_path, "totp-v1")
}
pub fn verify(state: &HostState, supplied: &str) -> Result<()> {
    let _lock = TRANSACTION.lock().unwrap();
    let id = key(state);
    let data = Zeroizing::new(crate::vault::get(&id)?.context("动态码凭据不可用")?);
    let (seed, last) = data.split_once(':').context("动态码凭据无效")?;
    let next = advance(seed, last.parse()?, supplied, step())?;
    crate::vault::put(&id, Some(&Zeroizing::new(format!("{seed}:{next}"))))
}
pub fn enroll(state: &HostState, seed: &str, confirm: &str) -> Result<()> {
    let _lock = TRANSACTION.lock().unwrap();
    let id = key(state);
    {
        let rt = state.runtime.lock().unwrap();
        ensure!(
            rt.connected.is_none() && rt.pending_approval.is_none(),
            "请先结束协助"
        );
    }
    let old = state.config_snapshot().totp;
    ensure!(old == seed.is_empty(), "动态码设置已变化");
    if old {
        let data = Zeroizing::new(crate::vault::get(&id)?.context("动态码凭据不可用")?);
        let (stored, last) = data.split_once(':').context("动态码凭据无效")?;
        advance(stored, last.parse()?, confirm, step())?;
    } else {
        let last = advance(seed, 0, confirm, step())?;
        crate::vault::put(&id, Some(&Zeroizing::new(format!("{seed}:{last}"))))?;
    }
    state.config.lock().unwrap().totp = !old;
    if let Err(e) = state.save_config() {
        state.config.lock().unwrap().totp = old;
        if !old {
            let _ = crate::vault::put(&id, None);
        }
        anyhow::bail!(e);
    }
    state.notify_reconnect();
    if old {
        crate::vault::put(&id, None)?;
    }
    Ok(())
}

fn magic_packet(mac: &str) -> Result<[u8; 102]> {
    let addr = mac.trim().replace([':', '-'], "").to_ascii_lowercase();
    let bytes = data_encoding::HEXLOWER
        .decode(addr.as_bytes())
        .context("网卡地址格式不正确")?;
    ensure!(
        bytes.len() == 6 && bytes[0] & 1 == 0 && bytes.iter().any(|b| *b != 0),
        "请输入有效的单播网卡地址"
    );
    let mut packet = [0xff; 102];
    for dest in packet[6..].chunks_exact_mut(6) {
        dest.copy_from_slice(&bytes);
    }
    Ok(packet)
}
pub fn wake(mac: &str) -> Result<()> {
    let packet = magic_packet(mac)?;
    let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.send_to(&packet, "255.255.255.255:9")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn totp_rfc_vectors_and_replay() {
        let seed = BASE32_NOPAD.encode(b"12345678901234567890");
        for (t, v) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1234567890, "005924"),
            (2000000000, "279037"),
        ] {
            let tick = t / 30;
            assert_eq!(advance(&seed, 0, v, tick).unwrap(), tick);
            assert!(advance(&seed, tick, v, tick).is_err());
            assert!(advance(&seed, 0, v, tick + 2).is_err());
        }
    }
    #[test]
    fn wol_frame_without_broadcast() {
        let pkt = magic_packet("02:11:22:AA:BB:CC").unwrap();
        assert_eq!(&pkt[..6], &[255; 6]);
        assert!(
            pkt[6..]
                .chunks_exact(6)
                .all(|b| b == [2, 17, 34, 170, 187, 204])
        );
        for bad in ["", "00:00:00:00:00:00", "ff-ff-ff-ff-ff-ff", "192.168.1.1"] {
            assert!(magic_packet(bad).is_err());
        }
    }
}
