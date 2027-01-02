//! One batch at a time, four binary chunks in flight. Direct browsing uses
//! virtual paths under folders previously granted to the peer certificate.
mod folders;
use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE64;
pub use folders::approved_root;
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

pub const MAGIC: &[u8; 4] = b"YLB1";
const WINDOW: u64 = 4;
const CHUNK: usize = 384 * 1024;
const LIMIT: u64 = 1024 * 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub directory: Option<String>,
    pub completed: u64,
    pub browse_error: String,
    pub remote: Arc<Vec<Entry>>,
    pub key: u32,
    pub sharing: usize,
    pub name: String,
    pub total: u64,
    pub done: u64,
    pub message: String,
    pub active: bool,
    pub pending: Option<u32>,
    pub incoming: Arc<Vec<Entry>>,
    pub can_resume: bool,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Packet {
    Browse {
        path: String,
    },
    Listing {
        path: String,
        items: Vec<Entry>,
    },
    Unavailable,
    Pull {
        path: String,
        names: Vec<String>,
    },
    Upload {
        path: String,
        items: Vec<Entry>,
    },
    Delivery {
        items: Vec<Entry>,
    },
    Offer {
        items: Vec<Entry>,
    },
    Shelf {
        key: u32,
        items: Vec<Entry>,
    },
    Get {
        key: u32,
        indices: Vec<usize>,
    },
    Accept {
        index: usize,
        offset: u64,
        prefix: String,
    },
    #[serde(skip)]
    Chunk {
        offset: u64,
        bytes: Vec<u8>,
    },
    Ack {
        offset: u64,
    },
    Finish {
        digest: String,
    },
    Saved,
    Pause,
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
    Browse(String),
    Upload(String, Vec<PathBuf>),
    Pull(String, Vec<String>, PathBuf),
    Send(Vec<PathBuf>),
    Share(Vec<PathBuf>),
    Get(u32, Vec<usize>),
    Approve(u32),
    Pause,
    Resume,
    #[cfg(test)]
    TestApprove(u32, PathBuf),
    Cancel,
    Peer(Wire),
}

#[derive(Clone, Debug)]
pub struct Endpoint {
    link: Option<crate::mux::Link>,
    queue: mpsc::SyncSender<Event>,
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
    offers: Arc<AtomicUsize>,
    focused: Arc<AtomicBool>,
}

pub struct Session(pub Endpoint);
impl Drop for Session {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
    }
}
impl Endpoint {
    pub fn focus(&self, on: bool) {
        self.focused.store(on, Ordering::Release);
    }
    pub fn direct(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.live()) && !self.stop.load(Ordering::Acquire)
    }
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
    pub fn send_many(&self, paths: Vec<PathBuf>) -> bool {
        self.direct() && self.post(Event::Send(paths))
    }
    pub fn browse(&self, path: String) -> bool {
        self.direct() && self.post(Event::Browse(path))
    }
    pub fn upload(&self, path: String, items: Vec<PathBuf>) -> bool {
        self.direct() && self.post(Event::Upload(path, items))
    }
    pub fn pull(&self, path: String, names: Vec<String>, dest: PathBuf) -> bool {
        self.direct() && self.post(Event::Pull(path, names, dest))
    }
    pub fn share(&self, paths: Vec<PathBuf>) -> bool {
        self.direct() && self.post(Event::Share(paths))
    }
    pub fn get(&self, key: u32, indices: Vec<usize>) -> bool {
        self.direct() && self.post(Event::Get(key, indices))
    }
    #[cfg(test)]
    pub fn test_accept(&self, id: u32, dir: PathBuf) {
        self.post(Event::TestApprove(id, dir));
    }
    pub fn accept(&self, id: u32) {
        self.post(Event::Approve(id));
    }
    pub fn pause(&self) {
        self.post(Event::Pause);
    }
    pub fn resume(&self) {
        if self.direct() {
            self.post(Event::Resume);
        }
    }
    pub fn cancel(&self) {
        self.post(Event::Cancel);
    }
}

