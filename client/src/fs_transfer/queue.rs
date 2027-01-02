use super::*;
use std::sync::atomic::AtomicBool;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Batch {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: Location,
    pub selection: Vec<String>,
    pub key: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Skip,
    Overwrite,
    Rename(String),
    Merge,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conflict {
    pub conflict_id: String,
    pub file_index: u32,
    pub components: Vec<String>,
    pub src_stat: storage::Stat,
    pub dst_stat: storage::Stat,
}
#[derive(Clone, Default, Debug)]
pub struct Progress {
    pub job_id: String,
    pub total: u64,
    pub resumed: u64,
    pub bytes: u64,
    pub wire: u64,
    pub completed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub name_error: String,
    pub current: String,
    pub speed: f64,
    pub conflict: Option<Conflict>,
    pub relay: bool,
    pub state: String,
    pub first_block: Option<u64>,
    pub durable: u64,
}
#[derive(Default)]
pub(super) struct Control {
    #[cfg(test)]
    pub disk_gate: std::sync::atomic::AtomicU8,
    #[cfg(test)]
    pub fail_on: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub interrupt: std::sync::atomic::AtomicU64,
    pub info: Mutex<Progress>,
    pub pause: AtomicBool,
    pub cancel: AtomicBool,
    pub relay: AtomicBool,
    pub decision: Mutex<Option<(String, Decision, bool)>>,
    sample: Mutex<Option<(Instant, u64)>>,
}
impl Control {
    pub fn name_failure(&self, count: usize, detail: String) {
        let mut info = self.info.lock().unwrap();
        info.failed += count;
        if info.name_error.is_empty() {
            info.name_error = detail;
        }
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn finish(&self, r: &Result<()>) {
        let mut p = self.info.lock().unwrap();
        p.state = match r {
            Ok(_) => "完成".into(),
            Err(e) => e.to_string(),
        };
        p.relay = false;
        p.conflict = None;
    }
    pub fn progress(&self, block: u64, n: u64, wire: usize) {
        let mut p = self.info.lock().unwrap();
        p.first_block.get_or_insert(block);
        p.bytes += n;
        p.wire += wire as u64;
        let mut s = self.sample.lock().unwrap();
        let (t, b) = s.get_or_insert((Instant::now(), p.bytes));
        if t.elapsed().as_millis() > 200 {
            p.speed = (p.bytes - *b) as f64 / t.elapsed().as_secs_f64();
            *t = Instant::now();
            *b = p.bytes;
        }
    }
}
pub struct Ticket {
    pub spec: Batch,
    control: Arc<Control>,
    rx: oneshot::Receiver<Result<()>>,
}
#[allow(dead_code)]
impl Ticket {
    pub fn progress(&self) -> Progress {
        self.control.info.lock().unwrap().clone()
    }
    pub fn cancel(&self) {
        self.control.cancel.store(true, Ordering::Release)
    }
    #[cfg(test)]
    pub fn hold_disk(&self) {
        self.control.disk_gate.store(1, Ordering::Release)
    }
    #[cfg(test)]
    pub fn disk_held(&self) -> bool {
        self.control.disk_gate.load(Ordering::Acquire) == 2
    }
    #[cfg(test)]
    pub fn fail_at(&self, offset: u64) {
        self.control.fail_on.store(offset, Ordering::Release);
    }
    #[cfg(test)]
    pub fn interrupt_at(&self, offset: u64) {
        self.control.interrupt.store(offset, Ordering::Release);
    }
    pub fn pause(&self) {
        self.control.pause.store(true, Ordering::Release)
    }
    pub fn allow_relay(&self) -> Result<()> {
        ensure!(self.progress().relay, "许可已过期");
        self.control.relay.store(true, Ordering::Release);
        Ok(())
    }
    pub fn decide(&self, conflict: &str, d: Decision, all: bool) -> Result<()> {
        ensure!(
            self.progress()
                .conflict
                .is_some_and(|v| v.conflict_id == conflict),
            "冲突已过期"
        );
        ensure!(!all || !matches!(d, Decision::Rename(_)));
        *self.control.decision.lock().unwrap() = Some((conflict.into(), d, all));
        Ok(())
    }
    pub fn poll(&mut self) -> Option<Result<()>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!("文件连接中断，请重试"))),
        }
    }
    pub async fn wait(&mut self) -> Result<Progress> {
        (&mut self.rx).await.context("连接中断，请重试")??;
        Ok(self.progress())
    }
}
#[allow(dead_code)]
impl Client {
    fn lane(&self, i: usize) -> Result<Port> {
        self.port()?
            .sub
            .get(i - 1)
            .cloned()
            .context("需要升级对方客户端")
    }
    pub fn submit(&self, spec: Batch) -> Result<Ticket> {
        ensure!(valid_id(&spec.key));
        ensure!(
            !spec.selection.is_empty()
                && spec.selection.len() <= 100000
                && spec.selection.iter().all(|name| storage::name(name)),
            "文件名或选择数量无效"
        );
        ensure!(
            serde_json::to_vec(&(&spec.remote, &spec.selection))?.len() < 250 * 1024,
            "所选文件名过多，请拆批传输"
        );
        let port = self.lane(if spec.direction == Direction::Upload {
            1
        } else {
            2
        })?;
        let (tx, rx) = oneshot::channel();
        let control = Arc::new(Control::default());
        control.info.lock().unwrap().state = "排队".into();
        port.tx
            .try_send(Event::Batch(spec.clone(), control.clone(), tx))
            .map_err(|_| anyhow::anyhow!("任务队列已满"))?;
        Ok(Ticket { control, spec, rx })
    }
    async fn rpc(&self, q: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.lane(3)?
            .tx
            .try_send(Event::Rpc(q, tx))
            .map_err(|_| anyhow::anyhow!("查询繁忙"))?;
        rx.await.context("目录通道已关闭")?
    }
    pub async fn page(&self, query_id: String, q: Query) -> Result<Page> {
        ensure!(valid_id(&query_id));
        Ok(serde_json::from_value(
            self.rpc(json!({"kind":"DirListReq","query_id":query_id,"query":q}))
                .await?,
        )?)
    }
    pub async fn cancel_query(&self, query_id: &str) -> Result<()> {
        ensure!(valid_id(query_id));
        let p = self.lane(3)?;
        let body = json!({"kind":"DirListCancel","query_id":query_id,"lane":3});
        p.out.send(Packet::new("", ALL, body), &Stop::default())
    }
    pub async fn operate(&self, op: Operation) -> Result<OpResult> {
        Ok(serde_json::from_value(
            self.rpc(json!({"kind":"FsOp","query_id":id(),"op":op}))
                .await?,
        )?)
    }
}
impl Backend {
    pub(super) fn check_access(&self, root: &PathBuf, sender: bool) -> Result<()> {
        self.authorized(root)?;
        let a = self.access();
        ensure!(if sender { a.send } else { a.receive }, "DENIED");
        ensure!(self.port.direct || a.relay, "RELAY_DENIED");
        Ok(())
    }
    pub(super) fn wait_decision(&self, c: Conflict) -> Result<(Decision, bool)> {
        self.control.info.lock().unwrap().conflict = Some(c.clone());
        loop {
            self.check()?;
            if let Some((k, d, all)) = self.control.decision.lock().unwrap().take()
                && k == c.conflict_id
            {
                self.control.info.lock().unwrap().conflict = None;
                return Ok((d, all));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
