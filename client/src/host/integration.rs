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
    run_session(false).await
}

mod files;
mod extensions;
pub(crate) mod coexistence;
mod terminal;

async fn run_session(check_files:bool) -> anyhow::Result<()> {
    fixture(check_files,false).await
}
async fn fixture(check_files:bool,advanced:bool) -> anyhow::Result<()> {
    file_fixture(check_files,advanced,false).await
}
async fn file_fixture(check_files:bool,advanced:bool,with_ui:bool) -> anyhow::Result<()> {
    transport_fixture(check_files, advanced, with_ui, false).await
}

async fn transport_fixture(
    check_files: bool,
    advanced: bool,
    with_ui: bool,
    with_terminal: bool,
) -> anyhow::Result<()> {
    run_fixture(check_files, advanced, with_ui, with_terminal, false).await
}

async fn run_fixture(check_files: bool, advanced: bool, with_ui: bool, with_terminal: bool, mixed: bool) -> anyhow::Result<()> {
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("yuanlian-secure-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir)?;
    let mut node = tokio::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../scripts/test-secure-relay.mjs"
        ))
        .arg(&dir)
        .arg(if check_files {"--extensions"} else {""})
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(node.stdout.take().unwrap()).lines();
    let port = lines.next_line().await?.unwrap();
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
        config_path: dir.join(if mixed { "mix.json" } else { "config.json" }),
        config: Mutex::new(cfg),
        runtime: Mutex::new(Runtime::new("test-secret".into())),
        host_tx,
        input_tx,
        reconnect_tx,
        history: Arc::new(HistoryStore::load(dir.join("host.json"))),
        terminals: Default::default(),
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
                direct: Default::default(),
                code: Default::default(),
                routes: Default::default(),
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
    let direct = std::env::var_os("YUANLIAN_TEST_LAN").is_some()
        || std::env::var_os("YUANLIAN_TEST_WAN").is_some();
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
            .send(HostCommand::Approve {
                request_id,
                allow,
                microphone: false,
                curtain: false,
            })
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
        if with_terminal {
            let key = format!("{} · 987654321", state.config_snapshot().server);
            let fp = state.history.pins()[&key].clone();
            assert!(!state.config_snapshot().terminal_enabled);
            wait(|| {
                viewer
                    .lock()
                    .unwrap()
                    .file_backend
                    .as_ref()
                    .is_some_and(|c| c.direct() == Some(direct))
            })
            .await;
            assert!(
                viewer
                    .lock()
                    .unwrap()
                    .terminal
                    .as_ref()
                    .unwrap()
                    .direct()
                    .is_none()
            );
            handle.tx.send(control::Command::Disconnect).unwrap();
            wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
            crate::host_ops::terminal_policy(&state, true, [(key.clone(), fp.clone())].into())
                .map_err(|e| anyhow::anyhow!(e.message().to_string()))?;
            let mut service = None;
            for phase in 0..if mixed { 1 } else { 2 } {
                let password = state.runtime.lock().unwrap().password.clone();
                let (viewer, handle) = open(&password);
                wait(|| state.runtime.lock().unwrap().pending_approval.is_some()).await;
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
                    .send(HostCommand::Approve {
                        request_id,
                        allow: true,
                        microphone: false,
                        curtain: false,
                    })
                    .await?;
                wait(|| viewer.lock().unwrap().frame_gen > 0).await;
                wait(|| {
                    viewer
                        .lock()
                        .unwrap()
                        .terminal
                        .as_ref()
                        .is_some_and(|c| c.direct() == Some(direct))
                })
                .await;
                let c = viewer.lock().unwrap().terminal.clone().unwrap();
                if mixed {
                    coexistence::run(&dir, &state, &viewer, &handle, direct).await?;
                } else if with_ui {
                    crate::app::ui::terminal::tests::exercise(c, phase, &state).await?;
                } else if phase == 0 {
                    service = Some(terminal::exercise(&c, &viewer, &state, &dir, direct).await?);
                } else {
                    terminal::restore(&c, service.take().unwrap(), &state).await?;
                }
                assert!(viewer.lock().unwrap().cipher.is_some());
                handle.tx.send(control::Command::Disconnect).unwrap();
                wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
            }
            let log = std::fs::read_to_string(dir.join("file-events.log"))?;
            assert!(
                (mixed || log.contains("终端恢复"))
                    && !log.contains("yl-pty-sentinel")
                    && !log.contains("WriteLine")
            );
            break;
        }
        if check_files {
            let resume = if with_ui {
                crate::app::ui::files::tests::exercise(&dir,&state,&viewer,direct).await?;
                None
            } else if advanced {
                files::backend::exercise(&dir,&state,&viewer,direct).await?
            } else {
                files::exercise(&dir,&state,&viewer,direct).await?;
                None
            };
            handle.tx.send(control::Command::Disconnect).unwrap();
            wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
            if let Some(retry) = resume {
                wait(||state.runtime.lock().unwrap().password!="test-secret").await;
                let password=state.runtime.lock().unwrap().password.clone();
                let (viewer, handle)=open(&password);
                wait(||state.runtime.lock().unwrap().pending_approval.is_some()).await;
                let request_id=state.runtime.lock().unwrap().pending_approval.as_ref().unwrap().request_id.clone();
                state.host_tx.send(HostCommand::Approve{request_id,allow:true,microphone:false,curtain:false}).await?;
                wait(||viewer.lock().unwrap().frame_gen>0).await;
                assert!(viewer.lock().unwrap().cipher.is_some());
                files::backend::resume(&viewer,retry).await?;
                handle.tx.send(control::Command::Disconnect).unwrap();
                wait(||state.runtime.lock().unwrap().connected.is_none()).await;
            }
            break
        }
        let mut baseline = String::new();
        if direct {
            use tokio::io::AsyncWriteExt;
            wait(|| {
                viewer
                    .lock()
                    .unwrap()
                    .link
                    .as_ref()
                    .is_some_and(|l| l.live())
            })
            .await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            node.stdin.as_mut().unwrap().write_all(b"count\n").await?;
            baseline = lines.next_line().await?.unwrap();
            let source = dir.join("sample.bin");
            std::fs::write(&source, vec![87u8; 300000])?;
            let file = viewer.lock().unwrap().files.clone().unwrap();
            assert!(file.send_many(vec![source]));
            wait(|| {
                state
                    .runtime
                    .lock()
                    .unwrap()
                    .files
                    .as_ref()
                    .unwrap()
                    .status()
                    .pending
                    .is_some()
            })
            .await;
            let remote = state
                .runtime
                .lock()
                .unwrap()
                .files
                .as_ref()
                .unwrap()
                .clone();
            remote.cancel();
            wait(|| file.status().message.contains("拒绝")).await;
            let item = dir.join("full.bin");
            let bytes = vec![112u8; 6_200_002];
            std::fs::write(&item, &bytes)?;
            assert!(file.share(vec![item]));
            wait(|| !remote.status().remote.is_empty()).await;
            assert!(remote.get(remote.status().key, vec![0]));
            wait(|| remote.status().pending.is_some()).await;
            remote.test_accept(remote.status().pending.unwrap(), dir.join("received"));
            wait(|| file.status().message.contains("已校验")).await;
            assert_eq!(std::fs::read(dir.join("received/full.bin"))?, bytes);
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
        if direct {
            use tokio::io::AsyncWriteExt;
            tokio::time::sleep(Duration::from_millis(2700)).await;
            node.stdin.as_mut().unwrap().write_all(b"count\n").await?;
            let after = lines.next_line().await?.unwrap();
            eprintln!("relay bytes before={baseline} after={after}");
            assert_eq!(baseline, after);
        }
        handle.tx.send(control::Command::Disconnect).unwrap();
        wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
    }
    if check_files{
        use tokio::io::AsyncWriteExt;
        node.stdin.as_mut().unwrap().write_all(b"evidence\n").await?;
        let counts=lines.next_line().await?.unwrap();
        eprintln!("WS {counts}");
        let report:Value=serde_json::from_str(&counts)?;
        assert_eq!(report["leaks"],0);
        let bytes=report["bytes"].as_u64().unwrap();
        assert!(bytes>0);
        if mixed { assert!(report["outbound"].as_u64().unwrap()>0); }else if direct{assert!(bytes<128*1024)}else if !advanced{assert!(bytes>1024*1024)}
    }
    if direct && !check_files {
        use tokio::io::AsyncWriteExt;
        let key = format!("{} · 987654321", state.config_snapshot().server);
        let fp = state.history.pins()[&key].clone();
        let base = dir.join("批准目录");
        let downloads = dir.join("取回");
        let original = dir.join("本地文件夹");
        for path in [&base, &downloads, &original] {
            std::fs::create_dir_all(path)?;
        }
        let bytes = vec![29u8; 2_500_001];
        std::fs::write(original.join("跨平台.bin"), &bytes)?;
        state
            .history
            .set_folders(&key, &fp, vec![crate::transfer::approved_root(&base)?])?;
        assert!(state.history.folders(&key, "different-device").is_empty());
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.verifier = Some(crate::secure::Verifier::new("fixed-test-password")?);
            cfg.require_approval = false;
            // Legacy profile with a previously approved controller.
            cfg.unattended = false;
        }
        let (viewer, handle) = open("fixed-test-password");
        wait(|| {
            viewer
                .lock()
                .unwrap()
                .files
                .as_ref()
                .is_some_and(|f| f.direct())
        })
        .await;
        assert!(state.runtime.lock().unwrap().pending_approval.is_none());
        let file = viewer.lock().unwrap().files.clone().unwrap();
        let remote = state.runtime.lock().unwrap().files.clone().unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        node.stdin.as_mut().unwrap().write_all(b"count\n").await?;
        let baseline = lines.next_line().await?.unwrap();
        assert!(file.browse("".into()));
        wait(|| file.status().directory.as_deref() == Some("")).await;
        assert_eq!(file.status().remote[0].path, "批准目录");
        assert!(file.browse("批准目录".into()));
        wait(|| file.status().directory.as_deref() == Some("批准目录")).await;
        assert!(file.upload("批准目录".into(), vec![original]));
        wait(|| file.status().completed == 1).await;
        assert!(remote.status().pending.is_none());
        assert_eq!(std::fs::read(base.join("本地文件夹/跨平台.bin"))?, bytes);
        assert!(file.browse("批准目录".into()));
        wait(|| !file.status().remote.is_empty()).await;
        assert!(file.pull(
            "批准目录".into(),
            vec!["本地文件夹".into()],
            downloads.clone()
        ));
        wait(|| file.status().completed == 2 && remote.status().completed == 2).await;
        assert_eq!(
            std::fs::read(downloads.join("本地文件夹/跨平台.bin"))?,
            bytes
        );
        assert!(file.status().pending.is_none() && remote.status().pending.is_none());
        node.stdin.as_mut().unwrap().write_all(b"count\n").await?;
        assert_eq!(baseline, lines.next_line().await?.unwrap());
        handle.tx.send(control::Command::Disconnect).unwrap();
        wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
        state.history.unpin(&key);
        assert!(state.history.folders(&key, &fp).is_empty());
    }
    // A new controller must authenticate even when local confirmation is off.
    if !direct && !check_files {
        let key = format!("{} · 987654321", state.config_snapshot().server);
        state.history.unpin(&key);
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.verifier = Some(crate::secure::Verifier::new("fixed-test-password")?);
            cfg.require_approval = false;
            cfg.unattended = true;
            cfg.allow_new_devices = true;
        }
        let (bad, _bad) = open("incorrect");
        wait(|| matches!(bad.lock().unwrap().status, control::Status::Error { .. })).await;
        assert!(!state.history.pins().contains_key(&key));
        // A rotated host identity must stop before video. Only a locally
        // checked, authenticated fingerprint can be used for the next retry.
        let host_key = format!("{server} · {id}");
        let verified = history.pins()[&host_key].clone();
        history.unpin(&host_key);
        history.pin(&server, &id, &"0".repeat(64))?;
        let (changed, _changed) = open("fixed-test-password");
        wait(|| matches!(changed.lock().unwrap().status, control::Status::Error { .. })).await;
        let change = changed.lock().unwrap().pin_change.clone().unwrap();
        assert_eq!(change.presented, verified);
        assert!(changed.lock().unwrap().frame.is_none());
        assert_eq!(history.pins()[&host_key], change.previous);
        history.replace_verified_pin(&change)?;
        wait(|| state.runtime.lock().unwrap().connected.is_none()).await;
        let (viewer, handle) = open("fixed-test-password");
        wait(|| viewer.lock().unwrap().frame_gen > 0).await;
        assert!(state.history.pins().contains_key(&key));
        assert!(state.runtime.lock().unwrap().pending_approval.is_none());
        assert!(
            !state
                .runtime
                .lock()
                .unwrap()
                .connected
                .as_ref()
                .unwrap()
                .microphone
        );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "requires Node and a pair of local relays"]
