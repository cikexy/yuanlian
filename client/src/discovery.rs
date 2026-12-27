//! Visible only while the user has LAN pairing open. An announcement is
//! a hint for filling an ID, never an authentication or routing decision.
use crate::{
    host_config::Config,
    protocol::{self, PeerInfo},
};
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, UdpSocket},
    time::{Duration, Instant},
};

const PORT: u16 = 39741;
const MAGIC: &[u8] = b"YL-DISCOVER/1 ";
const PERIOD: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Discovery {
    socket: Option<UdpSocket>,
    next_send: Option<Instant>,
    pub peers: BTreeMap<String, (PeerInfo, Instant)>,
    pub error: Option<String>,
}

fn announcement(peer: &PeerInfo) -> Vec<u8> {
    let mut buf = MAGIC.to_vec();
    serde_json::to_writer(&mut buf, peer).unwrap();
    buf
}

fn parse(bytes: &[u8], own_id: Option<&str>) -> Option<PeerInfo> {
    let peer: PeerInfo = serde_json::from_slice(bytes.strip_prefix(MAGIC)?).ok()?;
    if protocol::valid_device_id(&peer.id).as_deref() != Some(peer.id.as_str())
        || Some(peer.id.as_str()) == own_id
        || !matches!(peer.platform.as_str(), "macos" | "windows" | "linux")
    {
        return None;
    }
    let mut peer = peer.sanitized();
    peer.name
        .retain(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    (!peer.name.is_empty()).then_some(peer)
}

impl Discovery {
    fn observe(&mut self, source: Ipv4Addr, bytes: &[u8], own_id: Option<&str>, now: Instant) {
        if !source.is_private() && !source.is_link_local() {
            return;
        }
        if let Some(peer) = parse(bytes, own_id) {
            if self.peers.len() < 48 || self.peers.contains_key(&peer.id) {
                self.peers.insert(peer.id.clone(), (peer, now));
            }
        }
    }

    fn listen() -> io::Result<UdpSocket> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        socket.set_nonblocking(true)?;
        socket.set_broadcast(true)?;
        socket.set_ttl(1)?;
        Ok(socket)
    }

    pub fn poll(&mut self, cfg: &Config, online: bool) {
        let now = Instant::now();
        self.peers
            .retain(|_, (_, t)| now.duration_since(*t) < PERIOD * 4);
        let due = self.next_send.is_none_or(|t| now >= t);
        if due {
            self.next_send = Some(now + PERIOD);
            self.error = None;
            if self.socket.is_none() {
                match Self::listen() {
                    Ok(s) => self.socket = Some(s),
                    Err(e) => self.error = Some(format!("无法监听 UDP {PORT}，可手动填写 ID。{e}")),
                }
            }
        }
        let Some(socket) = &self.socket else {
            return;
        };
        if due && online && cfg.allow_assistance {
            if let Some(id) = &cfg.id {
                let bytes = announcement(&PeerInfo {
                    id: id.clone(),
                    name: cfg.name.clone(),
                    platform: crate::host_config::platform_name().to_string(),
                });
                if let Err(e) = socket.send_to(&bytes, (Ipv4Addr::BROADCAST, PORT)) {
                    self.error = Some(format!("无法发送局域网广播。{e}"));
                }
            }
        }
        let mut buf = [0u8; 1024];
        for _ in 0..32 {
            let Some(socket) = &self.socket else {
                break;
            };
            let Ok((n, std::net::SocketAddr::V4(addr))) = socket.recv_from(&mut buf) else {
                break;
            };
            self.observe(*addr.ip(), &buf[..n], cfg.id.as_deref(), now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearby_devices_are_local_unique_and_expire() {
        let now = Instant::now();
        let mut d = Discovery {
            next_send: Some(now + PERIOD),
            ..Default::default()
        };
        let bytes = announcement(&PeerInfo {
            id: "123456789".into(),
            name: "工作站".into(),
            platform: "windows".into(),
        });
        d.observe(Ipv4Addr::new(203, 0, 113, 2), &bytes, None, now);
        assert!(d.peers.is_empty());
        for _ in 0..2 {
            d.observe(Ipv4Addr::new(192, 168, 1, 5), &bytes, None, now);
        }
        assert_eq!(d.peers.len(), 1);
        d.peers.get_mut("123456789").unwrap().1 = now - PERIOD * 5;
        d.poll(&Config::default(), false);
        assert!(d.peers.is_empty());
    }
    #[test]
    fn discovery_filters_self_and_invalid_ids() {
        let mut peer = PeerInfo {
            id: "123456789".into(),
            name: "Mac\nmini".into(),
            platform: "macos".into(),
        };
        let bytes = announcement(&peer);
        assert_eq!(parse(&bytes, None).unwrap().name, "Macmini");
        assert!(parse(&bytes, Some(&peer.id)).is_none());
        assert!(parse(&bytes[MAGIC.len()..], None).is_none());
        peer.id.push('x');
        assert!(parse(&announcement(&peer), None).is_none());
    }
}
