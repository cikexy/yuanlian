//! Ordered native video over a reliable stream plus an optional datagram path.
//! The reliable stream remains open. Its zero-length records announce even
//! completely lost frames, but never gate presentation of a complete datagram.
use crate::native;
use anyhow::{Result, anyhow, ensure};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::UdpSocket,
    sync::mpsc,
    time::timeout,
};

pub const MODE: u8 = 3;
const PART: usize = 1120;
pub const QUIC_MIN_SIZE: usize = HEADER + PART;
const KEEPALIVE: u64 = u64::MAX;
const HEADER: usize = 12;
const MAX_DELTA: usize = 32 * PART;
const HISTORY: usize = 32;
const MAX_PENDING: usize = 2 * native::LIMIT;
const STALL: Duration = Duration::from_secs(2);

#[derive(Default, Clone, Copy, Debug)]
pub struct Delivery {
    pub frames: u64,
    pub repaired: u64,
    pub fallback: bool,
}

pub fn enabled() -> bool {
    native::enabled() && std::env::var_os("YUANLIAN_DISABLE_DATAGRAMS").is_none()
}

pub enum Lane {
    Lan(UdpSocket, LessSafeKey),
    Quic(quinn::Connection),
}
pub const EXPORTER: &[u8] = b"EXPORTER-Yuanlian-LAN-Video-Datagrams-v1";

// Exchange ports only inside the authenticated TLS connection. The IP is
// ALWAYS the verified TCP peer. Probe in both directions before enabling UDP.
pub async fn negotiate<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    local: SocketAddr,
    peer: SocketAddr,
    secret: &[u8; 64],
    host: bool,
) -> Result<Option<Lane>> {
    let socket = UdpSocket::bind((local.ip(), 0)).await.ok();
    let port = socket
        .as_ref()
        .and_then(|s| s.local_addr().ok())
        .map_or(0, |a| a.port());
    stream.write_u16(port).await?;
    stream.flush().await?;
    let remote = stream.read_u16().await?;
    if port < 1024 || remote < 1024 {
        return Ok(None);
    }
    let socket = socket.unwrap();
    let _ = socket2::SockRef::from(&socket).set_recv_buffer_size(1024 * 1024);
    let _ = socket2::SockRef::from(&socket).set_send_buffer_size(256 * 1024);
    let check = async {
        socket.connect((peer.ip(), remote)).await?;
        let (tx, rx) = if host {
            (&secret[32..48], &secret[48..])
        } else {
            (&secret[48..], &secret[32..48])
        };
        let mut buf = [0; 32];
        // Both sides send first so either local firewall can open a return path.
        for _ in 0..3 {
            socket.send(tx).await?;
            if let Ok(Ok(n)) = timeout(Duration::from_millis(40), socket.recv(&mut buf)).await
                && &buf[..n] == rx
            {
                socket.send(tx).await?;
                return Ok::<_, std::io::Error>(true);
            }
        }
        Ok(false)
    }
    .await
    .unwrap_or(false);
    stream.write_u8(u8::from(check)).await?;
    stream.flush().await?;
    let other = stream.read_u8().await?;
    if !check || other != 1 {
        return Ok(None);
    }
    let key = UnboundKey::new(&AES_256_GCM, &secret[..32]).map_err(|_| anyhow!("UDP key"))?;
    Ok(Some(Lane::Lan(socket, LessSafeKey::new(key))))
}

impl Lane {
    fn grace(&self) -> Duration {
        match self {
            Self::Lan(..) => Duration::from_millis(6),
            Self::Quic(c) => c
                .rtt()
                .div_f32(2.0)
                .clamp(Duration::from_millis(12), Duration::from_millis(48)),
        }
    }
    async fn emit(&self, mut data: Vec<u8>) -> Result<()> {
        match self {
            Self::Lan(s, key) => {
                seal(key, &mut data)?;
                ensure!(s.send(&data).await? == data.len());
            }
            Self::Quic(c) => c.send_datagram_wait(data.into()).await?,
        }
        Ok(())
    }
    async fn recv(&self) -> Result<Vec<u8>> {
        match self {
            Self::Quic(c) => Ok(c.read_datagram().await?.to_vec()),
            Self::Lan(s, key) => {
                let mut buf = [0; HEADER + PART + 16 + 1];
                let n = s.recv(&mut buf).await?;
                if n > HEADER + PART + 16 || !open(key, &mut buf[..n]) {
                    return Ok(Vec::new());
                }
                Ok(buf[..n - 16].to_vec())
            }
        }
    }
}

