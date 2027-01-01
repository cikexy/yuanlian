//! Reliable substreams on the authenticated desktop QUIC connection.
//! Keep clipboard and input ordered so a paste never overtakes its contents.
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

const INPUT: usize = 0;
const AUDIO: usize = 1;
const FILE: usize = 2;
const FRAME: usize = 3; // JPEG / compatibility video; native video owns stream zero
const LIMIT: [usize; 4] = [
    crate::clipboard::MAX_IMAGE_FRAME_BYTES,
    256 * 1024,
    2 * 1024 * 1024,
    34 * 1024 * 1024,
];
const DEPTH: [usize; 4] = [64, 6, 12, 2];
const PRIORITY: [i32; 4] = [4, 3, -2, 0];

type Queues = [mpsc::Sender<Message>; 4];
#[derive(Clone, Debug)]
pub struct Link {
    // The session owns this Link. Only the selected, authenticated connection
    // can publish readiness, after stream zero and all four tag exchanges.
    ready: watch::Sender<Option<quinn::Connection>>,
    lanes: watch::Sender<Option<Queues>>,
    inbox: mpsc::Sender<Message>,
}

impl Link {
    pub fn new() -> (Self, mpsc::Receiver<Message>) {
        let (inbox, rx) = mpsc::channel(16);
        (
            Self {
                ready: watch::Sender::new(None),
                lanes: watch::Sender::new(None),
                inbox,
            },
            rx,
        )
    }
    pub fn ready(&self) -> watch::Receiver<Option<quinn::Connection>> {
        self.ready.subscribe()
    }
    // Temporarily withdraw the test path without changing the WS session.
    #[cfg(test)]
    pub(crate) fn suspend_path(&self) -> impl FnOnce() + use<> {
        let link = self.clone();
        let ready = self.ready.send_replace(None).expect("QUIC ready");
        let lanes = self.lanes.send_replace(None).expect("QUIC lanes");
        move || {
            assert!(ready.close_reason().is_none());
            link.lanes.send_replace(Some(lanes));
            link.ready.send_replace(Some(ready));
        }
    }
    pub fn desktop_busy(&self) -> bool {
        self.lanes.borrow().as_ref().is_some_and(|queues| {
            [INPUT, AUDIO, FRAME].iter().any(|&i| queues[i].capacity() <= DEPTH[i] / 2)
        })
    }
    pub fn live(&self) -> bool {
        self.lanes.borrow().is_some() && !self.inbox.is_closed()
    }
    pub fn preview(&self, data: Vec<u8>) {
        if let Some(q) = self.lanes.borrow().as_ref() {
            let _ = q[FRAME].try_send(Message::binary(data));
        }
    }
    pub fn voice(&self, data: Vec<u8>) {
        if let Some(q) = self.lanes.borrow().as_ref() {
            let _ = q[AUDIO].try_send(Message::binary(data));
        }
    }
    // No relay writer for file offers, acknowledgements or chunks.
    pub fn file(&self, msg: Message) -> bool {
        self.live()
            && self
                .lanes
                .borrow()
                .as_ref()
                .is_some_and(|q| q[FILE].try_send(msg).is_ok())
    }
    pub async fn route(&self, msg: Message) -> Option<Message> {
        let lane = classify(&msg);
        if lane == FILE {
            return None;
        }
        let Some(tx) = self.lanes.borrow().as_ref().map(|q| q[lane].clone()) else {
            return Some(msg);
        };
        // Independent JPEG frames can be dropped under pressure. Never
        // stall the audio/control pump behind a queue of obsolete previews.
        if lane == AUDIO
            || matches!(&msg,Message::Binary(b) if b.starts_with(crate::host_protocol::FRAME_MAGIC))
        {
            let _ = tx.try_send(msg);
            return None;
        }
        tx.send(msg).await.err().map(|e| e.0)
    }

