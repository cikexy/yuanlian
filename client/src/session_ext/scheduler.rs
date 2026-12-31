//! P1 desktop traffic stays with mux / the WS pump. Recheck P0 at
//! every fragment boundary, including while waiting for relay tokens.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::time::Instant;
use wire::{Frames, Packet};

pub const RATE: u64 = 512 * 1024;
const BURST: f64 = 16384.;
pub struct Bucket {
    tokens: f64,
    at: Instant,
    link: Option<crate::mux::Link>,
}
impl Default for Bucket {
    fn default() -> Self {
        Self {
            tokens: BURST,
            at: Instant::now(),
            link: None,
        }
    }
}
impl Bucket {
    pub fn new(link: crate::mux::Link) -> Self {
        Self {
            link: Some(link),
            ..Default::default()
        }
    }
    fn delay(&mut self, n: usize) -> Duration {
        let now = Instant::now();
        self.tokens =
            (self.tokens + now.duration_since(self.at).as_secs_f64() * RATE as f64).min(BURST);
        self.at = now;
        Duration::from_secs_f64(((n as f64 - self.tokens) / RATE as f64).max(0.))
    }
}
pub type Stop = Arc<AtomicBool>;
type Item = (Packet, Option<Stop>);
pub struct Outbox([mpsc::Sender<Item>; 3], Stop);
impl Outbox {
    pub fn congested(&self) -> bool {
        self.1.load(Ordering::Acquire)
    }
    pub fn room(&self) -> bool {
        self.0[1].capacity() > 8
    }
    pub fn send(&self, p: Packet, stop: &Stop) -> Result<()> {
        let (q, interrupt) = match p.kind() {
            "TransferCancel" | "TransferCancelled" | "TransferError" | "TransferPause" => (0, true),
            "TerminalOpened" if p.body["ok"] == false => (0, false),
            "TerminalAck" | "TerminalResize" | "TerminalClose" | "TerminalDetach"
            | "TerminalClosed" | "TerminalDetached" | "TerminalError" => (0, false),
            "TerminalData" if p.body["interactive"] == true && p.bytes.len() <= 512 => (0, false),
            "TransferRouteResult" | "TransferResume" | "TransferCredit" => (0, false),
            "TransferBlock" => (2, false),
            "TransferDone" if p.body["phase"] == "finish" => (2, false), // barrier behind blocks
            _ => (1, false),
        };
        // Keep eight P0 slots for release, cancellation and cumulative credit.
        if q == 0
            && matches!(p.kind(), "TerminalData" | "TerminalResize")
            && self.0[q].capacity() <= 8
        {
            bail!("终端控制队列繁忙")
        }
        self.0[q]
            .try_send((p, (!interrupt).then(|| stop.clone())))
            .map_err(|_| anyhow::anyhow!("扩展发送队列已满"))
    }
}
pub struct Queues([mpsc::Receiver<Item>; 3], Stop);
pub fn queues() -> (Arc<Outbox>, Queues) {
    let slow = Stop::default();
    let (a, x) = mpsc::channel(64);
    let (b, y) = mpsc::channel(48);
    let (c, z) = mpsc::channel(12);
    (
        Arc::new(Outbox([a, b, c], slow.clone())),
        Queues([x, y, z], slow),
    )
}
struct Pending {
    frames: Frames,
    stop: Option<Stop>,
    block: bool,
    prepaid: usize,
}
impl Pending {
    fn new(c: &wire::Context, (p, stop): Item) -> Result<Self> {
        let block = p.kind() == "TransferBlock";
        Ok(Self {
            frames: Frames::new(c, p)?,
            stop,
            block,
            prepaid: 0,
        })
    }
}
pub async fn pump(
    c: &wire::Context,
    mut queues: Queues,
    ws: &Ws,
    mut stream: Option<quinn::SendStream>,
    bucket: &mut Bucket,
) -> Result<()> {
    let mut slots: [Option<Pending>; 3] = [None, None, None];
    let mut streak = 0;
    let mut slow = 0;
    let mut retry = Instant::now();
    let mut resumed = None;
    loop {
        if queues.1.load(Ordering::Acquire) && Instant::now() >= retry {
            queues.1.store(false, Ordering::Release);
        }
        for (i, rx) in queues.0.iter_mut().enumerate() {
            if slots[i].is_none()
                && let Ok(item) = rx.try_recv()
            {
                slots[i] = Some(Pending::new(c, item)?);
            }
        }
        let order = if streak < 4 { [0, 1, 2] } else { [0, 2, 1] };
        let Some(i) = order.into_iter().find(|i| slots[*i].is_some()) else {
            let [a, b, d] = &mut queues.0;
            let (i, item) = tokio::select! {biased;Some(p)=a.recv()=>(0,p),Some(p)=b.recv()=>(1,p),Some(p)=d.recv()=>(2,p),_=tokio::time::sleep_until(retry),if queues.1.load(Ordering::Acquire)=>continue,else=>return Ok(())};
            slots[i] = Some(Pending::new(c, item)?);
            continue;
        };
        let item = slots[i].as_mut().unwrap();
        if item
            .stop
            .as_ref()
            .is_some_and(|s| s.load(Ordering::Acquire))
        {
            slots[i] = None;
            continue;
        }
        if item.block {
            let mut wait = if c.direct {
                Duration::ZERO
            } else {
                let due = item.frames.charge() - item.prepaid;
                bucket.delay(due.min(BURST as usize))
            };
            if bucket.link.as_ref().is_some_and(|l| l.desktop_busy()) {
                wait = wait.max(Duration::from_millis(3));
            }
            wait = wait.max(retry.saturating_duration_since(Instant::now()));
            if !wait.is_zero() {
                let [a, b, _] = &mut queues.0;
                tokio::select! {
                 Some(p)=a.recv()=>slots[0]=Some(Pending::new(c,p)?),
                 Some(p)=b.recv(),if slots[1].is_none()=>{slots[1]=Some(Pending::new(c,p)?);streak=0;},
                 _=tokio::time::sleep(wait)=>{streak=0;}
                }
                continue;
            }
        }
        let charge = item.frames.charge() - item.prepaid;
        if item.block && !c.direct && charge > BURST as usize {
            bucket.tokens -= BURST;
            item.prepaid += BURST as usize;
            continue;
        }
        item.prepaid = 0;
        let (frame, _) = item.frames.next()?;
        let start = Instant::now();
        if let Some(tx) = stream.as_mut() {
            timeout(Duration::from_secs(10), wire::write(tx, &frame)).await??;
        } else {
            let permit = timeout(Duration::from_secs(10), ws.reserve()).await??;
            if item
                .stop
                .as_ref()
                .is_some_and(|s| s.load(Ordering::Acquire))
            {
                slots[i] = None;
                continue;
            }
            if item.block {
                bucket.delay(0);
                bucket.tokens -= charge as f64;
            }
            permit.send(Message::binary(frame));
        }
        let latency = start.elapsed();
        if latency < Duration::from_millis(20) {
            if resumed.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(1) {
                queues.1.store(false, Ordering::Release);
            }
        } else {
            resumed = None;
            if queues.1.load(Ordering::Acquire) {
                retry = Instant::now() + Duration::from_secs(1);
            }
        }
        if latency > Duration::from_millis(50) {
            slow += 1;
            if slow >= 3 {
                retry = Instant::now() + Duration::from_secs(1);
                queues.1.store(true, Ordering::Release);
                slow = 0;
            }
        } else {
            slow = 0;
        }
        if item.frames.done() {
            slots[i] = None;
        }
        if i == 2 {
            streak = 0;
        } else if i == 1 {
            streak += 1;
        }
    }
}