// One fresh TLS exporter key per verified LAN connection. Only the host
// seals. Frame ordinals never reset across encoder changes. Each index is
// emitted once. Repairs go exclusively over TLS, not through seal again.
fn seal(key: &LessSafeKey, data: &mut Vec<u8>) -> Result<()> {
    let header: [u8; HEADER] = data[..HEADER].try_into()?;
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(header),
            Aad::from(header),
            &mut data[HEADER..],
        )
        .map_err(|_| anyhow!("UDP seal"))?;
    data.extend_from_slice(tag.as_ref());
    Ok(())
}
fn open(key: &LessSafeKey, data: &mut [u8]) -> bool {
    if data.len() <= HEADER + 16 {
        return false;
    }
    let header: [u8; HEADER] = data[..HEADER].try_into().unwrap();
    key.open_in_place(
        Nonce::assume_unique_for_key(header),
        Aad::from(header),
        &mut data[HEADER..],
    )
    .is_ok()
}

fn fragment(id: u64, len: usize, i: usize, part: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(HEADER + part.len() + 16);
    buf.extend(id.to_be_bytes());
    buf.extend((len as u16).to_be_bytes());
    buf.extend((i as u16).to_be_bytes());
    buf.extend_from_slice(part);
    buf
}
fn xor(dst: &mut [u8], src: &[u8]) {
    for (a, b) in dst.iter_mut().zip(src) {
        *a ^= *b;
    }
}
async fn transmit(lane: &Lane, id: u64, packet: &[u8], fec: bool) -> Result<()> {
    let count = packet.len().div_ceil(PART);
    let mut parity = [0; PART];
    for (i, chunk) in packet.chunks(PART).enumerate() {
        if fec && count > 1 {
            xor(&mut parity, chunk);
        }
        lane.emit(fragment(id, packet.len(), i, chunk)).await?;
    }
    if fec && count > 1 {
        lane.emit(fragment(id, packet.len(), count, &parity))
            .await?;
    }
    Ok(())
}

struct Parts {
    data: Vec<u8>,
    mask: u32,
    parity: Option<Vec<u8>>,
    started: Instant,
}
impl Parts {
    fn put(&mut self, i: usize, bytes: &[u8]) -> Option<bool> {
        let n = self.data.len().div_ceil(PART);
        if i == n && n > 1 && bytes.len() == PART {
            self.parity = Some(bytes.to_vec());
        } else if i < n {
            let start = i * PART;
            let end = (start + PART).min(self.data.len());
            if self.mask & (1 << i) != 0 || bytes.len() != end - start {
                return None;
            }
            self.data[start..end].copy_from_slice(bytes);
            self.mask |= 1 << i;
        } else {
            return None;
        }
        let missing = (!self.mask) & (u32::MAX >> (32 - n));
        if missing == 0 {
            return Some(false);
        }
        if missing.count_ones() != 1 {
            return None;
        }
        let mut parity = self.parity.take()?;
        for part in self.data.chunks(PART) {
            xor(&mut parity, part);
        }
        let start = missing.trailing_zeros() as usize * PART;
        let len = PART.min(self.data.len() - start);
        self.data[start..start + len].copy_from_slice(&parity[..len]);
        Some(true)
    }
}

async fn write_record(w: &mut (impl AsyncWrite + Unpin), id: u64, data: &[u8]) -> Result<()> {
    let mut head = [0u8; 12];
    head[..8].copy_from_slice(&id.to_be_bytes());
    head[8..].copy_from_slice(&(data.len() as u32).to_be_bytes());
    w.write_all(&head).await?;
    if !data.is_empty() {
        w.write_all(data).await?;
    }
    w.flush().await?;
    Ok(())
}

