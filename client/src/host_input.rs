use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::host_protocol::{InputEvent, MonitorRect};
use crate::host_state::HostState;

const WHEEL_PIXELS_PER_STEP: f64 = 80.0;
const MAX_WHEEL_STEPS: i32 = 12;

#[derive(Debug)]
pub enum InputCmd {
    Event(InputEvent),
    SetGeometry(Option<MonitorRect>),
    ReleaseAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyTarget {
    Named(Key),
    Raw(u16),
}

fn direction(action: &str) -> Option<Direction> {
    match action {
        "down" => Some(Direction::Press),
        "up" => Some(Direction::Release),
        _ => None,
    }
}

fn button_from_name(name: &str) -> Option<Button> {
    match name {
        "left" => Some(Button::Left),
        "middle" => Some(Button::Middle),
        "right" => Some(Button::Right),
        "back" => Some(Button::Back),
        "forward" => Some(Button::Forward),
        _ => None,
    }
}

/// Printable keys use physical/raw key codes so modifiers and keyboard layouts
/// behave like a real keyboard. Tuples are (macOS CGKeyCode, Windows scan code,
/// Linux X11 keycode).
fn printable_raw(code: &str) -> Option<(u16, u16, u16)> {
    Some(match code {
        "KeyA" => (0, 0x1E, 38),
        "KeyB" => (11, 0x30, 56),
        "KeyC" => (8, 0x2E, 54),
        "KeyD" => (2, 0x20, 40),
        "KeyE" => (14, 0x12, 26),
        "KeyF" => (3, 0x21, 41),
        "KeyG" => (5, 0x22, 42),
        "KeyH" => (4, 0x23, 43),
        "KeyI" => (34, 0x17, 31),
        "KeyJ" => (38, 0x24, 44),
        "KeyK" => (40, 0x25, 45),
        "KeyL" => (37, 0x26, 46),
        "KeyM" => (46, 0x32, 58),
        "KeyN" => (45, 0x31, 57),
        "KeyO" => (31, 0x18, 32),
        "KeyP" => (35, 0x19, 33),
        "KeyQ" => (12, 0x10, 24),
        "KeyR" => (15, 0x13, 27),
        "KeyS" => (1, 0x1F, 39),
        "KeyT" => (17, 0x14, 28),
        "KeyU" => (32, 0x16, 30),
        "KeyV" => (9, 0x2F, 55),
        "KeyW" => (13, 0x11, 25),
        "KeyX" => (7, 0x2D, 53),
        "KeyY" => (16, 0x15, 29),
        "KeyZ" => (6, 0x2C, 52),
        "Digit0" => (29, 0x0B, 19),
        "Digit1" => (18, 0x02, 10),
        "Digit2" => (19, 0x03, 11),
        "Digit3" => (20, 0x04, 12),
        "Digit4" => (21, 0x05, 13),
        "Digit5" => (23, 0x06, 14),
        "Digit6" => (22, 0x07, 15),
        "Digit7" => (26, 0x08, 16),
        "Digit8" => (28, 0x09, 17),
        "Digit9" => (25, 0x0A, 18),
        "Backquote" => (50, 0x29, 49),
        "Minus" => (27, 0x0C, 20),
        "Equal" => (24, 0x0D, 21),
        "BracketLeft" => (33, 0x1A, 34),
        "BracketRight" => (30, 0x1B, 35),
        "Backslash" => (42, 0x2B, 51),
        "Semicolon" => (41, 0x27, 47),
        "Quote" => (39, 0x28, 48),
        "Comma" => (43, 0x33, 59),
        "Period" => (47, 0x34, 60),
        "Slash" => (44, 0x35, 61),
        "IntlBackslash" => (10, 0x56, 94),
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
fn printable_raw_for_platform(code: &str) -> Option<u16> {
    printable_raw(code).map(|(mac, _, _)| mac)
}

#[cfg(target_os = "windows")]
fn printable_raw_for_platform(code: &str) -> Option<u16> {
    printable_raw(code).map(|(_, win, _)| win)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn printable_raw_for_platform(code: &str) -> Option<u16> {
    printable_raw(code).map(|(_, _, linux)| linux)
}

#[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
fn printable_raw_for_platform(_code: &str) -> Option<u16> {
    None
}

#[cfg(target_os = "macos")]
fn alt_right() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::ROption))
}

#[cfg(target_os = "windows")]
fn alt_right() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::RMenu))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn alt_right() -> Option<KeyTarget> {
    // evdev KEY_RIGHTALT (100) + 8 = X11 keycode 108
    Some(KeyTarget::Raw(108))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
fn alt_right() -> Option<KeyTarget> {
    None
}

#[cfg(target_os = "macos")]
fn meta_right() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::RCommand))
}

