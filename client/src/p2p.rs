//! One approved, video-only QUIC stream. The existing WSS session carries
//! pairing, ephemeral credentials, relay fallback and the lifetime signal.
use crate::{host_state::HostState, native};
use anyhow::{Result, anyhow, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use ice::{
    Candidate, IceAgent, IceAgentEvent, IceCreds, Protocol,
    stun::{StunMessage, StunPacket},
};
use ice::{DefaultSha1HmacProvider, Sha1HmacProvider};
use serde::Deserialize;
use serde_json::Value;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_rustls::rustls::{
    RootCertStore,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use tokio_tungstenite::tungstenite::{Message, http::Uri};

const NAME: &str = "video.yuanlian.invalid";
const SETUP: Duration = Duration::from_secs(9);
#[cfg(test)]
mod tests;

pub fn domain(url: &str) -> Option<String> {
    if !native::enabled() || std::env::var_os("YUANLIAN_DISABLE_P2P").is_some() {
        return None;
    }
    secure_host(url)
}

fn secure_host(url: &str) -> Option<String> {
    let uri = url.parse::<Uri>().ok()?;
    if uri.scheme_str()? != "wss" {
        return None;
    }
    Some(uri.host()?.trim_matches(['[', ']']).to_owned())
}

fn allowed(ip: IpAddr) -> bool {
    #[cfg(test)]
    if ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            a != 0
                && a < 224
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_private()
                && !v.is_documentation()
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(v) => {
            v.segments()[0] & 0xe000 == 0x2000
                && v.segments()[..2] != [0x2001, 0xdb8]
                && v.segments()[0] != 0x2002
        }
    }
}

#[derive(Deserialize)]
struct Config {
    port: u16,
    tickets: Tickets,
    #[serde(rename = "bindingKey")]
    binding_key: [u8; 32],
    local: IceCreds,
    remote: IceCreds,
    #[serde(skip)]
    token: [u8; 32],
}
#[derive(Deserialize)]
struct Tickets {
    #[serde(rename = "IPv4")]
    v4: String,
    #[serde(rename = "IPv6")]
    v6: String,
}

pub struct Signals {
    token: [u8; 32],
    start: Option<oneshot::Sender<Config>>,
    v4: Option<oneshot::Sender<SocketAddr>>,
    v6: Option<oneshot::Sender<SocketAddr>>,
}
pub struct Attempt {
    host: String,
    start: oneshot::Receiver<Config>,
    v4: oneshot::Receiver<SocketAddr>,
    v6: oneshot::Receiver<SocketAddr>,
}

pub fn session(host: String, token: [u8; 32]) -> (Signals, Attempt) {
    let (start, config) = oneshot::channel();
    let (v4, rx4) = oneshot::channel();
    let (v6, rx6) = oneshot::channel();
    (
        Signals {
            token,
            start: Some(start),
            v4: Some(v4),
            v6: Some(v6),
        },
        Attempt {
            host,
            start: config,
            v4: rx4,
            v6: rx6,
        },
    )
}

impl Signals {
    pub fn deliver(&mut self, msg: &Value) {
        if msg["type"] == "p2p_start" {
            if let Some(tx) = self.start.take()
                && let Ok(mut config) = serde_json::from_value::<Config>(msg["config"].clone())
            {
                // Only the authenticated TLS peers know this token.
                config.token = self.token;
                let _ = tx.send(config);
            }
        } else if msg["type"] == "p2p_peer"
            && self.start.is_none()
            && let Some(ip) = msg["address"]
                .as_str()
                .and_then(|s| s.parse::<IpAddr>().ok())
            && let Some(port @ 1024..=65535) = msg["port"].as_u64()
            && allowed(ip)
        {
            let slot = if ip.is_ipv4() {
                &mut self.v4
            } else {
                &mut self.v6
            };
            if let Some(tx) = slot.take() {
                let _ = tx.send(SocketAddr::new(ip, port as u16));
            }
        }
    }
}

// Prove receipt of the relay's STUN response on this very socket before
// the server discloses the observed address to the approved counterpart.
async fn discover(
    socket: &UdpSocket,
    server: SocketAddr,
    ticket: &str,
    key: &[u8; 32],
) -> Result<SocketAddr> {
    let mut request = [0u8; 44];
    request[20..24].copy_from_slice(&[0, 8, 0, 20]);
    request[..8].copy_from_slice(&[0, 1, 0, 24, 0x21, 0x12, 0xa4, 0x42]);
    ensure!(ticket.len() == 24);
    data_encoding::HEXLOWER
        .decode_mut(ticket.as_bytes(), &mut request[8..20])
        .map_err(|_| anyhow!("invalid ticket"))?;
    let mut reply = [0u8; 128];
    for challenge in [true, false] {
        let mac = DefaultSha1HmacProvider.sha1_hmac(key, &[&request[..20]]);
        request[24..].copy_from_slice(&mac);
        let mut success = false;
        for delay in [160, 320, 640, 900] {
            socket.send_to(&request, server).await?;
            let response = timeout(Duration::from_millis(delay), async {
                loop {
                    let (n, from) = socket.recv_from(&mut reply).await?;
                    if from == server
                        && n >= 56
                        && reply[..2] == [1, 1]
                        && reply[4..20] == request[4..20]
                        && u16::from_be_bytes([reply[2], reply[3]]) as usize + 20 == n
                    {
                        return Ok::<_, std::io::Error>(n);
                    }
                }
            })
            .await;
            let Ok(n) = response else { continue };
            let n = n?;
            let message = StunMessage::parse(&reply[..n])?;
            ensure!(message.verify(key, |k, data| DefaultSha1HmacProvider.sha1_hmac(k, data)));
            let mapped = message
                .mapped_address()
                .ok_or_else(|| anyhow!("missing mapping"))?;
            ensure!(mapped.is_ipv4() == server.is_ipv4());
            if !challenge {
                return Ok(mapped);
            }
            ensure!(reply[n - 40..n - 36] == [0xc0, 1, 0, 12]);
            request[8..20].copy_from_slice(&reply[n - 36..n - 24]);
            success = true;
            break;
        }
        ensure!(success, "STUN timeout");
    }
    bail!("missing address")
}

async fn nominate(
    socket: &UdpSocket,
    mapped: SocketAddr,
    peer: SocketAddr,
    cfg: &Config,
    controlling: bool,
) -> Result<()> {
    let local = socket.local_addr()?;
    let mut agent = IceAgent::new(cfg.local.clone());
    agent.set_controlling(controlling);
    agent.set_remote_credentials(cfg.remote.clone());
    agent.add_local_candidate(Candidate::host(local, "udp")?);
    if mapped != local {
        agent.add_local_candidate(Candidate::server_reflexive(mapped, local, "udp")?);
    }
    agent.add_remote_candidate(Candidate::host(peer, "udp")?);
    let mut buf = [0u8; 2048];
    let mut nominated = false;
    loop {
        agent.handle_timeout(Instant::now());
        while let Some(tx) = agent.poll_transmit() {
            if tx.destination == peer {
                socket.send_to(&tx.contents, peer).await?;
            }
        }
        while let Some(event) = agent.poll_event() {
            if let IceAgentEvent::NominatedSend { destination, .. } = event
                && destination == peer
            {
                nominated = true;
                if !controlling {
                    return Ok(());
                }
            }
        }
        let next = agent
            .poll_timeout()
            .unwrap_or_else(|| Instant::now() + Duration::from_millis(100));
        // The controlling agent can nominate a pair *before* sending its
        // USE-CANDIDATE check. Keep answering checks until the controlled
        // viewer starts QUIC, leaving its Initial on the socket for Quinn.
        if let Ok(result) = tokio::time::timeout_at(next.into(), socket.peek_from(&mut buf)).await {
            let (n, source) = result?;
            if nominated && source == peer && n >= 1200 && buf[0] & 0xc0 == 0xc0 {
                return Ok(());
            }
            let (n, source) = socket.recv_from(&mut buf).await?;
            if source == peer
                && let Ok(message) = StunMessage::parse(&buf[..n])
            {
                agent.handle_packet(
                    Instant::now(),
                    StunPacket {
                        proto: Protocol::Udp,
                        source,
                        destination: local,
                        message,
                    },
                );
            }
        }
    }
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.max_concurrent_bidi_streams(1u8.into())
        .max_concurrent_uni_streams(0u8.into())
        .keep_alive_interval(Some(Duration::from_secs(1)))
        .send_window(1024 * 1024)
        .max_idle_timeout(Some(Duration::from_secs(5).try_into().unwrap()));
    Arc::new(t)
}

#[derive(Clone)]
enum Role {
    Host(quinn::ServerConfig),
    Viewer(quinn::ClientConfig, Vec<u8>),
}
impl Role {
    fn host() -> Result<(Self, Vec<u8>)> {
        let rcgen::CertifiedKey { cert, key_pair } =
            rcgen::generate_simple_self_signed(vec![NAME.into()])?;
        let mut config = quinn::ServerConfig::with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
        )?;
        config.migration(false).transport_config(transport());
        Ok((Self::Host(config), cert.der().to_vec()))
    }
    fn viewer(cert: Vec<u8>) -> Result<Self> {
        ensure!((128..=2048).contains(&cert.len()));
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone().into())?;
        let mut config = quinn::ClientConfig::with_root_certificates(Arc::new(roots))?;
        config.transport_config(transport());
        Ok(Self::Viewer(config, cert))
    }
}

