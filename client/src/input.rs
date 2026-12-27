use std::collections::BTreeSet;

use egui::{Modifiers, MouseWheelUnit, Vec2};
use serde_json::json;

pub const WHEEL_MAX_PER_EVENT: f32 = 2400.0;

/// Tracks which keys/buttons/modifiers are currently held on the remote side so that
/// releases are always paired and nothing gets stuck when focus is lost.
#[derive(Default, Debug)]
pub struct InputTracker {
    keys: BTreeSet<&'static str>,
    buttons: BTreeSet<&'static str>,
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModifierKey {
    #[default]
    Auto,
    Ctrl,
    Alt,
    Meta,
    Shift,
}

impl ModifierKey {
    pub const OPTIONS: [Self; 5] = [Self::Auto, Self::Ctrl, Self::Alt, Self::Meta, Self::Shift];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Ctrl => "Control",
            Self::Alt => "Option / Alt",
            Self::Meta => "Command / Win",
            Self::Shift => "Shift",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MacKeys {
    pub ctrl: ModifierKey,
    pub alt: ModifierKey,
    pub meta: ModifierKey,
    pub shift: ModifierKey,
}

impl MacKeys {
    pub fn map(self, keys: Mods, local_mac: bool, platform: &str) -> Mods {
        use ModifierKey::*;
        if !local_mac && platform != "macos" { return keys; }
        let swap = local_mac != (platform == "macos") && matches!(platform, "windows" | "linux" | "macos");
        let mut result = Mods::default();
        for (down, choice, fallback) in [
            (keys.ctrl, self.ctrl, if swap { Meta } else { Ctrl }),
            (keys.meta, self.meta, if swap { Ctrl } else { Meta }),
            (keys.alt, self.alt, Alt),
            (keys.shift, self.shift, Shift),
        ] {
            if !down { continue; }
            match if choice == Auto { fallback } else { choice } {
                Ctrl => result.ctrl = true,
                Alt => result.alt = true,
                Meta => result.meta = true,
                Shift => result.shift = true,
                Auto => unreachable!(),
            }
        }
        result
    }
}

impl Mods {
    pub fn from_egui(modifiers: &Modifiers) -> Self {
        Self {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            // The session viewport preserves Super separately from Ctrl.
            meta: modifiers.mac_cmd,
        }
    }
}

impl InputTracker {
    /// egui clipboard events can arrive without a corresponding key-up event.
    pub fn clipboard_shortcut(&mut self, code: &'static str, primary: Mods, out: &mut Vec<String>) {
        self.sync_modifiers(primary, out);
        self.key_down(code, out);
        self.key_up(code, out);
    }
    pub fn has_button(&self, button: &str) -> bool {
        self.buttons.contains(button)
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
            && self.buttons.is_empty()
            && !self.shift
            && !self.ctrl
            && !self.alt
            && !self.meta
    }

    /// Emits modifier key transitions (ShiftLeft / ControlLeft / AltLeft / MetaLeft).
    pub fn sync_modifiers(&mut self, mods: Mods, out: &mut Vec<String>) {
        sync_one(&mut self.shift, mods.shift, "ShiftLeft", out);
        sync_one(&mut self.ctrl, mods.ctrl, "ControlLeft", out);
        sync_one(&mut self.alt, mods.alt, "AltLeft", out);
        sync_one(&mut self.meta, mods.meta, "MetaLeft", out);
    }

    pub fn key_down(&mut self, code: &'static str, out: &mut Vec<String>) {
        if self.keys.insert(code) {
            push_key(out, code, true);
        }
    }

    pub fn key_up(&mut self, code: &'static str, out: &mut Vec<String>) {
        if self.keys.remove(code) {
            push_key(out, code, false);
        }
    }

    pub fn mouse_move(&mut self, x: f32, y: f32, out: &mut Vec<String>) {
        let (x, y) = (round4(x), round4(y));
        out.push(
            json!({"type": "input", "kind": "mouse_move", "x": x, "y": y}).to_string(),
        );
    }

    pub fn mouse_down(&mut self, button: &'static str, out: &mut Vec<String>) {
        if self.buttons.insert(button) {
            push_button(out, button, true);
        }
    }

    pub fn mouse_up(&mut self, button: &'static str, out: &mut Vec<String>) {
        if self.buttons.remove(button) {
            push_button(out, button, false);
        }
    }