#[cfg(target_os = "windows")]
fn meta_right() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::RWin))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn meta_right() -> Option<KeyTarget> {
    // evdev KEY_RIGHTMETA (126) + 8 = X11 keycode 134
    Some(KeyTarget::Raw(134))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
fn meta_right() -> Option<KeyTarget> {
    None
}

#[cfg(target_os = "windows")]
fn context_menu_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::Apps))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn context_menu_key() -> Option<KeyTarget> {
    // evdev KEY_MENU (139) + 8 = X11 keycode 147
    Some(KeyTarget::Raw(147))
}

#[cfg(not(any(target_os = "windows", all(unix, not(target_os = "macos")))))]
fn context_menu_key() -> Option<KeyTarget> {
    None
}

#[cfg(any(target_os = "windows", all(unix, not(target_os = "macos"))))]
fn insert_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::Insert))
}

#[cfg(target_os = "macos")]
fn insert_key() -> Option<KeyTarget> {
    None
}

#[cfg(any(target_os = "windows", all(unix, not(target_os = "macos"))))]
fn print_screen_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::PrintScr))
}

#[cfg(target_os = "macos")]
fn print_screen_key() -> Option<KeyTarget> {
    None
}

#[cfg(any(target_os = "windows", all(unix, not(target_os = "macos"))))]
fn pause_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::Pause))
}

#[cfg(target_os = "macos")]
fn pause_key() -> Option<KeyTarget> {
    None
}

#[cfg(any(target_os = "windows", all(unix, not(target_os = "macos"))))]
fn num_lock_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::Numlock))
}

