use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

pub const FRAME_MAGIC: &[u8; 4] = b"YLF1";
pub const MAX_FRAME_DIMENSION: u32 = 16_384;

/// Basic, non-sensitive identity exchanged when a session is established and
/// stored alongside connection history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
}

impl PeerInfo {
    pub fn sanitized(self) -> Self {
        fn clean(text: &str, max_chars: usize) -> String {
            text.chars().filter(|ch| !ch.is_control()).take(max_chars).collect::<String>().trim().to_string()
        }
        Self {
            id: clean(&self.id, 24),
            name: clean(&self.name, 48),
            platform: clean(&self.platform, 24),
        }
    }
}

/// Accepts ws://, wss://, http:// and https:// and returns a normalized ws(s):// base URL.
pub fn normalize_server(input: &str) -> Result<String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("中继地址不能为空");
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        bail!("中继地址需要以 ws://、wss://、http:// 或 https:// 开头");
    };
    let rest = normalized
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    if rest.is_empty() || rest.starts_with('/') {
        bail!("中继地址缺少主机名");
    }
    if normalized.chars().any(char::is_whitespace) {
        bail!("中继地址不能包含空格");
    }
    Ok(normalized)
}

pub fn control_ws_url(server: &str, id: &str) -> Result<String> {
    let base = normalize_server(server)?;
    Ok(format!("{base}/ws/control?id={id}"))
}

/// Returns the 9-digit device ID if the input contains a valid one.
pub fn valid_device_id(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(char::is_ascii_digit).collect();
    if digits.len() == 9 && !digits.starts_with('0') {
        Some(digits)
    } else {
        None
    }
}

/// Formats up to 9 digits as "XXX XXX XXX" while the user types.
pub fn format_device_id(input: &str) -> String {
    let digits: String = input.chars().filter(char::is_ascii_digit).take(9).collect();
    let mut out = String::with_capacity(11);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && index % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Parses a binary YLF1 frame: [4B magic][u32 BE width][u32 BE height][u32 BE seq][JPEG...].
pub fn parse_frame(bytes: &[u8]) -> Option<(u32, u32, u32, &[u8])> {
    if bytes.len() <= 17 || &bytes[..4] != FRAME_MAGIC {
        return None;
    }
    let width = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let height = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let seq = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
        return None;
    }
    Some((width, height, seq, &bytes[16..]))
}

pub fn error_title(code: &str) -> &'static str {
    match code {
        "invalid_id" => "设备 ID 不正确",
        "host_offline" => "设备不在线",
        "host_busy" => "设备正忙",
        "auth_failed" => "验证失败",
        "auth_timeout" => "请求超时",
        "disconnected_by_host" => "连接已结束",
        "host_reconnected" => "连接已重置",
        "too_many_attempts" => "尝试次数过多",
        _ => "连接失败",
    }
}

pub fn close_reason_text(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "host_offline" => "对方设备已离线。",
        "host_busy" => "该设备正忙，请稍后再试。",
        "host_reconnected" => "对方设备重新连接了中继，请重新建立会话。",
        "auth_failed" => "密码错误次数过多，请重新连接。",
        "disconnected_by_host" => "对方已断开本次会话。",
        "auth_timeout" => "连接请求超时，请重试。",
        "invalid_id" => "设备 ID 不正确。",
        "too_many_attempts" => "尝试次数过多，请稍后再试。",
        _ => return None,
    })
}

pub fn platform_label(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "macos" => "macOS".to_string(),
        "windows" => "Windows".to_string(),
        "linux" => "Linux".to_string(),
        other => {
            let trimmed = other.trim();
            if trimmed.is_empty() {
                String::new()
            } else {
                trimmed.to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_server_urls() {
        assert_eq!(normalize_server("wss://remote.example.com/").unwrap(), "wss://remote.example.com");
        assert_eq!(normalize_server("https://remote.example.com").unwrap(), "wss://remote.example.com");
        assert_eq!(normalize_server(" http://127.0.0.1:8080 ").unwrap(), "ws://127.0.0.1:8080");
        assert_eq!(
            control_ws_url("wss://remote.example.com/", "123456789").unwrap(),
            "wss://remote.example.com/ws/control?id=123456789"
        );
        assert!(normalize_server("ftp://example.com").is_err());
        assert!(normalize_server("wss://").is_err());
        assert!(normalize_server("ws://host with space").is_err());
    }

    #[test]
    fn formats_and_validates_device_ids() {
        assert_eq!(format_device_id("312973047"), "312 973 047");
        assert_eq!(format_device_id("3129"), "312 9");
        assert_eq!(format_device_id("312-973-047999"), "312 973 047");
        assert_eq!(valid_device_id("312 973 047").as_deref(), Some("312973047"));
        assert_eq!(valid_device_id("012345678"), None);
        assert_eq!(valid_device_id("12345678"), None);
    }

    #[test]
    fn parses_frame_header() {
        let mut frame = Vec::new();
        frame.extend_from_slice(FRAME_MAGIC);
        frame.extend_from_slice(&1280u32.to_be_bytes());
        frame.extend_from_slice(&720u32.to_be_bytes());
        frame.extend_from_slice(&42u32.to_be_bytes());
        frame.extend_from_slice(&[0xff, 0xd8, 0xff, 0xd9]);
        let (w, h, seq, jpeg) = parse_frame(&frame).unwrap();
        assert_eq!((w, h, seq), (1280, 720, 42));
        assert_eq!(jpeg, &[0xff, 0xd8, 0xff, 0xd9]);
        assert!(parse_frame(b"YLF1").is_none());
        let bad = [b"XXXX".as_slice(), &frame[4..]].concat();
        assert!(parse_frame(&bad).is_none());
    }

    #[test]
    fn maps_error_codes_and_reasons() {
        assert_eq!(error_title("host_offline"), "设备不在线");
        assert_eq!(error_title("something_else"), "连接失败");
        assert_eq!(close_reason_text("disconnected_by_host"), Some("对方已断开本次会话。"));
        assert_eq!(close_reason_text("unknown"), None);
        assert_eq!(platform_label("macos"), "macOS");
    }
}
