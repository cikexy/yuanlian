//! First five streams use the real QUIC fixture. Exercise the extension
//! after mux is live. The full authenticated WS path is covered by files.
use super::*;
use crate::{
    fs_transfer::{Direction, Location},
    session_ext::{Session, exporter},
};
use anyhow::{Result, ensure};
use std::fs;
use tokio::time::timeout;

async fn sample(
    a: &quinn::Connection,
    b: &quinn::Connection,
    tx: &mut quinn::SendStream,
    rx: &mut quinn::RecvStream,
    datagram: bool,
    link: &crate::mux::Link,
    inbox: &mut mpsc::Receiver<Message>,
    host: &crate::mux::Link,
    echo: &mut mpsc::Receiver<Message>,
) -> Result<()> {
    let mut ticker = tokio::time::interval(Duration::from_millis(16));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut latency = Vec::new();
    let mut frames = 0;
    let mut audio = 0;
    let start = Instant::now();
    let long = std::env::var_os("YUANLIAN_TEST_MINUTE").is_some();
    for j in 0.. {
        if if long {
            start.elapsed() >= Duration::from_secs(60)
        } else {
            j >= 45
        } {
            break;
        }
        let i = j as u8;
        ticker.tick().await;
        let t = Instant::now();
        let input = async {
            let msg = Message::text(format!("key-{i}"));
            ensure!(link.route(msg.clone()).await.is_none());
            ensure!(inbox.recv().await == Some(msg.clone()));
            ensure!(host.route(msg.clone()).await.is_none());
            let mut sound = crate::audio::AUDIO_MAGIC.to_vec();
            sound.extend([i; 320]);
            host.voice(sound.clone());
            let mut key = false;
            for _ in 0..2 {
                match echo.recv().await {
                    Some(Message::Binary(b)) if b.as_ref() == sound => audio += 1,
                    Some(event) if event == msg => key = true,
                    _ => anyhow::bail!("unexpected mux reply"),
                }
            }
            ensure!(key);
            Ok::<_, anyhow::Error>(t.elapsed().as_micros())
        };
        let video = async {
            if datagram {
                a.send_datagram(vec![i; 1100].into())?;
                if let Ok(data) = timeout(Duration::from_millis(100), b.read_datagram()).await {
                    ensure!(data?[0] == i);
                    frames += 1;
                }
            } else {
                let payload = vec![i; 16384];
                let mut out = vec![0; 16384];
                tx.write_all(&payload).await?;
                rx.read_exact(&mut out).await?;
                ensure!(out == payload);
                frames += 1;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (us, _) = tokio::try_join!(input, video)?;
        latency.push(us);
    }
    latency.sort();
    eprintln!(
        "datagram={datagram} audio={audio} frames={frames} fps={:.1} input RTT us p50={} p95={}",
        frames as f64 / start.elapsed().as_secs_f64(),
        latency[latency.len() / 2],
        latency[(latency.len() - 1) * 95 / 100]
    );
    ensure!(frames >= 40 && audio == latency.len());
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "local Node QUIC fixture"]
async fn live_mux_and_video_window() -> Result<()> {
    measure(false).await
}
pub(super) async fn measure(terms: bool) -> Result<()> {
    let long = std::env::var_os("YUANLIAN_TEST_MINUTE").is_some();
    let mut previous = None;
    for mode in ["", "impaired"] {
        if long && !mode.is_empty() {
            continue;
        }
        let (mut left, mut right, _relay) = crate::p2p::extension_pair(mode).await?;
        let (a, (mut tx, _)) = left.test_video();
        let (b, (_, mut rx)) = right.test_video();
        let key = exporter(&a)?;
        assert_eq!(key, exporter(&b)?);
        assert_ne!(Some(key), previous.replace(key));
        let (host, mut input) = crate::mux::Link::new();
        let (viewer, mut output) = crate::mux::Link::new();
        let root = std::env::temp_dir()
            .canonicalize()?
            .join(crate::session_ext::id());
        let grant = root.join("share");
        fs::create_dir_all(&grant)?;
        let data = vec![42; 4 * 1024 * 1024];
        fs::write(grant.join("video.bin"), &data)?;
        let check = async {
            wait(|| host.live() && viewer.live()).await;
            let (h, mut h_rx) = mpsc::channel(4);
            let (c, mut c_rx) = mpsc::channel(4);
            let app = if terms {
                Some(terminal::authorized(&root)?)
            } else {
                None
            };
            let hs = Session::with_terminal(
                "session",
                &host,
                h,
                "test-c",
                Some(crate::fs_transfer::Policy {
                    access: Arc::new(Default::default),
                    roots: Arc::new(move || vec![grant.clone()]),
                    audit: Arc::new(|_| {}),
                }),
                app.as_ref().map(|(_, permit)| permit.clone()),
                terms,
            );
            let cs = Session::with_terminal("session", &viewer, c, "test-h", None, None, terms);
            for kind in ["ExtHello", "ExtReady", "ExtPrepare", "ExtPrepared"] {
                let (from, to) = if matches!(kind, "ExtHello" | "ExtPrepare") {
                    (&mut c_rx, &hs)
                } else {
                    (&mut h_rx, &cs)
                };
                let msg = from.recv().await.unwrap();
                let value: Value = serde_json::from_str(msg.to_text()?)?;
                assert_eq!(value["kind"], kind);
                if kind == "ExtPrepare" {
                    for (field, bad) in [
                        ("role", json!("H")),
                        ("generation", json!(0)),
                        ("epoch", json!("old")),
                        ("connection_binding", json!("00".repeat(32))),
                    ] {
                        let mut invalid = value.clone();
                        invalid[field] = bad;
                        to.signal(invalid, false);
                    }
                }
                to.signal(value.clone(), true);
                tokio::time::sleep(Duration::from_millis(20)).await;
                assert_ne!(cs.client.direct(), Some(true));
                to.signal(value, false);
            }
            wait(|| cs.client.direct() == Some(true)).await;
            let roots = cs.client.list(Location::default()).await?;
            let tabs = if terms {
                terminal::tabs(&cs.terminal).await?
            } else {
                vec![]
            };
            for datagram in [false, true] {
                if long && !datagram {
                    continue;
                }
                let target = root.join(format!("out-{datagram}"));
                let loc = Location {
                    root_id: roots[0].root_id.clone(),
                    components: vec!["video.bin".into()],
                };
                eprintln!("mode={mode} baseline");
                sample(
                    &a,
                    &b,
                    &mut tx,
                    &mut rx,
                    datagram,
                    &viewer,
                    &mut input,
                    &host,
                    &mut output,
                )
                .await?;
                eprintln!("mode={mode} with file");
                tokio::try_join!(
                    sample(
                        &a,
                        &b,
                        &mut tx,
                        &mut rx,
                        datagram,
                        &viewer,
                        &mut input,
                        &host,
                        &mut output
                    ),
                    async {
                        let at = Instant::now();
                        let mut count = 0;
                        loop {
                            cs.client
                                .transfer(Direction::Download, target.clone(), loc.clone())
                                .await?;
                            ensure!(fs::read(&target)? == data);
                            count += 1;
                            if !long || at.elapsed() >= Duration::from_secs(60) {
                                break;
                            }
                            let mut upload = loc.clone();
                            upload.components = vec![format!("upload-{count}.bin")];
                            cs.client
                                .transfer(Direction::Upload, target.clone(), upload)
                                .await?;
                            let copy = root.join("share").join(format!("upload-{count}.bin"));
                            ensure!(fs::read(&copy)? == data);
                            fs::remove_file(copy)?;
                            fs::remove_file(&target)?;
                        }
                        eprintln!("verified downloads={count} uploads={}", count - 1);
                        Ok::<_, anyhow::Error>(())
                    },
                    async {
                        let at = Instant::now();
                        let mut rounds = 0;
                        loop {
                            terminal::load(&cs.terminal, &tabs).await?;
                            rounds += 1;
                            if !long || at.elapsed() >= Duration::from_secs(60) {
                                break;
                            }
                        }
                        eprintln!("shell rounds={rounds}");
                        Ok::<_, anyhow::Error>(())
                    }
                )?;
                assert_eq!(fs::read(target)?, data);
            }
            terminal::finish(&cs.terminal, &tabs).await?;
            assert!(h_rx.try_recv().is_err() && c_rx.try_recv().is_err());
            assert!(host.live() && viewer.live());
            Ok::<_, anyhow::Error>(())
        };
        let result = timeout(
            Duration::from_secs(if long {
                180
            } else if terms {
                100
            } else {
                50
            }),
            async {
                tokio::select! {
                    r=host.run(a.clone(),true)=>r,
                    r=viewer.run(b.clone(),false)=>r,
                    r=check=>r,
                }
            },
        )
        .await;
        fs::remove_dir_all(&root)?;
        result??;
    }
    Ok(())
}
