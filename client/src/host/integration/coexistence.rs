//! X1. Real encrypted session, isolated PTYs, synthetic media only.
use super::*;
use crate::{
    fs_transfer::{Batch, Direction, Location},
    mux::Link,
};
use anyhow::{Result, ensure};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use tokio::time::timeout;

struct Media {
    link: Link,
    frames: mpsc::Sender<Message>,
    sound: mpsc::Sender<Message>,
}
static MEDIA: Mutex<Option<Media>> = Mutex::new(None);
static AUDIO: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
static FRAMES: Mutex<Option<Vec<Instant>>> = Mutex::new(None);
static REPLY: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) fn frame() {
    if let Some(times) = FRAMES.lock().unwrap().as_mut() {
        times.push(Instant::now());
    }
}
static PONG: AtomicU64 = AtomicU64::new(0);

pub(crate) fn register(link: Link, frames: mpsc::Sender<Message>, sound: mpsc::Sender<Message>) {
    *MEDIA.lock().unwrap() = Some(Media {
        link,
        frames,
        sound,
    });
}
pub(crate) fn audio(data: &[u8]) -> bool {
    if data.get(4..10) != Some(b"X1TEST") {
        return false;
    }
    AUDIO.lock().unwrap().push(Instant::now());
    true
}
pub(crate) fn pong(t: &Value) {
    if let Some(n) = t.as_i64().filter(|n| *n < 0) {
        PONG.store(n.unsigned_abs(), Relaxed);
        REPLY.notify_one();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local encrypted relay, 4 current-user PTYs and synthetic media"]
async fn mixed_load() -> Result<()> {
    timeout(
        Duration::from_secs(300),
        run_fixture(true, true, false, true, true),
    )
    .await?
}

struct Metrics {
    fps: f64,
    p95: u128,
}
fn percentile(samples: &mut [u128], pct: usize) -> u128 {
    samples.sort_unstable();
    samples[(samples.len() * pct).div_ceil(100) - 1]
}
async fn sample(
    media: &Media,
    viewer: &control::State,
    handle: &control::ConnHandle,
    span: Duration,
) -> Result<Metrics> {
    let mut ticks = tokio::time::interval(Duration::from_millis(16));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut audio = crate::audio::AUDIO_MAGIC.to_vec();
    audio.extend(b"X1TEST");
    audio.resize(330, 0);
    let mut delays = vec![];
    *FRAMES.lock().unwrap() = Some(Vec::new());
    let mut waits = vec![];
    let frame = || viewer.lock().unwrap().frame_gen;
    let first = frame();
    let start = Instant::now();
    AUDIO.lock().unwrap().clear();
    let mut sent = 0;
    while start.elapsed() < span {
        ticks.tick().await;
        sent += 1;
        let t = Instant::now();
        let seq = sent + first;
        media
            .frames
            .send(Message::binary(crate::host_protocol::build_frame(
                32,
                24,
                seq as u32,
                include_bytes!("../../testdata/sample.jpg"),
            )))
            .await?;
        media.sound.send(Message::binary(audio.clone())).await?;
        waits.push(t.elapsed().as_micros());
        let at = Instant::now();
        let nonce = PONG.load(Relaxed) + 1;
        handle.tx.send(control::Command::Json(
            json!({"type":"ping","t":-(nonce as i64)}).to_string(),
        ))?;
        timeout(Duration::from_secs(3), async {
            while PONG.load(Relaxed) != nonce {
                REPLY.notified().await;
            }
        })
        .await?;
        delays.push(at.elapsed().as_micros());
    }
    let elapsed = start.elapsed().as_secs_f64();
    let times = FRAMES.lock().unwrap().take().unwrap();
    let mut gaps: Vec<_> = times
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_micros())
        .collect();
    let count = times.len();
    wait(|| AUDIO.lock().unwrap().len() as u64 >= sent).await;
    let sounds = std::mem::take(&mut *AUDIO.lock().unwrap());
    let interruptions = sounds
        .windows(2)
        .filter(|p| p[1] - p[0] > Duration::from_millis(250))
        .count();
    ensure!(gaps.len() > 5 && sounds.len() as u64 == sent && interruptions == 0);
    let fps = count as f64 / elapsed;
    let p95 = percentile(&mut delays, 95);
    eprintln!(
        "X1 fps={fps:.2} frame_gap_p95_us={} ping_p50_us={} ping_p95_us={p95} audio={sent}/{sent} gaps_gt250ms={interruptions} media_queue_p95_us={}",
        percentile(&mut gaps, 95),
        percentile(&mut delays, 50),
        percentile(&mut waits, 95)
    );
    Ok(Metrics { fps, p95 })
}

pub(super) async fn run(
    dir: &Path,
    state: &Arc<HostState>,
    viewer: &control::State,
    handle: &control::ConnHandle,
    direct: bool,
) -> Result<()> {
    let media = MEDIA.lock().unwrap().take().unwrap();
    let key = format!("{} · 987654321", state.config_snapshot().server);
    let host = dir.join("remote");
    let local = dir.join("local");
    fs::create_dir(&host)?;
    fs::create_dir(&local)?;
    let fp = state.history.pins()[&key].clone();
    state
        .history
        .set_folders(&key, &fp, vec![crate::transfer::approved_root(&host)?])?;
    let (files, pty, link) = {
        let s = viewer.lock().unwrap();
        (
            s.file_backend.clone().unwrap(),
            s.terminal.clone().unwrap(),
            s.link.clone(),
        )
    };
    let switch = std::env::var_os("YUANLIAN_TEST_SWITCH").is_some();
    ensure!(!switch || direct);
    let paths: &[bool] = if switch {
        &[true, false, true]
    } else if direct {
        &[true]
    } else {
        &[false]
    };
    let long = std::env::var_os("YUANLIAN_TEST_MINUTE").is_some();
    let span = Duration::from_secs(if long { 60 / paths.len() as u64 } else { 2 });
    let mut baseline = Vec::new();
    let mut passed = true;
    for loaded in [false, true] {
        let mut suspended = None;
        for (index, &p2p) in paths.iter().enumerate() {
            let now = Instant::now();
            if index == 1 {
                suspended = Some((
                    media.link.suspend_path(),
                    link.as_ref().unwrap().suspend_path(),
                ));
            } else if let Some((resume_h, resume_c)) = suspended.take() {
                resume_h();
                resume_c();
            }
            wait(|| files.direct() == Some(p2p) && pty.direct() == Some(p2p)).await;
            ensure!(viewer.lock().unwrap().cipher.is_some() && media.link.live() == p2p);
            eprintln!(
                "X1 phase={index} loaded={loaded} direct={p2p} ready_ms={}",
                now.elapsed().as_millis()
            );
            if !loaded {
                baseline.push(sample(&media, viewer, handle, span).await?);
                continue;
            }
            let tabs = terminal::tabs(&pty).await?;
            let root = Location {
                root_id: files.list(Location::default()).await?[0].root_id.clone(),
                components: vec![],
            };
            let n = if p2p { 1048576 } else { 262144 };
            let mut data = vec![17; n];
            let marker = b"yl-x1-synthetic-data";
            data[..marker.len()].copy_from_slice(marker);
            let transfer = |direction, name: &'static str, src: &Path, dst: &Path| {
                let src = src.join(name);
                let dst = dst.join(name);
                let spec = Batch {
                    direction,
                    local: local.clone(),
                    remote: root.clone(),
                    selection: vec![name.into()],
                    key: crate::session_ext::id(),
                };
                let files = &files;
                let data = &data;
                async move {
                    fs::write(src, data)?;
                    let start = Instant::now();
                    let mut bytes = 0;
                    while start.elapsed() < span {
                        let mut job = spec.clone();
                        job.key = crate::session_ext::id();
                        let mut ticket = files.submit(job)?;
                        if !p2p {
                            wait(|| ticket.progress().relay).await;
                            ticket.allow_relay()?;
                        }
                        let p = ticket.wait().await?;
                        ensure!(p.bytes == n as u64 && fs::read(&dst)? == *data);
                        fs::remove_file(&dst)?;
                        bytes += p.bytes;
                    }
                    let seconds = start.elapsed().as_secs_f64();
                    eprintln!(
                        "X1 {name} bytes={bytes} KiB/s={:.1}",
                        bytes as f64 / 1024.0 / seconds
                    );
                    ensure!(bytes > 0);
                    if !p2p {
                        ensure!(bytes as f64 <= seconds * 524288.0 + 16384.0);
                    }
                    Ok::<_, anyhow::Error>(())
                }
            };
            let (m, _, _, _) = tokio::try_join!(
                sample(&media, viewer, handle, span),
                transfer(Direction::Upload, "x1-upload.zip", &local, &host),
                transfer(Direction::Download, "x1-download.zip", &host, &local),
                async {
                    let start = Instant::now();
                    let mut rounds = 0;
                    while start.elapsed() < span {
                        terminal::load(&pty, &tabs).await?;
                        rounds += 1;
                    }
                    eprintln!("X1 tabs={} rounds={rounds}", tabs.len());
                    ensure!(rounds > 0);
                    Ok::<_, anyhow::Error>(())
                }
            )?;
            terminal::finish(&pty, &tabs).await?;
            let b = &baseline[index];
            let drop = 100.0 * (1.0 - m.fps / b.fps);
            let delta = m.p95 as i64 - b.p95 as i64;
            eprintln!("X1 phase={index} fps_drop_pct={drop:.2} ping_delta_us={delta}");
            passed &= drop <= 10.0 && delta <= 20000;
        }
    }
    ensure!(!long || passed, "X1 稳态性能超出预算");
    Ok(())
}
