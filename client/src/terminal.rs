//! Native terminal backend. A route owns only an attachment. The host's
//! registry owns PTYs. Nothing here listens on a socket or accepts commands
//! outside an authenticated extension.
mod client;
mod flow;
mod registry;
mod replay;
mod server;
#[cfg(test)]
mod tests;
pub(crate) mod wire;
use crate::session_ext::{Outbox, Packet, Stop, id, valid_id};
use crate::terminal_pty::Size;
use anyhow::{Context, Result, bail, ensure};
pub use client::Client;
use flow::*;
pub use registry::{Permit, Registry};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};
use wire::*;

pub struct Channel {
    pub client: Client,
    pub permit: Option<Permit>,
    pub enabled: bool,
}
pub struct Route {
    packets: mpsc::SyncSender<Packet>,
    stop: Stop,
}
impl Drop for Route {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Route {
    pub fn receive(&self, p: Packet) {
        if self.packets.try_send(p).is_err() {
            self.stop.store(true, Ordering::Release);
        }
    }
}
impl Channel {
    pub fn start(&self, direct: bool, out: Arc<Outbox>) -> Result<Option<Route>> {
        if !self.enabled {
            return Ok(None);
        }
        let (packets, rx) = mpsc::sync_channel(128);
        let stop = Stop::default();
        let flag = stop.clone();
        let limit = if direct { 16384 } else { 4096 };
        let mut host = self
            .permit
            .clone()
            .map(|p| server::Server::new(p, out.clone(), stop.clone(), limit));
        let mut viewer = host
            .is_none()
            .then(|| self.client.connect(out, stop.clone(), limit));
        std::thread::Builder::new()
            .name("terminal-route".into())
            .spawn(move || {
                while !flag.load(Ordering::Acquire) {
                    let packet = match rx.recv_timeout(Duration::from_millis(3)) {
                        Ok(p) => match wire::decode(p, limit) {
                            Ok(v) => Some(v),
                            Err(_) => break,
                        },
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(_) => None,
                    };
                    let result = if let Some(h) = host.as_mut() {
                        h.step(packet)
                    } else {
                        viewer.as_mut().unwrap().step(packet)
                    };
                    if result.is_err() {
                        break;
                    }
                }
                flag.store(true, Ordering::Release);
            })?;
        Ok(Some(Route { packets, stop }))
    }
}
