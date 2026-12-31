use super::*;
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, Write},
};
const WINDOW: u64 = 4 * BLOCK as u64;
const LIMIT: u64 = 8 * 1024 * 1024 * 1024;
struct FilePlan {
    dir: Directory,
    name: String,
    root: PathBuf,
    sender: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    kind: String,
    direction: Direction,
    source: Value,
    target: Value,
    request_nonce: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    kind: String,
    manifest_id: String,
    items: [Item; 1],
    total_bytes: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    file_index: u32,
    name: String,
    size: u64,
    mtime: u64,
}
fn digest(b: &[u8]) -> String {
    HEXLOWER.encode(&Sha256::digest(b))
}
pub(super) fn validate_block(p: &Packet, offset: u64, n: u64, until: u64) -> Result<()> {
    ensure!(
        n > 0
            && n <= BLOCK as u64
            && offset.checked_add(n).is_some_and(|end| end <= until)
            && p.bytes.len() as u64 == n
            && p.body
                == json!({"kind":"TransferBlock","block_id":offset/BLOCK as u64,"offset":offset,"raw_len":n,"wire_len":n,"compressed":false,"block_sha256":digest(&p.bytes)}),
        "文件块偏移或摘要不符"
    );
    Ok(())
}
impl Backend {
    pub(super) fn request(&self, d: Direction, local: PathBuf, remote: Location) -> Result<()> {
        let (dir, name) = Directory::local(&local)?;
        let upload = d == Direction::Upload;
        if upload {
            dir.source(&name)?;
        } else {
            dir.check_target(&name)?;
        }
        let nonce = id();
        let (source, target) = if upload {
            (json!(id()), json!(remote))
        } else {
            (json!(remote), json!(id()))
        };
        self.send("",ALL,json!({"kind":"TransferRequest","request_nonce":nonce,"direction":d,"source":source,"target":target}))?;
        let p = self.recv("", "TransferRequested", ALL)?;
        ensure!(
            p.body["request_nonce"] == nonce && p.body["accepted"] == true && valid_id(&p.job),
            "对方未批准文件任务"
        );
        self.run_job(
            &p.job,
            FilePlan {
                dir,
                name,
                root: local,
                sender: upload,
            },
        )
    }
    pub(super) fn accept(&mut self, v: Value) -> Result<()> {
        let req: Request = serde_json::from_value(v.clone())?;
        let nonce = req.request_nonce;
        ensure!(req.kind == "TransferRequest" && valid_id(&nonce));
        let reply = json!({"kind":"TransferRequested","request_nonce":nonce,"accepted":true});
        let requests = self.nonce_cache.lock().unwrap();
        if let Some((old, job)) = requests.get(&nonce) {
            ensure!(*old == v);
            return self.send(job, ALL, reply);
        }
        ensure!(requests.len() < 4096 && v.to_string().len() <= 8192);
        drop(requests);
        let sender = req.direction == Direction::Download;
        ensure!(
            if sender {
                self.access().send
            } else {
                self.access().receive
            },
            "DENIED"
        );
        let (remote, reference) = if sender {
            (req.source, req.target)
        } else {
            (req.target, req.source)
        };
        ensure!(valid_id(reference.as_str().unwrap_or("")));
        let mut loc: Location = serde_json::from_value(remote)?;
        let root = self.root(&loc)?;
        let name = loc.components.pop().context("需要普通文件")?;
        let dir = Directory::open(&root, &loc.components)?;
        if sender {
            dir.source(&name)?;
        } else {
            dir.check_target(&name)?;
        }
        let job = id();
        self.nonce_cache
            .lock()
            .unwrap()
            .insert(nonce, (v, job.clone()));
        self.send(&job, ALL, reply)?;
        self.run_job(
            &job,
            FilePlan {
                dir,
                name,
                root,
                sender,
            },
        )
    }
    fn run_job(&self, job: &str, plan: FilePlan) -> Result<()> {
        self.port.active.lock().unwrap().job = job.into();
        let (manifest, size, mut source) = if plan.sender {
            let file = plan.dir.source(&plan.name)?;
            let size = file.metadata()?.len();
            ensure!(size <= LIMIT, "超出单文件大小限制");
            let manifest = id();
            self.send(job,ALL,json!({"kind":"TransferOffer","manifest_id":manifest,"items":[{"file_index":0,"name":plan.name,"size":size,"mtime":storage::modified(&file)?}],"total_bytes":size}))?;
            (manifest, size, Some(file))
        } else {
            let offer: Offer = serde_json::from_value(self.recv(job, "TransferOffer", ALL)?.body)?;
            let [item] = offer.items;
            ensure!(
                offer.kind == "TransferOffer"
                    && valid_id(&offer.manifest_id)
                    && item.file_index == 0
                    && storage::name(&item.name)
                    && item.size <= LIMIT
                    && item.size == offer.total_bytes
                    && item.mtime <= i64::MAX as u64,
                "非法文件清单"
            );
            (offer.manifest_id, item.size, None)
        };
        let accept = json!({"kind":"TransferAccept","manifest_id":manifest,"decision_rev":1,"items":[{"file_index":0,"action":"accept"}]});
        if plan.sender {
            ensure!(self.recv(job, "TransferAccept", 0)?.body == accept)
        } else {
            self.send(job, 0, accept)?
        }
        self.route(job, &manifest)?;
        self.check_access(&plan.root, plan.sender)?;
        if let Some(f) = source.as_mut() {
            self.upload(job, &manifest, size, &plan, f)?;
        } else {
            self.download(job, &manifest, size, &plan)?;
        }
        self.done(job,ALL,json!({"kind":"TransferDone","scope":"job","size":size,"counts":{"files":1,"dirs":0,"skipped":0,"failed":0,"cancelled":0}}),plan.sender)
    }
    pub(super) fn route(&self, job: &str, manifest: &str) -> Result<()> {
        let relay = !self.port.direct;
        let viewer = self.policy.is_none();
        ensure!(!relay || self.access().relay, "RELAY_DENIED");
        let mut route = json!({"kind":"TransferRoute","manifest_id":manifest,"route_generation":self.generation,"path":if relay{"relay"}else{"direct"},"rate_limit":if relay{RATE}else{0}});
        if viewer {
            if relay {
                *self.port.waiting.lock().unwrap() = Some((job.into(), false));
                self.control.info.lock().unwrap().relay = true;
                loop {
                    self.check()?;
                    if self.control.relay.load(Ordering::Acquire) {
                        break;
                    }
                    if self
                        .port
                        .waiting
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|x| x.1)
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                *self.port.waiting.lock().unwrap() = None;
                self.control.info.lock().unwrap().relay = false;
                route["consent_id"] = json!(id());
            }
            self.send(job, ALL, route.clone())?;
        } else {
            let p = self.recv(job, "TransferRoute", ALL)?;
            if relay {
                ensure!(valid_id(p.body["consent_id"].as_str().unwrap_or("")));
                route["consent_id"] = p.body["consent_id"].clone();
            }
            ensure!(p.body == route, "路径授权不匹配");
        }
        route["kind"] = json!("TransferRouteResult");
        route["accepted"] = json!(true);
        if viewer {
            ensure!(
                self.recv(job, "TransferRouteResult", ALL)?.body == route,
                "文件路径未确认"
            );
            Ok(())
        } else {
            self.send(job, ALL, route)
        }
    }
    pub(super) fn done(&self, job: &str, index: u32, mut body: Value, sender: bool) -> Result<()> {
        let (finish, ack) = if index == ALL {
            ("job_done", "job_ack")
        } else {
            ("finish", "committed")
        };
        for (send, phase) in [(sender, finish), (!sender, ack)] {
            body["phase"] = json!(phase);
            if send {
                self.send(job, index, body.clone())?
            } else {
                ensure!(
                    self.recv(job, "TransferDone", index)?.body == body,
                    "文件大小或摘要不匹配"
                );
            }
        }
        Ok(())
    }
    fn upload(
        &self,
        job: &str,
        manifest: &str,
        size: u64,
        plan: &FilePlan,
        file: &mut File,
    ) -> Result<()> {
        let (mut offset, mut until) = (0u64, 0u64);
        let mut hash = Sha256::new();
        while offset < size {
            let end = (offset + BLOCK as u64).min(size);
            while until < end {
                let c = self.recv(job, "TransferCredit", 0)?.body;
                let bound = c["send_until"].as_u64().context("无效额度")?;
                ensure!(
                    c["manifest_id"] == manifest
                        && c["route_generation"] == self.generation
                        && bound >= until
                        && bound <= size
                        && bound <= offset + WINDOW
                );
                until = bound;
            }
            let mut bytes = vec![0; (end - offset) as usize];
            self.check_access(&plan.root, plan.sender)?;
            file.read_exact(&mut bytes)?;
            self.check()?;
            hash.update(&bytes);
            let mut p = Packet::new(
                job,
                0,
                json!({"kind":"TransferBlock","block_id":offset/BLOCK as u64,"offset":offset,"raw_len":bytes.len(),"wire_len":bytes.len(),"compressed":false,"block_sha256":digest(&bytes)}),
            );
            p.bytes = bytes;
            self.out.send(p, &self.port.active.lock().unwrap().stop)?;
            offset = end;
        }
        self.check_access(&plan.root, plan.sender)?;
        ensure!(file.metadata()?.len() == size, "源文件已变化");
        self.done(job,0,json!({"kind":"TransferDone","scope":"file","size":size,"sha256":HEXLOWER.encode(&hash.finalize())}),true)
    }
    fn download(&self, job: &str, manifest: &str, size: u64, plan: &FilePlan) -> Result<()> {
        let mut dest = plan.dir.stage(&plan.name)?;
        let (mut offset, mut until) = (0u64, 0u64);
        while offset < size {
            self.check_access(&plan.root, plan.sender)?;
            if until < size {
                until = (offset + WINDOW).min(size);
                self.send(job,0,json!({"kind":"TransferCredit","manifest_id":manifest,"route_generation":self.generation,"send_until":until}))?;
            }
            let p = self.recv(job, "TransferBlock", 0)?;
            let n = (size - offset).min(BLOCK as u64);
            validate_block(&p, offset, n, until)?;
            self.check_access(&plan.root, plan.sender)?;
            dest.file.write_all(&p.bytes)?;
            offset += n;
        }
        let mut finish = self.recv(job, "TransferDone", 0)?.body;
        dest.file.sync_all()?;
        dest.file.rewind()?;
        let mut hash = Sha256::new();
        let mut buf = vec![0; BLOCK];
        loop {
            self.check_access(&plan.root, plan.sender)?;
            let n = dest.file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        ensure!(
            dest.file.metadata()?.len() == size
                && finish
                    == json!({"kind":"TransferDone","scope":"file","phase":"finish","size":size,"sha256":HEXLOWER.encode(&hash.finalize())}),
            "文件校验失败"
        );
        self.check_access(&plan.root, plan.sender)?;
        {
            let mut a = self.port.active.lock().unwrap();
            ensure!(!a.stop.load(Ordering::Acquire), "已取消");
            // Linearization point: cancellation before this wins. Never hold
            // the reader's mutex during a potentially blocking filesystem call.
            a.committing = true;
        }
        let commit = dest.commit();
        {
            let mut a = self.port.active.lock().unwrap();
            a.committing = false;
            a.committed = commit.is_ok();
        }
        commit?;
        finish["phase"] = json!("committed");
        self.send(job, 0, finish)
    }
}