// A single request repairs the first gap and retires the unreliable lane.
// Keep at most 32 small deltas, independent of the number of keyframes.
pub async fn send(
    mut r: impl AsyncRead + Unpin,
    mut w: impl AsyncWrite + Unpin,
    lane: Lane,
    rx: &mut mpsc::Receiver<Vec<u8>>,
    mut record: impl FnMut(usize),
) -> Result<()> {
    let mut history: VecDeque<(u64, Vec<u8>)> = VecDeque::new();
    let mut id = 0u64;
    let mut active = true;
    let mut switched = false;
    let mut losses = 0;
    let mut protect_until = Instant::now() + Duration::from_secs(2);
    // Keep monitoring EOF after switching back (including minimized sessions).
    let mut requested = [0u8; 8];
    let mut used = 0;
    // Keep the reliable side alive during minimize, and bound black holes.
    let mut heartbeat = tokio::time::interval(Duration::from_secs(1));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;
    loop {
        let frame = tokio::select! {
            biased;
            n=r.read(&mut requested[used..])=>{
                let n=n?;
                ensure!(n!=0 && !switched,"control stream closed");
                used+=n;
                if used<8{continue;}
                let first=u64::from_be_bytes(requested);
                used=0;
                ensure!(first>0 && first<=id && history.iter().any(|(i,_)|*i==first),"expired video repair");
                active=false;
                switched=true;
                timeout(STALL,async{
                    for (i,packet) in history.drain(..).filter(|(i,_)|*i>=first) {
                        write_record(&mut w,i,&packet).await?;
                    }
                    Ok::<_,anyhow::Error>(())
                }).await??;
                continue;
            }
            frame=rx.recv()=>frame.ok_or_else(||anyhow!("capture closed"))?,
            _=heartbeat.tick()=>{
                timeout(STALL,write_record(&mut w,KEEPALIVE,&[])).await??;
                continue;
            }
        };
        ensure!(
            !frame.is_empty() && frame.len() <= native::LIMIT,
            "native encoder stopped"
        );
        heartbeat.reset();
        id = id
            .checked_add(1)
            .filter(|i| *i != KEEPALIVE)
            .ok_or_else(|| anyhow!("video counter exhausted"))?;
        let size = frame.len();
        let mut sent = false;
        if active && size <= MAX_DELTA && native::is_delta(&frame) {
            let fec = match &lane {
                Lane::Lan(..) => true,
                Lane::Quic(connection) => {
                    let now = Instant::now();
                    let lost = connection.stats().path.lost_packets;
                    if lost > losses {
                        protect_until = now + Duration::from_secs(5);
                        losses = lost;
                    }
                    now < protect_until || size >= 8 * PART || id % 4 == 0
                }
            };
            sent = matches!(
                timeout(lane.grace(), transmit(&lane, id, &frame, fec)).await,
                Ok(Ok(()))
            );
            if !sent {
                active = false;
                timeout(STALL, write_record(&mut w, 0, &[])).await??;
            }
        }
        timeout(
            STALL,
            write_record(&mut w, id, if sent { &[] } else { &frame }),
        )
        .await??;
        if sent {
            if history.len() == HISTORY {
                history.pop_front();
            }
            history.push_back((id, frame));
        }
        record(size);
    }
}

struct Frame {
    bytes: Vec<u8>,
    started: Instant,
    udp: bool,
    repaired: bool,
}
struct Order {
    next: u64,
    parts: BTreeMap<u64, Parts>,
    ready: BTreeMap<u64, Frame>,
    pending: usize,
    delivery: Delivery,
}
impl Order {
    fn new() -> Self {
        Self {
            next: 1,
            parts: BTreeMap::new(),
            ready: BTreeMap::new(),
            pending: 0,
            delivery: Delivery::default(),
        }
    }
    fn fragment(&mut self, bytes: &[u8]) -> Result<()> {
        if !(HEADER + 1..=HEADER + PART).contains(&bytes.len()) {
            return Ok(());
        }
        let id = u64::from_be_bytes(bytes[..8].try_into()?);
        let len = u16::from_be_bytes(bytes[8..10].try_into()?) as usize;
        let i = u16::from_be_bytes(bytes[10..12].try_into()?) as usize;
        if id < self.next
            || id - self.next >= HISTORY as u64
            || self.ready.contains_key(&id)
            || !(25..=MAX_DELTA).contains(&len)
            || i > len.div_ceil(PART)
        {
            return Ok(());
        }
        let parts = self.parts.entry(id).or_insert_with(|| Parts {
            data: vec![0; len],
            mask: 0,
            parity: None,
            started: Instant::now(),
        });
        if parts.data.len() == len
            && let Some(repaired) = parts.put(i, &bytes[HEADER..])
        {
            let parts = self.parts.remove(&id).unwrap();
            self.insert(
                id,
                Frame {
                    bytes: parts.data,
                    started: parts.started,
                    udp: true,
                    repaired,
                },
            )?;
        }
        Ok(())
    }
    fn insert(&mut self, id: u64, frame: Frame) -> Result<()> {
        if id < self.next || self.ready.contains_key(&id) {
            return Ok(());
        }
        ensure!(
            id - self.next < 64 && self.pending + frame.bytes.len() <= MAX_PENDING,
            "video reorder limit"
        );
        self.pending += frame.bytes.len();
        self.parts.remove(&id);
        self.ready.insert(id, frame);
        Ok(())
    }
    fn pop(&mut self) -> Option<Frame> {
        let f = self.ready.remove(&self.next)?;
        self.next += 1;
        self.pending -= f.bytes.len();
        self.delivery.frames += f.udp as u64;
        self.delivery.repaired += f.repaired as u64;
        Some(f)
    }
}

