//! One optional extension per authenticated desktop session. Only the
//! existing WS writer owns Channel::seal. Direct traffic uses QUIC itself.
mod binding;
#[cfg(test)]
pub(crate) use binding::exporter;
mod scheduler;
#[cfg(test)]
mod tests;
mod wire;
use crate::fs_transfer::{self, Client, Policy};
use anyhow::{Context as _, Result, bail, ensure};
pub use scheduler::{Outbox, RATE, Stop};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;
pub use wire::{BLOCK, MAGIC, Packet};
type Ws = mpsc::Sender<Message>;
type Streams = (quinn::SendStream, quinn::RecvStream);

pub fn id() -> String {
    format!("{:032x}", rand::random::<u128>().max(1))
}
pub fn valid_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && s.bytes().any(|b| b != b'0')
}

pub struct Session {
    signals: mpsc::Sender<Value>,
    data: mpsc::Sender<Vec<u8>>,
    task: tokio::task::JoinHandle<Result<()>>,
    pub client: Client,
    pub terminal: crate::terminal::Client,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Session {
    #[cfg(test)]
    pub fn start(
        request: &str,
        link: &crate::mux::Link,
        ws: Ws,
        peer: &str,
        policy: Option<Policy>,
    ) -> Self {
        Self::with_terminal(request, link, ws, peer, policy, None, false)
    }
    pub fn with_terminal(
        request: &str,
        link: &crate::mux::Link,
        ws: Ws,
        peer: &str,
        policy: Option<Policy>,
        permit: Option<crate::terminal::Permit>,
        enabled: bool,
    ) -> Self {
        let terminal = crate::terminal::Client::default();
        let tc = terminal.clone();
        let (signals, sig) = mpsc::channel(8);
        let (data, mut relay) = mpsc::channel(32);
        let (mut publish, client) = fs_transfer::channel(peer);
        let mut n = binding::Negotiation {
            host: policy.is_some(),
            advanced: false,
            terminal: enabled
                && if policy.is_some() {
                    permit.as_ref().is_some_and(|p| p.trusted())
                } else {
                    true
                },
            request: request.into(),
            epoch: String::new(),
            ws: ws.clone(),
            signals: sig,
            ready: link.ready(),
            generation: 0,
            used: Default::default(),
            cached: None,
        };
        let link = link.clone();
        let task = tokio::spawn(async move {
            n.hello().await?;
            publish.advanced = n.advanced;
            let terms = crate::terminal::Channel {
                client: tc,
                permit,
                enabled: n.terminal,
            };
            let mut bucket = scheduler::Bucket::new(link);
            let mut ready = n.ready.clone();
            let mut generation = 0;
            loop {
                let ctx = n.context(false);
                let pair = tokio::select! {
                 r=serve(ctx,&ws,Some(&mut relay),None,policy.clone(),&publish,&mut bucket,&terms)=>return r,
                 r=n.open()=>r?,
                };
                generation += 1;
                let _ = ready.borrow_and_update();
                let ctx = n.context(true);
                // No data may migrate implicitly. Discard stale relay frames while
                // direct, without ever cancelling an in-progress QUIC read_exact.
                let discard = async { while relay.recv().await.is_some() {} };
                tokio::select! {
                 _=ready.changed()=>{},
                 _=discard=>return Ok(()),
                 _=serve(ctx,&ws,None,Some(pair),policy.clone(),&publish,&mut bucket,&terms)=>{},
                }
                if generation >= 1024 {
                    bail!("直连重试次数超限")
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        Self {
            signals,
            data,
            task,
            client,
            terminal,
        }
    }
    pub fn signal(&self, v: Value, via_quic: bool) {
        if !via_quic && v["type"] == "yl_ext" && v.to_string().len() <= 8192 {
            let _ = self.signals.try_send(v);
        }
    }
    pub fn receive(&self, b: &[u8]) {
        if b.len() > 32768 || self.data.try_send(b.to_vec()).is_err() {
            self.task.abort();
        }
    }
}

async fn serve(
    ctx: wire::Context,
    ws: &Ws,
    mut relay: Option<&mut mpsc::Receiver<Vec<u8>>>,
    streams: Option<Streams>,
    policy: Option<Policy>,
    publish: &fs_transfer::Publisher,
    bucket: &mut scheduler::Bucket,
    terms: &crate::terminal::Channel,
) -> Result<()> {
    let (tx, mut rx) = match streams {
        Some((t, r)) => (Some(t), Some(r)),
        None => (None, None),
    };
    let (out, queues) = scheduler::queues();
    let terminal = terms.start(ctx.direct, out.clone())?;
    let worker = fs_transfer::start(policy, out, ctx.generation, ctx.direct, publish)?;
    let read = async {
        let mut assembly = wire::Assembly::default();
        loop {
            let b = if let Some(s) = rx.as_mut() {
                wire::read(s).await?
            } else {
                relay
                    .as_mut()
                    .context("缺少传输通道")?
                    .recv()
                    .await
                    .context("中继已断开")?
            };
            if let Some(packet) = assembly.push(&ctx, &b)? {
                ensure!(!matches!(packet.kind(), "ExtBind" | "ExtBound"));
                if packet.kind().starts_with("Terminal") {
                    if let Some(t) = terminal.as_ref() {
                        t.receive(packet)
                    }
                } else {
                    worker.receive(packet)?;
                }
            }
        }
    };
    let reset = async {
        #[cfg(test)]
        worker.fault().await;
        #[cfg(not(test))]
        std::future::pending::<()>().await;
    };
    tokio::select! {
     _=reset=>bail!("扩展流复位"),
     r=read=>r,
     r=scheduler::pump(&ctx,queues,ws,tx,bucket)=>r,
    }
}
