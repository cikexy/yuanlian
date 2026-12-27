//! One offer at a time, one bounded chunk in flight. The receiver always
//! chooses whether to accept; peer data never specifies a local directory.
use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE64;
use ring::digest::{Context as Hash, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::Message;

const CHUNK: usize = 96 * 1024;
const LIMIT: u64 = 8 * 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub name: String,
    pub total: u64,
    pub done: u64,
    pub message: String,
    pub active: bool,
    pub pending: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Packet {
    Offer { name: String, size: u64 },
    Accept,
    Chunk { offset: u64, bytes: String },
    Ack { offset: u64 },
    Finish { digest: String },
    Saved,
    Cancel,
}

#[derive(Debug, Serialize, Deserialize)]
struct Wire {
    id: u32,
    #[serde(flatten)]
    packet: Packet,
}

#[derive(Debug)]
enum Event {
    Send(PathBuf),
    Approve(u32),
    Cancel,
    Peer(Wire),
}

#[derive(Clone, Debug)]
pub struct Endpoint {
    queue: mpsc::SyncSender<Event>,
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
    offers: Arc<AtomicUsize>,
}

pub struct Session(pub Endpoint);
impl Drop for Session {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
    }
}
impl Endpoint {
    pub fn status(&self) -> Progress {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn post(&self, event: Event) -> bool {
        if self.stop.load(Ordering::Acquire) || self.queue.try_send(event).is_err() {
            self.stop.store(true, Ordering::Release);
            return false;
        }
        true
    }
    pub fn send(&self, path: PathBuf) -> bool {
        self.post(Event::Send(path))
    }
    pub fn accept(&self, id: u32) {
        self.post(Event::Approve(id));
    }
    pub fn cancel(&self) {
        self.post(Event::Cancel);
    }
}

impl Session {
    pub fn start(request: &str, send: impl Fn(Message) -> bool + Send + 'static) -> Self {
        let request = request.to_owned();
        let (queue, rx) = mpsc::sync_channel(8);
        let endpoint = Endpoint {
            queue,
            progress: Default::default(),
            stop: Default::default(),
            offers: Default::default(),
        };
        let state = endpoint.progress.clone();
        let stop = endpoint.stop.clone();
        let offers = endpoint.offers.clone();
        let result = std::thread::Builder::new()
            .name("yuanlian-file".into())
            .spawn(move || {
                let folder = receive_dir();
                let mut transfer = Transfer::default();
                let mut last = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    let event = match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(e) => e,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(_) if transfer.info.active && last.elapsed() >= TIMEOUT => {
                            transfer.end("传输超时，请确认两端及中继已升级");
                            let _ = send(message(&request, transfer.id, Packet::Cancel));
                            *state.lock().unwrap_or_else(|e| e.into_inner()) =
                                transfer.info.clone();
                            continue;
                        }
                        Err(_) => continue,
                    };
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let is_offer = matches!(
                        event,
                        Event::Peer(Wire {
                            packet: Packet::Offer { .. },
                            ..
                        })
                    );
                    if is_offer {
                        last = Instant::now();
                    }
                    let result = transfer.step(event, &folder);
                    let reply = match result {
                        Ok(reply) => reply,
                        Err(e) => {
                            let cancel = transfer.info.active;
                            transfer.end(&format!("传输失败：{e}"));
                            cancel.then_some(Packet::Cancel)
                        }
                    };
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(packet) = reply {
                        if !send(message(&request, transfer.id, packet)) {
                            transfer.end("连接繁忙或已断开，请重试");
                        } else {
                            last = Instant::now();
                        }
                    }
                    *state.lock().unwrap_or_else(|e| e.into_inner()) = transfer.info.clone();
                    if is_offer {
                        offers.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let mut info = state.lock().unwrap_or_else(|e| e.into_inner());
                if info.active || stop.load(Ordering::Acquire) {
                    info.active = false;
                    info.pending = None;
                    info.message = "文件通道已关闭".into();
                }
            });
        if result.is_err() {
            endpoint.progress.lock().unwrap().message = "无法启动文件传输".into();
        }
        Session(endpoint)
    }

    pub fn blocks_input(&self) -> bool {
        !self.0.stop.load(Ordering::Acquire)
            && (self.0.offers.load(Ordering::Acquire) > 0
                || self
                    .0
                    .progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pending
                    .is_some())
    }
    pub fn receive(&self, value: &mut Value) {
        if let Ok(wire) = serde_json::from_value::<Wire>(value["data"].take()) {
            if matches!(wire.packet, Packet::Offer { .. }) {
                self.0.offers.fetch_add(1, Ordering::AcqRel);
            }
            self.0.post(Event::Peer(wire));
        }
    }
}

fn message(request: &str, id: u32, packet: Packet) -> Message {
    Message::Text(
        json!({"type":"file","requestId":request,"data":Wire{id,packet}})
            .to_string()
            .into(),
    )
}

pub fn receive_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(crate::host_config::config_dir)
        .join("远联接收")
}

