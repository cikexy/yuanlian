use super::*;
use crate::{
    terminal::{
        Client,
        wire::{Event, Message::*},
    },
    terminal_pty::Size,
};
use anyhow::{Result, bail, ensure};
use tokio::time::{sleep, timeout};
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "uses an isolated loopback relay and current user PTYs"]
async fn persistent() -> Result<()> {
    transport_fixture(true, true, false, true).await
}
async fn event(c: &Client, t: &str) -> Result<Event> {
    timeout(Duration::from_secs(20), async {
        loop {
            if let Some(e) = c.next(t)? {
                match e.message {
                    TerminalError {
                        ref code,
                        ref message,
                        ..
                    } => bail!("terminal: {code} {message}"),
                    TerminalData {
                        offset, raw_len, ..
                    } => c.consumed(t, offset + raw_len as u64)?,
                    _ => {}
                }
                return Ok(e);
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await?
}
async fn until(c: &Client, t: &str, marker: &str) -> Result<u64> {
    let mut recent = Vec::new();
    timeout(Duration::from_secs(25), async {
        loop {
            let e = event(c, t).await?;
            let TerminalData {
                offset, raw_len, ..
            } = e.message
            else {
                bail!("unexpected reply")
            };
            recent.extend(e.data);
            if recent.windows(marker.len()).any(|w| w == marker.as_bytes()) {
                return Ok(offset + raw_len as u64);
            }
            if recent.len() > 32768 {
                recent.drain(..recent.len() - 8192);
            }
        }
    })
    .await?
}
async fn open(c: &Client) -> Result<(String, String)> {
    let tab = c.open(Size::new(32, 150)?, None, None)?;
    let e = event(c, &tab).await?;
    ensure!(matches!(e.message, TerminalOpened { ok: true, .. }));
    let sid = e.address.service_id.unwrap();
    Ok((tab, sid))
}
fn send(c: &Client, t: &str, win: &str, unix: &str) -> Result<()> {
    let text = if cfg!(windows) { win } else { unix };
    ensure!(c.input(t, text.as_bytes())? == text.len());
    Ok(())
}
async fn payload(c: &Client, tab: &str, sid: &str, app: &HostState) -> Result<u64> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    let mut end = 0u64;
    while end < 1048576 {
        let e = event(c, tab).await?;
        let TerminalData {
            offset, raw_len, ..
        } = e.message
        else {
            bail!("unexpected response")
        };
        ensure!(offset == end);
        let n = raw_len.min(1048576 - end as usize);
        sha.update(&e.data[..n]);
        end += raw_len as u64;
    }
    let (_, expected, peak, _) = app.terminals.probe(sid);
    ensure!(sha.finalize()[..] == expected && peak <= 16384);
    Ok(end)
}
pub(super) async fn exercise(
    c: &Client,
    viewer: &control::State,
    app: &Arc<HostState>,
    dir: &std::path::Path,
    direct: bool,
) -> Result<(String, u64)> {
    use crate::fs_transfer::{Batch, Direction, Location};
    use std::fs;
    let key = format!("{} · 987654321", app.config_snapshot().server);
    let fp = app.history.pins()[&key].clone();
    let host = dir.join("Shared");
    let recv = dir.join("Recv");
    fs::create_dir(&host)?;
    fs::create_dir(&recv)?;
    fs::write(host.join("held.bin"), vec![7; 2097152])?;
    app.history
        .set_folders(&key, &fp, vec![crate::transfer::approved_root(&host)?])?;
    let files = viewer.lock().unwrap().file_backend.clone().unwrap();
    let roots = files.list(Location::default()).await?;
    let (tab, sid) = open(c).await?;
    let (other, s2) = open(c).await?;
    let (third, s3) = open(c).await?;
    let (fourth, s4) = open(c).await?;
    sleep(Duration::from_millis(1500)).await;
    let mut t = files.submit(Batch {
        direction: Direction::Download,
        local: recv.clone(),
        remote: Location {
            root_id: roots[0].root_id.clone(),
            components: vec![],
        },
        selection: vec!["held.bin".into()],
        key: crate::session_ext::id(),
    })?;
    t.hold_disk();
    if !direct {
        wait(|| t.progress().relay).await;
        t.allow_relay()?;
    }
    wait(|| t.disk_held()).await;
    for id in [&tab, &third, &fourth, &other] {
        send(
            c,
            id,
            "$v='yl-pty-'+'sentinel';[Console]::Write(([string][char]90)*1050000)\r",
            "v=yl-pty-'sentinel';printf '%1050000s' '' | tr ' ' '\\132'\r",
        )?;
    }
    wait(|| app.terminals.probe(&sid).3 > 0).await;
    let stalled = app.terminals.probe(&sid).0;
    let _ = payload(c, &other, &s2, app).await?;
    send(
        c,
        &other,
        "[Console]::WriteLine('中文'+'测试')\r",
        "echo 中文'测试'\r",
    )?;
    until(c, &other, "中文测试").await?;
    ensure!(app.terminals.probe(&sid).0 == stalled && t.progress().bytes == 0);
    t.cancel();
    ensure!(timeout(Duration::from_secs(8), t.wait()).await?.is_err());
    ensure!(fs::read_dir(&recv)?.count() == 0 && files.direct() == Some(direct));
    send(c, &other, "Start-Sleep 30\r", "sleep 30\r")?;
    sleep(Duration::from_millis(300)).await;
    ensure!(c.input(&other, b"\x03")? == 1);
    sleep(Duration::from_millis(300)).await;
    send(c, &other, "exit 17\r", "exit 17\r")?;
    loop {
        let e = event(c, &other).await?;
        if let TerminalClosed { exit_code, .. } = e.message {
            ensure!(exit_code == Some(17));
            break;
        }
    }
    let (end, _, _) = timeout(Duration::from_secs(90), async {
        tokio::try_join!(
            payload(c, &tab, &sid, app),
            payload(c, &third, &s3, app),
            payload(c, &fourth, &s4, app)
        )
    })
    .await??;
    for tid in [&third, &fourth] {
        c.close(tid, false)?;
        while !matches!(event(c, tid).await?.message, TerminalClosed { .. }) {}
    }
    eprintln!(
        "direct={direct} four 1 MiB PTY SHA-256 matches, fourth tab interactive, stalled at {stalled}, disk cancelled"
    );
    c.resize(&tab, Size::new(38, 160)?)?;
    send(
        c,
        &tab,
        "[Console]::Write(('q'*32768));[Console]::WriteLine('tail'+'marker')\r",
        "printf '%32768s' '';echo tail'marker'\r",
    )?;
    sleep(Duration::from_millis(400)).await;
    Ok((sid, end))
}
pub(super) async fn restore(
    c: &Client,
    (sid, offset): (String, u64),
    state: &Arc<HostState>,
) -> Result<()> {
    c.list()?;
    let TerminalListResp {
        persistent_sessions: list,
    } = event(c, "").await?.message
    else {
        bail!("missing terminal list")
    };
    ensure!(list.len() == 1 && list[0].service_id == sid && !list[0].attached);
    let tab = c.open(Size::new(32, 150)?, Some(sid.clone()), Some(offset))?;
    let TerminalOpened {
        truncated,
        live_from,
        replay_start,
        ..
    } = event(c, &tab).await?.message
    else {
        bail!("missing attach")
    };
    ensure!(truncated && live_from - replay_start == 8192);
    let mut pos = replay_start;
    while pos < live_from {
        let e = event(c, &tab).await?;
        ensure!(matches!(e.message, TerminalData { replay: true, .. }));
        pos += e.data.len() as u64;
    }
    wait(|| state.terminals.redrawn(&sid, Size::new(32, 150).unwrap())).await;
    send(c, &tab, "[Console]::WriteLine($v)\r", "echo $v\r")?;
    until(c, &tab, "yl-pty-sentinel").await?;
    c.close(&tab, false)?;
    while !matches!(event(c, &tab).await?.message, TerminalClosed { .. }) {}
    c.list()?;
    ensure!(
        matches!(event(c,"").await?.message,TerminalListResp{persistent_sessions} if persistent_sessions.is_empty())
    );
    let (t, service) = open(c).await?;
    let busy = c.open(Size::new(24, 80)?, Some(service.clone()), None)?;
    wait(|| {
        matches!(
            c.next(&busy),
            Ok(Some(Event {
                message: TerminalError { .. },
                ..
            }))
        )
    })
    .await;
    c.close(&t, true)?;
    while !matches!(event(c, &t).await?.message, TerminalDetached { .. }) {}
    let resumed = c.open(Size::new(24, 80)?, Some(service.clone()), None)?;
    let e = event(c, &resumed).await?;
    ensure!(e.address.generation == 2);
    crate::host_ops::disable_terminal(state);
    wait(|| state.terminals.stopped(&service)).await;
    c.list()?;
    wait(|| {
        matches!(
            c.next(""),
            Ok(Some(Event {
                message: TerminalError { .. },
                ..
            }))
        )
    })
    .await;
    eprintln!(
        "attach: replay={} bytes, state retained; explicit close + revoke OK",
        pos - replay_start
    );
    drop(t);
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "four interactive user PTYs on the isolated QUIC fixture"]
async fn shared_window() -> Result<()> {
    super::extensions::measure(true).await
}
pub(super) fn authorized(
    root: &std::path::Path,
) -> Result<(Arc<HostState>, crate::terminal::Permit)> {
    let history = Arc::new(HistoryStore::load(root.join("test-identity.json")));
    history.pin("test", "987654321", "test-c")?;
    let key = "test · 987654321".to_string();
    let mut rt = Runtime::new("test".into());
    rt.connected = Some(crate::host_state::ConnectedInfo {
        request_id: "session".into(),
        viewer: None,
        connected_at_ms: 0,
        microphone: false,
    });
    let app = Arc::new(HostState {
        config_path: root.join("test.json"),
        config: Mutex::new(Config {
            terminal_enabled: true,
            terminal_peers: [(key.clone(), "test-c".into())].into(),
            ..Default::default()
        }),
        history,
        save_lock: Mutex::new(()),
        terminals: Default::default(),
        runtime: Mutex::new(rt),
        input_tx: mpsc::unbounded_channel().0,
        host_tx: mpsc::channel(1).0,
        reconnect_tx: watch::channel(0).0,
    });
    let permit = crate::terminal::Permit {
        app: Arc::downgrade(&app),
        key,
        fingerprint: "test-c".into(),
        request: "session".into(),
    };
    Ok((app, permit))
}
pub(super) async fn tabs(c: &Client) -> Result<Vec<String>> {
    wait(|| c.direct() == Some(true)).await;
    let mut tabs = vec![];
    for _ in 0..4 {
        tabs.push(open(c).await?.0)
    }
    sleep(Duration::from_millis(1400)).await;
    Ok(tabs)
}
pub(super) async fn load(c: &Client, tabs: &[String]) -> Result<()> {
    let start = tokio::time::Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for tab in tabs {
        send(
            c,
            tab,
            "[Console]::Write(('X'*131072));[Console]::WriteLine('test'+'finished')\r",
            "printf '%131072s' '';echo test'finished'\r",
        )?;
        let c = c.clone();
        let tab = tab.clone();
        set.spawn(async move { until(&c, &tab, "testfinished").await });
    }
    while let Some(r) = set.join_next().await {
        r??;
    }
    if !tabs.is_empty() && std::env::var_os("YUANLIAN_TEST_MINUTE").is_none() {
        eprintln!("4 shell responses {:?}", start.elapsed())
    }
    Ok(())
}
pub(super) async fn finish(c: &Client, tabs: &[String]) -> Result<()> {
    for tab in tabs {
        c.close(tab, false)?;
        while !matches!(event(c, tab).await?.message, TerminalClosed { .. }) {}
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an interactive login and one local PTY"]
async fn ownership_generation_and_expiry() -> Result<()> {
    use crate::terminal::{Permit, wire::Address};
    let dir = std::env::temp_dir().join(crate::session_ext::id());
    std::fs::create_dir(&dir)?;
    let (app, permit) = authorized(&dir)?;
    let mut a = Address::tab(&crate::session_ext::id());
    let size = Size::new(24, 80)?;
    let mut denied = permit.clone();
    denied.fingerprint = "untrusted".into();
    ensure!(!denied.allowed() && app.terminals.attach(&denied, &mut a, size, 0).is_err());
    let (entry, _, _) = app.terminals.attach(&permit, &mut a, size, 0)?;
    let service = a.service_id.clone().unwrap();
    let mut b = Address::tab(&crate::session_ext::id());
    b.service_id = a.service_id.clone();
    ensure!(app.terminals.attach(&permit, &mut b, size, 0).is_err());
    entry.detach(a.generation);
    app.history.pin("test", "123456789", "test-d")?;
    let second = Permit {
        key: "test · 123456789".into(),
        fingerprint: "test-d".into(),
        ..permit.clone()
    };
    app.config
        .lock()
        .unwrap()
        .terminal_peers
        .insert(second.key.clone(), second.fingerprint.clone());
    ensure!(
        second.allowed()
            && app.terminals.list(&second).is_empty()
            && app.terminals.attach(&second, &mut b, size, 0).is_err()
    );
    let _ = app.terminals.attach(&permit, &mut b, size, 0)?;
    entry.detach(a.generation);
    ensure!(b.generation > a.generation && app.terminals.list(&permit)[0].attached);
    entry.detach(b.generation);
    entry.state.lock().unwrap().detached =
        Some(std::time::Instant::now() - Duration::from_secs(3601));
    ensure!(app.terminals.attach(&permit, &mut b, size, 0).is_err());
    wait(|| app.terminals.stopped(&service)).await;
    ensure!(app.terminals.list(&permit).is_empty());
    drop(entry);
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "pair of loopback relays and a local PTY"]
async fn relay_failover() -> Result<()> {
    super::failover_fixture(true).await
}
async fn negotiated(s: &control::State) -> Client {
    wait(|| {
        s.lock()
            .unwrap()
            .terminal
            .as_ref()
            .is_some_and(|c| c.direct().is_some())
    })
    .await;
    s.lock().unwrap().terminal.clone().unwrap()
}
pub(super) async fn before_switch(s: &control::State) -> Result<(String, u64)> {
    let c = negotiated(s).await;
    let (t, service) = open(&c).await?;
    sleep(Duration::from_millis(1300)).await;
    send(
        &c,
        &t,
        "$v='test'+'switch';[Console]::WriteLine($v)\r",
        "v=test'switch';echo $v\r",
    )?;
    Ok((service, until(&c, &t, "testswitch").await?))
}
pub(super) async fn after_switch(s: &control::State, (service, end): (String, u64)) -> Result<()> {
    let c = negotiated(s).await;
    c.list()?;
    ensure!(
        matches!(event(&c,"").await?.message,TerminalListResp{persistent_sessions} if persistent_sessions.iter().any(|p|p.service_id==service&&!p.attached))
    );
    let t = c.open(Size::new(32, 150)?, Some(service), Some(end))?;
    let e = event(&c, &t).await?;
    ensure!(e.address.generation == 2);
    let TerminalOpened {
        live_from,
        replay_start,
        ..
    } = e.message
    else {
        bail!("attach failed")
    };
    let mut n = replay_start;
    while n < live_from {
        n += event(&c, &t).await?.data.len() as u64;
    }
    sleep(Duration::from_millis(150)).await;
    send(&c, &t, "[Console]::WriteLine($v)\r", "echo $v\r")?;
    until(&c, &t, "testswitch").await?;
    finish(&c, &[t]).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "real current-user PTYs and isolated encrypted relay with egui input"]
async fn ui_loopback() -> Result<()> {
    transport_fixture(true, true, true, true).await
}