    pub async fn run(&self, connection: quinn::Connection, host: bool) -> Result<()> {
        let mut pipes = FuturesUnordered::new();
        let mut queues = Vec::new();
        let mut streams = Vec::new();
        // The viewer opens all streams in order. An old peer only permits stream
        // zero, so this waits harmlessly alongside its existing video channel.
        for lane in 0..4 {
            let (mut tx, rx) = if host {
                connection.accept_bi().await?
            } else {
                connection.open_bi().await?
            };
            tx.set_priority(PRIORITY[lane])?;
            let header = [b'Y', b'L', 1, lane as u8];
            if !host {
                tx.write_all(&header).await?;
            }
            streams.push((tx, rx, header));
        }
        // Send all four tags before waiting for the first echo (one RTT).
        for (lane, (mut tx, mut rx, header)) in streams.into_iter().enumerate() {
            let mut tag = [0; 4];
            rx.read_exact(&mut tag).await?;
            ensure!(tag == header, "unexpected substream");
            if host {
                tx.write_all(&header).await?;
            }
            let (sender, receiver) = mpsc::channel(DEPTH[lane]);
            queues.push(sender);
            pipes.push(pipe(lane, tx, rx, receiver, self.inbox.clone()));
        }
        // Reserve a slot so key releases are queued after the last direct
        // input even on a saturated connection. Close is a local event only.
        let release = if host {
            Some(self.inbox.reserve().await?)
        } else {
            None
        };
        struct Reset<'a>(
            &'a Link,
            quinn::Connection,
            Option<mpsc::Permit<'a, Message>>,
        );
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.ready.send_replace(None);
                self.0.lanes.send_replace(None);
                if let Some(permit) = self.2.take() {
                    permit.send(Message::Close(None));
                }
                self.1.close(0u8.into(), b"session ended");
            }
        }
        // The winner is published atomically even if two upgrade paths race.
        ensure!(self.lanes.send_if_modified(|active| {
            if active.is_some() { return false; }
            *active = Some(queues.try_into().unwrap());
            true
        }));
        let _reset = Reset(self, connection.clone(), release);
        self.ready.send_replace(Some(connection.clone()));
        tokio::select! {
            Some(result)=pipes.next()=>result,
            _=connection.closed()=>bail!("QUIC closed"),
            _=self.inbox.closed()=>bail!("session closed"),
        }
    }
}

fn classify(msg: &Message) -> usize {
    match msg {
        Message::Binary(b)
            if b.starts_with(crate::audio::AUDIO_MAGIC)
                || b.starts_with(crate::audio::MIC_MAGIC) =>
        {
            AUDIO
        }
        Message::Binary(b) if b.starts_with(crate::transfer::MAGIC) => FILE,
        Message::Binary(b) if !b.starts_with(crate::clipboard::IMAGE_MAGIC) => FRAME,
        Message::Text(t)
            if t.contains("\"file\"")
                && serde_json::from_str::<serde_json::Value>(t)
                    .is_ok_and(|v| v["type"] == "file") =>
        {
            FILE
        }
        _ => INPUT,
    }
}

async fn pipe(
    lane: usize,
    mut tx: quinn::SendStream,
    mut rx: quinn::RecvStream,
    mut outgoing: mpsc::Receiver<Message>,
    inbox: mpsc::Sender<Message>,
) -> Result<()> {
    let send = async {
        while let Some(msg) = outgoing.recv().await {
            ensure!(msg.len() <= LIMIT[lane]);
            let mut header = [0; 5];
            header[0] = msg.is_binary() as u8;
            header[1..].copy_from_slice(&(msg.len() as u32).to_be_bytes());
            tokio::time::timeout(Duration::from_secs(8), async {
                tx.write_all(&header).await?;
                tx.write_all(&msg.into_data()).await
            })
            .await??;
        }
        Ok::<_, anyhow::Error>(())
    };
    let read = async {
        loop {
            let mut header = [0; 5];
            rx.read_exact(&mut header).await?;
            let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            ensure!(header[0] <= 1 && (1..=LIMIT[lane]).contains(&len));
            let mut data = vec![0; len];
            tokio::time::timeout(Duration::from_secs(10), rx.read_exact(&mut data)).await??;
            let msg = if header[0] == 1 {
                Message::binary(data)
            } else {
                Message::text(String::from_utf8(data)?)
            };
            ensure!(classify(&msg) == lane);
            inbox.send(msg).await?;
        }
    };
    tokio::select! {r=send=>r,r=read=>r}
}