#[cfg(target_os = "macos")]
fn num_lock_key() -> Option<KeyTarget> {
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn scroll_lock_key() -> Option<KeyTarget> {
    Some(KeyTarget::Named(Key::ScrollLock))
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn scroll_lock_key() -> Option<KeyTarget> {
    None
}

fn key_target(code: &str) -> Option<KeyTarget> {
    let named = match code {
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Enter" | "NumpadEnter" => Key::Return,
        "Space" => Key::Space,
        "CapsLock" => Key::CapsLock,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "ShiftLeft" => Key::LShift,
        "ShiftRight" => Key::RShift,
        "ControlLeft" => Key::LControl,
        "ControlRight" => Key::RControl,
        "AltLeft" => Key::Alt,
        "MetaLeft" => Key::Meta,
        "Numpad0" => Key::Numpad0,
        "Numpad1" => Key::Numpad1,
        "Numpad2" => Key::Numpad2,
        "Numpad3" => Key::Numpad3,
        "Numpad4" => Key::Numpad4,
        "Numpad5" => Key::Numpad5,
        "Numpad6" => Key::Numpad6,
        "Numpad7" => Key::Numpad7,
        "Numpad8" => Key::Numpad8,
        "Numpad9" => Key::Numpad9,
        "NumpadAdd" => Key::Add,
        "NumpadSubtract" => Key::Subtract,
        "NumpadMultiply" => Key::Multiply,
        "NumpadDivide" => Key::Divide,
        "NumpadDecimal" => Key::Decimal,
        "AudioVolumeUp" => Key::VolumeUp,
        "AudioVolumeDown" => Key::VolumeDown,
        "AudioVolumeMute" => Key::VolumeMute,
        "MediaPlayPause" => Key::MediaPlayPause,
        "MediaTrackNext" => Key::MediaNextTrack,
        "MediaTrackPrevious" => Key::MediaPrevTrack,
        _ => {
            return match code {
                "AltRight" => alt_right(),
                "MetaRight" => meta_right(),
                "ContextMenu" => context_menu_key(),
                "Insert" => insert_key(),
                "PrintScreen" => print_screen_key(),
                "Pause" => pause_key(),
                "NumLock" => num_lock_key(),
                "ScrollLock" => scroll_lock_key(),
                _ => printable_raw_for_platform(code).map(KeyTarget::Raw),
            };
        }
    };
    Some(KeyTarget::Named(named))
}

struct InputWorker {
    state: Arc<HostState>,
    enigo: Option<Enigo>,
    last_init_attempt: Option<Instant>,
    geometry: Option<MonitorRect>,
    pressed_keys: HashSet<String>,
    pressed_buttons: HashSet<String>,
    scroll_x: f64,
    scroll_y: f64,
    last_error_log: Option<Instant>,
}

impl InputWorker {
    fn new(state: Arc<HostState>) -> Self {
        let mut worker = Self {
            state,
            enigo: None,
            last_init_attempt: None,
            geometry: None,
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_error_log: None,
        };
        worker.try_init_enigo(true);
        worker
    }

    fn try_init_enigo(&mut self, startup: bool) {
        let now = Instant::now();
        if let Some(last) = self.last_init_attempt {
            if now.duration_since(last) < Duration::from_secs(5) {
                return;
            }
        }
        self.last_init_attempt = Some(now);
        #[cfg(target_os = "windows")]
        let _ = enigo::set_dpi_awareness();
        match Enigo::new(&Settings::default()) {
            Ok(enigo) => {
                self.enigo = Some(enigo);
                if !startup {
                    self.state.log("info", "输入注入已就绪");
                }
            }
            Err(error) => {
                if startup {
                    self.state.log(
                        "warn",
                        format!("输入注入尚未就绪：{error}。请检查系统的辅助功能 / 屏幕录制权限。"),
                    );
                }
            }
        }
    }

    fn enigo(&mut self) -> Option<&mut Enigo> {
        if self.enigo.is_none() {
            self.try_init_enigo(false);
        }
        self.enigo.as_mut()
    }

    fn warn_throttled(&mut self, message: String) {
        let now = Instant::now();
        let should_log = self
            .last_error_log
            .map(|last| now.duration_since(last) >= Duration::from_secs(3))
            .unwrap_or(true);
        if should_log {
            self.last_error_log = Some(now);
            self.state.log("warn", message);
        }
    }

    fn release_all(&mut self) {
        let keys: Vec<String> = self.pressed_keys.drain().collect();
        let buttons: Vec<String> = self.pressed_buttons.drain().collect();
        if let Some(enigo) = self.enigo.as_mut() {
            for code in keys {
                if let Some(target) = key_target(&code) {
                    let _ = match target {
                        KeyTarget::Named(key) => enigo.key(key, Direction::Release),
                        KeyTarget::Raw(raw) => enigo.raw(raw, Direction::Release),
                    };
                }
            }
            for name in buttons {
                if let Some(button) = button_from_name(&name) {
                    let _ = enigo.button(button, Direction::Release);
                }
            }
        }
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
    }

    fn handle(&mut self, cmd: InputCmd) {
        match cmd {
            InputCmd::SetGeometry(rect) => {
                self.release_all();
                self.geometry = rect;
            }
            InputCmd::ReleaseAll => self.release_all(),
            InputCmd::Event(event) => self.handle_event(event),
        }
    }

    fn handle_event(&mut self, event: InputEvent) {
        let allowed = self.state.config.lock().unwrap_or_else(|e| e.into_inner()).allow_input;
        if !allowed {
            self.release_all();
            return;
        }

        match event {
            InputEvent::MouseMove { x, y } => {
                let Some(geometry) = self.geometry else { return };
                if geometry.width == 0 || geometry.height == 0 {
                    return;
                }
                let nx = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
                let ny = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.0 };
                let px = geometry.x
                    + (nx * f64::from(geometry.width.saturating_sub(1))).round() as i32;
                let py = geometry.y
                    + (ny * f64::from(geometry.height.saturating_sub(1))).round() as i32;
                let Some(enigo) = self.enigo() else { return };
                if let Err(error) = enigo.move_mouse(px, py, Coordinate::Abs) {
                    self.warn_throttled(format!("鼠标移动注入失败：{error}"));
                }
            }
            InputEvent::MouseButton { button, action } => {
                let Some(direction) = direction(&action) else { return };
                let Some(button_kind) = button_from_name(&button) else { return };
                let tracked = if direction == Direction::Press {
                    self.pressed_buttons.insert(button.clone())
                } else {
                    self.pressed_buttons.remove(&button)
                };
                if !tracked {
                    return;
                }
                let Some(enigo) = self.enigo() else { return };
                if let Err(error) = enigo.button(button_kind, direction) {
                    self.warn_throttled(format!("鼠标按键注入失败：{error}"));
                }
            }
            InputEvent::Wheel { dx, dy } => {
                let dx = if dx.is_finite() { dx.clamp(-2400.0, 2400.0) } else { 0.0 };
                let dy = if dy.is_finite() { dy.clamp(-2400.0, 2400.0) } else { 0.0 };
                self.scroll_x += dx;
                self.scroll_y += dy;
                let mut steps_y = (self.scroll_y / WHEEL_PIXELS_PER_STEP).trunc() as i32;
                let mut steps_x = (self.scroll_x / WHEEL_PIXELS_PER_STEP).trunc() as i32;
                if steps_y.abs() > MAX_WHEEL_STEPS {
                    steps_y = steps_y.clamp(-MAX_WHEEL_STEPS, MAX_WHEEL_STEPS);
                    self.scroll_y = 0.0;
                } else {
                    self.scroll_y -= f64::from(steps_y) * WHEEL_PIXELS_PER_STEP;
                }
                if steps_x.abs() > MAX_WHEEL_STEPS {
                    steps_x = steps_x.clamp(-MAX_WHEEL_STEPS, MAX_WHEEL_STEPS);
                    self.scroll_x = 0.0;
                } else {
                    self.scroll_x -= f64::from(steps_x) * WHEEL_PIXELS_PER_STEP;
                }
                if steps_x == 0 && steps_y == 0 {
                    return;
                }
                let mut failures: Vec<String> = Vec::new();
                {
                    let Some(enigo) = self.enigo() else { return };
                    if steps_y != 0 {
                        if let Err(error) = enigo.scroll(steps_y, Axis::Vertical) {
                            failures.push(format!("滚轮注入失败：{error}"));
                        }
                    }
                    if steps_x != 0 {
                        if let Err(error) = enigo.scroll(steps_x, Axis::Horizontal) {
                            failures.push(format!("横向滚轮注入失败：{error}"));
                        }
                    }
                }
                for failure in failures {
                    self.warn_throttled(failure);
                }
            }
            InputEvent::Key { code, action } => {
                let Some(direction) = direction(&action) else { return };
                let Some(target) = key_target(&code) else { return };
                let tracked = if direction == Direction::Press {
                    self.pressed_keys.insert(code.clone())
                } else {
                    self.pressed_keys.remove(&code)
                };
                if !tracked {
                    return;
                }
                let Some(enigo) = self.enigo() else { return };
                let result = match target {
                    KeyTarget::Named(key) => enigo.key(key, direction),
                    KeyTarget::Raw(raw) => enigo.raw(raw, direction),
                };
                if let Err(error) = result {
                    self.warn_throttled(format!("按键 {code} 注入失败：{error}"));
                }
            }
            InputEvent::Text { text } => {
                if text.is_empty() {
                    return;
                }
                let Some(enigo) = self.enigo() else { return };
                if let Err(error) = enigo.text(&text) {
                    self.warn_throttled(format!("文本注入失败：{error}"));
                }
            }
        }
    }
}

pub fn spawn_input_worker(state: Arc<HostState>, mut rx: UnboundedReceiver<InputCmd>) {
    let _ = std::thread::Builder::new()
        .name("yuanlian-input".to_string())
        .spawn(move || {
            let mut worker = InputWorker::new(state);
            let mut desktop=crate::desktop_guard::Guard::default();
            let mut suspended=false;
            while let Some(cmd) = rx.blocking_recv() {
                if !desktop.ready(){
                    suspended=true;
                    if let InputCmd::SetGeometry(rect)=cmd {worker.geometry=rect;}
                    // Drop stale input while the OS owns the desktop. Pending
                    // releases run on the user's desktop on return.
                    continue;
                }
                if suspended {worker.release_all(); suspended=false;}
                worker.handle(cmd);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_browser_codes_to_named_keys() {
        assert_eq!(key_target("ArrowUp"), Some(KeyTarget::Named(Key::UpArrow)));
        assert_eq!(key_target("Enter"), Some(KeyTarget::Named(Key::Return)));
        assert_eq!(key_target("ShiftLeft"), Some(KeyTarget::Named(Key::LShift)));
        assert_eq!(key_target("NumpadAdd"), Some(KeyTarget::Named(Key::Add)));
        assert_eq!(key_target("DefinitelyNotAKey"), None);
        assert_eq!(direction("down"), Some(Direction::Press));
        assert_eq!(direction("up"), Some(Direction::Release));
        assert_eq!(direction("press"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn maps_printable_keys_per_platform() {
        assert_eq!(key_target("KeyA"), Some(KeyTarget::Raw(0)));
        assert_eq!(key_target("KeyZ"), Some(KeyTarget::Raw(6)));
        assert_eq!(key_target("Digit1"), Some(KeyTarget::Raw(18)));
        assert_eq!(key_target("Slash"), Some(KeyTarget::Raw(44)));
        assert_eq!(key_target("AltRight"), Some(KeyTarget::Named(Key::ROption)));
        assert_eq!(key_target("MetaRight"), Some(KeyTarget::Named(Key::RCommand)));
        assert_eq!(key_target("Insert"), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn maps_printable_keys_per_platform() {
        assert_eq!(key_target("KeyA"), Some(KeyTarget::Raw(0x1E)));
        assert_eq!(key_target("Digit1"), Some(KeyTarget::Raw(0x02)));
        assert_eq!(key_target("AltRight"), Some(KeyTarget::Named(Key::RMenu)));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn maps_printable_keys_per_platform() {
        assert_eq!(key_target("KeyA"), Some(KeyTarget::Raw(38)));
        assert_eq!(key_target("Digit1"), Some(KeyTarget::Raw(10)));
        assert_eq!(key_target("AltRight"), Some(KeyTarget::Raw(108)));
    }

    #[test]
    fn raw_table_covers_letters_and_digits() {
        for letter in b'A'..=b'Z' {
            let code = format!("Key{}", letter as char);
            let (mac, win, linux) = printable_raw(&code).unwrap();
            assert!(mac <= 126 && win > 0 && win <= 0x60 && linux > 0, "{code}");
        }
        for digit in b'0'..=b'9' {
            let code = format!("Digit{}", digit as char);
            let (mac, win, linux) = printable_raw(&code).unwrap();
            assert!(mac > 0 && mac <= 126 && win > 0 && linux > 0, "{code}");
        }
        // KeyA on macOS is CGKeyCode 0, which is valid (not "missing").
        assert_eq!(printable_raw("KeyA"), Some((0, 0x1E, 38)));
    }
}
