//! PR 4 consumes these events after parsing, never on socket receipt.
#![allow(dead_code)]
use super::*;
struct Tab {
    addr: Address,
    open_id: String,
    tx: Tx,
    rx: Rx,
    live: u64,
    events: VecDeque<Event>,
    closing: bool,
    resize: Option<(Size, Instant)>,
    seq: u64,
}
struct Peer {
    out: Arc<Outbox>,
    stop: Stop,
    limit: usize,
    tabs: HashMap<String, Tab>,
    general: VecDeque<Event>,
}
#[derive(Clone, Default)]
pub struct Client(Arc<Mutex<Option<Arc<Mutex<Peer>>>>>);
pub struct Viewer(Arc<Mutex<Peer>>);
impl Client {
    pub(super) fn connect(&self, out: Arc<Outbox>, stop: Stop, limit: usize) -> Viewer {
        let peer = Arc::new(Mutex::new(Peer {
            out,
            stop,
            limit,
            tabs: Default::default(),
            general: Default::default(),
        }));
        *self.0.lock().unwrap() = Some(peer.clone());
        Viewer(peer)
    }
    fn with<T>(&self, op: impl FnOnce(&mut Peer) -> Result<T>) -> Result<T> {
        let p = self
            .0
            .lock()
            .unwrap()
            .clone()
            .context("终端不可用，请检查对端版本和权限")?;
        let mut p = p.lock().unwrap();
        ensure!(
            !p.stop.load(Ordering::Acquire),
            "终端连接已断开，请重新附着"
        );
        op(&mut p)
    }
    pub(crate) fn route_token(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.with(|p| Ok(p.stop.clone())).ok()
    }
    pub fn direct(&self) -> Option<bool> {
        self.with(|p| Ok(p.limit == 16384)).ok()
    }
    pub fn list(&self) -> Result<()> {
        self.with(|p| {
            p.out
                .send(Address::default().packet(TerminalList)?, &p.stop)
        })
    }
    pub fn open(
        &self,
        size: Size,
        service_id: Option<String>,
        offset: Option<u64>,
    ) -> Result<String> {
        self.with(|p| {
            ensure!(
                p.tabs.len() < TAGS && service_id.as_deref().is_none_or(valid_id),
                "标签已达上限或服务标识无效"
            );
            let tab = id();
            let open_id = id();
            let mut a = Address::tab(&tab);
            a.service_id = service_id;
            p.out.send(
                a.packet(TerminalOpen {
                    rows: size.rows,
                    cols: size.cols,
                    open_id: open_id.clone(),
                    last_output_offset: offset,
                })?,
                &p.stop,
            )?;
            p.tabs.insert(
                tab.clone(),
                Tab {
                    addr: a,
                    open_id,
                    tx: Tx::default(),
                    rx: Rx::new(0),
                    live: 0,
                    events: Default::default(),
                    closing: false,
                    resize: None,
                    seq: 0,
                },
            );
            Ok(tab)
        })
    }
    pub fn next(&self, tab: &str) -> Result<Option<Event>> {
        self.with(|p| {
            if tab.is_empty() {
                return Ok(p.general.pop_front());
            }
            let t = p.tabs.get_mut(tab).context("标签已关闭")?;
            let event = t.events.pop_front();
            if event.as_ref().is_some_and(|e| {
                matches!(
                    e.message,
                    TerminalClosed { .. } | TerminalDetached { .. } | TerminalError { .. }
                )
            }) {
                p.tabs.remove(tab);
            }
            Ok(event)
        })
    }
    pub fn consumed(&self, tab: &str, to: u64) -> Result<()> {
        self.with(|p| p.tabs.get_mut(tab).context("标签无效")?.rx.consume(to))
    }
    pub fn input(&self, tab: &str, data: &[u8]) -> Result<usize> {
        self.with(|p| {
            let t = p.tabs.get_mut(tab).context("标签无效")?;
            ensure!(
                t.addr.generation > 0 && !t.closing && t.rx.consumed >= t.live,
                "标签未就绪"
            );
            let n = t.tx.available().min(data.len()).min(p.limit);
            if n == 0 || !p.out.room() {
                return Ok(0);
            }
            let key = n <= 512 && t.tx.ack == t.tx.sent;
            p.out.send(
                t.addr
                    .data(Direction::Input, t.tx.sent, &data[..n], false, key)?,
                &p.stop,
            )?;
            t.tx.sent += n as u64;
            Ok(n)
        })
    }
    pub fn resize(&self, tab: &str, size: Size) -> Result<()> {
        self.with(|p| {
            let t = p.tabs.get_mut(tab).context("标签无效")?;
            let due = t
                .resize
                .map_or_else(|| Instant::now() + Duration::from_millis(50), |(_, t)| t);
            t.resize = Some((size, due));
            Ok(())
        })
    }
    pub fn close(&self, tab: &str, detach: bool) -> Result<()> {
        self.with(|p| {
            let t = p.tabs.get_mut(tab).context("标签无效")?;
            ensure!(!t.closing && t.addr.generation > 0);
            p.out.send(
                t.addr.packet(if detach {
                    TerminalDetach {
                        last_output_offset: t.rx.consumed,
                    }
                } else {
                    TerminalClose { close_id: id() }
                })?,
                &p.stop,
            )?;
            t.closing = true;
            Ok(())
        })
    }
}
impl Viewer {
    pub fn step(&mut self, event: Option<Event>) -> Result<()> {
        let mut p = self.0.lock().unwrap();
        if let Some(e) = event {
            let tab = &e.address.tab_id;
            if tab.is_empty() {
                ensure!(
                    matches!(e.message, TerminalListResp { .. } | TerminalError { .. })
                        && p.general.len() < 32
                );
                p.general.push_back(e)
            } else if let Some(t) = p.tabs.get_mut(tab) {
                if let TerminalOpened {
                    ok: false, open_id, ..
                } = &e.message
                {
                    ensure!(t.addr == e.address && *open_id == t.open_id);
                    // Its paired TerminalError contains the safe, localized reason.
                    t.closing = true;
                    return Ok(());
                }
                if let TerminalOpened {
                    ok: true,
                    open_id,
                    initial_window,
                    replay_start,
                    live_from,
                    ..
                } = &e.message
                {
                    ensure!(
                        e.address.generation > 0
                            && e.address.service_id.is_some()
                            && *open_id == t.open_id
                            && *initial_window == WINDOW
                    );
                    if t.addr.generation > 0 {
                        return Ok(());
                    }
                    ensure!(
                        replay_start <= live_from
                            && live_from - replay_start <= 8192
                            && *live_from < u64::MAX - WINDOW
                    );
                    ensure!(
                        t.addr.service_id.is_none() || t.addr.service_id == e.address.service_id
                    );
                    t.addr = e.address.clone();
                    t.tx = Tx::new(0);
                    t.rx = Rx::new(*replay_start);
                    t.live = *live_from;
                } else if t.addr != e.address {
                    return Ok(());
                } else {
                    match &e.message {
                        TerminalData {
                            direction: Direction::Output,
                            offset,
                            replay,
                            ..
                        } if t.addr.generation > 0 => {
                            ensure!(*replay == (*offset < t.live));
                            t.rx.receive(*offset, e.data.len())?;
                            if *replay {
                                ensure!(t.rx.next <= t.live)
                            }
                        }
                        TerminalAck {
                            direction: Direction::Input,
                            next_offset,
                            credit_bytes,
                        } => {
                            t.tx.apply(*next_offset, *credit_bytes)?;
                            return Ok(());
                        }
                        TerminalError { .. } | TerminalDetached { .. } | TerminalClosed { .. } => {
                            t.closing = true
                        }
                        _ => bail!("未知终端响应"),
                    }
                }
                ensure!(t.events.len() < WINDOW as usize + 4);
                t.events.push_back(e);
            }
        }
        let Peer {
            tabs, out, stop, ..
        } = &mut *p;
        for t in tabs
            .values_mut()
            .filter(|t| t.addr.generation > 0 && !t.closing)
        {
            t.rx.update(&t.addr, Direction::Output, out, stop)?;
            if let Some((size, due)) = t.resize
                && Instant::now() >= due
            {
                t.resize = None;
                t.seq += 1;
                out.send(
                    t.addr.packet(TerminalResize {
                        rows: size.rows,
                        cols: size.cols,
                        resize_seq: t.seq,
                    })?,
                    stop,
                )?;
            }
        }
        Ok(())
    }
}
