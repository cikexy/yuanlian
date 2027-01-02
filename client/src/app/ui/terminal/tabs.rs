use super::*;
use crate::terminal::wire::Message::*;
use anyhow::{Result, ensure};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const INPUT_BUSY: &str = "输入繁忙，请稍后再试";

#[derive(Default)]
pub(super) struct Effects {
    pub clip: Option<String>,
    pub reply: Vec<u8>,
    live: bool,
}
impl vt100::Callbacks for Effects {
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, ty: &[u8], data: &[u8]) {
        // vte's bounded OSC buffer is 1024 bytes. Never accept a truncated payload.
        if self.live && matches!(ty, b"" | b"c") && data.len() <= 960 && self.clip.is_none() {
            self.clip = data_encoding::BASE64
                .decode(data)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .filter(|v| !v.is_empty() && !v.contains('\0'));
        }
    }
    fn unhandled_csi(
        &mut self,
        s: &mut vt100::Screen,
        a: Option<u8>,
        b: Option<u8>,
        p: &[&[u16]],
        c: char,
    ) {
        if !self.live || self.reply.len() > 256 || a.is_some() || b.is_some() {
            return;
        }
        match (c, p.first().and_then(|v| v.first()).copied().unwrap_or(0)) {
            ('n', 6) => {
                let (r, x) = s.cursor_position();
                self.reply
                    .extend(format!("\x1b[{};{}R", r + 1, x + 1).bytes())
            }
            ('n', 5) => self.reply.extend(b"\x1b[0n"),
            ('c', 0) => self.reply.extend(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

pub(super) type Pos = (u16, u16);
pub(super) struct Tab {
    pub id: String,
    pub service: Option<String>,
    pub label: String,
    pub parser: vt100::Parser<Effects>,
    pub size: Size,
    pub offset: u64,
    live: u64,
    pub state: Phase,
    pub note: String,
    pub selection: Option<(Pos, Pos)>,
    pub input: VecDeque<u8>,
    pub ctrl: bool,
    pub alt: bool,
    pub ime: Option<String>,
    pub mouse: Option<u8>,
    pub last_mouse: Option<Pos>,
    pub wheel: f32,
    pub unread: bool,
    pub truncated: bool,
    resize: Option<(Size, Instant)>,
}
#[derive(PartialEq, Debug)]
pub(super) enum Phase {
    Opening,
    Replay,
    Live,
    Closing,
    Ended,
    Lost,
}
fn parser(size: Size) -> vt100::Parser<Effects> {
    vt100::Parser::new_with_callbacks(
        size.rows.try_into().unwrap(),
        size.cols.try_into().unwrap(),
        10_000,
        Effects::default(),
    )
}
impl Tab {
    pub fn new(id: String, size: Size, service: Option<String>, label: String) -> Self {
        Self {
            id,
            service,
            label,
            parser: parser(size),
            size,
            offset: 0,
            live: 0,
            state: Phase::Opening,
            note: String::new(),
            selection: None,
            input: Default::default(),
            ctrl: false,
            alt: false,
            ime: None,
            mouse: None,
            last_mouse: None,
            wheel: 0.,
            unread: false,
            truncated: false,
            resize: None,
        }
    }
    pub fn writable(&self) -> bool {
        self.state == Phase::Live
    }
    pub fn reset(&mut self) {
        if !matches!(self.state, Phase::Lost | Phase::Ended) {
            self.note.clear();
        }
        self.ctrl = false;
        self.alt = false;
        self.ime = None;
        self.input.clear();
        self.mouse = None;
        self.last_mouse = None;
        self.parser.callbacks_mut().clip = None;
        self.parser.callbacks_mut().reply.clear();
    }
    pub fn lost(&mut self, why: &str) {
        if self.state != Phase::Ended {
            self.reset();
            self.state = Phase::Lost;
            self.note = why.into();
        }
    }
    pub fn enqueue(&mut self, b: &[u8]) -> bool {
        if !self.writable() {
            return false;
        }
        if self.input.len() + b.len() > 48 * 1024 {
            self.note = INPUT_BUSY.into();
            return false;
        }
        self.note.clear();
        self.input.extend(b);
        true
    }
    pub fn flush(&mut self, c: &Client) -> Result<()> {
        if self.writable() && !self.input.is_empty() {
            let n = c.input(&self.id, self.input.make_contiguous())?;
            self.input.drain(..n);
            if n > 0 && self.note == INPUT_BUSY {
                self.note.clear();
            }
        }
        Ok(())
    }
    pub fn fit(&mut self, c: &Client, size: Size) -> Result<()> {
        if size == self.size || !self.writable() {
            self.resize = None;
            return Ok(());
        }
        let (target, at) = self.resize.get_or_insert((size, Instant::now()));
        *target = size;
        if at.elapsed() >= Duration::from_millis(50) {
            c.resize(&self.id, size)?;
            self.set_size(size);
        }
        Ok(())
    }
    pub fn set_size(&mut self, size: Size) {
        self.parser
            .set_size(size.rows.try_into().unwrap(), size.cols.try_into().unwrap());
        self.selection = None;
        self.size = size;
        self.resize = None;
    }
    pub fn feed(&mut self, data: &[u8], replay: bool, active: bool) {
        // A sequence may start in the replay tail and finish in live input.
        // Permit effects only after a fresh live ESC. Feed ESC itself muted
        // since it may terminate an old OSC string.
        if replay {
            self.parser.callbacks_mut().live = false;
        }
        let mut data = data;
        if !replay
            && !self.parser.callbacks().live
            && let Some(i) = data.iter().position(|&b| b == 27)
        {
            self.parser.process(&data[..=i]);
            self.parser.callbacks_mut().live = true;
            data = &data[i + 1..];
        }
        self.parser.process(data);
        let fx = self.parser.callbacks_mut();
        if !active {
            fx.clip = None;
            self.unread = true;
        }
        let reply = std::mem::take(&mut fx.reply);
        if !reply.is_empty() {
            self.enqueue(&reply);
        }
    }
    pub fn pump(&mut self, c: &Client, active: bool) -> Result<bool> {
        if matches!(self.state, Phase::Ended | Phase::Lost) {
            return Ok(false);
        }
        // Give every background tab time to drain. ACK only parsed output.
        for _ in 0..128 {
            let Some(e) = c.next(&self.id)? else { break };
            match e.message {
                TerminalOpened {
                    live_from,
                    replay_start,
                    truncated,
                    persistent_sessions,
                    rows,
                    cols,
                    ..
                } => {
                    let size = Size::new(rows, cols)?;
                    self.service = e.address.service_id;
                    if let Some(item) = persistent_sessions
                        .iter()
                        .find(|v| Some(&v.service_id) == self.service.as_ref())
                    {
                        self.label = item
                            .shell
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(18)
                            .collect();
                    }
                    if truncated || replay_start != self.offset {
                        self.parser = parser(size);
                        self.truncated = true;
                    }
                    if size != self.size {
                        self.set_size(size)
                    }
                    self.offset = replay_start;
                    self.live = live_from;
                    self.state = if self.offset == self.live {
                        Phase::Live
                    } else {
                        Phase::Replay
                    };
                }
                TerminalData { offset, replay, .. } => {
                    ensure!(self.offset == offset, "输出中断，请恢复会话");
                    self.feed(&e.data, replay, active);
                    self.offset += e.data.len() as u64;
                    c.consumed(&self.id, self.offset)?;
                    if self.state == Phase::Replay && self.offset >= self.live {
                        self.state = Phase::Live;
                    }
                }
                TerminalError { message, .. } => {
                    self.lost(if message == "请以普通用户打开远联" {
                        crate::terminal_pty::ELEVATED_NOTICE
                    } else {
                        &message
                    });
                    break;
                }
                TerminalDetached { .. } => return Ok(true),
                TerminalClosed {
                    exit_code,
                    signal,
                    reason,
                    ..
                } => {
                    if self.state == Phase::Closing {
                        return Ok(true);
                    }
                    self.reset();
                    self.state = Phase::Ended;
                    self.note = if let Some(code) = exit_code {
                        format!("进程已退出 · 退出码 {code}")
                    } else if let Some(n) = signal {
                        format!("进程已退出 · 信号 {n}")
                    } else {
                        format!("已结束 · {reason}")
                    };
                    break;
                }
                _ => {}
            }
        }
        self.flush(c)?;
        Ok(false)
    }
}
