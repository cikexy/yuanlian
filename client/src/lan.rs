//! Upgrade an authenticated LAN rendezvous to QUIC, retaining legacy video support.
use crate::{datagram, host_state::HostState, video};
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{ClientConfig, RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer},
};
use tokio_tungstenite::tungstenite::Message;

const NAME: &str = "session.yuanlian.invalid";
const HANDSHAKE: Duration = Duration::from_secs(3);
const MAX_JPEG: usize = 32 * 1024 * 1024;

pub struct Raw {
    pub pixels: image::RgbaImage,
    pub max_width: u32,
    pub quality: u8,
    pub fps: u32,
}
pub type Frames = watch::Sender<Option<Arc<Raw>>>;
pub type Source = watch::Receiver<Option<Arc<Raw>>>;
pub async fn latest(source: &mut Source) -> Result<Arc<Raw>> {
    source.changed().await?;
    source
        .borrow_and_update()
        .clone()
        .ok_or_else(|| anyhow::anyhow!("empty capture"))
}
pub struct Host {
    pub datagrams: bool,
    pub local_ip: IpAddr,
    pub request: String,
    pub control: mpsc::Sender<Message>,
}

#[derive(Serialize, Deserialize)]
struct Offer {
    #[serde(default)]
    mux: bool,
    #[serde(default)]
    datagrams: bool,
    #[serde(default)]
    native: bool,
    address: SocketAddrV4,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    alternates: Vec<SocketAddrV4>,
    certificate: Vec<u8>,
    token: [u8; 32],
}

const MAX_PATHS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Network {
    ip: Ipv4Addr,
    prefix: u8,
}

impl Network {
    fn contains(self, remote: Ipv4Addr) -> bool {
        #[cfg(test)]
        if self.ip == Ipv4Addr::LOCALHOST && remote == self.ip {
            return true;
        }
        if !self.ip.is_private()
            || !remote.is_private()
            || self.ip == remote
            || !(1..=30).contains(&self.prefix)
        {
            return false;
        }
        // Do not broaden to the entire private address space on a /8 adapter.
        let mask = u32::MAX << (32 - self.prefix);
        let peer = u32::from(remote);
        let diff = u32::from(self.ip) ^ peer;
        diff <= 0xffff && diff & mask == 0 && peer & !mask != 0 && peer & !mask != !mask
    }
}

fn prioritize(preferred: IpAddr, mut nets: Vec<Network>) -> Vec<Network> {
    nets.retain(|n| n.ip.is_private() && (1..=30).contains(&n.prefix));
    nets.sort_by_key(|n| {
        (
            IpAddr::V4(n.ip) != preferred.to_canonical(),
            std::cmp::Reverse(n.prefix),
        )
    });
    nets
}

fn networks(preferred: IpAddr) -> Vec<Network> {
    #[cfg(test)]
    if std::env::var_os("YUANLIAN_TEST_WAN").is_some() {
        return Vec::new();
    }
    #[cfg(test)]
    if std::env::var_os("YUANLIAN_TEST_LAN").is_some() {
        return vec![Network {
            ip: Ipv4Addr::LOCALHOST,
            prefix: 8,
        }];
    }
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return vec![];
    };
    let nets = interfaces
        .into_iter()
        .filter(|i| i.is_oper_up() && !i.is_p2p)
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) => Some(Network {
                ip: a.ip,
                prefix: a.prefixlen,
            }),
            _ => None,
        })
        .collect();
    prioritize(preferred, nets)
}

pub(crate) fn same_lan(local: IpAddr, peer: IpAddr) -> bool {
    let (IpAddr::V4(local), IpAddr::V4(peer)) = (local, peer) else {
        return false;
    };
    local.is_private()
        && peer.is_private()
        && networks(local.into())
            .iter()
            .any(|n| n.ip == local && n.contains(peer))
}

