use super::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Input,
    Output,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub service_id: String,
    pub shell: String,
    pub created: u64,
    pub last_activity: u64,
    pub attached: bool,
    pub rows: u16,
    pub cols: u16,
    pub remaining: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Message {
    TerminalList,
    TerminalListResp {
        persistent_sessions: Vec<Info>,
    },
    TerminalOpen {
        rows: u16,
        cols: u16,
        last_output_offset: Option<u64>,
        open_id: String,
    },
    TerminalOpened {
        ok: bool,
        open_id: String,
        rows: u16,
        cols: u16,
        initial_window: u64,
        replay_start: u64,
        live_from: u64,
        truncated: bool,
        persistent_sessions: Vec<Info>,
    },
    TerminalData {
        direction: Direction,
        offset: u64,
        raw_len: usize,
        compressed: bool,
        replay: bool,
        interactive: bool,
    },
    TerminalAck {
        direction: Direction,
        next_offset: u64,
        credit_bytes: u64,
    },
    TerminalResize {
        rows: u16,
        cols: u16,
        resize_seq: u64,
    },
    TerminalDetach {
        last_output_offset: u64,
    },
    TerminalDetached {
        last_output_offset: u64,
    },
    TerminalClose {
        close_id: String,
    },
    TerminalClosed {
        exit_code: Option<i32>,
        signal: Option<i32>,
        reason: String,
        final_offset: u64,
    },
    TerminalError {
        code: String,
        retryable: bool,
        message: String,
    },
}
pub use Message::*;
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub tab_id: String,
    pub service_id: Option<String>,
    pub generation: u64,
}
impl Address {
    pub fn tab(tab: &str) -> Self {
        Self {
            tab_id: tab.to_owned(),
            ..Default::default()
        }
    }
    pub fn packet(&self, msg: Message) -> Result<Packet> {
        let mut body = serde_json::to_value(msg)?;
        body.as_object_mut()
            .unwrap()
            .extend(serde_json::to_value(self)?.as_object().unwrap().clone());
        Ok(Packet::new("", u32::MAX, body))
    }
    pub fn data(
        &self,
        direction: Direction,
        offset: u64,
        bytes: &[u8],
        replay: bool,
        interactive: bool,
    ) -> Result<Packet> {
        ensure!(!bytes.is_empty() && bytes.len() <= 16384);
        let z = if bytes.len() > 512 {
            zstd::bulk::compress(bytes, 1)?
        } else {
            vec![]
        };
        let compressed = !z.is_empty() && z.len() < bytes.len();
        let mut p = self.packet(TerminalData {
            direction,
            offset,
            raw_len: bytes.len(),
            compressed,
            replay,
            interactive,
        })?;
        p.bytes = if compressed { z } else { bytes.to_vec() };
        Ok(p)
    }
}
pub struct Event {
    pub address: Address,
    pub message: Message,
    pub data: Vec<u8>,
}
pub fn decode(mut p: Packet, limit: usize) -> Result<Event> {
    let body = p.body.as_object_mut().context("无效终端消息")?;
    let tab_id = body
        .remove("tab_id")
        .and_then(|v| v.as_str().map(str::to_owned))
        .context("缺少终端标识")?;
    let generation = body
        .remove("generation")
        .and_then(|v| v.as_u64())
        .context("缺少终端代次")?;
    let service_id: Option<String> =
        serde_json::from_value(body.remove("service_id").unwrap_or_default())?;
    ensure!(service_id.as_deref().is_none_or(valid_id));
    let message: Message = serde_json::from_value(p.body)?;
    ensure!(
        valid_id(&tab_id)
            || tab_id.is_empty()
                && matches!(
                    message,
                    TerminalList | TerminalListResp { .. } | TerminalError { .. }
                )
    );
    if let TerminalData {
        raw_len,
        compressed,
        interactive,
        direction: ref dir,
        replay,
        ..
    } = message
    {
        ensure!(
            raw_len > 0
                && raw_len <= limit
                && (!interactive || (*dir == Direction::Input && raw_len <= 512))
                && (!replay || *dir == Direction::Output)
        );
        if compressed {
            ensure!(raw_len > 512 && p.bytes.len() < raw_len);
            p.bytes = zstd::bulk::decompress(&p.bytes, raw_len)?;
        }
        ensure!(p.bytes.len() == raw_len);
    } else {
        ensure!(p.bytes.is_empty());
    }
    Ok(Event {
        address: Address {
            tab_id,
            service_id,
            generation,
        },
        message,
        data: p.bytes,
    })
}
