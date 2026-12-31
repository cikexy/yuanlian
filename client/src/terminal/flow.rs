use super::*;
pub const WINDOW: u64 = 16384;
pub const TAGS: usize = 8;
#[derive(Debug, Default)]
pub struct Tx {
    pub sent: u64,
    pub ack: u64,
    pub end: u64,
}
impl Tx {
    pub fn new(offset: u64) -> Self {
        Self {
            sent: offset,
            ack: offset,
            end: offset + WINDOW,
        }
    }
    pub fn available(&self) -> usize {
        self.end.saturating_sub(self.sent) as usize
    }
    pub fn apply(&mut self, next: u64, width: u64) -> Result<()> {
        ensure!(
            next >= self.ack && next <= self.sent && width <= WINDOW,
            "终端额度无效"
        );
        let end = next.checked_add(width).context("终端偏移无效")?;
        ensure!(end >= self.end, "窗口不可回退");
        self.ack = next;
        self.end = end;
        Ok(())
    }
}
pub struct Rx {
    pub next: u64,
    pub consumed: u64,
    ack: u64,
    end: u64,
    last: Instant,
}
impl Rx {
    pub fn new(offset: u64) -> Self {
        Self {
            next: offset,
            consumed: offset,
            ack: offset,
            end: offset + WINDOW,
            last: Instant::now(),
        }
    }
    pub fn receive(&mut self, offset: u64, n: usize) -> Result<()> {
        ensure!(
            offset == self.next && n > 0 && (n as u64) <= self.end.saturating_sub(offset),
            "终端数据位置错误"
        );
        self.next += n as u64;
        Ok(())
    }
    pub fn consume(&mut self, to: u64) -> Result<()> {
        ensure!((self.consumed..=self.next).contains(&to));
        self.consumed = to;
        Ok(())
    }
    pub fn update(
        &mut self,
        addr: &Address,
        dir: Direction,
        out: &Outbox,
        stop: &Stop,
    ) -> Result<()> {
        if dir == Direction::Output && out.congested() {
            return Ok(());
        }
        let delta = self.consumed - self.ack;
        if delta == 0 || delta < 4096 && self.last.elapsed() < Duration::from_millis(20) {
            return Ok(());
        }
        let next = self.ack + delta.min(4096);
        out.send(
            addr.packet(TerminalAck {
                direction: dir,
                next_offset: next,
                credit_bytes: WINDOW,
            })?,
            stop,
        )?;
        self.ack = next;
        self.end = next + WINDOW;
        self.last = Instant::now();
        Ok(())
    }
}