    pub fn wheel(&mut self, dx: f32, dy: f32, out: &mut Vec<String>) {
        let dx = dx.clamp(-WHEEL_MAX_PER_EVENT, WHEEL_MAX_PER_EVENT);
        let dy = dy.clamp(-WHEEL_MAX_PER_EVENT, WHEEL_MAX_PER_EVENT);
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        out.push(json!({"type": "input", "kind": "wheel", "dx": dx, "dy": dy}).to_string());
    }

    /// Releases every held key, modifier and mouse button on the remote side.
    pub fn release_all(&mut self, out: &mut Vec<String>) {
        sync_one(&mut self.shift, false, "ShiftLeft", out);
        sync_one(&mut self.ctrl, false, "ControlLeft", out);
        sync_one(&mut self.alt, false, "AltLeft", out);
        sync_one(&mut self.meta, false, "MetaLeft", out);
        let keys: Vec<&'static str> = self.keys.iter().copied().collect();
        self.keys.clear();
        for code in keys {
            push_key(out, code, false);
        }
        let buttons: Vec<&'static str> = self.buttons.iter().copied().collect();
        self.buttons.clear();
        for button in buttons {
            push_button(out, button, false);
        }
    }

    /// Forgets all local state without producing events (used when starting a fresh session).
    pub fn reset(&mut self) {
        self.keys.clear();
        self.buttons.clear();
        self.shift = false;
        self.ctrl = false;
        self.alt = false;
        self.meta = false;
    }
}

fn sync_one(current: &mut bool, want: bool, code: &'static str, out: &mut Vec<String>) {
    if *current != want {
        *current = want;
        push_key(out, code, want);
    }
}

fn push_key(out: &mut Vec<String>, code: &'static str, down: bool) {
    out.push(
        json!({
            "type": "input",
            "kind": "key",
            "code": code,
            "action": if down { "down" } else { "up" },
        })
        .to_string(),
    );
}

fn push_button(out: &mut Vec<String>, button: &'static str, down: bool) {
    out.push(
        json!({
            "type": "input",
            "kind": "mouse_button",
            "button": button,
            "action": if down { "down" } else { "up" },
        })
        .to_string(),
    );
}

fn round4(value: f32) -> f64 {
    let clamped = value.clamp(0.0, 1.0);
    (f64::from(clamped) * 10_000.0).round() / 10_000.0
}

/// Converts an egui wheel delta into browser-style pixel deltas for the agent.
///
/// egui reports the movement of the *content* (positive Y = content moves down, i.e. wheel up),
/// while the agent expects browser `deltaY` (positive = scroll down). So both axes are negated.
/// One wheel line maps to 120 px, matching the browser convention; precise/trackpad deltas
/// (`Point`) are already in logical pixels and are passed through. `Page` is approximated.
pub fn wheel_delta(unit: MouseWheelUnit, delta: Vec2) -> (f32, f32) {
    let factor = match unit {
        MouseWheelUnit::Point => 1.0,
        MouseWheelUnit::Line => 120.0,
        MouseWheelUnit::Page => 480.0,
    };
    let dx = (-delta.x * factor).clamp(-WHEEL_MAX_PER_EVENT, WHEEL_MAX_PER_EVENT);
    let dy = (-delta.y * factor).clamp(-WHEEL_MAX_PER_EVENT, WHEEL_MAX_PER_EVENT);
    (dx, dy)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clipboard_shortcuts_follow_peer_os_and_never_stick() {
        for (local_mac, peer, modifier) in [(true, "windows", "ControlLeft"), (false, "macos", "MetaLeft"), (true, "linux", "ControlLeft")] {
            let mut tracker = InputTracker::default();
            let mut out = Vec::new();
            let mods = MacKeys::default().map(Mods { ctrl: !local_mac, meta: local_mac, ..Mods::default() }, local_mac, peer);
            tracker.sync_modifiers(mods, &mut out);
            for code in ["KeyC", "KeyX", "KeyV", "KeyV"] {
                tracker.clipboard_shortcut(code, mods, &mut out);
            }
            tracker.sync_modifiers(Mods::default(), &mut out);
            assert!(tracker.is_empty());
            assert_eq!(out.len(), 10);
            assert!(out[0].contains(modifier) && out[9].contains(modifier));
            assert!(out[7].contains("down") && out[8].contains("up"));
        }
    }
    use super::*;

    #[test]
    fn custom_mapping_only_applies_to_mac_sessions() {
        let keys = MacKeys { ctrl: ModifierKey::Alt, meta: ModifierKey::Meta, ..Default::default() };
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let cmd = Mods { meta: true, ..Default::default() };
        assert!(keys.map(ctrl, false, "macos").alt);
        assert_eq!(keys.map(ctrl, false, "windows"), ctrl);
        assert_eq!(keys.map(cmd, true, "windows"), cmd);
        assert_eq!(keys.map(cmd, true, "macos"), cmd);
        assert_eq!(keys.map(Mods::default(), true, "macos"), Mods::default());
    }

    #[test]
    fn keys_and_modifiers_pair_up() {
        let mut tracker = InputTracker::default();
        let mut out = Vec::new();
        tracker.sync_modifiers(
            Mods {
                shift: true,
                ..Default::default()
            },
            &mut out,
        );
        tracker.key_down("KeyA", &mut out);
        // Repeated down events (auto-repeat) are ignored.
        tracker.key_down("KeyA", &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("\"ShiftLeft\"") && out[0].contains("\"down\""));
        assert!(out[1].contains("\"KeyA\"") && out[1].contains("\"down\""));

        out.clear();
        tracker.key_up("KeyA", &mut out);
        tracker.key_up("KeyA", &mut out);
        tracker.sync_modifiers(Mods::default(), &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("\"KeyA\"") && out[0].contains("\"up\""));
        assert!(out[1].contains("\"ShiftLeft\"") && out[1].contains("\"up\""));
        assert!(tracker.is_empty());
    }

    #[test]
    fn release_all_clears_everything_once() {
        let mut tracker = InputTracker::default();
        let mut out = Vec::new();
        tracker.sync_modifiers(
            Mods {
                ctrl: true,
                alt: true,
                meta: true,
                shift: true,
            },
            &mut out,
        );
        tracker.key_down("KeyC", &mut out);
        tracker.mouse_down("left", &mut out);
        tracker.mouse_down("right", &mut out);
        out.clear();
        tracker.release_all(&mut out);
        // 4 modifiers + 1 key + 2 buttons
        assert_eq!(out.len(), 7);
        assert!(out.iter().filter(|m| m.contains("\"up\"")).count() == 7);
        assert!(tracker.is_empty());
        out.clear();
        tracker.release_all(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn mouse_buttons_are_deduplicated() {
        let mut tracker = InputTracker::default();
        let mut out = Vec::new();
        tracker.mouse_down("left", &mut out);
        tracker.mouse_down("left", &mut out);
        tracker.mouse_up("left", &mut out);
        tracker.mouse_up("left", &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("\"button\":\"left\"") && out[0].contains("\"down\""));
        assert!(out[1].contains("\"button\":\"left\"") && out[1].contains("\"up\""));
    }

    #[test]
    fn normalizes_mouse_coordinates() {
        let mut tracker = InputTracker::default();
        let mut out = Vec::new();
        tracker.mouse_move(0.123456, 1.7, &mut out);
        let value: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(value["type"], "input");
        assert_eq!(value["kind"], "mouse_move");
        assert_eq!(value["x"], 0.1235);
        assert_eq!(value["y"], 1.0);
    }

    #[test]
    fn converts_and_clamps_wheel() {
        assert_eq!(wheel_delta(MouseWheelUnit::Line, Vec2::new(0.0, 1.0)), (0.0, -120.0));
        assert_eq!(wheel_delta(MouseWheelUnit::Line, Vec2::new(1.0, -3.0)), (-120.0, 360.0));
        assert_eq!(wheel_delta(MouseWheelUnit::Point, Vec2::new(0.0, -12.5)), (0.0, 12.5));
        assert_eq!(wheel_delta(MouseWheelUnit::Page, Vec2::new(0.0, 10.0)), (0.0, -2400.0));

        let mut tracker = InputTracker::default();
        let mut out = Vec::new();
        tracker.wheel(0.0, 0.0, &mut out);
        assert!(out.is_empty());
        tracker.wheel(5000.0, -12.0, &mut out);
        let value: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(value["kind"], "wheel");
        assert_eq!(value["dx"], 2400.0);
        assert_eq!(value["dy"], -12.0);
    }
}
