//! Same inner frame on both transports. Only QUIC needs a record length.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;

pub const MAGIC: &[u8; 4] = b"YLX1";
pub const BLOCK: usize = 128 * 1024;
const RECORD: usize = 32768;
const CONTROL: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u8,
    class: String,
    kind: String,
    request_id: String,
    epoch: String,
    msg_id: String,
    route_generation: u64,
    fragment_offset: u64,
    total_len: u64,
    #[serde(default)]
    job_id: Value,
    file_index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    block: Option<Value>,
}

#[derive(Debug)]
pub struct Packet {
    pub job: String,
    pub index: u32,
    pub body: Value,
    pub bytes: Vec<u8>,
}
impl Packet {
    pub fn new(job: &str, index: u32, body: Value) -> Self {
        Self {
            job: job.into(),
            index,
            body,
            bytes: vec![],
        }
    }
    pub fn kind(&self) -> &str {
        self.body["kind"].as_str().unwrap_or("")
    }
}
#[derive(Clone)]
pub struct Context {
    pub request: String,
    pub epoch: String,
    pub generation: u64,
    pub direct: bool,
}
impl Context {
    pub fn slice(&self) -> usize {
        if self.direct { 16384 } else { 4096 }
    }
}
pub struct Frames {
    h: Header,
    payload: Vec<u8>,
    slice: usize,
    raw: usize,
}
impl Frames {
    pub fn new(c: &Context, p: Packet) -> Result<Self> {
        let kind = p.kind().to_owned();
        let block = kind == "TransferBlock";
        let terminal = kind == "TerminalData";
        ensure!((block || terminal) == !p.bytes.is_empty());
        if terminal {
            ensure!(
                p.bytes.len() <= c.slice()
                    && p.body["raw_len"]
                        .as_u64()
                        .is_some_and(|n| n > 0 && n <= c.slice() as u64)
            );
        }
        let class = match kind.as_str() {
            "ExtBind" | "ExtBound" => "management",
            "TransferBlock" => "file_block",
            "TerminalData" => "terminal_data",
            k if k.starts_with("Terminal") => "terminal_control",
            _ => "file_control",
        };
        let raw = if block {
            p.body["raw_len"].as_u64().unwrap_or(p.bytes.len() as u64) as usize
        } else {
            0
        };
        ensure!(raw <= BLOCK);
        let (payload, meta) = if block || terminal {
            (p.bytes, Some(p.body))
        } else {
            (serde_json::to_vec(&p.body)?, None)
        };
        ensure!(payload.len() <= if block { BLOCK } else { CONTROL });
        let job_id = if p.job.is_empty() {
            json!(0)
        } else {
            Value::String(p.job)
        };
        Ok(Self {
            h: Header {
                version: 1,
                class: class.into(),
                kind,
                request_id: c.request.clone(),
                epoch: c.epoch.clone(),
                msg_id: id(),
                route_generation: c.generation,
                fragment_offset: 0,
                total_len: payload.len() as u64,
                job_id,
                file_index: p.index,
                block: meta,
            },
            payload,
            slice: c.slice(),
            raw,
        })
    }
    pub fn charge(&self) -> usize {
        let from = self.h.fragment_offset as usize;
        let end = (from + self.slice).min(self.payload.len());
        // Cumulative floor differences charge exactly raw_len, even for a
        // tiny independently compressed frame with a short final fragment.
        self.raw * end / self.payload.len() - self.raw * from / self.payload.len()
    }
    pub fn next(&mut self) -> Result<(Vec<u8>, usize)> {
        let header = serde_json::to_vec(&self.h)?;
        ensure!(header.len() <= 8192);
        let from = self.h.fragment_offset as usize;
        let end = (from + self.slice).min(self.payload.len());
        let mut data = Vec::with_capacity(8 + header.len() + end - from);
        data.extend(MAGIC);
        data.extend((header.len() as u32).to_be_bytes());
        data.extend(header);
        data.extend(&self.payload[from..end]);
        self.h.fragment_offset = end as u64;
        Ok((data, end - from))
    }
    pub fn done(&self) -> bool {
        self.h.fragment_offset == self.h.total_len
    }
}
#[derive(Default)]
pub struct Assembly(HashMap<String, (Header, Vec<u8>, Instant)>);
impl Assembly {
    pub fn push(&mut self, c: &Context, b: &[u8]) -> Result<Option<Packet>> {
        self.0
            .retain(|_, (_, _, at)| at.elapsed() < Duration::from_secs(10));
        ensure!((10..=RECORD).contains(&b.len()) && b.starts_with(MAGIC));
        let n = u32::from_be_bytes(b[4..8].try_into()?) as usize;
        ensure!((1..=8192).contains(&n) && 8 + n < b.len());
        let mut h: Header = serde_json::from_slice(&b[8..8 + n])?;
        let part = &b[8 + n..];
        ensure!(
            h.version == 1
                && h.epoch == c.epoch
                && h.request_id == c.request
                && h.route_generation == c.generation
                && valid_id(&h.msg_id)
        );
        let block = h.kind == "TransferBlock";
        let terminal = h.kind.starts_with("Terminal");
        let data = h.kind == "TerminalData";
        if terminal {
            ensure!(h.total_len <= if data { c.slice() as u64 } else { 8192 });
        }
        let mgmt = matches!(h.kind.as_str(), "ExtBind" | "ExtBound");
        ensure!(
            h.class
                == if block {
                    "file_block"
                } else if data {
                    "terminal_data"
                } else if terminal {
                    "terminal_control"
                } else if mgmt {
                    "management"
                } else {
                    "file_control"
                }
        );
        ensure!(
            h.block.is_some() == (block || data)
                && (!mgmt || (c.direct && part.len() as u64 == h.total_len))
        );
        ensure!(
            part.len() <= c.slice()
                && h.total_len <= if block { BLOCK as u64 } else { CONTROL as u64 }
        );
        let job = match &h.job_id {
            v if v.is_null() || v == 0 => String::new(),
            Value::String(s) if valid_id(s) => s.clone(),
            _ => bail!("任务标识无效"),
        };
        match h.kind.as_str() {
            _ if terminal => ensure!(job.is_empty() && h.file_index == u32::MAX),
            "ExtBind" | "ExtBound" | "TransferRequest" | "DirListReq" | "DirListResp"
            | "DirListCancel" | "FsOp" | "FsOpResult" => {
                ensure!(job.is_empty() && h.file_index == u32::MAX)
            }
            "TransferError" => {}
            "TransferRequested"
            | "TransferOffer"
            | "TransferRoute"
            | "TransferRouteResult"
            | "TransferCancel"
            | "TransferCancelled" => ensure!(!job.is_empty() && h.file_index == u32::MAX),
            "TransferAccept" => ensure!(!job.is_empty()),
            "TransferBlock" | "TransferCredit" | "TransferAck" | "TransferPause"
            | "TransferResume" | "TransferConflict" | "TransferDecision" => {
                ensure!(!job.is_empty() && h.file_index < 100000)
            }
            "TransferDone" => ensure!(!job.is_empty()),
            _ => bail!("不支持的文件消息"),
        }
        let offset = std::mem::take(&mut h.fragment_offset);
        let key = h.msg_id.clone();
        if offset == 0 {
            ensure!(!self.0.contains_key(&key) && self.0.len() < 16);
            ensure!(
                self.0.values().map(|(h, _, _)| h.total_len).sum::<u64>() + h.total_len
                    <= 2 * 1024 * 1024
            );
            self.0
                .insert(key.clone(), (h.clone(), Vec::new(), Instant::now()));
        }
        let (first, buf, at) = self.0.get_mut(&key).context("未知分片")?;
        ensure!(
            *first == h && offset == buf.len() as u64 && offset + part.len() as u64 <= h.total_len
        );
        *at = Instant::now();
        buf.extend(part);
        if (buf.len() as u64) < h.total_len {
            return Ok(None);
        }
        let (_, payload, _) = self.0.remove(&key).unwrap();
        let (body, bytes) = match h.block {
            Some(meta) => (meta, payload),
            None => (serde_json::from_slice(&payload)?, vec![]),
        };
        ensure!(body["kind"] == h.kind);
        Ok(Some(Packet {
            body,
            bytes,
            index: h.file_index,
            job,
        }))
    }
}
pub async fn read(rx: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut len = [0; 4];
    rx.read_exact(&mut len[..1]).await?;
    timeout(Duration::from_secs(10), rx.read_exact(&mut len[1..])).await??;
    let n = u32::from_be_bytes(len) as usize;
    ensure!((10..=RECORD).contains(&n));
    let mut data = vec![0; n];
    timeout(Duration::from_secs(10), rx.read_exact(&mut data)).await??;
    Ok(data)
}
pub async fn write(tx: &mut quinn::SendStream, b: &[u8]) -> Result<()> {
    tx.write_all(&(b.len() as u32).to_be_bytes()).await?;
    tx.write_all(b).await?;
    Ok(())
}
