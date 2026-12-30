//! One approved QUIC session with independent streams. The existing WSS session carries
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
#[cfg(test)]
pub(crate) use tests::extension_pair;

pub fn domain(url: &str) -> Option<String> {
    if std::env::var_os("YUANLIAN_DISABLE_P2P").is_some() {
        return None;
    }
    #[cfg(test)]
    if std::env::var_os("YUANLIAN_TEST_WAN").is_some() && url.starts_with("ws://127.0.0.1:") {
        return Some("127.0.0.1".into());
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
    #[serde(default)]
    nodes: Vec<String>,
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
#[derive(Clone, Copy, Debug, Default, serde::Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Options {
    pub port: u16,
    pub map: bool,
}

pub struct Attempt {
    options: Options,
    host: String,
    start: oneshot::Receiver<Config>,
    v4: oneshot::Receiver<SocketAddr>,
    v6: oneshot::Receiver<SocketAddr>,
}

pub fn session(host: String, token: [u8; 32], options: Options) -> (Signals, Attempt) {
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
            options,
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
    t.max_concurrent_bidi_streams(6u8.into())
        .congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()))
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
        config.migration(true).transport_config(transport());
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

struct Lease(portmapper::Client);
impl Lease {
    async fn open(local: SocketAddr, enabled: bool) -> Option<Self> {
        let IpAddr::V4(ip) = local.ip() else {
            return None;
        };
        if !enabled || !ip.is_private() {
            return None;
        }
        let lease = Self(portmapper::Client::default());
        let mut external = lease.0.watch_external_address();
        let _ = timeout(Duration::from_millis(750), lease.0.probe()).await;
        lease
            .0
            .update_local_port(std::num::NonZeroU16::new(local.port())?);
        // Still use authenticated STUN on the very same socket. A gateway
        // response alone never grants authority to contact another address.
        let _ = timeout(Duration::from_millis(600), external.changed()).await;
        Some(lease)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.deactivate();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let service = self.0.clone();
            rt.spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(service);
            });
        }
    }
}

pub(crate) struct Path {
    lease: Option<Lease>,
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    stream: Option<(quinn::SendStream, quinn::RecvStream)>,
}

#[cfg(test)]
impl Path {
    pub(crate) fn test_video(&mut self) -> (quinn::Connection, (quinn::SendStream,quinn::RecvStream)) {
        (self.connection.clone(),self.stream.take().unwrap())
    }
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
        lease: None,
        endpoint: endpoint,
        connection,
        stream,
    })
}

async fn bind_udp(ip: IpAddr, preferred: u16) -> Result<UdpSocket> {
    if preferred >= 1024
        && let Ok(s) = UdpSocket::bind((ip, preferred)).await
    {
        return Ok(s);
    }
    if let Some(port) = std::env::var("YUANLIAN_P2P_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p >= 1024)
        && let Ok(s) = UdpSocket::bind((ip, port)).await
    {
        return Ok(s);
    }
    Ok(UdpSocket::bind((ip, 0)).await?)
}

// Only addresses supplied on the authenticated signaling connection are
// eligible. Prefer independent listeners over repeated A/AAAA answers.
fn listeners(primary: &[SocketAddr], nodes: &[String], v4: bool) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let primary = primary.iter().copied().filter(|a| a.is_ipv4() == v4);
    for a in primary
        .clone()
        .take(1)
        .chain(
            nodes
                .iter()
                .take(4)
                .filter_map(|s| s.parse::<SocketAddr>().ok()),
        )
        .chain(primary.skip(1))
    {
        if a.is_ipv4() == v4
            && a.port() >= 1024
            && allowed(a.ip())
            && !out.contains(&a)
            && !matches!(a,SocketAddr::V6(ip) if ip.scope_id()!=0)
        {
            out.push(a);
            if out.len() == 3 {
                break;
            }
        }
    }
    out
}