struct Path {
    _endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    stream: Option<(quinn::SendStream, quinn::RecvStream)>,
}

async fn handshake(
    socket: UdpSocket,
    peer: SocketAddr,
    role: Role,
    token: &[u8; 32],
) -> Result<Path> {
    let server = match &role {
        Role::Host(c) => Some(c.clone()),
        _ => None,
    };
    let endpoint = quinn::Endpoint::new(
        Default::default(),
        server,
        socket.into_std()?,
        Arc::new(quinn::TokioRuntime),
    )?;
    let (connection, stream) = match role {
        Role::Host(_) => {
            let incoming = loop {
                let incoming = endpoint
                    .accept()
                    .await
                    .ok_or_else(|| anyhow!("endpoint closed"))?;
                if incoming.remote_address() == peer {
                    break incoming;
                }
                incoming.ignore();
            };
            let conn = incoming.await?;
            let (send, mut recv) = conn.accept_bi().await?;
            let mut buf = [0u8; 32];
            recv.read_exact(&mut buf).await?;
            ensure!(&buf == token, "wrong session");
            (conn, Some((send, recv)))
        }
        Role::Viewer(config, cert) => {
            let conn = endpoint.connect_with(config, peer, NAME)?.await?;
            let identity = conn
                .peer_identity()
                .ok_or_else(|| anyhow!("no certificate"))?;
            let chain = identity.downcast_ref::<Vec<CertificateDer<'static>>>();
            ensure!(
                chain
                    .and_then(|c| c.first())
                    .is_some_and(|der| der.as_ref() == cert)
            );
            (conn, None)
        }
    };
    Ok(Path {
        _endpoint: endpoint,
        connection,
        stream,
    })
}

