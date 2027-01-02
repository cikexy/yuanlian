use super::*;
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton};
use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};

const MAX_PASTE: usize = 32 * 1024;
pub(super) enum Prompt {
    Paste(String),
    Copy(String),
}
fn special(key: Key, app: bool, mods: Modifiers) -> Option<String> {
    use Key::*;
    let seq = match key {
        Enter => "\r",
        Tab if mods.shift => "\x1b[Z",
        Tab => "\t",
        Backspace => "\x7f",
        Escape => "\x1b",
        ArrowUp | ArrowDown | ArrowLeft | ArrowRight | Home | End => {
            let c = match key {
                ArrowUp => 'A',
                ArrowDown => 'B',
                ArrowRight => 'C',
                ArrowLeft => 'D',
                Home => 'H',
                _ => 'F',
            };
            let m = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;
            return Some(if m > 1 {
                format!("\x1b[1;{m}{c}")
            } else if app {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[{c}")
            });
        }
        Insert => "\x1b[2~",
        Delete => "\x1b[3~",
        PageUp => "\x1b[5~",
        PageDown => "\x1b[6~",
        F1 => "\x1bOP",
        F2 => "\x1bOQ",
        F3 => "\x1bOR",
        F4 => "\x1bOS",
        F5 => "\x1b[15~",
        F6 => "\x1b[17~",
        F7 => "\x1b[18~",
        F8 => "\x1b[19~",
        F9 => "\x1b[20~",
        F10 => "\x1b[21~",
        F11 => "\x1b[23~",
        F12 => "\x1b[24~",
        _ => return None,
    };
    Some(seq.into())
}
fn ctrl(c: u8) -> Option<u8> {
    match c {
        b' ' | b'@' => Some(0),
        b'?' => Some(127),
        b'a'..=b'z' | b'A'..=b'_' => Some(c & 31),
        _ => None,
    }
}
impl Tab {
    pub fn paste(&mut self, text: &str) {
        if !self.writable() {
            return;
        }
        if text.len() > MAX_PASTE
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            self.note = "粘贴已阻止，文本超过 32 KiB 或含控制符".into();
            return;
        }
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.parser.screen().bracketed_paste() {
            self.enqueue(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.enqueue(text.as_bytes());
        }
    }
    pub fn copy(&self, ctx: &Context) {
        if let Some((a, b)) = self.selection {
            let (lo, hi) = (a.min(b), a.max(b));
            let s = self.parser.screen();
            let left = lo.1
                - u16::from(
                    lo.1 > 0 && s.cell(lo.0, lo.1).is_some_and(|c| c.is_wide_continuation()),
                );
            let text = s.contents_between(lo.0, left, hi.0, hi.1 + 1);
            if !text.is_empty() {
                ctx.copy_text(text)
            }
        }
    }
    pub fn keyboard(&mut self, ctx: &Context, events: &[Event], mods: Modifiers) -> Option<Prompt> {
        let mut committed = None;
        for ev in events {
            match ev {
                Event::Copy if mods.mac_cmd || mods.shift || !mods.ctrl => self.copy(ctx),
                Event::Key {
                    key: Key::C,
                    pressed: true,
                    modifiers: m,
                    ..
                } if m.ctrl && m.shift => self.copy(ctx),
                _ if !self.writable() => continue,
                Event::Copy => {
                    self.enqueue(&[3]);
                }
                Event::Cut if mods.ctrl => {
                    self.enqueue(&[24]);
                }
                Event::Paste(s) => {
                    if s.len() > MAX_PASTE {
                        self.note = "一次最多粘贴 32 KiB".into();
                    } else if s.contains(['\r', '\n']) {
                        return Some(Prompt::Paste(s.clone()));
                    } else {
                        self.paste(s);
                    }
                }
                Event::Ime(ImeEvent::Commit(text)) => {
                    self.ime = None;
                    self.enqueue(text.as_bytes());
                    committed = Some(text);
                }
                Event::Ime(ImeEvent::Preedit(text)) => {
                    self.ime = (!text.is_empty()).then(|| text.clone())
                }
                Event::Ime(ImeEvent::Disabled) => self.ime = None,
                Event::Text(text) if self.ime.is_none() && !mods.ctrl && !mods.mac_cmd => {
                    if committed.take() == Some(text) {
                        continue;
                    }
                    if self.ctrl {
                        if let [c] = text.as_bytes()
                            && let Some(b) = ctrl(*c)
                        {
                            self.enqueue(&[b]);
                        }
                    } else if self.alt || mods.alt {
                        self.enqueue(format!("\x1b{text}").as_bytes());
                    } else {
                        self.enqueue(text.as_bytes());
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } if self.ime.is_none() && !m.mac_cmd => {
                    if m.shift
                        && matches!(key, Key::PageUp | Key::PageDown)
                        && !self.parser.screen().alternate_screen()
                    {
                        let n = self.size.rows as isize - 1;
                        self.scroll(if *key == Key::PageUp { n } else { -n });
                        continue;
                    }
                    if let Some(b) = special(
                        *key,
                        self.parser.screen().application_cursor(),
                        Modifiers {
                            ctrl: m.ctrl || self.ctrl,
                            alt: m.alt || self.alt,
                            ..*m
                        },
                    ) {
                        self.enqueue(b.as_bytes());
                    } else if m.ctrl {
                        let name = key.name();
                        let code = match key {
                            Key::Space => Some(0),
                            _ if name.len() == 1 => ctrl(name.as_bytes()[0]),
                            _ => None,
                        };
                        if let Some(code) = code {
                            self.enqueue(&[code]);
                        }
                    }
                }
                _ => {}
            }
        }
        if !self.input.is_empty() {
            self.parser.screen_mut().set_scrollback(0);
            self.selection = None;
        }
        self.parser.callbacks_mut().clip.take().map(Prompt::Copy)
    }
    pub fn scroll(&mut self, n: isize) {
        let row = self.parser.screen().scrollback().saturating_add_signed(n);
        self.parser.screen_mut().set_scrollback(row);
        self.selection = None;
    }
    fn report(&mut self, button: u8, pos: Pos, up: bool, m: Modifiers) {
        let code = button + 8 * m.alt as u8 + 16 * m.ctrl as u8;
        let (x, y) = (pos.1 + 1, pos.0 + 1);
        match self.parser.screen().mouse_protocol_encoding() {
            Encoding::Sgr => {
                self.enqueue(
                    format!("\x1b[<{code};{x};{y}{}", if up { 'm' } else { 'M' }).as_bytes(),
                );
            }
            enc => {
                let mut b = vec![27, b'[', b'M', 32 + if up { 3 } else { code }];
                for v in [x, y] {
                    if enc == Encoding::Utf8 {
                        b.extend(char::from_u32(v as u32 + 32).unwrap().to_string().bytes());
                    } else if v <= 223 {
                        b.push(v as u8 + 32)
                    } else {
                        return;
                    }
                }
                self.enqueue(&b);
            }
        }
    }
    pub fn pointer(&mut self, events: &[Event], rect: Rect, step: Vec2, m: Modifiers) {
        let mode = self.parser.screen().mouse_protocol_mode();
        let reporting = mode != Mode::None
            && !m.shift
            && self.writable()
            && self.parser.screen().scrollback() == 0;
        let hit = |p: Pos2| {
            (
                ((p.y - rect.top()) / step.y) as u16,
                ((p.x - rect.left()) / step.x) as u16,
            )
        };
        let size = self.size;
        let cell = |p| {
            let (y, x) = hit(p);
            (y.min(size.rows - 1), x.min(size.cols - 1))
        };
        for e in events {
            match *e {
                Event::PointerButton {
                    pos,
                    pressed,
                    button,
                    ..
                } if rect.contains(pos) || !pressed && self.mouse.is_some() => {
                    let code = match button {
                        PointerButton::Primary => 0,
                        PointerButton::Middle => 1,
                        PointerButton::Secondary => 2,
                        _ => continue,
                    };
                    let p = cell(pos);
                    if reporting && (pressed || mode != Mode::Press && self.mouse.is_some()) {
                        self.report(code, p, !pressed, m);
                    } else if pressed && code == 0 {
                        self.selection = Some((p, p));
                    }
                    self.mouse = pressed.then_some(code);
                    self.last_mouse = Some(p);
                }
                Event::PointerMoved(pos) if rect.contains(pos) || self.mouse.is_some() => {
                    let p = cell(pos);
                    if self.last_mouse == Some(p) {
                        continue;
                    }
                    self.last_mouse = Some(p);
                    if reporting
                        && (mode == Mode::AnyMotion
                            || mode == Mode::ButtonMotion && self.mouse.is_some())
                    {
                        self.report(32 + self.mouse.unwrap_or(3), p, false, m);
                    } else if let Some((_, end)) = &mut self.selection
                        && self.mouse == Some(0)
                    {
                        *end = p;
                    }
                }
                Event::MouseWheel { unit, delta, .. } => {
                    self.wheel += match unit {
                        egui::MouseWheelUnit::Point => delta.y / step.y,
                        egui::MouseWheelUnit::Line => delta.y * 3.,
                        egui::MouseWheelUnit::Page => delta.y * f32::from(size.rows),
                    };
                    let n = self.wheel.trunc() as isize;
                    self.wheel = self.wheel.fract();
                    if reporting {
                        if let Some(p) = self.last_mouse {
                            for _ in 0..n.unsigned_abs().min(32) {
                                self.report(if n > 0 { 64 } else { 65 }, p, false, m);
                            }
                        }
                    } else if n != 0 {
                        self.scroll(n);
                    }
                }
                _ => {}
            }
        }
    }
}
