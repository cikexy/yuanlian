//! File backend. The UI is deliberately not part of this stage.
mod blocks;
mod browse;
mod job;
mod manifest;
mod ops;
mod queue;
mod resume;
fn hash(s: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    data_encoding::HEXLOWER.encode(&Sha256::digest(s))
}
pub(crate) use browse::local_error;
#[allow(unused_imports)]
pub use browse::{Entry, Local, Page, Query, Sort};
pub use ops::{Action, OpResult, Operation};
use queue::Control;
pub use queue::{Batch, Decision, Progress, Ticket};
pub use storage::{Stat, name as valid_name};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub send: bool,
    pub receive: bool,
    pub hidden: bool,
    pub manage: bool,
    pub overwrite: bool,
    pub relay: bool,
}
impl Default for Access {
    fn default() -> Self {
        Self {
            send: true,
            receive: true,
            hidden: false,
            manage: false,
            overwrite: false,
            relay: true,
        }
    }
}

mod storage;
#[cfg(test)]
mod tests;
use crate::session_ext::{BLOCK, Outbox, Packet, RATE, Stop, id, valid_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::Ordering,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};
use storage::Directory;
use tokio::sync::{oneshot, watch};
const ALL: u32 = u32::MAX;
#[derive(Clone)]
pub struct Policy {
    pub access: Arc<dyn Fn() -> Access + Send + Sync>,
    pub roots: Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    pub audit: Arc<dyn Fn(&'static str) + Send + Sync>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub root_id: Option<String>,
    pub components: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub root_id: Option<String>,
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
}
#[derive(Debug, Deserialize)]
pub struct Listing {
    pub entries: Vec<Row>,
    #[serde(default)]
    pub access: Option<Access>,
    #[serde(default)]
    pub drives: std::collections::HashMap<String, String>,
}
enum Event {
    Wake,
    Rpc(Value, oneshot::Sender<Result<Value>>),
    Batch(Batch, Arc<Control>, oneshot::Sender<Result<()>>),
    List(Location, oneshot::Sender<Result<Listing>>),
    Copy(Direction, PathBuf, Location, oneshot::Sender<Result<()>>),
    Wire(Packet),
}
#[derive(Default)]
struct Active {
    job: String,
    stop: Stop,
    committing: bool,
    committed: bool,
    remote_cancel: bool,
}
impl Active {
    fn cancel(&mut self, remote: bool) {
        self.remote_cancel |= remote;
        if !self.committing {
            self.stop.store(true, Ordering::Release);
        }
    }
}
#[derive(Clone)]
pub struct Port {
    #[cfg(test)]
    fault: Arc<tokio::sync::Notify>,
    tx: SyncSender<Event>,
    sub: Vec<Port>,
    out: Arc<Outbox>,
    search: Arc<Mutex<Option<String>>>,
    active: Arc<Mutex<Active>>,
    closed: Stop,
    direct: bool,
    waiting: Arc<Mutex<Option<(String, bool)>>>,
}
// These are session-scoped, not stream-scoped. A new stream invalidates
// jobs, never the authorized root IDs or request replay history.
type Grants = Arc<Mutex<Vec<(String, PathBuf)>>>;
type Requests = Arc<Mutex<std::collections::HashMap<String, (Value, String)>>>;
pub struct Publisher {
    peer: String,
    pub advanced: bool,
    tx: watch::Sender<Option<Port>>,
    grants: Grants,
    requests: Requests,
}
#[derive(Clone)]
pub struct Client(watch::Receiver<Option<Port>>);
pub fn channel(peer: &str) -> (Publisher, Client) {
    let (tx, rx) = watch::channel(None);
    (
        Publisher {
            peer: peer.into(),
            advanced: false,
            tx,
            grants: Default::default(),
            requests: Default::default(),
        },
        Client(rx),
    )
}
#[allow(dead_code)] // Public backend API for the later file window.
impl Client {
    fn port(&self) -> Result<Port> {
        self.0
            .borrow()
            .clone()
            .filter(|p| !p.closed.load(Ordering::Acquire))
            .context("对方未启用新版文件传输或通道已切换")
    }
    #[cfg(test)]
    pub fn reset_stream(&self) {
        self.port().unwrap().fault.notify_one();
    }
    pub fn direct(&self) -> Option<bool> {
        self.port().ok().map(|p| p.direct)
    }
    pub fn advanced(&self) -> bool {
        self.port().is_ok_and(|p| p.sub.len() == 3)
    }
    pub fn same_session(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }
    pub async fn list(&self, path: Location) -> Result<Vec<Row>> {
        Ok(self.listing(path).await?.entries)
    }
    pub async fn listing(&self, path: Location) -> Result<Listing> {
        let (tx, rx) = oneshot::channel();
        self.port()?
            .tx
            .try_send(Event::List(path, tx))
            .map_err(|_| anyhow::anyhow!("目录请求繁忙"))?;
        rx.await.context("文件通道已关闭")?
    }
    pub async fn transfer(&self, d: Direction, local: PathBuf, remote: Location) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.port()?
            .tx
            .try_send(Event::Copy(d, local, remote, tx))
            .map_err(|_| anyhow::anyhow!("文件任务繁忙"))?;
        rx.await.context("文件通道已关闭")?
    }
    pub fn waiting(&self) -> Option<String> {
        self.port()
            .ok()?
            .waiting
            .lock()
            .unwrap()
            .as_ref()
            .map(|v| v.0.clone())
    }
    pub fn allow_relay(&self, job: &str) -> Result<()> {
        let p = self.port()?;
        let mut w = p.waiting.lock().unwrap();
        let pending = w
            .as_mut()
            .filter(|v| v.0 == job && !p.direct)
            .context("许可已过期")?;
        pending.1 = true;
        Ok(())
    }
    pub fn cancel(&self) -> Result<()> {
        self.port()?.active.lock().unwrap().cancel(false);
        Ok(())
    }
}
pub struct Worker(Port);
impl Drop for Worker {
    fn drop(&mut self) {
        for port in &self.0.sub {
            port.closed.store(true, Ordering::Release);
            port.active.lock().unwrap().cancel(false);
        }
        self.0.closed.store(true, Ordering::Release);
        self.0.active.lock().unwrap().cancel(false);
    }
}
impl Worker {
    #[cfg(test)]
    pub async fn fault(&self) {
        if self.0.sub.is_empty() {
            self.0.fault.notified().await
        } else {
            tokio::select! {_=self.0.fault.notified()=>{},_=self.0.sub[0].fault.notified()=>{},_=self.0.sub[1].fault.notified()=>{}}
        }
    }
    pub fn receive(&self, p: Packet) -> Result<()> {
        let mut p = p;
        let lane = match p.body.get("lane") {
            None => 0,
            Some(x) => x.as_u64().filter(|v| *v <= 3).context("无效文件通道")?,
        };
        let dest = if lane == 0 {
            &self.0
        } else {
            self.0
                .sub
                .get((lane - 1) as usize)
                .context("未协商文件扩展")?
        };
        if let Some(o) = p.body.as_object_mut() {
            o.remove("lane");
        }
        if p.kind() == "DirListCancel" {
            let mut q = dest.search.lock().unwrap();
            if q.as_deref() == p.body["query_id"].as_str() {
                *q = None;
            }
        } else if p.kind() == "DirListReq" {
            *dest.search.lock().unwrap() = p.body["query_id"].as_str().map(str::to_owned);
        }
        if p.kind() == "TransferCancel" && !p.job.is_empty() && p.index == ALL {
            let mut a = dest.active.lock().unwrap();
            if a.job == p.job {
                a.cancel(true);
                let _ = dest.tx.try_send(Event::Wake);
                return Ok(());
            }
        }
        use std::sync::mpsc::TrySendError;
        match dest.tx.try_send(Event::Wire(p)) {
            Ok(()) => Ok(()),
            // Credit limits an honest peer to four blocks. A producer
            // exceeding the queue cannot stall the shared extension reader.
            Err(TrySendError::Full(_)) => {
                dest.active.lock().unwrap().cancel(false);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => anyhow::bail!("文件接收已停止"),
        }
    }
}
pub fn start(
    policy: Option<Policy>,
    out: Arc<Outbox>,
    generation: u64,
    direct: bool,
    publish: &Publisher,
) -> Result<Worker> {
    let mut base = spawn(policy.clone(), out.clone(), generation, direct, publish, 0)?;
    if publish.advanced {
        for lane in 1..=3 {
            base.sub.push(spawn(
                policy.clone(),
                out.clone(),
                generation,
                direct,
                publish,
                lane,
            )?);
        }
    }
    publish.tx.send_replace(Some(base.clone()));
    Ok(Worker(base))
}
fn spawn(
    policy: Option<Policy>,
    out: Arc<Outbox>,
    generation: u64,
    direct: bool,
    publish: &Publisher,
    lane: u8,
) -> Result<Port> {
    let (tx, rx) = sync_channel(16);
    let port = Port {
        #[cfg(test)]
        fault: Default::default(),
        tx,
        out: out.clone(),
        sub: vec![],
        search: Default::default(),
        active: Default::default(),
        waiting: Default::default(),
        closed: Default::default(),
        direct,
    };
    let mut worker = Backend {
        lane,
        backlog: Default::default(),
        peer: publish.peer.clone(),
        control: Default::default(),
        catalog: Default::default(),
        operations: Default::default(),
        policy,
        out,
        generation,
        port: port.clone(),
        rx,
        grants: publish.grants.clone(),
        nonce_cache: publish.requests.clone(),
    };
    // Blocking filesystem and hashing never run on a socket reader.
    std::thread::Builder::new()
        .name("yl-file".into())
        .spawn(move || worker.run())?;
    Ok(port)
}
struct Backend {
    backlog: Mutex<std::collections::VecDeque<Event>>,
    lane: u8,
    peer: String,
    control: Arc<Control>,
    catalog: browse::Catalog,
    operations: ops::Operations,
    policy: Option<Policy>,
    out: Arc<Outbox>,
    generation: u64,
    port: Port,
    rx: Receiver<Event>,
    grants: Grants,
    nonce_cache: Requests,
}
impl Backend {
    fn run(&mut self) {
        while !self.port.closed.load(Ordering::Acquire) {
            let event = self.backlog.lock().unwrap().pop_front();
            let Some(event) =
                event.or_else(|| self.rx.recv_timeout(Duration::from_millis(100)).ok())
            else {
                continue;
            };
            *self.port.active.lock().unwrap() = Active::default();
            match event {
                Event::Rpc(body, reply) if self.lane == 3 && self.policy.is_none() => {
                    let _ = reply.send(self.rpc(body));
                }
                Event::Batch(spec, c, reply)
                    if self.policy.is_none() && matches!(self.lane, 1 | 2) =>
                {
                    self.control = c;
                    let result = self.initiate(spec).map_err(browse::local_error);
                    self.control.finish(&result);
                    self.finish(&result);
                    let _ = reply.send(result);
                }
                Event::List(loc, reply) if self.policy.is_none() => {
                    let query = id();
                    let result = (|| {
                        self.send(
                            "",
                            ALL,
                            json!({
                                "kind":"DirListReq","query_id":query,"page_size":200,
                                "root_id":loc.root_id,"components":loc.components,
                            }),
                        )?;
                        let p = self.recv("", "DirListResp", ALL)?;
                        ensure!(p.body["query_id"] == query);
                        let rows: Listing = serde_json::from_value(p.body)?;
                        ensure!(rows.entries.len() <= 200);
                        Ok(rows)
                    })();
                    let _ = reply.send(result);
                }
                Event::Copy(d, local, remote, reply) if self.policy.is_none() => {
                    let r = self.request(d, local, remote);
                    self.finish(&r);
                    let _ = reply.send(r);
                }
                Event::Wire(p) if self.policy.is_some() && p.job.is_empty() && p.index == ALL => {
                    if self.lane == 3 {
                        self.handle_rpc(p.body);
                        continue;
                    }
                    self.control = Default::default();
                    let result = match p.kind() {
                        "TransferRequest" if self.lane != 0 => self.accept_batch(p.body),
                        "DirListReq" => self.list(&p.body),
                        "TransferRequest" => self.accept(p.body),
                        _ => continue,
                    };
                    self.finish(&result);
                }
                _ => {}
            }
        }
    }
    fn finish(&self, result: &Result<()>) {
        *self.port.waiting.lock().unwrap() = None;
        if self.control.cancelled() {
            self.port.active.lock().unwrap().cancel(false);
        }
        let (job, remote, cancelled, committed) = {
            let a = self.port.active.lock().unwrap();
            (
                a.job.clone(),
                a.remote_cancel,
                a.stop.load(Ordering::Acquire),
                a.committed,
            )
        };
        if let Some(policy) = &self.policy {
            (policy.audit)(match (cancelled, result.is_ok(), job.is_empty()) {
                (true, _, _) => "文件传输已取消",
                (_, true, false) if self.control.info.lock().unwrap().failed > 0 => "文件传输存在名称错误",
                (_, true, false) => "文件传输完成",
                (_, true, true) => "已读取授权目录",
                _ => "文件请求未完成",
            });
        }
        if self.control.pause.load(Ordering::Acquire)
            && !cancelled
            && result.as_ref().is_err_and(|e| e.to_string() == "已暂停")
        {
            // Pause is a barrier. Do not deliver queued blocks from this manifest
            // after the peer starts resuming the same stable job ID.
            self.port
                .active
                .lock()
                .unwrap()
                .stop
                .store(true, Ordering::Release);
            return;
        }
        if result.is_err() || remote {
            self.port
                .active
                .lock()
                .unwrap()
                .stop
                .store(true, Ordering::Release);
            let body = if (cancelled || remote) && !job.is_empty() {
                json!({"kind":if remote{"TransferCancelled"}else{"TransferCancel"},"scope":"job","reason":"cancelled","committed_count":committed as u32,"cleanup_status":"closed"})
            } else {
                json!({"kind":"TransferError","code":result.as_ref().err().map(browse::code),"stage":"file","retryable":true})
            };
            let _ = self.send(&job, ALL, body);
            if cancelled && !remote && !job.is_empty() {
                // Do not admit a new request until the receiver has discarded its stage.
                let start = Instant::now();
                while !self.port.closed.load(Ordering::Acquire)
                    && start.elapsed() < Duration::from_secs(5)
                {
                    match self.rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(Event::Wire(p))
                            if p.job == job
                                && matches!(p.kind(), "TransferCancelled" | "TransferError") =>
                        {
                            break;
                        }
                        Ok(e @ Event::Batch(..)) => self.defer(e),
                        _ => {}
                    }
                }
            }
        }
    }
    fn access(&self) -> Access {
        self.policy
            .as_ref()
            .map(|p| (p.access)())
            .unwrap_or(Access {
                hidden: true,
                manage: true,
                overwrite: true,
                ..Access::default()
            })
    }
    fn send(&self, job: &str, index: u32, mut body: Value) -> Result<()> {
        if self.lane > 0 {
            body["lane"] = json!(self.lane);
        }
        self.out.send(
            Packet::new(job, index, body),
            &self.port.active.lock().unwrap().stop,
        )
    }
    fn check(&self) -> Result<()> {
        ensure!(
            !self.port.closed.load(Ordering::Acquire),
            "文件通道已切换，请重试"
        );
        ensure!(
            !self
                .port
                .active
                .lock()
                .unwrap()
                .stop
                .load(Ordering::Acquire),
            "传输已取消"
        );
        ensure!(!self.control.cancelled(), "传输已取消");
        Ok(())
    }
    fn defer(&self, e: Event) {
        let mut q = self.backlog.lock().unwrap();
        if q.len() < 12 {
            q.push_back(e)
        } else if let Event::Batch(_, _, r) = e {
            let _ = r.send(Err(anyhow::anyhow!("队列已满")));
        }
    }
    fn recv(&self, job: &str, kind: &str, index: u32) -> Result<Packet> {
        let mut start = Instant::now();
        loop {
            self.check()?;
            ensure!(
                matches!(
                    kind,
                    "TransferDecision" | "TransferAccept" | "TransferRoute"
                ) || start.elapsed() < Duration::from_secs(120),
                "等待文件消息超时"
            );
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Wire(p)) => {
                    if p.job != job && !(kind == "TransferRequested" && p.kind() == kind) {
                        continue;
                    }
                    if p.kind() == "TransferError" {
                        anyhow::bail!("{}", browse::message(p.body["code"].as_str().unwrap_or("")))
                    }
                    ensure!(p.kind() != "TransferCancelled", "任务已取消");
                    if self.lane != 0 {
                        match p.kind() {
                            "TransferConflict"
                                if self.policy.is_none() && kind == "TransferAccept" =>
                            {
                                let c: queue::Conflict =
                                    serde_json::from_value(p.body["conflict"].clone())?;
                                ensure!(c.file_index == p.index);
                                let (d, all) = self.wait_decision(c.clone())?;
                                self.send(job,p.index,json!({"kind":"TransferDecision","id":c.conflict_id,"action":d,"all":all}))?;
                                start = Instant::now();
                                continue;
                            }
                            "TransferAck" if p.index == index => {
                                let offset =
                                    p.body["durable_offset"].as_u64().context("无效检查点")?;
                                self.control.info.lock().unwrap().durable = offset;
                                continue;
                            }
                            "TransferPause" if p.index == index && p.body["scope"] == "file" => {
                                self.control.pause.store(true, Ordering::Release);
                                anyhow::bail!("已暂停")
                            }
                            _ => {}
                        }
                    }
                    ensure!(p.kind() == kind && p.index == index, "文件消息顺序错误");
                    return Ok(p);
                }
                Ok(Event::List(_, r)) => {
                    let _ = r.send(Err(anyhow::anyhow!("单任务传输中")));
                }
                Ok(Event::Copy(_, _, _, r)) => {
                    let _ = r.send(Err(anyhow::anyhow!("已有传输任务")));
                }
                Ok(Event::Wake) | Err(_) => {}
                Ok(e @ Event::Batch(..)) => self.defer(e),
                Ok(_) => anyhow::bail!("已有文件任务"),
            }
        }
    }
    fn root(&self, loc: &Location) -> Result<PathBuf> {
        let key = loc.root_id.as_deref().context("缺少授权目录")?;
        let grants = self.grants.lock().unwrap();
        let (_, path) = grants
            .iter()
            .find(|(k, _)| k == key)
            .context("目录未授权")?;
        self.authorized(path)?;
        if !self.access().hidden {
            for (i, name) in loc.components.iter().enumerate() {
                ensure!(
                    !name.starts_with('.')
                        && !Directory::open(path, &loc.components[..i])?
                            .stat(name)?
                            .is_some_and(|s| s.hidden),
                    "DENIED"
                );
            }
        }
        Ok(path.clone())
    }
    fn authorized(&self, path: &PathBuf) -> Result<()> {
        self.check()?;
        let a = self.access();
        if self.lane == 1 {
            ensure!(a.receive, "DENIED");
        }
        if self.lane == 2 {
            ensure!(a.send, "DENIED");
        }
        if let Some(policy) = &self.policy {
            ensure!((policy.roots)().contains(path), "目录授权已撤销")
        }
        Ok(())
    }
    fn list(&mut self, v: &Value) -> Result<()> {
        ensure!(
            self.access().send || (self.access().receive && v["root_id"].is_null()),
            "没有访问权限"
        );
        ensure!(valid_id(v["query_id"].as_str().unwrap_or("")));
        let loc = Location {
            root_id: serde_json::from_value(v["root_id"].clone())?,
            components: serde_json::from_value(v["components"].clone())?,
        };
        #[allow(unused_mut)]
        let mut drives = std::collections::HashMap::<String, String>::new();
        let entries = if loc.root_id.is_none() {
            ensure!(loc.components.is_empty());
            let roots = (self.policy.as_ref().unwrap().roots)();
            let mut grants = self.grants.lock().unwrap();
            grants.retain(|(_, path)| roots.contains(path));
            let mut rows = vec![];
            for path in roots {
                Directory::open(&path, &[])?;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("目录名无效")?
                    .to_owned();
                let key = if let Some((key, _)) = grants.iter().find(|(_, p)| p == &path) {
                    key.clone()
                } else {
                    let key = id();
                    grants.push((key.clone(), path.clone()));
                    key
                };
                #[cfg(windows)]
                if let Some(std::path::Component::Prefix(p)) = path.components().next()
                    && let std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) =
                        p.kind()
                {
                    drives.insert(key.clone(), format!("{}:", letter as char));
                }
                rows.push(Row {
                    root_id: Some(key),
                    name,
                    dir: true,
                    size: 0,
                    mtime: 0,
                });
            }
            rows
        } else {
            let root = self.root(&loc)?;
            let rows = Directory::open(&root, &loc.components)?.list()?;
            self.authorized(&root)?;
            rows
        };
        self.send(
            "",
            ALL,
            json!({"kind":"DirListResp","query_id":v["query_id"],"entries":entries,"access":self.access(),"drives":drives}),
        )
    }
}