pub async fn receive(
    mut r: impl AsyncRead + Unpin,
    mut w: impl AsyncWrite + Unpin,
    lane: Lane,
    input: &native::Input,
) -> Result<()> {
    let (tx, mut rx) = mpsc::channel(2);
    // A concurrent stream reader keeps partial reads cancellation-safe
    // while the receiver consumes out-of-order datagrams.
    let read = async {
        loop {
            let id = timeout(Duration::from_secs(5), r.read_u64()).await??;
            let started = Instant::now();
            let len = timeout(STALL, r.read_u32()).await?? as usize;
            if id == KEEPALIVE {
                ensure!(len == 0);
                continue;
            }
            ensure!(len <= native::LIMIT && (id != 0 || len == 0));
            let mut frame = vec![0; len];
            if len != 0 {
                timeout(STALL, r.read_exact(&mut frame)).await??;
            }
            tx.send((id, frame, started))
                .await
                .map_err(|_| anyhow!("video closed"))?;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let process = async {
        let mut order = Order::new();
        let mut announced = 0u64;
        let mut deadline = None;
        let mut udp_alive = true;
        let mut requested = false;
        loop {
            let waiting = deadline.unwrap_or_else(tokio::time::Instant::now);
            tokio::select! {
                record=rx.recv()=>{
                    let (id,bytes,started)=record.ok_or_else(||anyhow!("stream ended"))?;
                    if id==0 {order.delivery.fallback=true;continue;}
                    ensure!(id<=announced.saturating_add(1),"bad video ordinal");
                    announced=announced.max(id);
                    if !bytes.is_empty(){order.insert(id,Frame{bytes,started,udp:false,repaired:false})?;}
                }
                bytes=lane.recv(),if udp_alive=>{
                    match bytes {
                        Ok(bytes)=>order.fragment(&bytes)?,
                        Err(_)=>udp_alive=false,
                    }
                }
                _=tokio::time::sleep_until(waiting),if deadline.is_some()=>{
                    ensure!(!requested,"video repair timed out");
                    requested=true;
                    timeout(STALL,async{
                        w.write_u64(order.next).await?;
                        w.flush().await
                    }).await??;
                    order.delivery.fallback=true;
                    order.parts.clear();
                    udp_alive=false;
                    deadline=None;
                }
            }
            while let Some(f) = order.pop() {
                deadline = None;
                let us = f.started.elapsed().as_micros().min(u32::MAX as u128) as u32;
                timeout(STALL, input.deliver(f.bytes, us, Some(order.delivery))).await??;
            }
            // Start the timer only after the reliable marker. A delayed or
            // large reliable keyframe must never trigger a spurious repair.
            if order.next <= announced && deadline.is_none() {
                let wait = if requested { STALL } else { lane.grace() };
                deadline = Some(tokio::time::Instant::now() + wait);
            }
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! {result=read=>result,result=process=>result}
}

#[cfg(test)]
pub(crate) fn sample_frames() -> Vec<Vec<u8>> {
    let data = include_bytes!("testdata/startup.h264");
    let mut offsets: Vec<_> = data
        .windows(5)
        .enumerate()
        .filter_map(|(i, b)| (b == [0, 0, 0, 1, 9]).then_some(i))
        .collect();
    offsets.push(data.len());
    offsets
        .windows(2)
        .enumerate()
        .map(|(i, p)| {
            let mut packet = native::MAGIC.to_vec();
            for word in [(320u32 << 16) | 180, 1, i as u32, 123, 456] {
                packet.extend(word.to_be_bytes());
            }
            packet.extend_from_slice(&data[p[0]..p[1]]);
            packet
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, split};

    fn key(byte: u8) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[byte; 32]).unwrap())
    }

    #[test]
    fn authenticated_fragments_and_session_isolation() -> Result<()> {
        let mut wire = fragment(8, 250, 0, &[12; 250]);
        seal(&key(5), &mut wire)?;
        assert!(!open(&key(6), &mut wire.clone()));
        for pos in [0, 9, 11, 12, wire.len() - 1] {
            let mut changed = wire.clone();
            changed[pos] ^= 1;
            assert!(!open(&key(5), &mut changed));
        }
        assert!(open(&key(5), &mut wire));
        assert_eq!(&wire[HEADER..HEADER + 250], &[12; 250]);
        Ok(())
    }

    #[test]
    fn one_loss_reordered_duplicates_and_bounds() -> Result<()> {
        for len in [PART + 1, PART * 5 - 7, MAX_DELTA] {
            let source: Vec<_> = (0..len).map(|i| (i % 251) as u8).collect();
            let n = len.div_ceil(PART);
            let mut parity = [0; PART];
            for part in source.chunks(PART) {
                xor(&mut parity, part);
            }
            for drop in 0..n {
                let mut order = Order::new();
                order.fragment(&fragment(2, len, n, &parity))?;
                for (i, part) in source.chunks(PART).enumerate().rev() {
                    if i != drop {
                        for _ in 0..2 {
                            order.fragment(&fragment(2, len, i, part))?;
                        }
                    }
                }
                assert!(order.pop().is_none());
                order.fragment(&fragment(1, 25, 0, &[3; 25]))?;
                assert_eq!(order.pop().unwrap().bytes, [3; 25]);
                assert_eq!(order.pop().unwrap().bytes, source);
                assert_eq!(order.delivery.repaired, 1);
                for id in [1, 2, u64::MAX] {
                    order.fragment(&fragment(id, 25, 0, &[1; 25]))?;
                }
                order.fragment(&fragment(3, 65535, 0, &[1; 25]))?;
                assert!(order.ready.is_empty() && order.parts.is_empty());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn blocked_probe_keeps_stream_usable() -> Result<()> {
        let (mut a, mut b) = duplex(128);
        let addr = "127.0.0.1:45000".parse()?;
        let (one, two) = tokio::try_join!(
            negotiate(&mut a, addr, addr, &[1; 64], true),
            negotiate(&mut b, addr, addr, &[2; 64], false)
        )?;
        assert!(one.is_none() && two.is_none());
        a.write_u8(2).await?;
        assert_eq!(b.read_u8().await?, 2);
        Ok(())
    }

    #[tokio::test]
    async fn lost_entire_datagrams_are_replayed_in_order_on_the_same_stream() -> Result<()> {
        let (a, b) = duplex(2048);
        let (ar, aw) = split(a);
        let (br, bw) = split(b);
        let first = UdpSocket::bind("127.0.0.1:0").await?;
        let second = UdpSocket::bind("127.0.0.1:0").await?;
        first.connect(second.local_addr()?).await?;
        second.connect(first.local_addr()?).await?;
        let (tx, mut rx) = mpsc::channel(12);
        let (input, mut decoded) = native::queue(12);
        let run = async {
            let frames = sample_frames();
            assert!(!native::is_delta(&frames[0]) && native::is_delta(&frames[1]));
            for frame in &frames {
                tx.send(frame.clone()).await?;
            }
            for (i, expected) in frames.into_iter().enumerate() {
                let (data, _, _, status) = decoded.recv().await.unwrap();
                assert_eq!(data, expected);
                assert_eq!(status.unwrap().fallback, i != 0);
            }
            // The first new picture after replay must still use the same stream.
            let last = sample_frames().pop().unwrap();
            tx.send(last.clone()).await?;
            let (data, _, _, status) = decoded.recv().await.unwrap();
            assert_eq!(data, last);
            assert!(status.unwrap().fallback);
            Ok::<_, anyhow::Error>(())
        };
        // The receiver rejects every UDP packet. A complete loss of the final
        // packet must be detected even when the desktop then stays still.
        timeout(Duration::from_secs(3), async {
            tokio::select! {
                r=send(ar,aw,Lane::Lan(first,key(1)),&mut rx,|_|{})=>r,
                r=receive(br,bw,Lane::Lan(second,key(2)),&input)=>r,
                r=run=>r,
            }
        })
        .await?
    }
}
