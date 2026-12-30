//! Single-file backend. The UI is deliberately not part of this stage.
mod job;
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
    pub roots: Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    pub audit: Arc<dyn Fn(&str) + Send + Sync>,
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
enum Event {
    Wake,
    List(Location, oneshot::Sender<Result<Vec<Row>>>),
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
        if !self.committed && !self.committing {
            self.stop.store(true, Ordering::Release);
        }
    }
}
#[derive(Clone)]
pub struct Port {
    #[cfg(test)]
    fault: Arc<tokio::sync::Notify>,
    tx: SyncSender<Event>,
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
    tx: watch::Sender<Option<Port>>,
    grants: Grants,
    requests: Requests,
}
#[derive(Clone)]
pub struct Client(watch::Receiver<Option<Port>>);
pub fn channel() -> (Publisher, Client) {
    let (tx, rx) = watch::channel(None);
    (
        Publisher {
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
    pub async fn list(&self, path: Location) -> Result<Vec<Row>> {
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
        self.0.closed.store(true, Ordering::Release);
        self.0.active.lock().unwrap().cancel(false);
    }
}
impl Worker {
    #[cfg(test)]
    pub async fn fault(&self) {
        self.0.fault.notified().await
    }
    pub fn receive(&self, p: Packet) -> Result<()> {
        if p.kind() == "TransferCancel" && !p.job.is_empty() && p.index == ALL {
            let mut a = self.0.active.lock().unwrap();
            if a.job == p.job {
                a.cancel(true);
                let _ = self.0.tx.try_send(Event::Wake);
                return Ok(());
            }
        }
        use std::sync::mpsc::TrySendError;
        match self.0.tx.try_send(Event::Wire(p)) {
            Ok(()) => Ok(()),
            // Credit limits an honest peer to four blocks. A producer
            // exceeding the queue cannot stall the shared extension reader.
            Err(TrySendError::Full(_)) => {
                self.0.active.lock().unwrap().cancel(false);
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
    let (tx, rx) = sync_channel(12);
    let port = Port {
        #[cfg(test)]
        fault: Default::default(),
        tx,
        active: Default::default(),
        waiting: Default::default(),
        closed: Default::default(),
        direct,
    };
    let mut worker = Backend {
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
    publish.tx.send_replace(Some(port.clone()));
    Ok(Worker(port))
}
struct Backend {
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
            let Ok(event) = self.rx.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            *self.port.active.lock().unwrap() = Active::default();
            match event {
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
                        let rows: Vec<Row> = serde_json::from_value(p.body["entries"].clone())?;
                        ensure!(rows.len() <= 200);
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
                    let result = match p.kind() {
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
                (_, true, false) => "单文件传输完成",
                (_, true, true) => "已读取授权目录",
                _ => "文件请求未完成",
            });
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
                json!({"kind":"TransferError","code":"OPERATION_FAILED","stage":"file","retryable":true})
            };
            let _ = self.send(&job, ALL, body);
            if cancelled && !remote && !job.is_empty() {
                // Do not admit a new request until the receiver has discarded its stage.
                let start = Instant::now();
                while !self.port.closed.load(Ordering::Acquire)
                    && start.elapsed() < Duration::from_secs(5)
                {
                    if let Ok(Event::Wire(p)) = self.rx.recv_timeout(Duration::from_millis(50))
                        && p.job == job
                        && matches!(p.kind(), "TransferCancelled" | "TransferError")
                    {
                        break;
                    }
                }
            }
        }
    }
    fn send(&self, job: &str, index: u32, body: Value) -> Result<()> {
        self.out.send(
            Packet::new(job, index, body),
            &self.port.active.lock().unwrap().stop,
        )
    }
    fn check(&self) -> Result<()> {
        ensure!(
            !self.port.closed.load(Ordering::Acquire),
            "文件通道已切换，请从头重试"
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
        Ok(())
    }
    fn recv(&self, job: &str, kind: &str, index: u32) -> Result<Packet> {
        let start = Instant::now();
        loop {
            self.check()?;
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "等待文件消息超时"
            );
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Wire(p)) => {
                    if p.job != job && !(kind == "TransferRequested" && p.kind() == kind) {
                        continue;
                    }
                    ensure!(
                        p.kind() != "TransferError",
                        "对方无法处理文件请求，请检查目录授权、文件状态及写入权限"
                    );
                    ensure!(p.kind() != "TransferCancelled", "任务已取消");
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
        Ok(path.clone())
    }
    fn authorized(&self, path: &PathBuf) -> Result<()> {
        self.check()?;
        if let Some(policy) = &self.policy {
            ensure!((policy.roots)().contains(path), "目录授权已撤销")
        }
        Ok(())
    }
    fn list(&mut self, v: &Value) -> Result<()> {
        ensure!(valid_id(v["query_id"].as_str().unwrap_or("")));
        let loc = Location {
            root_id: serde_json::from_value(v["root_id"].clone())?,
            components: serde_json::from_value(v["components"].clone())?,
        };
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
                    grants.push((key.clone(), path));
                    key
                };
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
            json!({"kind":"DirListResp","query_id":v["query_id"],"entries":entries}),
        )
    }
}