fn valid_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 200
        && name == name.trim()
        && !name.ends_with('.')
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && !matches!(
            base.as_str(),
            "NUL" | "CON" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
        )
        && !(base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.as_bytes()[3].is_ascii_digit())
}

struct Incoming {
    file: Option<File>,
    temp: PathBuf,
    dest: PathBuf,
}

impl Incoming {
    fn create(folder: &Path, name: &str) -> Result<Self> {
        ensure!(valid_name(name), "文件名不合法");
        fs::create_dir_all(folder)?;
        let dest = folder.join(name);
        ensure!(!dest.try_exists()?, "同名文件已存在，请先移动原文件");
        let temp = folder.join(format!(".{:016x}.part", rand::random::<u64>()));
        let file = File::create_new(&temp)?;
        Ok(Self {
            file: Some(file),
            temp,
            dest,
        })
    }
    fn save(&mut self) -> Result<()> {
        self.file.take().context("文件已关闭")?.sync_all()?;
        // Atomic, never replace an existing destination, even in a race.
        fs::hard_link(&self.temp, &self.dest)?;
        Ok(())
    }
}
impl Drop for Incoming {
    fn drop(&mut self) {
        self.file.take();
        let _ = fs::remove_file(&self.temp);
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Offered(File),
    Sending(File),
    Confirm,
    Receiving(Incoming),
    Finishing,
}
#[derive(Default)]
struct Transfer {
    info: Progress,
    id: u32,
    phase: Phase,
    hash: Option<Hash>,
}
impl Transfer {
    fn end(&mut self, message: &str) {
        self.phase = Phase::Idle;
        self.hash = None;
        self.info.active = false;
        self.info.pending = None;
        self.info.message = message.into();
    }
    fn next(&mut self) -> Result<Option<Packet>> {
        let Phase::Sending(file) = &mut self.phase else {
            bail!("发送状态异常")
        };
        let offset = self.info.done;
        if offset == self.info.total {
            let digest = BASE64.encode(self.hash.take().unwrap().finish().as_ref());
            self.phase = Phase::Finishing;
            self.info.message = "等待对方校验".into();
            return Ok(Some(Packet::Finish { digest }));
        }
        let mut bytes = vec![0u8; (self.info.total - offset).min(CHUNK as u64) as usize];
        file.read_exact(&mut bytes)?;
        self.hash.as_mut().unwrap().update(&bytes);
        Ok(Some(Packet::Chunk {
            offset,
            bytes: BASE64.encode(&bytes),
        }))
    }
    fn step(&mut self, event: Event, folder: &Path) -> Result<Option<Packet>> {
        match event {
            Event::Send(path) if !self.info.active => {
                self.info = Progress::default();
                ensure!(path.is_absolute(), "请填写文件的完整路径");
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("请填写文件路径")?
                    .to_owned();
                ensure!(
                    valid_name(&name),
                    "请使用普通文件名，不能包含特殊字符或以点开头"
                );
                ensure!(fs::symlink_metadata(&path)?.is_file(), "请选择普通文件");
                let file = File::open(path)?;
                let size = file.metadata()?.len();
                ensure!(size <= LIMIT, "单个文件不能超过 8 GiB");
                self.id = rand::random();
                self.phase = Phase::Offered(file);
                self.info = Progress {
                    name: name.clone(),
                    total: size,
                    active: true,
                    message: "等待对方接收".into(),
                    ..Default::default()
                };
                Ok(Some(Packet::Offer { name, size }))
            }
            Event::Cancel if self.info.active => {
                self.end("已取消传输");
                Ok(Some(Packet::Cancel))
            }
            Event::Approve(id) if self.info.pending == Some(id) => {
                let dest = Incoming::create(folder, &self.info.name)?;
                self.phase = Phase::Receiving(dest);
                self.hash = Some(Hash::new(&SHA256));
                self.info.pending = None;
                self.info.message = "接收中".into();
                Ok(Some(Packet::Accept))
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Offer { name, size },
            }) => {
                if self.info.active {
                    bail!("同时发起了两次传输，请稍后再试");
                }
                self.id = id;
                self.info = Progress {
                    active: true,
                    ..Default::default()
                };
                ensure!(
                    valid_name(&name) && size <= LIMIT,
                    "已拒绝不合法的文件名或大小"
                );
                self.phase = Phase::Confirm;
                self.info = Progress {
                    name,
                    total: size,
                    active: true,
                    pending: Some(id),
                    message: "对方希望发送文件".into(),
                    ..Default::default()
                };
                Ok(None)
            }
            Event::Peer(Wire { id, packet }) if self.info.active && id == self.id => match packet {
                Packet::Cancel => {
                    self.end("对方取消或拒绝了传输");
                    Ok(None)
                }
                Packet::Accept if matches!(self.phase, Phase::Offered(_)) => {
                    let Phase::Offered(file) = std::mem::take(&mut self.phase) else {
                        unreachable!()
                    };
                    self.phase = Phase::Sending(file);
                    self.hash = Some(Hash::new(&SHA256));
                    self.info.message = "发送中".into();
                    self.next()
                }
                Packet::Ack { offset } if matches!(self.phase, Phase::Sending(_)) => {
                    ensure!(
                        offset == (self.info.done + CHUNK as u64).min(self.info.total),
                        "确认偏移错误"
                    );
                    self.info.done = offset;
                    self.next()
                }
                Packet::Chunk { offset, bytes } => {
                    let Phase::Receiving(dest) = &mut self.phase else {
                        bail!("尚未确认接收")
                    };
                    ensure!(
                        offset == self.info.done && bytes.len() <= CHUNK * 4 / 3,
                        "分块偏移或大小异常"
                    );
                    let bytes = BASE64.decode(bytes.as_bytes())?;
                    ensure!(
                        !bytes.is_empty()
                            && bytes.len() as u64 == (self.info.total - offset).min(CHUNK as u64),
                        "分块长度错误"
                    );
                    dest.file.as_mut().unwrap().write_all(&bytes)?;
                    self.hash.as_mut().unwrap().update(&bytes);
                    self.info.done += bytes.len() as u64;
                    Ok(Some(Packet::Ack {
                        offset: self.info.done,
                    }))
                }
                Packet::Finish { digest } => {
                    let Phase::Receiving(dest) = &mut self.phase else {
                        bail!("接收状态异常")
                    };
                    ensure!(
                        self.info.done == self.info.total
                            && digest == BASE64.encode(self.hash.take().unwrap().finish().as_ref()),
                        "文件校验失败"
                    );
                    dest.save()?;
                    let path = dest.dest.display().to_string();
                    self.end(&format!("已校验并保存到 {path}"));
                    Ok(Some(Packet::Saved))
                }
                Packet::Saved if matches!(self.phase, Phase::Finishing) => {
                    self.end("对方已校验并保存文件");
                    Ok(None)
                }
                _ => bail!("传输顺序异常"),
            },
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("yl-transfer-{:016x}", rand::random::<u64>()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn peer(id: u32, packet: Packet) -> Event {
        let msg = message("session-a", id, packet);
        let mut json: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(json["requestId"], "session-a");
        Event::Peer(serde_json::from_value(json["data"].take()).unwrap())
    }

    #[test]
    fn confirmed_binary_and_empty_round_trip() {
        for len in [0, CHUNK * 2 + 13] {
            let dir = TestDir::new();
            let folder = dir.0.join("received");
            let file = dir.0.join("测试.bin");
            let bytes: Vec<_> = (0..len).map(|i| i as u8).collect();
            fs::write(&file, &bytes).unwrap();
            let mut tx = Transfer::default();
            let mut rx = Transfer::default();
            let offer = tx.step(Event::Send(file), &folder).unwrap().unwrap();
            let id = tx.id;
            assert!(rx.step(peer(id, offer), &folder).unwrap().is_none());
            assert!(
                rx.step(Event::Approve(id.wrapping_add(1)), &folder)
                    .unwrap()
                    .is_none()
            );
            assert!(!folder.exists());
            let mut answer = rx.step(Event::Approve(id), &folder).unwrap().unwrap();
            while let Some(chunk) = tx.step(peer(id, answer), &folder).unwrap() {
                answer = rx.step(peer(id, chunk), &folder).unwrap().unwrap();
            }
            assert!(!tx.info.active && !rx.info.active);
            assert_eq!(fs::read(folder.join("测试.bin")).unwrap(), bytes);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        }
    }

    #[test]
    fn refuses_unsafe_names_corrupt_data_and_overwrite() {
        for name in [
            "",
            ".",
            "..",
            "../a",
            "C:\\foo",
            "NUL.txt",
            "COM1",
            "a/b",
            "path:ads",
            "test.",
            "ab\u{202e}exe",
        ] {
            assert!(!valid_name(name));
        }
        let dir = TestDir::new();
        let folder = &dir.0;
        let mut rx = Transfer::default();
        let offer = || {
            peer(
                5,
                Packet::Offer {
                    name: "data".into(),
                    size: 0,
                },
            )
        };
        rx.step(offer(), folder).unwrap();
        rx.step(Event::Approve(5), folder).unwrap();
        assert!(
            rx.step(
                peer(
                    5,
                    Packet::Finish {
                        digest: "bad".into()
                    }
                ),
                folder
            )
            .is_err()
        );
        rx.end("校验失败");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        rx.step(offer(), folder).unwrap();
        rx.step(Event::Approve(5), folder).unwrap();
        rx.step(Event::Cancel, folder).unwrap();
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        fs::write(folder.join("data"), b"original").unwrap();
        rx.step(offer(), folder).unwrap();
        assert!(rx.step(Event::Approve(5), folder).is_err());
        assert_eq!(fs::read(folder.join("data")).unwrap(), b"original");
    }
    #[test]
    fn remote_cannot_click_to_approve() {
        let (tx, rx) = mpsc::channel();
        let session = Session::start("s", move |msg| tx.send(msg).is_ok());
        session.receive(&mut json!({"data":{"op":"offer","name":"hello.txt","size":3,"id":7}}));
        assert!(session.blocks_input());
        session.0.cancel();
        let msg = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap()["data"]["op"],
            "cancel"
        );
    }
}