impl Session {
    pub fn direct(request: &str, link: crate::mux::Link, peer: &str) -> Self {
        Self::with_folders(request, link, peer, None, None)
    }
    pub fn host(request: &str, link: crate::mux::Link, peer: &str, roots: Vec<PathBuf>, policy: crate::fs_transfer::Policy) -> Self {
        Self::with_folders(request, link, peer, Some(roots), Some(policy))
    }
    fn with_folders(
        request: &str,
        link: crate::mux::Link,
        peer: &str,
        roots: Option<Vec<PathBuf>>,
        policy: Option<crate::fs_transfer::Policy>,
    ) -> Self {
        let tx = link.clone();
        let mut s = Self::start(
            request,
            peer.to_string(),
            Some(link.clone()),
            roots,
            policy,
            move |msg| tx.file(msg),
        );
        s.0.link = Some(link);
        s
    }
    fn start(
        request: &str,
        peer: String,
        link: Option<crate::mux::Link>,
        roots: Option<Vec<PathBuf>>,
        policy: Option<crate::fs_transfer::Policy>,
        send: impl Fn(Message) -> bool + Send + 'static,
    ) -> Self {
        let request = request.to_owned();
        let (queue, rx) = mpsc::sync_channel(8);
        let endpoint = Endpoint {
            link: None,
            queue,
            progress: Default::default(),
            stop: Default::default(),
            offers: Default::default(),
            focused: Default::default(),
        };
        let state = endpoint.progress.clone();
        let stop = endpoint.stop.clone();
        let offers = endpoint.offers.clone();
        let result = std::thread::Builder::new()
            .name("yuanlian-file".into())
            .spawn(move || {
                let folder = receive_dir();
                #[cfg(test)]
                let mut folder = folder;
                let mut transfer = Transfer {
                    peer,
                    roots,
                    ..Default::default()
                };
                let mut last = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    if link.as_ref().is_some_and(|l| !l.live())
                        && (transfer.info.active
                            || transfer.info.sharing > 0
                            || transfer.info.directory.is_some()
                            || !transfer.info.remote.is_empty())
                    {
                        transfer.pause("直连已断开，重连后可续传");
                        transfer.info.remote = Default::default();
                        transfer.info.directory = None;
                        transfer.info.sharing = 0;
                        transfer.share.clear();
                        *state.lock().unwrap() = transfer.info.clone();
                    }
                    let event = match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(e) => e,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(_) if transfer.info.active && last.elapsed() >= TIMEOUT => {
                            transfer.pause("传输超时，重连后可续传");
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
                    #[cfg(test)]
                    let event = match event {
                        Event::TestApprove(id, p) => {
                            folder = p;
                            Event::Approve(id)
                        }
                        e => e,
                    };
                    let result = if let Some(policy)=&policy {
                        let access=(policy.access)();
                        let current=(policy.roots)();
                        let allowed=match &event {
                            Event::Send(_)|Event::Share(_)|Event::Resume|Event::Peer(Wire{packet:Packet::Browse{..}|Packet::Pull{..}|Packet::Get{..}|Packet::Accept{..}|Packet::Ack{..},..})=>access.send,
                            Event::Approve(_)|Event::Get(..)|Event::Peer(Wire{packet:Packet::Upload{..}|Packet::Offer{..}|Packet::Delivery{..}|Packet::Chunk{..}|Packet::Finish{..},..})=>access.receive,
                            _=>true,
                        };
                        if !allowed || transfer.roots.as_ref()!=Some(&current) {
                            Err(anyhow::anyhow!("文件授权已改变，请重新连接"))
                        }else{transfer.step(event,&folder)}
                    }else{transfer.step(event,&folder)};
                    let mut reply = match result {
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
                    while let Some(packet) = reply.take() {
                        let chunk = matches!(packet, Packet::Chunk { .. });
                        if !send(message(&request, transfer.id, packet)) {
                            transfer.pause("直连已中断，重连后可续传");
                            break;
                        }
                        last = Instant::now();
                        if chunk && policy.as_ref().is_some_and(|p|!(p.access)().send || transfer.roots.as_ref()!=Some(&(p.roots)())) {
                            transfer.end("文件授权已撤销");break;
                        }
                        if chunk && !stop.load(Ordering::Acquire) {
                            reply = match transfer.next() {
                                Ok(next) => next,
                                Err(e) => {
                                    transfer.end(&format!("读取失败：{e}"));
                                    Some(Packet::Cancel)
                                }
                            };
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
                    info.message = "文件通道已关闭，重选原文件可续传".into();
                }
            });
        if result.is_err() {
            endpoint.progress.lock().unwrap().message = "无法启动文件传输".into();
        }
        Session(endpoint)
    }

    pub fn blocks_input(&self) -> bool {
        !self.0.stop.load(Ordering::Acquire)
            && (self.0.focused.load(Ordering::Acquire)
                || self.0.offers.load(Ordering::Acquire) > 0
                || self
                    .0
                    .progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pending
                    .is_some())
    }
    pub fn receive_chunk(&self, b: &[u8]) {
        if let Some(wire) = decode_chunk(b) {
            self.0.post(Event::Peer(wire));
        }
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

fn decode_chunk(b: &[u8]) -> Option<Wire> {
    if !b.starts_with(MAGIC) || !(17..=16 + CHUNK).contains(&b.len()) {
        return None;
    }
    let id = u32::from_be_bytes(b[4..8].try_into().ok()?);
    let offset = u64::from_be_bytes(b[8..16].try_into().ok()?);
    Some(Wire {
        id,
        packet: Packet::Chunk {
            offset,
            bytes: b[16..].to_vec(),
        },
    })
}

fn message(request: &str, id: u32, packet: Packet) -> Message {
    if let Packet::Chunk { offset, bytes } = packet {
        let mut data = Vec::with_capacity(16 + bytes.len());
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&id.to_be_bytes());
        data.extend_from_slice(&offset.to_be_bytes());
        data.extend_from_slice(&bytes);
        return Message::binary(data);
    }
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

pub(crate) fn valid_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.eq_ignore_ascii_case("io.yuanlian.remote.keys")
        && name.encode_utf16().count() <= 255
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

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub dir: bool,
    pub modified: i64,
    #[serde(skip)]
    pub local: PathBuf,
}

pub fn entry(path: &Path) -> Result<Entry> {
    let meta = ordinary(path)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("文件名无法识别")?;
    ensure!(valid_name(name), "不能传输隐藏项或特殊文件名");
    Ok(Entry {
        path: name.into(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        dir: meta.is_dir(),
        modified: meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64),
        local: path.into(),
    })
}

fn ordinary(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "不支持重解析点");
    }
    ensure!(m.is_dir() || m.is_file(), "不支持链接或特殊文件");
    Ok(m)
}

const MAX_ITEMS: usize = 4096;
fn check(items: &[Entry]) -> Result<u64> {
    ensure!((1..=MAX_ITEMS).contains(&items.len()), "每批最多 4096 项");
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    for e in items {
        ensure!(
            e.path.len() <= 768
                && e.path.split('/').count() <= 32
                && e.path.split('/').all(valid_name)
                && seen.insert(e.path.to_lowercase())
                && (!e.dir || e.size == 0)
                && e.size <= LIMIT - total,
            "文件名、目录层级、重复项或总大小不符合要求"
        );
        total += e.size;
    }
    ensure!(
        serde_json::to_vec(items)?.len() <= 1500000,
        "文件清单太大，请分批发送"
    );
    Ok(total)
}
fn collect(paths: Vec<PathBuf>) -> Result<Vec<Entry>> {
    fn visit(path: PathBuf, parent: &str, out: &mut Vec<Entry>) -> Result<()> {
        ensure!(
            path.is_absolute() && out.len() < MAX_ITEMS && parent.matches('/').count() < 32,
            "目录过深或项目过多"
        );
        let mut item = entry(&path)?;
        item.path = format!("{parent}{}", item.path);
        let dir = item.dir;
        let prefix = format!("{}/", item.path);
        out.push(item);
        if dir {
            for child in fs::read_dir(path)? {
                let child = child?;
                if child.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                visit(child.path(), &prefix, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for path in paths {
        visit(path, "", &mut out)?;
    }
    check(&out)?;
    Ok(out)
}

fn folder_at(root: &Path, rel: &str) -> Result<PathBuf> {
    fs::create_dir_all(root)?;
    ensure!(ordinary(root)?.is_dir());
    let mut path = root.to_owned();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        ensure!(valid_name(part));
        path.push(part);
        if !path.try_exists()? {
            fs::create_dir(&path)?;
        }
        ensure!(ordinary(&path)?.is_dir(), "目标目录包含链接或文件");
    }
    Ok(path)
}

fn hash_prefix(file: &mut File, n: u64, mut copy: Option<&mut File>) -> Result<Hash> {
    let mut hash = Hash::new(&SHA256);
    let mut buf = vec![0; CHUNK];
    let mut left = n;
    while left > 0 {
        let k = left.min(CHUNK as u64) as usize;
        file.read_exact(&mut buf[..k])?;
        hash.update(&buf[..k]);
        if let Some(dest) = &mut copy {
            dest.write_all(&buf[..k])?;
        }
        left -= k as u64;
    }
    Ok(hash)
}
fn digest(h: &Hash) -> String {
    BASE64.encode(h.clone().finish().as_ref())
}

struct Incoming {
    file: Option<File>,
    temp: PathBuf,
    dest: PathBuf,
    partial: PathBuf,
    keep: bool,
    existing: bool,
}
impl Incoming {
    fn create(folder: &Path, item: &Entry, peer: &str) -> Result<(Self, u64, Hash)> {
        let (dir, name) = item.path.rsplit_once('/').unwrap_or(("", &item.path));
        let parent = folder_at(folder, dir)?;
        let dest = parent.join(name);
        let key = format!("{peer}:{}:{}", item.size, item.path);
        let hash = ring::digest::digest(&SHA256, key.as_bytes());
        let partial = parent.join(format!(
            ".yuanlian-{}.part",
            data_encoding::HEXLOWER.encode(hash.as_ref())
        ));
        let existing = dest.try_exists()?;
        if existing {
            let m = ordinary(&dest)?;
            ensure!(
                m.is_file() && m.len() == item.size,
                "目标有同名文件，已保留原件"
            );
        }
        let temp = parent.join(format!(".{:016x}.part", rand::random::<u64>()));
        let file = File::create_new(&temp)?;
        let mut this = Self {
            file: Some(file),
            temp,
            dest,
            partial,
            keep: false,
            existing,
        };
        let mut offset = 0;
        let mut hash = Hash::new(&SHA256);
        let prev = if existing { &this.dest } else { &this.partial };
        if prev.try_exists()? {
            let m = ordinary(prev)?;
            ensure!(m.is_file() && m.len() <= item.size, "断点文件无效");
            offset = m.len();
            hash = hash_prefix(
                &mut File::open(prev)?,
                offset,
                if existing { None } else { this.file.as_mut() },
            )?;
        }
        if !existing && offset > 0 {
            fs::remove_file(&this.partial)?;
        }
        this.keep = !existing;
        Ok((this, offset, hash))
    }
    fn save(&mut self) -> Result<()> {
        self.file.take().context("文件已关闭")?.sync_all()?;
        if !self.existing {
            fs::hard_link(&self.temp, &self.dest)?;
        }
        self.keep = false;
        Ok(())
    }
}
impl Drop for Incoming {
    fn drop(&mut self) {
        self.file.take();
        if self.keep && self.temp.metadata().is_ok_and(|m| m.len() > 0) {
            let _ = fs::hard_link(&self.temp, &self.partial);
        }
        let _ = fs::remove_file(&self.temp);
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Offered,
    Sending(File),
    Confirm,
    Receiving(Incoming),
    Finishing,
}
#[derive(Default)]
struct Transfer {
    roots: Option<Vec<PathBuf>>,
    listing: Option<(u32, String)>,
    pull: Vec<String>,
    dest: Option<PathBuf>,
    upload: Option<String>,
    delivery: bool,
    info: Progress,
    id: u32,
    phase: Phase,
    hash: Option<Hash>,
    items: Vec<Entry>,
    index: usize,
    offset: u64,
    sent: u64,
    peer: String,
    share: Vec<Entry>,
    share_id: u32,
    paused: Vec<Entry>,
}
impl Transfer {
    fn pause(&mut self, msg: &str) {
        // Only the sender can renew an offer. Retain exactly the old manifest:
        // a new file added to the directory during the pause is never included.
        if !self.delivery
            && matches!(
                self.phase,
                Phase::Sending(_) | Phase::Finishing | Phase::Offered
            )
        {
            self.paused = std::mem::take(&mut self.items);
            self.info.can_resume = true;
        }
        self.end(msg);
    }
    fn end(&mut self, msg: &str) {
        self.pull.clear();
        self.dest = None;
        self.delivery = false;
        if !self.info.can_resume {
            self.upload = None;
        }
        self.info.incoming = Default::default();
        self.phase = Phase::Idle;
        self.hash = None;
        self.items.clear();
        self.info.active = false;
        self.info.pending = None;
        self.info.message = msg.into();
    }
    fn start(&mut self, items: Vec<Entry>, receiving: bool) -> Result<()> {
        let total = check(&items)?;
        let name = if items.len() == 1 {
            items[0].path.clone()
        } else {
            format!("{} 等 {} 项", items[0].path, items.len())
        };
        self.paused.clear();
        self.info.can_resume = false;
        if receiving {
            self.info.incoming = Arc::new(items.clone());
        }
        self.items = items;
        self.index = 0;
        self.offset = 0;
        self.info.name = name;
        self.info.done = 0;
        self.info.total = total;
        self.info.active = true;
        self.info.pending = receiving.then_some(self.id);
        self.info.message = if receiving {
            "对方希望发送文件"
        } else {
            "等待对方接收"
        }
        .into();
        self.phase = if receiving {
            Phase::Confirm
        } else {
            Phase::Offered
        };
        Ok(())
    }
    fn offer(&mut self, items: Vec<Entry>) -> Result<Option<Packet>> {
        self.upload = None;
        self.id = rand::random();
        self.start(items, false)?;
        Ok(Some(Packet::Offer {
            items: self.items.clone(),
        }))
    }
    fn next_file(&mut self, folder: &Path) -> Result<Option<Packet>> {
        while let Some(item) = self.items.get(self.index) {
            if item.dir {
                folder_at(folder, &item.path)?;
                self.index += 1;
                continue;
            }
            let (dest, offset, hash) = Incoming::create(folder, item, &self.peer)?;
            let prefix = digest(&hash);
            self.hash = Some(hash);
            self.phase = Phase::Receiving(dest);
            self.offset = offset;
            self.info.done += offset;
            self.info.message = format!(
                "接收中 · {}/{} · {}",
                self.index + 1,
                self.items.len(),
                item.path
            );
            return Ok(Some(Packet::Accept {
                index: self.index,
                offset,
                prefix,
            }));
        }
        self.info.completed = self.info.completed.wrapping_add(1);
        self.end(&format!("已校验并保存到 {}", folder.display()));
        Ok(Some(Packet::Saved))
    }
    fn next(&mut self) -> Result<Option<Packet>> {
        let Phase::Sending(file) = &mut self.phase else {
            bail!("发送状态异常")
        };
        let size = self.items[self.index].size;
        if self.offset == size {
            let digest = digest(self.hash.as_ref().unwrap());
            self.phase = Phase::Finishing;
            self.index += 1;
            return Ok(Some(Packet::Finish { digest }));
        }
        if self.sent == size || self.sent - self.offset >= WINDOW * CHUNK as u64 {
            return Ok(None);
        }
        let offset = self.sent;
        let mut bytes = vec![0; (size - offset).min(CHUNK as u64) as usize];
        file.read_exact(&mut bytes)?;
        self.hash.as_mut().unwrap().update(&bytes);
        self.sent += bytes.len() as u64;
        Ok(Some(Packet::Chunk { offset, bytes }))
    }
    fn step(&mut self, event: Event, folder: &Path) -> Result<Option<Packet>> {
        if folders::handles(&event) {
            return self.folder_event(event);
        }
        let dest = self.dest.clone();
        let folder = dest.as_deref().unwrap_or(folder);
        match event {
            Event::Send(paths) if !self.info.active => self.offer(collect(paths)?),
            Event::Share(paths) if !self.info.active => {
                self.share = if paths.is_empty() {
                    vec![]
                } else {
                    collect(paths)?
                };
                self.share_id = rand::random();
                self.info.sharing = self.share.len();
                self.info.message = if self.share.is_empty() {
                    "已停止共享"
                } else {
                    "已共享所选项目，本次会话结束后失效"
                }
                .into();
                Ok(Some(Packet::Shelf {
                    key: self.share_id,
                    items: self.share.clone(),
                }))
            }
            Event::Get(key, indices) if !self.info.active => Ok(Some(Packet::Get { key, indices })),
            Event::Peer(Wire {
                packet: Packet::Shelf { key, items },
                ..
            }) => {
                if self.info.active || self.info.directory.is_some() {
                    return Ok(None);
                }
                if !items.is_empty() {
                    check(&items)?;
                }
                self.info.remote = Arc::new(items);
                self.info.key = key;
                Ok(None)
            }
            Event::Peer(Wire {
                packet: Packet::Get { key, indices },
                ..
            }) if !self.info.active && self.share_id == key && !self.share.is_empty() => {
                ensure!(indices.len() <= MAX_ITEMS);
                let selected: std::collections::HashSet<_> = indices.into_iter().collect();
                let mut items = vec![];
                for (i, e) in self.share.iter().enumerate() {
                    if !selected.contains(&i) {
                        continue;
                    }
                    for ancestor in e.local.ancestors() {
                        ordinary(ancestor)?;
                    }
                    let now = entry(&e.local)?;
                    ensure!(
                        (now.size, now.modified, now.dir) == (e.size, e.modified, e.dir),
                        "共享文件已变化，请重新共享"
                    );
                    items.push(e.clone());
                }
                self.offer(items)
            }
            Event::Pause if self.info.active && self.info.pending.is_none() => {
                self.pause("已暂停，发送方可继续发送");
                Ok(Some(Packet::Pause))
            }
            Event::Resume if !self.info.active && self.info.can_resume => {
                let items = std::mem::take(&mut self.paused);
                if let Some(path) = self.upload.take() {
                    return self.upload_items(path, items);
                }
                self.offer(items)
            }
            Event::Cancel if self.info.active => {
                if let Phase::Receiving(dest) = &mut self.phase {
                    dest.keep = false;
                }
                self.end("已取消传输");
                Ok(Some(Packet::Cancel))
            }
            Event::Approve(id) if self.info.pending == Some(id) => {
                self.info.pending = None;
                self.info.incoming = Default::default();
                self.next_file(folder)
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Offer { items },
            }) => {
                ensure!(!self.info.active, "同时发起了两次传输，请稍后再试");
                self.id = id;
                self.start(items, true)?;
                Ok(None)
            }
            Event::Peer(Wire { id, packet }) if self.info.active && id == self.id => match packet {
                Packet::Pause if self.info.pending.is_none() => {
                    self.pause("对方已暂停，发送方可继续发送");
                    Ok(None)
                }
                Packet::Cancel => {
                    self.end("对方取消或拒绝了传输");
                    Ok(None)
                }
                Packet::Accept {
                    index,
                    offset,
                    prefix,
                } if matches!(self.phase, Phase::Offered | Phase::Finishing) => {
                    while self.items.get(self.index).is_some_and(|i| i.dir) {
                        self.index += 1;
                    }
                    ensure!(index == self.index && index < self.items.len());
                    let item = &self.items[index];
                    ensure!(offset <= item.size);
                    let now = entry(&item.local)?;
                    ensure!(
                        !now.dir && now.size == item.size && now.modified == item.modified,
                        "发送文件已变化"
                    );
                    for ancestor in item.local.ancestors() {
                        ordinary(ancestor)?;
                    }
                    let mut file = File::open(&item.local)?;
                    let hash = hash_prefix(&mut file, offset, None)?;
                    ensure!(digest(&hash) == prefix, "同名文件或断点内容不同，已停止");
                    self.phase = Phase::Sending(file);
                    self.sent = offset;
                    self.offset = offset;
                    self.info.done += offset;
                    self.hash = Some(hash);
                    self.info.message = format!(
                        "发送中 · {}/{} · {}",
                        index + 1,
                        self.items.len(),
                        item.path
                    );
                    self.next()
                }
                Packet::Ack { offset } if matches!(self.phase, Phase::Sending(_)) => {
                    ensure!(
                        offset <= self.sent
                            && offset
                                == (self.offset + CHUNK as u64).min(self.items[self.index].size),
                        "确认偏移错误"
                    );
                    self.info.done += offset - self.offset;
                    self.offset = offset;
                    self.next()
                }
                Packet::Chunk { offset, bytes } => {
                    let Phase::Receiving(dest) = &mut self.phase else {
                        bail!("尚未确认接收")
                    };
                    ensure!(offset == self.offset && bytes.len() <= CHUNK && !dest.existing);
                    ensure!(
                        !bytes.is_empty()
                            && bytes.len() as u64
                                == (self.items[self.index].size - offset).min(CHUNK as u64)
                    );
                    dest.file.as_mut().unwrap().write_all(&bytes)?;
                    self.hash.as_mut().unwrap().update(&bytes);
                    self.offset += bytes.len() as u64;
                    self.info.done += bytes.len() as u64;
                    Ok(Some(Packet::Ack {
                        offset: self.offset,
                    }))
                }
                Packet::Finish { digest: provided } => {
                    let Phase::Receiving(dest) = &mut self.phase else {
                        bail!("接收状态异常")
                    };
                    dest.keep = false;
                    ensure!(
                        self.offset == self.items[self.index].size
                            && provided == digest(self.hash.as_ref().unwrap()),
                        "文件校验失败"
                    );
                    dest.save()?;
                    self.index += 1;
                    self.next_file(folder)
                }
                Packet::Saved
                    if matches!(self.phase, Phase::Finishing | Phase::Offered)
                        && self.items[self.index..].iter().all(|i| i.dir) =>
                {
                    self.info.completed = self.info.completed.wrapping_add(1);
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
            Self(fs::canonicalize(dir).unwrap())
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn peer(id: u32, packet: Packet) -> Event {
        let msg = message("session-a", id, packet);
        if let Message::Binary(b) = msg {
            return Event::Peer(decode_chunk(&b).unwrap());
        }
        let mut json: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(json["requestId"], "session-a");
        Event::Peer(serde_json::from_value(json["data"].take()).unwrap())
    }

    #[test]
    fn folder_grants_are_scoped_to_one_side_and_one_tree() -> Result<()> {
        let tmp = TestDir::new();
        let base = tmp.0.join("working");
        fs::create_dir(&base)?;
        fs::write(tmp.0.join("outside.txt"), b"not-shared")?;
        fs::write(base.join("report.txt"), b"ok")?;
        let mut host = Transfer {
            roots: Some(vec![approved_root(&base)?]),
            ..Default::default()
        };
        let mut viewer = Transfer::default();
        for path in [
            "working/..",
            "../working",
            "working/../working",
            "other",
            "working/.ssh",
            "C:/",
            "/working",
            "working//child",
        ] {
            let p = host.step(peer(1, Packet::Browse { path: path.into() }), &tmp.0)?;
            assert!(matches!(p, Some(Packet::Unavailable)));
        }
        let upload = || Packet::Upload {
            path: "working".into(),
            items: vec![entry(&base.join("report.txt")).unwrap()],
        };
        assert!(viewer.step(peer(2, upload()), &tmp.0)?.is_none());
        assert!(!viewer.info.active);
        let mut denied = Transfer {
            roots: Some(vec![]),
            ..Default::default()
        };
        assert!(matches!(
            denied.step(peer(3, upload()), &tmp.0)?,
            Some(Packet::Unavailable)
        ));
        assert!(matches!(
            host.step(
                peer(
                    4,
                    Packet::Pull {
                        path: "working".into(),
                        names: vec!["../outside.txt".into()]
                    }
                ),
                &tmp.0
            )?,
            Some(Packet::Unavailable)
        ));
        let list = viewer
            .step(Event::Browse("working".into()), &tmp.0)?
            .unwrap();
        let reply = host.step(peer(viewer.id, list), &tmp.0)?.unwrap();
        viewer.step(peer(host.id, reply), &tmp.0)?;
        assert_eq!(viewer.info.remote[0].path, "report.txt");
        assert!(viewer.info.remote[0].local.as_os_str().is_empty());
        viewer.step(
            Event::Pull("working".into(), vec!["report.txt".into()], tmp.0.clone()),
            &tmp.0,
        )?;
        let unwanted = Packet::Delivery {
            items: vec![entry(&tmp.0.join("outside.txt"))?],
        };
        assert!(viewer.step(peer(viewer.id, unwanted), &tmp.0).is_err());
        assert!(!tmp.0.join("report.txt").exists());
        Ok(())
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
            let offer = tx.step(Event::Send(vec![file]), &folder).unwrap().unwrap();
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
    fn name_length_counts_utf16_units() {
        assert!(valid_name(&"文".repeat(255)));
        assert!(!valid_name(&"文".repeat(256)));
        assert!(valid_name(&"😀".repeat(127)));
        assert!(!valid_name(&"😀".repeat(128)));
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
                    items: vec![Entry {
                        path: "data".into(),
                        size: 0,
                        dir: false,
                        modified: 0,
                        local: Default::default(),
                    }],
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
    fn batch_disconnect_resume_and_nested_directories() {
        let dir = TestDir::new();
        let root = dir.0.join("示例");
        fs::create_dir_all(root.join("空目录")).unwrap();
        let bytes = vec![41u8; CHUNK + 50];
        fs::write(root.join("视频.bin"), &bytes).unwrap();
        let other = dir.0.join("note.txt");
        fs::write(&other, b"hello").unwrap();
        let folder = dir.0.join("received");
        for disconnect in [true, false] {
            let (mut tx, mut rx) = (Transfer::default(), Transfer::default());
            let offer = tx
                .step(Event::Send(vec![root.clone(), other.clone()]), &folder)
                .unwrap()
                .unwrap();
            let id = tx.id;
            rx.step(peer(id, offer), &folder).unwrap();
            let mut answer = rx.step(Event::Approve(id), &folder).unwrap().unwrap();
            assert_eq!(rx.info.done, if disconnect { 0 } else { CHUNK as u64 });
            while let Some(pkt) = tx.step(peer(id, answer), &folder).unwrap() {
                answer = rx.step(peer(id, pkt), &folder).unwrap().unwrap();
                if disconnect {
                    break;
                }
            }
            if !disconnect {
                assert!(!rx.info.active && !tx.info.active);
            }
        }
        assert!(folder.join("示例/空目录").is_dir());
        assert_eq!(fs::read(folder.join("示例/视频.bin")).unwrap(), bytes);
        assert_eq!(fs::read(folder.join("note.txt")).unwrap(), b"hello");
    }

    #[test]
    fn pause_and_resume_requires_fresh_approval_and_keeps_manifest() {
        let dir = TestDir::new();
        let root = dir.0.join("selected");
        fs::create_dir(&root).unwrap();
        let data = vec![3; CHUNK + 345];
        fs::write(root.join("test.bin"), &data).unwrap();
        let folder = dir.0.join("received");
        let (mut tx, mut rx) = (Transfer::default(), Transfer::default());
        let offer = tx
            .step(Event::Send(vec![root.clone()]), &folder)
            .unwrap()
            .unwrap();
        let id = tx.id;
        rx.step(peer(id, offer), &folder).unwrap();
        let accept = rx.step(Event::Approve(id), &folder).unwrap().unwrap();
        let chunk = tx.step(peer(id, accept), &folder).unwrap().unwrap();
        rx.step(peer(id, chunk), &folder).unwrap();
        let pause = rx.step(Event::Pause, &folder).unwrap().unwrap();
        tx.step(peer(id, pause), &folder).unwrap();
        assert!(tx.info.can_resume && !rx.info.can_resume);
        fs::write(root.join("later.txt"), b"unselected").unwrap();
        let offer = tx.step(Event::Resume, &folder).unwrap().unwrap();
        let id = tx.id;
        rx.step(peer(id, offer), &folder).unwrap();
        assert_eq!(rx.info.pending, Some(id));
        assert_eq!(rx.info.incoming.len(), 2);
        let mut answer = rx.step(Event::Approve(id), &folder).unwrap().unwrap();
        assert_eq!(rx.info.done, CHUNK as u64);
        while let Some(pkt) = tx.step(peer(id, answer), &folder).unwrap() {
            answer = rx.step(peer(id, pkt), &folder).unwrap().unwrap();
        }
        assert_eq!(fs::read(folder.join("selected/test.bin")).unwrap(), data);
        assert!(!folder.join("selected/later.txt").exists());
        assert!(!tx.info.can_resume && !tx.info.active);
    }

    #[test]
    fn remote_cannot_click_to_approve() {
        let (tx, rx) = mpsc::channel();
        let session = Session::start("s", String::new(), None, None, None, move |msg| {
            tx.send(msg).is_ok()
        });
        session.receive(&mut json!({"data":{"op":"offer","items":[{"path":"hello.txt","size":3,"dir":false,"modified":0}],"id":7}}));
        assert!(session.blocks_input());
        session.0.cancel();
        let msg = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap()["data"]["op"],
            "cancel"
        );
    }
}