async fn path(
    servers: Vec<SocketAddr>,
    options: Options,
    ticket: &str,
    remote: oneshot::Receiver<SocketAddr>,
    role: Role,
    cfg: &Config,
) -> Result<Path> {
    let server = servers[0];
    if server.is_ipv4() {
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    let route = UdpSocket::bind(if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .await?;
    route.connect(server).await?;
    let socket = bind_udp(route.local_addr()?.ip(), options.port).await?;
    drop(route);
    let lease = Lease::open(socket.local_addr()?, options.map).await;
    let mut mapped = None;
    for (i, addr) in servers.iter().enumerate() {
        let budget = if i + 1 < servers.len() { 780 } else { 4200 };
        if let Ok(Ok(found)) = timeout(
            Duration::from_millis(budget),
            discover(&socket, *addr, ticket, &cfg.binding_key),
        )
        .await
        {
            mapped = Some(found);
            break;
        }
    }
    let mapped = mapped.ok_or_else(|| anyhow!("no authenticated STUN response"))?;
    let peer = remote.await?;
    ensure!(mapped != peer && allowed(peer.ip()) && peer.port() >= 1024);
    nominate(&socket, mapped, peer, cfg, matches!(role, Role::Host(..))).await?;
    let mut result = handshake(socket, peer, role, &cfg.token).await?;
    result.lease = lease;
    Ok(result)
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
        let addresses = timeout(
            Duration::from_millis(1200),
            tokio::net::lookup_host((self.host.as_str(), cfg.port)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(|a| a.filter(|a| allowed(a.ip())).collect::<Vec<_>>())
        .unwrap_or_default();
        let mut race = FuturesUnordered::new();
        for (v4, rx, ticket) in [
            (true, self.v4, &cfg.tickets.v4),
            (false, self.v6, &cfg.tickets.v6),
        ] {
            let servers = listeners(&addresses, &cfg.nodes, v4);
            if !servers.is_empty() {
                race.push(path(servers, self.options, ticket, rx, role.clone(), &cfg));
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
    link: &crate::mux::Link,
) -> Result<()> {
    let (role, certificate) = Role::host()?;
    let msg =
        serde_json::json!({"type":"p2p_offer","requestId":offer.request,"certificate":certificate});
    offer
        .control
        .try_send(Message::Text(msg.to_string().into()))?;
    let path = timeout(SETUP, attempt.connect(role)).await??;
    host_session(path, route, offer.datagrams, state, link).await
}

pub(crate) async fn lan_upgrade(
    io: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
    local: IpAddr,
    mut remote: SocketAddr,
    host: bool,
    token: [u8; 32],
) -> Result<Path> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket = bind_udp(local, 0).await?;
    io.write_u16(socket.local_addr()?.port()).await?;
    io.flush().await?;
    remote.set_port(io.read_u16().await?);
    ensure!(remote.port() >= 1024);
    let role = if host {
        let (role, cert) = Role::host()?;
        io.write_u16(cert.len() as u16).await?;
        io.write_all(&cert).await?;
        io.flush().await?;
        role
    } else {
        let len = io.read_u16().await? as usize;
        ensure!((128..=2048).contains(&len));
        let mut cert = vec![0; len];
        io.read_exact(&mut cert).await?;
        Role::viewer(cert)?
    };
    let mut path = handshake(socket, remote, role, &token).await?;
    if !host {
        let (mut tx, rx) = path.connection.open_bi().await?;
        tx.write_all(&token).await?;
        path.stream = Some((tx, rx));
    }
    Ok(path)
}

pub(crate) async fn host_session(
    mut path: Path,
    route: &native::Route,
    datagrams: bool,
    state: &HostState,
    link: &crate::mux::Link,
) -> Result<()> {
    let conn = path.connection.clone();
    let result = tokio::select! {
        r=link.run(conn.clone(),true)=>r,
        r=async{
            let result=send_video(&mut path,route,datagrams,|n|state.record_frame(n)).await;
            // A codec fallback must not tear down a file transfer. JPEG
            // continues on its own reliable stream through the session pump.
            if link.live(){conn.closed().await;}
            result
        }=>r,
    };
    route.send_replace(None);
    conn.close(0u8.into(), b"done");
    result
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
    result
}

pub async fn receive(
    attempt: Attempt,
    certificate: Value,
    feedback: native::Feedback,
    link: &crate::mux::Link,
    mut show: impl FnMut(Arc<native::Picture>, bool),
) -> Result<()> {
    let role = Role::viewer(serde_json::from_value(certificate)?)?;
    let path = timeout(SETUP, attempt.connect(role)).await??;
    let v6 = path.connection.remote_address().is_ipv6();
    viewer_session(path, link, feedback, |p| show(p, v6)).await
}

async fn move_client(endpoint: &quinn::Endpoint, peer: IpAddr, source: IpAddr) -> Result<bool> {
    let current = endpoint.local_addr()?;
    if current.ip() == source || source.is_unspecified() || source.is_ipv4() != peer.is_ipv4() {
        return Ok(false);
    }
    // A previously authenticated private address must remain on the local
    // subnet. Don't forward LAN traffic to the default internet route.
    if !allowed(peer) && !crate::lan::same_lan(source, peer) {
        return Ok(false);
    }
    let socket = bind_udp(source, current.port()).await?;
    endpoint.rebind(socket.into_std()?)?;
    Ok(true)
}

// Only QUIC clients can start active migration. Keep the authenticated
// connection (including stream offsets) when the OS picks a new source IP.
// No probes leave this socket. connect() on UDP only performs a route lookup.
async fn watch_route(endpoint: &quinn::Endpoint, connection: &quinn::Connection) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let peer = connection.remote_address();
        let any = if peer.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let Ok(probe) = UdpSocket::bind(any).await else {
            continue;
        };
        if probe.connect(peer).await.is_err() {
            continue;
        }
        let Ok(addr) = probe.local_addr() else {
            continue;
        };
        let _ = move_client(endpoint, peer.ip(), addr.ip()).await;
    }
}

pub(crate) async fn viewer_session(
    mut path: Path,
    link: &crate::mux::Link,
    feedback: native::Feedback,
    show: impl FnMut(Arc<native::Picture>),
) -> Result<()> {
    let (send, recv) = path.stream.take().unwrap();
    let lane = crate::datagram::Lane::Quic(path.connection.clone());
    let conn = path.connection.clone();
    let result = tokio::select! {
        _=watch_route(&path.endpoint,&conn)=>bail!("route watcher stopped"),
        r=link.run(conn.clone(),false)=>r,
        r=async{
            let result=crate::lan::receive_native(recv,None,Some((Box::new(send),lane)),feedback,show).await;
            if link.live(){conn.closed().await;}
            result
        }=>r,
    };
    conn.close(0u8.into(), b"done");
    result
}
