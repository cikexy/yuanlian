use super::*;
use registry::Entry;
struct Attached {
    entry: Arc<Entry>,
    addr: Address,
    open_id: String,
    opened: Message,
    tx: Tx,
    rx: Rx,
    live: u64,
    seq: u64,
    size: Size,
    resize: Option<Instant>,
    redraw: bool,
}
impl Drop for Attached {
    fn drop(&mut self) {
        self.entry.detach(self.addr.generation)
    }
}
pub struct Server {
    permit: Permit,
    out: Arc<Outbox>,
    stop: Stop,
    limit: usize,
    tabs: VecDeque<Attached>,
    recent: VecDeque<(String, Address, Message)>,
    seen: std::collections::HashSet<String>,
}
impl Server {
    pub fn new(permit: Permit, out: Arc<Outbox>, stop: Stop, limit: usize) -> Self {
        Self {
            permit,
            out,
            stop,
            limit,
            tabs: Default::default(),
            recent: Default::default(),
            seen: Default::default(),
        }
    }
    fn send(&self, a: &Address, m: Message) -> Result<()> {
        self.out.send(a.packet(m)?, &self.stop)
    }
    fn error(&self, a: &Address, code: &str, message: &str) -> Result<()> {
        self.send(
            a,
            TerminalError {
                code: code.into(),
                message: message.into(),
                retryable: false,
            },
        )
    }
    fn refused(&self, a: &Address, open_id: String, code: &str, reason: &str) -> Result<()> {
        self.send(
            a,
            TerminalOpened {
                ok: false,
                open_id,
                rows: 0,
                cols: 0,
                initial_window: 0,
                replay_start: 0,
                live_from: 0,
                truncated: false,
                persistent_sessions: vec![],
            },
        )?;
        self.error(a, code, reason)
    }
    fn handle(&mut self, e: Event) -> Result<()> {
        let mut a = e.address;
        if !self.permit.allowed() {
            return self.error(&a, "DENIED", "未授权此设备使用远程终端");
        }
        let app = self.permit.app.upgrade().context("会话结束")?;
        match e.message {
            TerminalList if a == Address::default() => {
                return self.send(
                    &a,
                    TerminalListResp {
                        persistent_sessions: app.terminals.list(&self.permit),
                    },
                );
            }
            TerminalOpen {
                rows,
                cols,
                last_output_offset,
                open_id,
            } if valid_id(&open_id) && valid_id(&a.tab_id) && a.generation == 0 => {
                if let Some(t) = self
                    .tabs
                    .iter()
                    .find(|t| t.open_id == open_id && t.addr.tab_id == a.tab_id)
                {
                    return self.send(&t.addr, t.opened.clone());
                }
                if self.tabs.len() >= TAGS
                    || self.tabs.iter().any(|t| t.addr.tab_id == a.tab_id)
                    || self.seen.len() >= 4096
                    || !self.seen.insert(open_id.clone())
                {
                    return self.refused(&a, open_id, "BUSY", "标签重复或已达上限");
                }
                let Ok(size) = Size::new(rows, cols) else {
                    return self.refused(&a, open_id, "SIZE", "终端尺寸无效");
                };
                let last = last_output_offset.unwrap_or(0);
                let redraw = a.service_id.is_some();
                let (entry, start, live) =
                    match app.terminals.attach(&self.permit, &mut a, size, last) {
                        Ok(v) => v,
                        Err(e) => {
                            let text = e.to_string();
                            let safe = match text.as_str() {
                                "当前系统不支持原生终端，可使用 SSH"
                                | "终端数量已达上限"
                                | "终端已被占用或过期"
                                | "没有可恢复的会话"
                                | crate::terminal_pty::ELEVATED_NOTICE
                                | "无法确认当前登录会话"
                                | "请从当前登录用户桌面打开终端" => &text,
                                _ => "无法创建或恢复终端，请检查登录用户和终端权限",
                            };
                            return self.refused(&a, open_id, "OPEN", safe);
                        }
                    };
                let opened = TerminalOpened {
                    ok: true,
                    open_id: open_id.clone(),
                    rows,
                    cols,
                    initial_window: WINDOW,
                    replay_start: start,
                    live_from: live,
                    truncated: start > last,
                    persistent_sessions: app.terminals.list(&self.permit),
                };
                self.tabs.push_back(Attached {
                    entry,
                    addr: a.clone(),
                    open_id,
                    opened: opened.clone(),
                    tx: Tx::new(start),
                    rx: Rx::new(0),
                    live,
                    seq: 0,
                    size,
                    resize: None,
                    redraw,
                });
                return self.send(&a, opened);
            }
            TerminalClose { ref close_id } if valid_id(close_id) => {
                if let Some((_, _, reply)) = self
                    .recent
                    .iter()
                    .find(|(k, addr, _)| k == close_id && addr == &a)
                {
                    return self.send(&a, reply.clone());
                }
            }
            _ => {}
        }
        let Some(i) = self.tabs.iter().position(|t| t.addr == a) else {
            return self.error(&a, "STALE", "标签已失效或代次过期");
        };
        let t = &mut self.tabs[i];
        match e.message {
            TerminalAck {
                direction: Direction::Output,
                next_offset,
                credit_bytes,
            } => {
                t.tx.apply(next_offset, credit_bytes)?;
                t.entry.state.lock().unwrap().consumed = next_offset;
            }
            TerminalData {
                direction: Direction::Input,
                offset,
                replay: false,
                ..
            } => {
                t.rx.receive(offset, e.data.len())?;
                t.entry
                    .input
                    .try_send((a.generation, e.data))
                    .map_err(|_| anyhow::anyhow!("终端输入繁忙"))?;
            }
            TerminalResize {
                rows,
                cols,
                resize_seq,
            } if resize_seq > t.seq => {
                t.size = Size::new(rows, cols)?;
                t.seq = resize_seq;
                t.resize
                    .get_or_insert(Instant::now() + Duration::from_millis(50));
            }
            TerminalDetach { last_output_offset } => {
                ensure!((t.tx.ack..=t.tx.sent).contains(&last_output_offset));
                self.tabs.remove(i);
                self.send(&a, TerminalDetached { last_output_offset })?;
            }
            TerminalClose { close_id } if valid_id(&close_id) => {
                let t = self.tabs.remove(i).unwrap();
                t.entry.stop("终端主动关闭");
                let reply = TerminalClosed {
                    exit_code: None,
                    signal: None,
                    reason: "主动关闭".into(),
                    final_offset: t.tx.sent,
                };
                if self.recent.len() == 32 {
                    self.recent.pop_front();
                }
                self.recent.push_back((close_id, a.clone(), reply.clone()));
                self.send(&a, reply)?;
            }
            TerminalError { .. } => {
                self.tabs.remove(i);
            }
            _ => bail!("无效终端消息"),
        }
        Ok(())
    }
    pub fn step(&mut self, event: Option<Event>) -> Result<()> {
        if let Some(e) = event {
            let a = e.address.clone();
            if self.handle(e).is_err() {
                self.tabs.retain(|t| t.addr != a);
                self.error(&a, "ORDER", "终端数据异常，标签已分离")?;
            }
        }
        if self.tabs.is_empty() {
            return Ok(());
        }
        if !self.permit.allowed() {
            for t in self.tabs.drain(..) {
                if !self.permit.trusted() {
                    t.entry.stop("终端权限撤销")
                }
                let _ = self.out.send(
                    t.addr.packet(TerminalError {
                        code: "REVOKED".into(),
                        message: "终端授权已结束".into(),
                        retryable: false,
                    })?,
                    &self.stop,
                );
            }
            return Ok(());
        }
        // One fragment per tab per turn. A full or slow tab cannot block the next.
        for _ in 0..self.tabs.len() {
            let mut t = self.tabs.pop_front().unwrap();
            let result = t.pump(&self.out, &self.stop, self.limit);
            match result {
                Ok(true) => self.tabs.push_back(t),
                Ok(false) => {}
                Err(_) => {
                    self.error(&t.addr, "IO", "终端已停止或读写失败")?;
                }
            }
            if !self.out.room() {
                break;
            }
        }
        Ok(())
    }
}
impl Attached {
    fn pump(&mut self, out: &Outbox, stop: &Stop, limit: usize) -> Result<bool> {
        let mut s = self.entry.state.lock().unwrap();
        ensure!(!s.stopped && s.generation == self.addr.generation);
        self.rx.consume(s.written)?;
        self.rx.update(&self.addr, Direction::Input, out, stop)?;
        let n = self.tx.available().min(s.pending.len()).min(limit);
        if n > 0 && out.room() {
            let replay = self.tx.sent < self.live;
            let n = if replay {
                n.min((self.live - self.tx.sent) as usize)
            } else {
                n
            };
            let p = self.addr.data(
                Direction::Output,
                self.tx.sent,
                &s.pending.make_contiguous()[..n],
                replay,
                false,
            )?;
            out.send(p, stop)?;
            s.pending.drain(..n);
            self.tx.sent += n as u64;
        }
        if s.eof
            && s.pending.is_empty()
            && self.tx.sent == self.tx.ack
            && let Some(code) = s.exit
        {
            drop(s);
            self.entry.stop("终端正常退出");
            out.send(
                self.addr.packet(TerminalClosed {
                    exit_code: (code >= 0).then_some(code),
                    signal: (code < 0).then(|| code.saturating_abs()),
                    reason: "进程已退出".into(),
                    final_offset: self.tx.sent,
                })?,
                stop,
            )?;
            return Ok(false);
        }
        let running = s.exit.is_none();
        drop(s);
        if running {
            if self.redraw && self.tx.ack >= self.live {
                self.redraw = false;
                self.entry.resize(self.size.temporary())?;
                self.resize = Some(Instant::now() + Duration::from_millis(10));
            } else if !self.redraw && self.resize.is_some_and(|at| Instant::now() >= at) {
                self.entry.resize(self.size)?;
                self.resize = None;
            }
        }
        Ok(true)
    }
}
