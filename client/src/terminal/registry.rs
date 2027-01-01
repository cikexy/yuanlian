use super::*;
use crate::host_state::HostState;
use std::{
    io::{Read, Write},
    sync::Weak,
    thread,
};
const IDLE: Duration = Duration::from_secs(3600);
#[derive(Clone)]
pub struct Permit {
    pub app: Weak<HostState>,
    pub key: String,
    pub fingerprint: String,
    pub request: String,
}
impl Permit {
    pub fn trusted(&self) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let cfg = app.config.lock().unwrap();
        cfg.allow_assistance
            && cfg.allow_input
            && cfg.terminal_enabled
            && cfg.terminal_peers.get(&self.key) == Some(&self.fingerprint)
            && app.history.pinned(&self.key, &self.fingerprint)
    }
    pub fn allowed(&self) -> bool {
        self.allowed_for(&self.request)
    }
    fn allowed_for(&self, request: &str) -> bool {
        self.trusted()
            && self.app.upgrade().is_some_and(|a| {
                let r = a.runtime.lock().unwrap();
                r.connected
                    .as_ref()
                    .is_some_and(|c| c.request_id == request)
                    && r.terminal_disabled.as_deref() != Some(request)
            })
    }
    fn audit(&self, event: &str, code: Option<i32>) {
        if let Some(a) = self.app.upgrade()
            && let Some(dir) = a.config_path.parent()
            && crate::audit::terminal_event(dir, &self.fingerprint, event, code).is_err()
        {
            a.log("warn", "无法写入终端审计")
        }
    }
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub struct State {
    #[cfg(test)]
    pub resizes: Vec<Size>,
    #[cfg(test)]
    pub probe: (sha2::Sha256, u64, usize),
    pub request: String,
    pub tail: replay::Tail,
    pub pending: VecDeque<u8>,
    pub generation: u64,
    pub detached: Option<Instant>,
    pub consumed: u64,
    pub written: u64,
    pub size: Size,
    pub last: u64,
    pub eof: bool,
    pub exit: Option<i32>,
    pub stopped: bool,
}
pub struct Entry {
    pub owner: Permit,
    pub state: Mutex<State>,
    pub shell: String,
    pub created: u64,
    pub login: String,
    pub input: mpsc::SyncSender<(u64, Vec<u8>)>,
    pub process: Mutex<crate::terminal_pty::Process>,
}
impl Entry {
    fn start(owner: Permit, size: Size) -> Result<Arc<Self>> {
        let crate::terminal_pty::Pty {
            mut reader,
            mut writer,
            process,
            shell,
            login,
        } = crate::terminal_pty::spawn(size)?;
        let (tx, rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(64);
        let e = Arc::new(Self {
            owner,
            state: Mutex::new(State {
                #[cfg(test)]
                resizes: vec![],
                #[cfg(test)]
                probe: Default::default(),
                request: String::new(),
                tail: Default::default(),
                pending: Default::default(),
                generation: 0,
                detached: Some(Instant::now()),
                consumed: 0,
                written: 0,
                size,
                last: now(),
                eof: false,
                exit: None,
                stopped: false,
            }),
            shell,
            login,
            created: now(),
            input: tx,
            process: Mutex::new(process),
        });
        let weak = Arc::downgrade(&e);
        thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = [0; 8192];
                loop {
                    let Some(e) = weak.upgrade() else { break };
                    let available = {
                        let s = e.state.lock().unwrap();
                        if s.stopped || s.detached.is_some() {
                            8192
                        } else {
                            WINDOW.saturating_sub(s.tail.end - s.consumed).min(8192) as usize
                        }
                    };
                    drop(e);
                    if available == 0 {
                        thread::sleep(Duration::from_millis(3));
                        continue;
                    }
                    let n = match reader.read(&mut buf[..available]) {
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        r => r.unwrap_or(0),
                    };
                    let Some(e) = weak.upgrade() else { break };
                    let mut s = e.state.lock().unwrap();
                    if n == 0 {
                        s.eof = true;
                        break;
                    }
                    if s.stopped {
                        continue;
                    }
                    #[cfg(test)]
                    {
                        use sha2::Digest;
                        let measured = n.min(1048576usize.saturating_sub(s.tail.end as usize));
                        s.probe.0.update(&buf[..measured]);
                    }
                    s.tail.append(&buf[..n]);
                    if s.detached.is_none() {
                        s.pending.extend(&buf[..n]);
                        #[cfg(test)]
                        {
                            s.probe.1 = s.probe.1.max(s.tail.end - s.consumed);
                            if s.tail.end - s.consumed == WINDOW {
                                s.probe.2 += 1;
                            }
                        }
                    }
                }
            })?;
        let weak = Arc::downgrade(&e);
        thread::Builder::new()
            .name("pty-stdin".into())
            .spawn(move || {
                while let Ok((generation, bytes)) = rx.recv() {
                    let Some(e) = weak.upgrade() else { break };
                    let req = {
                        let s = e.state.lock().unwrap();
                        if s.stopped || s.detached.is_some() || generation != s.generation {
                            continue;
                        }
                        s.request.clone()
                    };
                    if !e.owner.allowed_for(&req) {
                        continue;
                    }
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                    let mut s = e.state.lock().unwrap();
                    if generation == s.generation {
                        s.written += bytes.len() as u64;
                        s.last = now();
                    }
                }
            })?;
        Ok(e)
    }
    pub fn detach(&self, generation: u64) {
        let mut s = self.state.lock().unwrap();
        if !s.stopped && s.generation == generation && s.detached.is_none() {
            s.detached = Some(Instant::now());
            s.pending.clear();
            drop(s);
            self.owner.audit("终端分离", None);
        }
    }
    pub fn stop(&self, reason: &str) {
        let mut s = self.state.lock().unwrap();
        if s.stopped {
            return;
        }
        s.stopped = true;
        s.pending.clear();
        let exit = s.exit;
        drop(s);
        self.process.lock().unwrap().stop();
        self.owner.audit(reason, exit);
    }
    pub fn poll(&self) -> Result<()> {
        let status = self.process.lock().unwrap().status()?;
        if let Some(code) = status {
            let mut s = self.state.lock().unwrap();
            s.exit = Some(code);
            // Close the console with the reader still running so its last bytes drain.
            drop(s);
            self.process.lock().unwrap().stop();
        }
        Ok(())
    }
    pub fn resize(&self, size: Size) -> Result<()> {
        self.process.lock().unwrap().resize(size)?;
        let mut state = self.state.lock().unwrap();
        state.size = size;
        #[cfg(test)]
        state.resizes.push(size);
        Ok(())
    }
}
#[derive(Default)]
pub struct Registry {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
}
impl Registry {
    #[cfg(test)]
    pub fn redrawn(&self, k: &str, size: Size) -> bool {
        self.entries.lock().unwrap().get(k).is_some_and(|e| {
            e.state
                .lock()
                .unwrap()
                .resizes
                .ends_with(&[size.temporary(), size])
        })
    }
    #[cfg(test)]
    pub fn stopped(&self, k: &str) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(k)
            .is_none_or(|e| e.state.lock().unwrap().stopped)
    }
    #[cfg(test)]
    pub fn probe(&self, k: &str) -> (u64, Vec<u8>, u64, usize) {
        use sha2::Digest;
        let entries = self.entries.lock().unwrap();
        let s = entries[k].state.lock().unwrap();
        (
            s.tail.end,
            s.probe.0.clone().finalize().to_vec(),
            s.probe.1,
            s.probe.2,
        )
    }
    pub fn list(&self, p: &Permit) -> Vec<Info> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(k, e)| {
                if e.owner.key != p.key || e.owner.fingerprint != p.fingerprint {
                    return None;
                }
                let s = e.state.lock().unwrap();
                (!s.stopped).then(|| Info {
                    service_id: k.clone(),
                    shell: e.shell.clone(),
                    created: e.created,
                    last_activity: s.last,
                    attached: s.detached.is_none(),
                    rows: s.size.rows,
                    cols: s.size.cols,
                    remaining: s.detached.map_or(IDLE.as_secs(), |t| {
                        IDLE.saturating_sub(t.elapsed()).as_secs()
                    }),
                })
            })
            .collect()
    }
    pub fn activity(&self) -> std::collections::BTreeMap<String, (usize, usize)> {
        let mut counts = std::collections::BTreeMap::new();
        if let Ok(entries) = self.entries.try_lock() {
            for entry in entries.values() {
                let state = entry.state.lock().unwrap();
                if !state.stopped {
                    let (total, detached) = counts.entry(entry.owner.key.clone()).or_insert((0, 0));
                    *total += 1;
                    *detached += usize::from(state.detached.is_some());
                }
            }
        }
        counts
    }

    pub fn end_request(&self, request: &str) {
        let entries = self.entries.lock().unwrap();
        for entry in entries.values() {
            let current = entry.state.lock().unwrap().request == request;
            if current {
                entry.stop("当前会话禁用终端");
            }
        }
    }
    pub fn revoke(&self, key: Option<&str>) {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, e| {
            if key.is_none_or(|k| e.owner.key == k) {
                e.stop("终端权限撤销");
                false
            } else {
                true
            }
        });
    }
    pub fn attach(
        &self,
        p: &Permit,
        addr: &mut Address,
        size: Size,
        last: u64,
    ) -> Result<(Arc<Entry>, u64, u64)> {
        ensure!(p.allowed(), "终端未授权");
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, e| !e.state.lock().unwrap().stopped);
        let fresh = addr.service_id.is_none();
        let entry = if let Some(k) = &addr.service_id {
            let e = entries.get(k).context("没有可恢复的会话")?;
            ensure!(
                e.owner.key == p.key
                    && e.owner.fingerprint == p.fingerprint
                    && e.login == crate::terminal_pty::identity()?,
                "无法恢复该会话"
            );
            e.clone()
        } else {
            ensure!(last == 0 && entries.len() < TAGS, "终端数量已达上限");
            let e = Entry::start(p.clone(), size)?;
            let k = id();
            addr.service_id = Some(k.clone());
            let weak = Arc::downgrade(&e);
            let app = p.app.clone();
            let key = addr.service_id.clone().unwrap();
            thread::Builder::new()
                .name("pty-watch".into())
                .spawn(move || {
                    let mut checked = Instant::now();
                    while let Some(e) = weak.upgrade() {
                        thread::sleep(Duration::from_millis(20));
                        let detached = {
                            let s = e.state.lock().unwrap();
                            if s.stopped {
                                break;
                            }
                            s.detached
                        };
                        let running = e.state.lock().unwrap().exit.is_none();
                        if running && e.poll().is_err() {
                            e.stop("终端退出状态异常");
                            break;
                        }
                        if detached.is_some() && e.state.lock().unwrap().exit.is_some() {
                            e.stop("终端进程已退出");
                            break;
                        }
                        if checked.elapsed() < Duration::from_secs(1) {
                            continue;
                        }
                        checked = Instant::now();
                        let reason = if !e.owner.trusted()
                            || crate::terminal_pty::identity().ok().as_ref() != Some(&e.login)
                        {
                            "终端授权或登录状态已变化"
                        } else if detached.is_some_and(|d| d.elapsed() >= IDLE) {
                            "终端空闲超时"
                        } else {
                            continue;
                        };
                        e.stop(reason);
                        break;
                    }
                    if let Some(app) = app.upgrade() {
                        app.terminals.entries.lock().unwrap().remove(&key);
                    }
                })?;
            entries.insert(k, e.clone());
            e
        };
        let mut s = entry.state.lock().unwrap();
        ensure!(
            !s.stopped && s.detached.is_some_and(|d| d.elapsed() < IDLE),
            "终端已被占用或过期"
        );
        let (start, data) = s.tail.snapshot(last)?;
        // Startup output is live. Only a resumed PTY has a replay phase.
        let live = if fresh { start } else { s.tail.end };
        s.pending = data;
        s.request = p.request.clone();
        s.generation += 1;
        s.detached = None;
        s.written = 0;
        s.consumed = start;
        s.last = now();
        addr.generation = s.generation;
        drop(s);
        drop(entries);
        p.audit(
            if fresh {
                "终端打开"
            } else {
                "终端恢复"
            },
            None,
        );
        Ok((entry, start, live))
    }
}
impl Drop for Registry {
    fn drop(&mut self) {
        self.revoke(None)
    }
}
