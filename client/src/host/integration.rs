use super::*;
use crate::{control, history::HistoryStore, host_config::Config, host_state::Runtime};
use std::{process::Stdio, sync::Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};

async fn wait(f: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("loopback timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "requires Node and relay dependencies installed in server"]
async fn encrypted_relay_end_to_end() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("yuanlian-secure-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir)?;
    let mut node = tokio::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../scripts/test-secure-relay.mjs"
        ))
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let port = BufReader::new(node.stdout.take().unwrap())
        .lines()
        .next_line()
        .await?
        .unwrap();
    let server = format!("ws://127.0.0.1:{port}");
    let cfg = Config {
        server: server.clone(),
        name: if std::env::var_os("YUANLIAN_TEST_CODEC").is_some() {
            "loopback-video-test"
        } else {
            "loopback-e2ee-test"
        }
        .into(),
        send_audio: false,
        sync_clipboard: false,
        require_approval: true,
        ..Default::default()
    };
    let (host_tx, commands) = mpsc::channel(4);
    let (input_tx, mut inputs) = mpsc::unbounded_channel();
    let (reconnect_tx, reconnect) = watch::channel(0);
    let (stop, shutdown) = watch::channel(false);
    let state = Arc::new(HostState {
        config_path: dir.join("config.json"),
        config: Mutex::new(cfg),
        runtime: Mutex::new(Runtime::new("test-secret".into())),
        host_tx,
        input_tx,
        reconnect_tx,
        history: Arc::new(HistoryStore::load(dir.join("host.json"))),
        save_lock: Mutex::new(()),
    });
    let host = tokio::spawn(run(state.clone(), commands, reconnect, shutdown));
    wait(|| state.runtime.lock().unwrap().online).await;
    let history = Arc::new(HistoryStore::load(dir.join("viewer.json")));
    let id = state.config_snapshot().id.unwrap();
    let open = |password: &str| {
        let shared = control::new_state();
        let handle = control::connect(
            &tokio::runtime::Handle::current(),
            shared.clone(),
            control::ConnectRequest {
                server: server.clone(),
                id: id.clone(),
                password: password.to_owned(),
                sync_clipboard: false,
                viewer: Some(PeerInfo {
                    id: "987654321".into(),
                    name: "viewer".into(),
                    platform: "windows".into(),
                }),
            },
            Some(history.clone()),
        );
        (shared, handle)
    };
    let (bad, _bad) = open("incorrect");
    wait(|| matches!(bad.lock().unwrap().status, control::Status::Error { .. })).await;
    assert!(state.runtime.lock().unwrap().pending_approval.is_none());
    assert!(history.password_for(&id).is_none());
    for allow in [false, true] {
        let (viewer, handle) = open("test-secret");
        wait(|| state.runtime.lock().unwrap().pending_approval.is_some()).await;
        assert!(!viewer.lock().unwrap().status.is_connected());
        let request_id = state
            .runtime
            .lock()
            .unwrap()
            .pending_approval
            .as_ref()
            .unwrap()
            .request_id
            .clone();
        state
            .host_tx
            .send(HostCommand::Approve { request_id, allow })
            .await?;
        if !allow {
            wait(|| matches!(viewer.lock().unwrap().status, control::Status::Error { .. })).await;
            assert!(history.password_for(&id).is_none());
            assert!(state.history.pins().is_empty());
            continue;
        }
        wait(|| viewer.lock().unwrap().frame_gen > 0).await;
        assert!(viewer.lock().unwrap().cipher.is_some());
        // Opt-in hardware run on an interactive desktop. The two endpoints
        // and the temporary relay run locally. No pixels are saved.
        if let Ok(name) = std::env::var("YUANLIAN_TEST_CODEC") {
            use crate::native::codec::Codec;
            let expected = match name.as_str() {
                "hevc" => Codec::Hevc,
                "av1" => Codec::Av1,
                _ => Codec::H264,
            };
            let codec = || {
                viewer
                    .lock()
                    .unwrap()
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.native.as_ref())
                    .map(|p| p.stats.codec)
            };
            wait(|| codec() == Some(expected)).await;
            eprintln!("Encrypted session received {}", expected.label());
            let via_udp = || {
                let s = viewer.lock().unwrap();
                if s.video_path != control::VideoPath::Lan {
                    return None;
                }
                let stats = s.frame.as_ref()?.native.as_ref()?.stats;
                Some((stats.codec, stats.delivery?, stats.software))
            };
            let test_lan = std::env::var_os("YUANLIAN_TEST_LAN").is_some();
            if test_lan {
                wait(|| {
                    via_udp()
                        .is_some_and(|(c, d, _)| c == expected && (d.frames >= 30 || d.fallback))
                })
                .await;
                let (_, d, software) = via_udp().unwrap();
                eprintln!("LAN {} {d:?} software={software}", expected.label());
                assert!(!d.fallback && d.frames >= 30);
                if expected != Codec::H264 {
                    assert!(!software);
                }
            }
            if expected != Codec::H264 {
                handle
                    .tx
                    .send(control::Command::Json(
                        json!({"type":"control","action":"codec_fallback"}).to_string(),
                    ))
                    .unwrap();
                wait(|| codec() == Some(Codec::H264)).await;
                if test_lan {
                    wait(|| via_udp().is_some_and(|(c, d, _)| c == Codec::H264 && d.frames >= 35))
                        .await;
                    assert!(!via_udp().unwrap().1.fallback);
                }
                eprintln!("Switched to H.264 without disconnect");
            }
        }
        assert_eq!(history.password_for(&id).as_deref(), Some("test-secret"));
        handle
            .tx
            .send(control::Command::Json(
                json!({"type":"input","kind":"text","text":"private-input"}).to_string(),
            ))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(cmd) = inputs.recv().await {
                if let InputCmd::Event(InputEvent::Text { text }) = cmd {
                    assert_eq!(text, "private-input");
                    return;
                }
            }
            panic!("no encrypted input");
        })
        .await?;
        handle.tx.send(control::Command::Disconnect).unwrap();
        wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
    }
    stop.send(true)?;
    host.await?;
    drop(node.stdin.take());
    node.wait().await?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
