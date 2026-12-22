use serde::Deserialize;

pub const FRAME_MAGIC: &[u8; 4] = b"YLF1";
pub const FRAME_HEADER_LEN: usize = 16;

#[derive(Debug, Clone, Copy, Default)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Binary host -> viewer frame: "YLF1" | width u32 BE | height u32 BE | seq u32 BE | JPEG bytes.
pub fn build_frame(width: u32, height: u32, seq: u32, jpeg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + jpeg.len());
    out.extend_from_slice(FRAME_MAGIC);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(jpeg);
    out
}

/// Input message sent by the browser viewer (after the server's `type:"input"` wrapper).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputEvent {
    MouseMove { x: f64, y: f64 },
    MouseButton { button: String, action: String },
    Wheel { #[serde(default)] dx: f64, #[serde(default)] dy: f64 },
    Key { code: String, action: String },
    Text { text: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_header_layout() {
        let frame = build_frame(1280, 720, 42, &[0xff, 0xd8, 0xff, 0xd9]);
        assert_eq!(&frame[..4], b"YLF1");
        assert_eq!(u32::from_be_bytes(frame[4..8].try_into().unwrap()), 1280);
        assert_eq!(u32::from_be_bytes(frame[8..12].try_into().unwrap()), 720);
        assert_eq!(u32::from_be_bytes(frame[12..16].try_into().unwrap()), 42);
        assert_eq!(&frame[16..], &[0xff, 0xd8, 0xff, 0xd9]);
    }

    #[test]
    fn parses_input_events() {
        let mv: InputEvent = serde_json::from_str(r#"{"type":"input","kind":"mouse_move","x":0.5,"y":0.25}"#).unwrap();
        assert!(matches!(mv, InputEvent::MouseMove { x, y } if (x - 0.5).abs() < 1e-9 && (y - 0.25).abs() < 1e-9));
        let wheel: InputEvent = serde_json::from_str(r#"{"kind":"wheel","dy":12.5}"#).unwrap();
        assert!(matches!(wheel, InputEvent::Wheel { dx, dy } if dx == 0.0 && dy == 12.5));
        let key: InputEvent = serde_json::from_str(r#"{"kind":"key","code":"KeyA","action":"down"}"#).unwrap();
        assert!(matches!(key, InputEvent::Key { code, action } if code == "KeyA" && action == "down"));
        assert!(serde_json::from_str::<InputEvent>(r#"{"kind":"bogus"}"#).is_err());
    }
}