async fn encrypted_relay_end_to_end_failover() -> anyhow::Result<()> {
    failover_fixture(false).await
}

async fn failover_fixture(terms: bool) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("yuanlian-routes-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir)?;
    let mut node = tokio::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../scripts/test-secure-relay.mjs"
        ))
        .arg(&dir)
        .arg("--cluster")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(node.stdout.take().unwrap()).lines();
    let server = format!("ws://127.0.0.1:{}", lines.next_line().await?.unwrap());
    let backup = format!("ws://127.0.0.1:{}", lines.next_line().await?.unwrap());
    let routes = crate::routing::Routes {
        backups: vec![backup.clone()],
        fixed: None,
    };
    let cfg = Config {
        server: server.clone(),
        routes: routes.clone(),
        name: "loopback-e2ee-test".into(),
        send_audio: false,
        sync_clipboard: false,
        ..Default::default()
    };
    let (host_tx, commands) = mpsc::channel(4);
    let (input_tx, mut inputs) = mpsc::unbounded_channel();
    let (reconnect_tx, reconnect) = watch::channel(0);
    let (stop, shutdown) = watch::channel(false);
    let state = Arc::new(HostState {
        config_path: dir.join("config.json"),
        config: Mutex::new(cfg),
        runtime: Mutex::new(Runtime::new("route-test".into())),
        host_tx,
        input_tx,
        reconnect_tx,
        history: Arc::new(HistoryStore::load(dir.join("host.json"))),
        terminals: Default::default(),
        save_lock: Mutex::new(()),
    });
    let host = tokio::spawn(run(state.clone(), commands, reconnect, shutdown));
    wait(|| state.runtime.lock().unwrap().online_nodes.len() == 2).await;
    let id = state.config_snapshot().id.unwrap();
    let history = Arc::new(HistoryStore::load(dir.join("viewer.json")));
    let open = |fixed, password: &str| {
        let shared = control::new_state();
        let handle = control::connect(
            &tokio::runtime::Handle::current(),
            shared.clone(),
            control::ConnectRequest {
                direct: Default::default(),
                code: Default::default(),
                server: server.clone(),
                routes: crate::routing::Routes {
                    fixed,
                    ..routes.clone()
                },
                id: id.clone(),
                password: password.into(),
                sync_clipboard: false,
                viewer: Some(PeerInfo {
                    id: "987654322".into(),
                    ..Default::default()
                }),
            },
            Some(history.clone()),
        );
        (shared, handle)
    };
    let (pinned, first) = open(Some(1), "route-test");
    wait(|| pinned.lock().unwrap().frame_gen > 0).await;
    assert_eq!(pinned.lock().unwrap().relay, backup);
    let (busy, _other) = open(Some(0), "route-test");
    wait(|| matches!(busy.lock().unwrap().status, control::Status::Error { .. })).await;
    assert!(state.runtime.lock().unwrap().connected.is_some());
    first.tx.send(control::Command::Disconnect).unwrap();
    wait(|| {
        let rt = state.runtime.lock().unwrap();
        rt.connected.is_none() && rt.password != "route-test"
    })
    .await;
    if terms {
        crate::host_ops::terminal_policy(&state, true, state.history.pins())
            .map_err(|e| anyhow::anyhow!(e.message().to_owned()))?;
    }
    let password = state.runtime.lock().unwrap().password.clone();
    let (viewer, handle) = open(None, &password);
    wait(|| viewer.lock().unwrap().frame_gen > 0).await;
    wait(|| viewer.lock().unwrap().rtt_ms.is_some()).await;
    let active = viewer.lock().unwrap().relay.clone();
    assert!(viewer.lock().unwrap().route_sample.is_some());
    let attachment = if terms {
        Some(terminal::before_switch(&viewer).await?)
    } else {
        None
    };
    let port = active.rsplit(':').next().unwrap();
    node.stdin
        .as_mut()
        .unwrap()
        .write_all(format!("{port}\n").as_bytes())
        .await?;
    wait(|| {
        let s = viewer.lock().unwrap();
        assert!(
            !matches!(s.status, control::Status::Error { .. }),
            "{:?}",
            s.status
        );
        s.switches == 1 && s.relay != active && s.frame_gen > 1 && s.status.is_connected()
    })
    .await;
    assert_ne!(password, state.runtime.lock().unwrap().password);
    assert_eq!(state.config_snapshot().id.as_deref(), Some(id.as_str()));
    assert_eq!(history.password_for(&id), Some(password));
    if let Some(saved) = attachment {
        terminal::after_switch(&viewer, saved).await?;
    }
    handle
        .tx
        .send(control::Command::Json(
            json!({"type":"input","kind":"text","text":"after-switch"}).to_string(),
        ))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(cmd) = inputs.recv().await {
            if let InputCmd::Event(InputEvent::Text { text }) = cmd {
                assert_eq!(text, "after-switch");
                return;
            }
        }
        panic!("missing input after failover");
    })
    .await?;
    let before = state.runtime.lock().unwrap().password.clone();
    handle.tx.send(control::Command::Disconnect).unwrap();
    wait(|| {
        let rt = state.runtime.lock().unwrap();
        rt.connected.is_none() && rt.password != before
    })
    .await;
    // A fresh connection must work even while the first node remains down.
    let next_password = state.runtime.lock().unwrap().password.clone();
    let (next, _next_handle) = open(None, &next_password);
    wait(|| next.lock().unwrap().frame_gen > 0).await;
    assert_ne!(next.lock().unwrap().relay, active);
    state.host_tx.send(HostCommand::Disconnect).await?;
    wait(|| matches!(next.lock().unwrap().status, control::Status::Error { .. })).await;
    assert_eq!(next.lock().unwrap().switches, 0);
    stop.send(true)?;
    host.await?;
    drop(node.stdin.take());
    node.wait().await?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