async fn path(
    server: SocketAddr,
    ticket: &str,
    remote: oneshot::Receiver<SocketAddr>,
    role: Role,
    cfg: &Config,
) -> Result<Path> {
    let route = UdpSocket::bind(if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .await?;
    route.connect(server).await?;
    let socket = UdpSocket::bind((route.local_addr()?.ip(), 0)).await?;
    drop(route);
    let mapped = discover(&socket, server, ticket, &cfg.binding_key).await?;
    let peer = remote.await?;
    ensure!(mapped != peer && allowed(peer.ip()) && peer.port() >= 1024);
    nominate(&socket, mapped, peer, cfg, matches!(role, Role::Host(..))).await?;
    handshake(socket, peer, role, &cfg.token).await
}

impl Attempt {
    async fn connect(self, role: Role) -> Result<Path> {
        let cfg = self.start.await?;
        ensure!(cfg.port >= 1024);
        for c in [&cfg.local, &cfg.remote] {
            ensure!(
                c.ufrag.len() == 12
                    && c.pass.len() == 32
                    && c.ufrag
                        .bytes()
                        .chain(c.pass.bytes())
                        .all(|c| c.is_ascii_hexdigit())
            );
        }
        let addresses = tokio::net::lookup_host((self.host.as_str(), cfg.port))
            .await?
            .filter(|a| allowed(a.ip()))
            .collect::<Vec<_>>();
        let mut race = FuturesUnordered::new();
        for (v4, rx, ticket) in [
            (true, self.v4, &cfg.tickets.v4),
            (false, self.v6, &cfg.tickets.v6),
        ] {
            if let Some(&addr) = addresses.iter().find(|a| a.is_ipv4() == v4) {
                race.push(path(addr, ticket, rx, role.clone(), &cfg));
            }
        }
        while let Some(result) = race.next().await {
            #[cfg(test)]
            if let Err(e) = &result {
                eprintln!("path: {e:#}");
            }
            if let Ok(mut winner) = result {
                // Only the viewer selects the winner. Without this step the
                // host and viewer might select different address families.
                if winner.stream.is_none() {
                    let (mut send, recv) = winner.connection.open_bi().await?;
                    send.write_all(&cfg.token).await?;
                    winner.stream = Some((send, recv));
                }
                return Ok(winner);
            }
        }
        bail!("no verified P2P path")
    }
}

pub async fn serve(
    attempt: Attempt,
    offer: &crate::lan::Host,
    state: &HostState,
    route: &native::Route,
) -> Result<()> {
    let (role, certificate) = Role::host()?;
    let msg =
        serde_json::json!({"type":"p2p_offer","requestId":offer.request,"certificate":certificate});
    offer
        .control
        .try_send(Message::Text(msg.to_string().into()))?;
    let mut path = timeout(SETUP, attempt.connect(role)).await??;
    send_video(&mut path, route, offer.datagrams, |n| state.record_frame(n)).await
}

async fn send_video(
    path: &mut Path,
    route: &native::Route,
    datagrams: bool,
    mut record: impl FnMut(usize),
) -> Result<()> {
    let (mut send, recv) = path.stream.take().unwrap();
    let datagrams = datagrams
        && path
            .connection
            .max_datagram_size()
            .is_some_and(|n| n >= crate::datagram::QUIC_MIN_SIZE);
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
    send.write_all(&[if datagrams { crate::datagram::MODE } else { 2 }])
        .await?;
    route.send_replace(Some(tx));
    let result = async {
        if datagrams {
            let lane = crate::datagram::Lane::Quic(path.connection.clone());
            return tokio::select! {
                r=crate::datagram::send(recv,send,lane,&mut rx,record)=>r,
                _=path.connection.closed()=>bail!("peer left"),
            };
        }
        loop {
            let packet = tokio::select! {
                _=path.connection.closed()=>bail!("peer left"),
                packet=rx.recv()=>packet.ok_or_else(||anyhow!("capture closed"))?,
            };
            ensure!(!packet.is_empty() && packet.len() <= native::LIMIT);
            timeout(Duration::from_secs(2), async {
                send.write_all(&(packet.len() as u32).to_be_bytes()).await?;
                send.write_all(&packet).await
            })
            .await??;
            record(packet.len());
        }
    }
    .await;
    route.send_replace(None);
    path.connection.close(0u8.into(), b"relay");
    result
}

pub async fn receive(
    attempt: Attempt,
    certificate: Value,
    feedback: native::Feedback,
    mut show: impl FnMut(Arc<native::Picture>, bool),
) -> Result<()> {
    let role = Role::viewer(serde_json::from_value(certificate)?)?;
    let mut path = timeout(SETUP, attempt.connect(role)).await??;
    let v6 = path.connection.remote_address().is_ipv6();
    let (send, recv) = path.stream.take().unwrap();
    let lane = crate::datagram::Lane::Quic(path.connection.clone());
    let result =
        crate::lan::receive_native(recv, None, Some((Box::new(send), lane)), feedback, |p| {
            show(p, v6)
        })
        .await;
    path.connection.close(0u8.into(), b"relay");
    result
}
