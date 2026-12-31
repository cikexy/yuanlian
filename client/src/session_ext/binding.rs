use super::*;
use data_encoding::HEXLOWER;
use std::collections::HashSet;

const WAIT: Duration = Duration::from_secs(5);
const FEATURES: [&str; 3] = ["fs_base_v2", "relay_blocks_v1", "direct_ext_v1"];
const EXTRA: [&str; 4] = ["fs_batch_v2", "fs_ops_v2", "fs_resume_v2", "zstd_block_v1"];
pub const LABEL: &[u8] = b"EXPORTER-Channel-Binding";
pub fn exporter(conn: &quinn::Connection) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    conn.export_keying_material(&mut out, LABEL, b"")
        .map_err(|_| anyhow::anyhow!("无法绑定当前直连"))?;
    Ok(out)
}
pub(super) fn matches_binding(value: &Value, expected: &[u8; 32]) -> bool {
    let Some(s) = value.as_str().filter(|s| s.len() == 64) else {
        return false;
    };
    let Ok(b) = HEXLOWER.decode(s.as_bytes()) else {
        return false;
    };
    #[allow(deprecated)]
    ring::constant_time::verify_slices_are_equal(&b, expected).is_ok()
}

// This state belongs to exactly one approved Channel and its pinned peer.
// Never move a ticket to another WS session, even on relay failover.
pub struct Negotiation {
    pub host: bool,
    pub advanced: bool,
    pub terminal: bool,
    pub request: String,
    pub epoch: String,
    pub ws: Ws,
    pub signals: mpsc::Receiver<Value>,
    pub ready: watch::Receiver<Option<quinn::Connection>>,
    pub generation: u64,
    pub used: HashSet<String>,
    pub cached: Option<(Value, Value)>,
}
impl Negotiation {
    async fn send(&self, mut v: Value) -> Result<()> {
        v["type"] = json!("yl_ext");
        v["request_id"] = json!(self.request);
        self.ws.send(Message::text(v.to_string())).await?;
        Ok(())
    }
    async fn next(&mut self) -> Result<Value> {
        while let Some(v) = self.signals.recv().await {
            if v["request_id"] != self.request {
                continue;
            }
            if let Some((hello, reply)) = &self.cached
                && v == *hello
            {
                self.send(reply.clone()).await?;
                continue;
            }
            return Ok(v);
        }
        bail!("会话已结束")
    }
    pub async fn hello(&mut self) -> Result<()> {
        let limits = json!({"block":wire::BLOCK,"relay_fragment":4096,"direct_fragment":16384});
        if self.host {
            let v = self.next().await?;
            ensure!(
                v["kind"] == "ExtHello" && valid_id(v["hello_id"].as_str().unwrap_or_default())
            );
            ensure!(
                v["versions"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(1)))
                    && v["limits"] == limits
                    && v["features"]
                        .as_array()
                        .is_some_and(|a| FEATURES.iter().all(|f| a.contains(&json!(f))))
            );
            self.epoch = id();
            self.advanced = v["optional"] == json!(EXTRA);
            let selected = if self.advanced {
                [FEATURES.as_slice(), EXTRA.as_slice()].concat()
            } else {
                FEATURES.to_vec()
            };
            self.terminal &= self.advanced && v["pty_v1"] == true;
            let reply = json!({"kind":"ExtReady","pty_v1":self.terminal,"hello_id":v["hello_id"],"epoch":self.epoch,"selected":selected,"limits":limits,"permissions":"granted_roots_only"});
            self.send(reply.clone()).await?;
            self.cached = Some((v, reply));
            return Ok(());
        }
        let hello = json!({"kind":"ExtHello","pty_v1":self.terminal,"hello_id":id(),"versions":[1],"features":FEATURES,"limits":limits,"optional":EXTRA,"compression":["zstd"]});
        for _ in 0..2 {
            self.send(hello.clone()).await?;
            let reply = timeout(WAIT, async {
                loop {
                    let v = self.next().await?;
                    if v["kind"] == "ExtReady" && v["hello_id"] == hello["hello_id"] {
                        return Ok::<_, anyhow::Error>(v);
                    }
                }
            })
            .await;
            if let Ok(r) = reply {
                let r = r?;
                self.advanced =
                    r["selected"] == json!([FEATURES.as_slice(), EXTRA.as_slice()].concat());
                ensure!(
                    (self.advanced || r["selected"] == json!(FEATURES)) && r["limits"] == limits
                );
                self.terminal &= self.advanced && r["pty_v1"] == true;
                self.epoch = r["epoch"].as_str().unwrap_or_default().into();
                ensure!(valid_id(&self.epoch));
                return Ok(());
            }
        }
        bail!("对方未启用新版文件传输")
    }
    pub fn context(&self, direct: bool) -> wire::Context {
        wire::Context {
            request: self.request.clone(),
            epoch: self.epoch.clone(),
            generation: if direct { self.generation } else { 0 },
            direct,
        }
    }
    async fn handshake(&mut self, conn: &quinn::Connection, v: Option<Value>) -> Result<Streams> {
        let binding = exporter(conn)?;
        let open = if let Some(v) = v {
            let open = v["open_id"].as_str().context("缺少开流标识")?.to_owned();
            let next_generation = v["generation"].as_u64().context("缺少代次")?;
            ensure!(
                v["epoch"] == self.epoch
                    && v["role"] == "C"
                    && next_generation > self.generation
                    && valid_id(&open)
                    && matches_binding(&v["connection_binding"], &binding)
            );
            ensure!(self.used.len() < 1024 && self.used.insert(open.clone()));
            self.generation = next_generation;
            open
        } else {
            self.generation = self.generation.checked_add(1).context("代次溢出")?;
            id()
        };
        let role = if self.host { "H" } else { "C" };
        self.send(json!({"kind":if self.host{"ExtPrepared"}else{"ExtPrepare"},"connection_binding":HEXLOWER.encode(&binding),"role":role,"epoch":self.epoch,"generation":self.generation,"open_id":open})).await?;
        let (mut tx, mut rx) = if self.host {
            conn.accept_bi().await?
        } else {
            loop {
                let r = self.next().await?;
                if r["kind"] != "ExtPrepared" || r["open_id"] != open {
                    continue;
                }
                ensure!(
                    r["role"] == "H"
                        && r["epoch"] == self.epoch
                        && r["generation"] == self.generation
                        && matches_binding(&r["connection_binding"], &binding)
                );
                break;
            }
            conn.open_bi().await?
        };
        tx.set_priority(-3)?;
        let c = self.context(true);
        let bind = |host: bool| json!({"kind":if host{"ExtBound"}else{"ExtBind"},"epoch":self.epoch,"open_id":open,"generation":self.generation,"role":if host{"H"}else{"C"}});
        let mut frames = wire::Frames::new(&c, wire::Packet::new("", u32::MAX, bind(self.host)))?;
        let (b, _) = frames.next()?;
        ensure!(frames.done());
        if !self.host {
            wire::write(&mut tx, &b).await?;
        }
        let incoming = wire::read(&mut rx).await?;
        let p = wire::Assembly::default()
            .push(&c, &incoming)?
            .context("缺少绑定")?;
        ensure!(p.job.is_empty() && p.index == u32::MAX && p.body == bind(!self.host));
        if self.host {
            wire::write(&mut tx, &b).await?;
        }
        Ok((tx, rx))
    }
    pub async fn open(&mut self) -> Result<Streams> {
        loop {
            let v = if self.host {
                let v = self.next().await?;
                if v["kind"] != "ExtPrepare" {
                    continue;
                }
                Some(v)
            } else {
                None
            };
            if !self.host {
                let _current = self.ready.wait_for(Option::is_some).await?;
            }
            let mut ready = self.ready.clone();
            let attempt = async {
                // Ready uses watch's local revision as conn_gen. Any down or
                // replacement invalidates both the pending record and both halves.
                let conn = ready.wait_for(Option::is_some).await?.clone().unwrap();
                tokio::select! {biased;_=ready.changed()=>bail!("连接已更换"),r=self.handshake(&conn,v)=>r}
            };
            if let Ok(Ok(pair)) = timeout(WAIT, attempt).await {
                return Ok(pair);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
}