fn paths(offer: &Offer, nets: &[Network]) -> Vec<(Ipv4Addr, SocketAddrV4)> {
    let mut paths = Vec::new();
    for addr in std::iter::once(&offer.address)
        .chain(&offer.alternates)
        .take(MAX_PATHS)
    {
        if addr.port() < 1024 || (!cfg!(test) && nets.iter().any(|n| n.ip == *addr.ip())) {
            continue;
        }
        if let Some(local) = nets.iter().find(|n| n.contains(*addr.ip())) {
            let path = (local.ip, *addr);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

impl Host {
    fn report_lan(&self, reason: &str) {
        let status =
            serde_json::json!({"type":"video_status","requestId":self.request,"lan":reason});
        let _ = self
            .control
            .try_send(Message::Text(status.to_string().into()));
    }

    pub async fn serve(
        self,
        frames: Frames,
        state: Arc<HostState>,
        route: crate::native::Route,
        p2p: Option<crate::p2p::Attempt>,
        link: crate::mux::Link,
    ) {
        let locals = networks(self.local_ip);
        let mut p2p = p2p;
        let fallback = |attempt| async {
            if let Err(error) = crate::p2p::serve(attempt, &self, &state, &route, &link).await {
                state.log(
                    "info",
                    format!("P2P 画面通道未建立或已断开，使用中继：{error}"),
                );
            }
        };
        if locals.is_empty() {
            self.report_lan("not_private");
            if let Some(attempt) = p2p {
                fallback(attempt).await;
            }
            return;
        }
        let mut allow_hardware = true;
        let mut native = crate::native::enabled();
        let mut reconnects = 0;
        let mut mux = true;
        // Refresh the offer after a resolution change. Never loop on a broken
        // device or network. No subscriber during setup means JPEG via relay.
        for _ in 0..8 {
            let (mut socket, hardware) = match timeout(
                if p2p.is_some() {
                    Duration::from_millis(1200)
                } else {
                    HANDSHAKE
                },
                self.accept_mode(&locals, native, mux),
            )
            .await
            {
                Ok(Ok(connection)) => connection,
                Ok(Err(error)) => {
                    state.log("info", format!("直连未建立：{error}"));
                    self.report_lan("setup_failed");
                    if let Some(attempt) = p2p {
                        fallback(attempt).await;
                    }
                    return;
                }
                Err(_) => {
                    self.report_lan("timeout");
                    if let Some(attempt) = p2p {
                        fallback(attempt).await;
                    }
                    return;
                }
            };
            if hardware == 4 {
                let (tcp, tls) = socket.get_ref();
                let (Ok(addr), Ok(peer), Ok(token)) = (
                    tcp.local_addr(),
                    tcp.peer_addr(),
                    tls.export_keying_material([0; 32], b"EXPORTER-Yuanlian-QUIC-v1", None),
                ) else {
                    return;
                };
                let upgrade = crate::p2p::lan_upgrade(&mut socket, addr.ip(), peer, true, token);
                if let Ok(Ok(path)) = timeout(Duration::from_millis(1250), upgrade).await {
                    drop(socket);
                    let _ =
                        crate::p2p::host_session(path, &route, self.datagrams, &state, &link).await;
                    if reconnects >= 2 {
                        return;
                    }
                    reconnects += 1;
                } else {
                    mux = false;
                }
                continue;
            }
            // A verified LAN path wins. Never replace a live LAN stream with QUIC.
            p2p = None;
            if hardware == datagram::MODE && native {
                let upgraded = timeout(HANDSHAKE, host_udp(&mut socket)).await;
                match upgraded {
                    Ok(Ok(Some(lane))) => {
                        let (tx, mut rx) = mpsc::channel(4);
                        route.send_replace(Some(tx));
                        let (r, w) = tokio::io::split(socket);
                        let result =
                            datagram::send(r, w, lane, &mut rx, |n| state.record_frame(n)).await;
                        route.send_replace(None);
                        if let Err(err) = result {
                            state.log("info", format!("局域网数据报通道已结束：{err}"));
                        }
                        return;
                    }
                    Ok(Ok(None)) => {} // The original TLS socket remains usable.
                    _ => return,
                }
            }
            if matches!(hardware, 2 | datagram::MODE) && native {
                let mut codec_failed = false;
                let mut delivered = 0usize;
                let mut write_timeout = false;
                let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
                route.send_replace(Some(tx));
                let result = async {
                    socket.write_u8(2).await?;
                    while let Some(packet) = timeout(HANDSHAKE, rx.recv()).await? {
                        if packet.is_empty() {
                            codec_failed = true;
                            bail!("native encoder stopped");
                        }
                        let write = timeout(Duration::from_secs(1), async {
                            socket.write_u32(packet.len() as u32).await?;
                            socket.write_all(&packet).await?;
                            socket.flush().await
                        })
                        .await;
                        write_timeout = write.is_err();
                        write??;
                        state.record_frame(packet.len());
                        delivered += 1;
                    }
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                route.send_replace(None);
                if let Err(error) = result {
                    state.log("info", format!("原生直连结束：{error}"));
                }
                // Network stalls do not imply a broken codec. A fresh TLS
                // session must start with an IDR, never a partial old packet.
                if !codec_failed && (write_timeout || delivered >= 30) {
                    if reconnects >= 2 {
                        state.log("info", "画面直连持续拥堵，继续通过中继发送 H.264");
                        return;
                    }
                    reconnects += 1;
                    state.log("info", "正在重新建立 H.264 画面直连");
                } else {
                    native = false;
                }
                continue;
            }
            let mut source = frames.subscribe();
            if hardware == 1 && allow_hardware {
                let Ok(first) = latest(&mut source).await else {
                    return;
                };
                if let Some(encoder) = video::encoder(&first) {
                    let result = video::send(encoder, first, source, &mut socket, |frames, n| {
                        state.record_video_chunk(frames, n)
                    })
                    .await;
                    if result.is_err() {
                        allow_hardware = false;
                        state.log("info", "硬件视频通道已关闭，尝试局域网 JPEG");
                    }
                    continue;
                }
            }
            let _ = send_jpeg(&mut socket, source, |n| state.record_frame(n)).await;
            state.log("info", "局域网画面通道已关闭，恢复中继传输");
            return;
        }
    }

    #[cfg(test)]
    async fn accept(
        &self,
        locals: &[Network],
        native: bool,
    ) -> Result<(tokio_rustls::server::TlsStream<TcpStream>, u8)> {
        self.accept_mode(locals, native, true).await
    }
    async fn accept_mode(
        &self,
        locals: &[Network],
        native: bool,
        mux: bool,
    ) -> Result<(tokio_rustls::server::TlsStream<TcpStream>, u8)> {
        let mut listeners = Vec::new();
        let mut addresses = Vec::new();
        for &net in locals {
            if addresses.iter().any(|a: &SocketAddrV4| *a.ip() == net.ip) {
                continue;
            }
            if let Ok(listener) = TcpListener::bind((net.ip, 0)).await {
                addresses.push(SocketAddrV4::new(net.ip, listener.local_addr()?.port()));
                listeners.push((net, listener));
                if listeners.len() == MAX_PATHS {
                    break;
                }
            }
        }
        ensure!(!listeners.is_empty(), "no LAN listener");
        let rcgen::CertifiedKey { cert, key_pair } =
            rcgen::generate_simple_self_signed(vec![NAME.to_owned()])?;
        let config = ServerConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
        )?;
        let offer = Offer {
            mux: mux && std::env::var_os("YUANLIAN_DISABLE_P2P").is_none(),
            datagrams: self.datagrams && native,
            native,
            address: addresses.remove(0),
            alternates: addresses,
            certificate: cert.der().to_vec(),
            token: rand::random(),
        };
        let message =
            serde_json::json!({"type":"lan_video","requestId":self.request,"offer":offer});
        self.control
            .try_send(Message::Text(message.to_string().into()))?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let mut attempts = FuturesUnordered::new();
        for (net, listener) in listeners {
            let acceptor = acceptor.clone();
            let expected = offer.token;
            let datagrams = offer.datagrams;
            attempts.push(async move {
                let (socket, peer) = listener.accept().await?;
                ensure!(matches!(peer.ip(), IpAddr::V4(ip) if net.contains(ip)));
                socket.set_nodelay(true)?;
                let mut stream = acceptor.accept(socket).await?;
                let mut token = [0; 32];
                stream.read_exact(&mut token).await?;
                ensure!(expected == token);
                let hardware = stream.read_u8().await?;
                ensure!(
                    hardware <= 1
                        || (hardware == 4 && mux)
                        || (hardware == 2 && native)
                        || (hardware == datagram::MODE && datagrams)
                );
                Ok::<_, anyhow::Error>((stream, hardware))
            });
        }
        while let Some(result) = attempts.next().await {
            if result.is_ok() {
                return result;
            }
        }
        bail!("LAN authentication failed")
    }
}

async fn send_jpeg(
    mut socket: impl tokio::io::AsyncWrite + Unpin,
    mut source: Source,
    mut record: impl FnMut(usize),
) -> Result<()> {
    socket.write_u8(0).await?;
    loop {
        let raw = latest(&mut source).await?;
        let jpeg = tokio::task::spawn_blocking(move || {
            crate::host_capture::encode_capture(&raw.pixels, raw.max_width, raw.quality)
        })
        .await??;
        ensure!(jpeg.jpeg.len() <= MAX_JPEG, "oversized JPEG");
        timeout(Duration::from_secs(1), async {
            socket.write_u32(jpeg.jpeg.len() as u32).await?;
            socket.write_all(&jpeg.jpeg).await?;
            socket.flush().await
        })
        .await??;
        record(jpeg.jpeg.len());
    }
}

async fn connect_on(
    offer: Offer,
    hardware: u8,
    nets: &[Network],
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let paths = paths(&offer, nets);
    ensure!(!paths.is_empty(), "different subnet");
    ensure!(offer.certificate.len() <= 2048);
    let mut roots = RootCertStore::empty();
    roots.add(offer.certificate.clone().into())?;
    let config = ClientConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let mut attempts = FuturesUnordered::new();
    for (ip, addr) in paths {
        let connector = connector.clone();
        let cert = &offer.certificate;
        attempts.push(async move {
            let socket = tokio::net::TcpSocket::new_v4()?;
            socket.bind((ip, 0).into())?;
            let socket = socket.connect(addr.into()).await?;
            socket.set_nodelay(true)?;
            let stream = connector.connect(NAME.try_into()?, socket).await?;
            ensure!(
                stream
                    .get_ref()
                    .1
                    .peer_certificates()
                    .and_then(|c| c.first())
                    .is_some_and(|c| c.as_ref() == cert.as_slice())
            );
            Ok::<_, anyhow::Error>(stream)
        });
    }
    // Only the winning, certificate-verified path receives the session token.
    while let Some(result) = attempts.next().await {
        if let Ok(mut stream) = result {
            stream.write_all(&offer.token).await?;
            stream.write_u8(hardware).await?;
            stream.flush().await?;
            return Ok(stream);
        }
    }
    bail!("no verified LAN path")
}

async fn host_udp(
    stream: &mut tokio_rustls::server::TlsStream<TcpStream>,
) -> Result<Option<datagram::Lane>> {
    let (tcp, tls) = stream.get_ref();
    let secret =
        zeroize::Zeroizing::new(tls.export_keying_material([0; 64], datagram::EXPORTER, None)?);
    let (local, remote) = (tcp.local_addr()?, tcp.peer_addr()?);
    let lane = datagram::negotiate(stream, local, remote, &secret, true).await?;
    if lane.is_some() {
        stream.write_u8(datagram::MODE).await?;
        stream.flush().await?;
    }
    Ok(lane)
}
async fn viewer_udp(
    stream: &mut tokio_rustls::client::TlsStream<TcpStream>,
) -> Result<Option<datagram::Lane>> {
    let (tcp, tls) = stream.get_ref();
    let secret =
        zeroize::Zeroizing::new(tls.export_keying_material([0; 64], datagram::EXPORTER, None)?);
    let (local, remote) = (tcp.local_addr()?, tcp.peer_addr()?);
    datagram::negotiate(stream, local, remote, &secret, false).await
}
pub async fn receive(
    local: IpAddr,
    value: serde_json::Value,
    link: &crate::mux::Link,
    feedback: crate::native::Feedback,
    display: impl FnMut(video::Decoded),
    native_display: impl FnMut(Arc<crate::native::Picture>),
) -> Result<()> {
    let offer: Offer = serde_json::from_value(value)?;
    let locals = networks(local);
    ensure!(!locals.is_empty(), "no local network");
    let decoder = video::decoder();
    let mode = if offer.mux && std::env::var_os("YUANLIAN_DISABLE_P2P").is_none() {
        4
    } else if offer.native && crate::native::enabled() {
        if offer.datagrams && datagram::enabled() {
            datagram::MODE
        } else {
            2
        }
    } else {
        decoder.is_some() as u8
    };
    let mut stream = timeout(HANDSHAKE, connect_on(offer, mode, &locals))
        .await
        .map_err(|_| anyhow::anyhow!("LAN timeout"))??;
    if mode == 4 {
        let (tcp, tls) = stream.get_ref();
        let (addr, peer, token) = (
            tcp.local_addr()?,
            tcp.peer_addr()?,
            tls.export_keying_material([0; 32], b"EXPORTER-Yuanlian-QUIC-v1", None)?,
        );
        let path = timeout(
            HANDSHAKE,
            crate::p2p::lan_upgrade(&mut stream, addr.ip(), peer, false, token),
        )
        .await??;
        drop(stream);
        return crate::p2p::viewer_session(path, link, feedback, native_display).await;
    }
    if mode == datagram::MODE
        && let Some(lane) = timeout(HANDSHAKE, viewer_udp(&mut stream)).await??
    {
        let (r, w) = tokio::io::split(stream);
        return receive_native(
            r,
            Some(HANDSHAKE),
            Some((Box::new(w), lane)),
            feedback,
            native_display,
        )
        .await;
    }
    if mode < 2 {
        return receive_stream(stream, decoder, display).await;
    }
    receive_native(stream, Some(HANDSHAKE), None, feedback, native_display).await
}

pub(crate) async fn receive_native(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    idle_timeout: Option<Duration>,
    datagrams: Option<(
        Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
        datagram::Lane,
    )>,
    feedback: crate::native::Feedback,
    mut native_display: impl FnMut(Arc<crate::native::Picture>),
) -> Result<()> {
    let mode = timeout(HANDSHAKE, stream.read_u8()).await??;
    ensure!(mode == 2 || (mode == datagram::MODE && datagrams.is_some()));
    let (input, mut frames) = crate::native::worker(true, feedback);
    let read = async {
        if mode == datagram::MODE
            && let Some((writer, lane)) = datagrams
        {
            return datagram::receive(stream, writer, lane, &input).await;
        }
        loop {
            // QUIC keepalives detect a dead path even when a minimized window
            // intentionally pauses capture. TLS/TCP still needs an idle bound.
            let len = match idle_timeout {
                Some(limit) => timeout(limit, stream.read_u32()).await??,
                None => stream.read_u32().await?,
            } as usize;
            ensure!(
                len > 0 && len <= crate::native::LIMIT,
                "oversized native packet"
            );
            let mut packet = vec![0; len];
            let start = std::time::Instant::now();
            timeout(HANDSHAKE, stream.read_exact(&mut packet)).await??;
            let elapsed = start.elapsed().as_micros() as u32;
            timeout(HANDSHAKE, input.direct(packet, elapsed)).await??;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let render = async {
        while frames.changed().await.is_ok() {
            if let Some(p) = frames.borrow_and_update().clone() {
                native_display(p);
            }
        }
        bail!("hardware decode stopped")
    };
    tokio::select! {r=read=>r,r=render=>r}
}

async fn receive_stream(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    decoder: Option<tokio::process::Command>,
    mut display: impl FnMut(video::Decoded),
) -> Result<()> {
    match timeout(HANDSHAKE, stream.read_u8()).await?? {
        0 => {
            // Read while decoding so a slow viewer never builds up a queue of old desktops.
            let (tx, mut rx) = watch::channel(None);
            let read = async {
                let mut total = 0usize;
                loop {
                    let bytes = timeout(HANDSHAKE, async {
                        let len = stream.read_u32().await? as usize;
                        ensure!(len > 0 && len <= MAX_JPEG);
                        let mut bytes = vec![0; len];
                        stream.read_exact(&mut bytes).await?;
                        Ok::<_, anyhow::Error>(bytes)
                    })
                    .await??;
                    total = total.wrapping_add(bytes.len());
                    if tx.send(Some((Arc::new(bytes), total))).is_err() {
                        break;
                    }
                }
                Ok::<(), anyhow::Error>(())
            };
            let decode = async {
                let mut previous = 0;
                while rx.changed().await.is_ok() {
                    let Some((bytes, total)) = rx.borrow_and_update().clone() else {
                        continue;
                    };
                    let len = total.wrapping_sub(previous);
                    previous = total;
                    let start = std::time::Instant::now();
                    let image = tokio::task::spawn_blocking(move || {
                        let mut decoder = image::ImageReader::with_format(
                            std::io::Cursor::new(bytes.as_slice()),
                            image::ImageFormat::Jpeg,
                        );
                        let mut limits = image::Limits::default();
                        limits.max_image_width = Some(3840);
                        limits.max_image_height = Some(8192);
                        limits.max_alloc = Some(128 * 1024 * 1024);
                        decoder.limits(limits);
                        decoder.decode().map(|img| img.into_rgba8())
                    })
                    .await??;
                    display(video::Decoded {
                        image,
                        bytes: len,
                        decode_ms: Some(start.elapsed().as_millis() as u32),
                    });
                }
                Ok::<(), anyhow::Error>(())
            };
            tokio::select! {r=read=>r, r=decode=>r}
        }
        1 if decoder.is_some() => video::receive(decoder.unwrap(), stream, display).await,
        _ => bail!("unsupported LAN stream"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOOPBACK: Network = Network {
        ip: Ipv4Addr::LOCALHOST,
        prefix: 8,
    };
    async fn connect(offer: Offer, mode: u8) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
        connect_on(offer, mode, &[LOOPBACK]).await
    }
    #[test]
    fn relay_route_does_not_hide_private_interfaces() {
        let a = Network {
            ip: Ipv4Addr::new(10, 10, 10, 25),
            prefix: 23,
        };
        let b = Network {
            ip: Ipv4Addr::new(192, 168, 1, 5),
            prefix: 25,
        };
        assert_eq!(prioritize(LOOPBACK.ip.into(), vec![LOOPBACK, a]), vec![a]);
        assert_eq!(prioritize(b.ip.into(), vec![a, b]), vec![b, a]);
        assert!(a.contains(Ipv4Addr::new(10, 10, 11, 25)));
        assert!(!a.contains(Ipv4Addr::new(10, 10, 11, 255)));
        assert!(!b.contains(Ipv4Addr::new(192, 168, 1, 128)));
        assert!(!b.contains(Ipv4Addr::new(192, 168, 1, 127)));
        let good = SocketAddrV4::new(Ipv4Addr::new(10, 10, 11, 25), 60123);
        let offer = Offer {
            mux: std::env::var_os("YUANLIAN_DISABLE_P2P").is_none(),
            datagrams: false,
            native: true,
            address: SocketAddrV4::new(b.ip, 60123),
            alternates: vec![SocketAddrV4::new(*good.ip(), 22), good, good],
            certificate: vec![],
            token: [0; 32],
        };
        assert_eq!(paths(&offer, &[a, b]), vec![(a.ip, good)]);
    }
    #[test]
    fn offers_stay_on_the_local_private_network() {
        let local = Ipv4Addr::new(10, 10, 10, 25);
        let net = Network {
            ip: local,
            prefix: 24,
        };
        assert!(net.contains(Ipv4Addr::new(10, 10, 10, 24)));
        for target in [
            local,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(10, 10, 11, 24),
            Ipv4Addr::new(10, 10, 10, 255),
            Ipv4Addr::new(8, 8, 8, 8),
        ] {
            assert!(!net.contains(target));
        }
    }
    #[tokio::test]
    async fn direct_jpeg_releases_capture_to_relay_on_disconnect() {
        let (tx, source) = watch::channel(None);
        let (host, viewer) = tokio::io::duplex(2048);
        let frame = Arc::new(Raw {
            pixels: image::RgbaImage::from_pixel(800, 600, image::Rgba([25, 170, 65, 255])),
            max_width: 640,
            quality: 70,
            fps: 60,
        });
        let sender = tokio::spawn(send_jpeg(host, source, |_| {}));
        tx.send(Some(frame.clone())).unwrap();
        let (ready, mut received) = mpsc::channel(1);
        let reader = tokio::spawn(receive_stream(viewer, None, move |frame| {
            ready.try_send(frame.image.dimensions()).unwrap()
        }));
        assert_eq!(
            timeout(HANDSHAKE, received.recv()).await.unwrap(),
            Some((640, 480))
        );
        reader.abort();
        let _ = reader.await;
        tx.send(Some(frame)).unwrap();
        assert!(timeout(HANDSHAKE, sender).await.unwrap().unwrap().is_err());
        assert!(tx.is_closed());
    }
    #[tokio::test]
    #[ignore = "requires local hardware encoder, decoder and FFmpeg"]
    async fn hardware_roundtrip() -> Result<()> {
        let (control, mut rx) = mpsc::channel(1);
        let host = Host {
            datagrams: false,
            control,
            request: "test".into(),
            local_ip: Ipv4Addr::LOCALHOST.into(),
        };
        let task = tokio::spawn(async move { host.accept(&[LOOPBACK], false).await });
        let msg = rx.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text().unwrap())?;
        let mut client = connect(serde_json::from_value(value["offer"].clone())?, 1).await?;
        let (server, hw) = task.await??;
        assert_eq!(hw, 1);
        let (tx, source) = watch::channel(None);
        let frame = Arc::new(Raw {
            pixels: image::RgbaImage::from_pixel(1920, 1080, image::Rgba([25, 170, 65, 255])),
            max_width: 1920,
            quality: 70,
            fps: 60,
        });
        let encoder = video::encoder(&frame).expect("encoder");
        let decoder = video::decoder().expect("decoder");
        let start = std::time::Instant::now();
        let mut count = 0;
        let mut first = None;
        let mut last = None;
        let receive = async {
            ensure!(client.read_u8().await? == 1);
            video::receive(decoder, client, |out| {
                assert_eq!(out.image.dimensions(), (1920, 1080));
                assert!(out.image.get_pixel(20, 20)[1].abs_diff(170) < 10);
                first.get_or_insert(start.elapsed());
                last = Some(start.elapsed());
                count += 1;
            })
            .await
        };
        let send = video::send(encoder, frame.clone(), source, server, |_, _| {});
        let feed = async {
            let mut tick = tokio::time::interval(Duration::from_micros(16667));
            loop {
                tick.tick().await;
                if start.elapsed() >= Duration::from_secs(4) {
                    break;
                }
                tx.send(Some(frame.clone())).unwrap();
            }
        };
        tokio::select! {
            r=send=>r?,
            r=receive=>r?,
            _=feed=>{},
        }
        println!("TLS + H264 1080p: {count} frames, first {first:?}, last {last:?}");
        assert!(count >= 20);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_native_length_closes_before_allocation() {
        let (mut sender, receiver) = tokio::io::duplex(16);
        sender.write_u8(2).await.unwrap();
        sender.write_u32(u32::MAX).await.unwrap();
        let result = receive_native(receiver, Some(HANDSHAKE), None, None, |_| {
            panic!("unexpected frame")
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("oversized"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires hardware H.264 decoder, sends only a synthetic green frame over loopback"]
    async fn native_tls_roundtrip() -> Result<()> {
        let (control, mut rx) = mpsc::channel(1);
        let host = Host {
            datagrams: false,
            control,
            request: "local-test".into(),
            local_ip: Ipv4Addr::LOCALHOST.into(),
        };
        let task = tokio::spawn(async move { host.accept(&[LOOPBACK], true).await });
        let msg = rx.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
        let offer: Offer = serde_json::from_value(value["offer"].clone())?;
        ensure!(offer.native);
        let client = connect(offer, 2).await?;
        let (mut sender, mode) = task.await??;
        ensure!(mode == 2);
        sender.write_u8(mode).await?;
        let (ready, mut output) = mpsc::channel(1);
        let reader = tokio::spawn(receive_native(
            client,
            Some(HANDSHAKE),
            None,
            None,
            move |p| {
                let _ = ready.try_send(p);
            },
        ));
        for seq in 0u32..4 {
            let mut packet = b"YLV2".to_vec();
            for v in [(320 << 16) | 180, 1, seq, 123, 456] {
                packet.extend(v.to_be_bytes());
            }
            packet.extend(include_bytes!("testdata/green.h264"));
            sender.write_u32(packet.len() as u32).await?;
            sender.write_all(&packet).await?;
            sender.flush().await?;
        }
        let frame = timeout(HANDSHAKE, output.recv())
            .await?
            .ok_or_else(|| anyhow::anyhow!("decoder stopped"))?;
        reader.abort();
        assert_eq!((frame.w, frame.h), (320, 180));
        assert_eq!((frame.stats.capture_us, frame.stats.encode_us), (123, 456));
        assert!(frame.stats.read_us.is_some());
        let rgb = crate::video_render::rgb(&frame);
        assert!(
            rgb.pixels
                .iter()
                .all(|p| p.g() > 180 && p.r() < 60 && p.b() < 60)
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn encrypted_udp_tls_roundtrip() -> Result<()> {
        let (control, mut offers) = mpsc::channel(1);
        let host = Host {
            datagrams: true,
            control,
            request: "raw-test".into(),
            local_ip: LOOPBACK.ip.into(),
        };
        let task = tokio::spawn(async move {
            let (mut stream, mode) = host.accept(&[LOOPBACK], true).await?;
            ensure!(mode == datagram::MODE);
            let lane = host_udp(&mut stream)
                .await?
                .ok_or_else(|| anyhow::anyhow!("no UDP"))?;
            Ok::<_, anyhow::Error>((stream, lane))
        });
        let msg = offers.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
        let offer: Offer = serde_json::from_value(value["offer"].clone())?;
        assert!(offer.datagrams);
        let mut client = connect(offer, datagram::MODE).await?;
        let viewer = timeout(HANDSHAKE, viewer_udp(&mut client)).await??.unwrap();
        let (server, sender) = task.await??;
        assert_eq!(client.read_u8().await?, datagram::MODE);
        let (ar, aw) = tokio::io::split(server);
        let (br, bw) = tokio::io::split(client);
        let (input, mut output) = crate::native::queue(8);
        let (tx, mut rx) = mpsc::channel(8);
        let run = async {
            let mut frames = datagram::sample_frames();
            assert_eq!(frames.len(), 8);
            // Exercise both single and multi-datagram pictures and a large reliable frame.
            frames[3].resize(12117, 1);
            frames[5].resize(60000, 2);
            for (i, frame) in frames.iter().enumerate() {
                tx.send(frame.clone()).await?;
                let (packet, _, _, stats) = output.recv().await.unwrap();
                assert_eq!(&packet, frame);
                let d = stats.unwrap();
                assert!(!d.fallback);
                assert_eq!(d.frames, i as u64 - u64::from(i >= 5));
            }
            Ok::<_, anyhow::Error>(())
        };
        timeout(HANDSHAKE, async {
            tokio::select! {
                r=datagram::send(ar,aw,sender,&mut rx,|_|{})=>r,
                r=datagram::receive(br,bw,viewer,&input)=>r,
                r=run=>r,
            }
        })
        .await?
    }

    #[tokio::test]
    async fn verified_alternate_wins_while_primary_stalls() -> Result<()> {
        let (control, mut rx) = mpsc::channel(1);
        let host = Host {
            datagrams: false,
            local_ip: LOOPBACK.ip.into(),
            control,
            request: "race".into(),
        };
        let task = tokio::spawn(async move { host.accept(&[LOOPBACK], true).await });
        let msg = rx.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
        let mut offer: Offer = serde_json::from_value(value["offer"].clone())?;
        assert!(offer.alternates.is_empty());
        let stalled = TcpListener::bind((LOOPBACK.ip, 0)).await?;
        offer.alternates.push(offer.address);
        offer.address = SocketAddrV4::new(LOOPBACK.ip, stalled.local_addr()?.port());
        let _client = timeout(HANDSHAKE, connect(offer, 2)).await??;
        assert_eq!(timeout(HANDSHAKE, task).await???.1, 2);
        Ok(())
    }

    #[tokio::test]
    async fn paired_stream_requires_session_token() {
        for valid in [false, true] {
            let (control, mut rx) = mpsc::channel(1);
            let host = Host {
                datagrams: false,
                control,
                request: "test".into(),
                local_ip: Ipv4Addr::LOCALHOST.into(),
            };
            let task = tokio::spawn(async move { host.accept(&[LOOPBACK], false).await });
            let msg = rx.recv().await.unwrap();
            let value: serde_json::Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            let mut offer: Offer = serde_json::from_value(value["offer"].clone()).unwrap();
            if !valid {
                offer.token[0] ^= 1;
            }
            let _client = connect(offer, 1).await.unwrap();
            assert_eq!(task.await.unwrap().is_ok(), valid);
        }
    }
}
