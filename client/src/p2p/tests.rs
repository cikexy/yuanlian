use super::*;
use tokio::io::{AsyncBufReadExt, BufReader};

#[test]
fn restrict_discovery_to_secure_signaling_and_public_peers() {
    assert!(secure_host("ws://example.com").is_none());
    assert_eq!(
        secure_host("wss://relay.example.org:443/ws/control?id=123").as_deref(),
        Some("relay.example.org")
    );
    assert_eq!(
        secure_host("wss://[2606:4700::1111]:444/ws").as_deref(),
        Some("2606:4700::1111")
    );
    for ip in [
        "0.0.0.0",
        "10.0.0.1",
        "192.168.1.1",
        "100.64.1.1",
        "169.254.1.1",
        "224.1.1.1",
        "::",
        "fe80::1",
        "fc00::99",
        "ff02::1",
        "::ffff:10.1.1.1",
        "2001:db8::1",
    ] {
        assert!(!allowed(ip.parse().unwrap()), "{ip}");
    }
}

pub(crate) async fn extension_pair(mode:&str)->Result<(Path,Path,tokio::process::Child)> {
    timeout(SETUP,pair("127.0.0.1",mode)).await?
}

async fn pair(host: &str, mode: &str) -> Result<(Path, Path, tokio::process::Child)> {
    let mut child = tokio::process::Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../scripts/test-p2p.mjs"
        ))
        .arg(mode)
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (mut a, left) = session(host.into(), [1; 32], Options::default());
    let (mut b, right) = session(
        host.into(),
        if mode == "wrong-token" {
            [2; 32]
        } else {
            [1; 32]
        },
        Options::default(),
    );
    let (server, cert) = Role::host()?;
    let viewer = Role::viewer(cert)?;
    let signals = async {
        while let Some(line) = lines.next_line().await? {
            let msg: Value = serde_json::from_str(&line)?;
            if msg["side"] == 0 {
                a.deliver(&msg);
            } else {
                b.deliver(&msg);
            }
        }
        bail!("UDP fixture stopped")
    };
    let result = tokio::select! {
        r=signals=>r,
        r=async {tokio::try_join!(left.connect(server),right.connect(viewer))} => r,
    };
    let (a, b) = result?;
    Ok((a, b, child))
}

#[tokio::test]
#[ignore = "requires Node and IPv4/IPv6 UDP loopback"]
async fn quic_roundtrip() -> Result<()> {
    for (addr, mode) in [
        ("127.0.0.1", ""),
        ("::1", ""),
        ("localhost", ""),
        ("127.0.0.1", "nat"),
    ] {
        let (mut a, mut b, _fixture) = timeout(SETUP, pair(addr, mode)).await??;
        let (mut send, _) = a.stream.take().unwrap();
        let (_, mut recv) = b.stream.take().unwrap();
        let mut packet = b"YLV2".to_vec();
        packet.extend_from_slice(include_bytes!("../testdata/green.h264"));
        send.write_all(&packet).await?;
        let mut buf = vec![0; packet.len()];
        timeout(Duration::from_secs(2), recv.read_exact(&mut buf)).await??;
        assert_eq!(packet, buf);
        eprintln!(
            "{} {} connected via {}",
            addr,
            mode,
            a.connection.remote_address()
        );
        a.connection.close(0u8.into(), b"done");
        timeout(Duration::from_secs(2), b.connection.closed()).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires Node and UDP loopback"]
async fn authentication_and_blocked_udp_never_activate_video() -> Result<()> {
    assert!(
        timeout(SETUP, pair("127.0.0.1", "wrong-token"))
            .await?
            .is_err()
    );
    assert!(
        timeout(Duration::from_secs(2), pair("127.0.0.1", "blocked"))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
#[cfg(any(windows, target_os = "macos"))]
#[ignore = "requires Node, UDP loopback and a video decoder"]
async fn nat_video_decodes_and_releases_route_on_disconnect() -> Result<()> {
    let (mut a, mut b, _fixture) = timeout(SETUP, pair("127.0.0.1", "nat")).await??;
    let (route, mut routes) = tokio::sync::watch::channel(None);
    let (writer, recv) = b.stream.take().unwrap();
    let lane = crate::datagram::Lane::Quic(b.connection.clone());
    let (tx, mut picture) = mpsc::channel(1);
    let reader = tokio::spawn(crate::lan::receive_native(
        recv,
        None,
        Some((Box::new(writer), lane)),
        None,
        move |frame| {
            if frame
                .stats
                .delivery
                .is_some_and(|d| d.frames > 0 && !d.fallback)
            {
                let _ = tx.try_send(frame);
            }
        },
    ));
    let sender = tokio::spawn(async move { send_video(&mut a, &route, true, |_| {}).await });
    timeout(SETUP, routes.changed()).await??;
    let queue = routes.borrow_and_update().clone().unwrap();
    // Pause longer than the LAN idle deadline, like a minimized viewer.
    tokio::time::sleep(Duration::from_millis(3300)).await;
    for packet in crate::datagram::sample_frames() {
        queue.send(packet).await?;
    }
    let frame = timeout(SETUP, picture.recv()).await?.unwrap();
    assert_eq!((frame.w, frame.h), (320, 180));
    assert!(
        crate::video_render::rgb(&frame)
            .pixels
            .iter()
            .all(|c| c.g() > 180 && c.r() < 60 && c.b() < 60)
    );
    b.connection.close(0u8.into(), b"test");
    timeout(SETUP, routes.changed()).await??;
    assert!(routes.borrow().is_none());
    assert!(timeout(SETUP, sender).await??.is_err());
    assert!(timeout(SETUP, reader).await??.is_err());
    Ok(())
}
#[tokio::test]
#[ignore = "requires local NAT fixture"]
async fn nat_independent_streams_and_shutdown() -> Result<()> {
    let (a, b, _fixture) = timeout(SETUP, pair("127.0.0.1", "nat")).await??;
    let (host, mut to_host) = crate::mux::Link::new();
    let (viewer, mut to_viewer) = crate::mux::Link::new();
    let exchange = async {
        while !host.live() || !viewer.live() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let file =
            Message::text(serde_json::json!({"type":"file","data":"x".repeat(131072)}).to_string());
        let input = Message::text(r#"{"type":"input","kind":"text","text":"sample"}"#);
        let mut sound = crate::audio::AUDIO_MAGIC.to_vec();
        sound.extend([1; 8192]);
        let audio = Message::binary(sound);
        let clip = Message::text(r#"{"type":"clipboard","text":"test"}"#);
        assert!(viewer.file(file.clone()));
        assert!(viewer.route(input.clone()).await.is_none());
        assert!(host.route(audio.clone()).await.is_none());
        assert!(host.route(clip.clone()).await.is_none());
        for (rx, expected) in [
            (&mut to_host, [file, input]),
            (&mut to_viewer, [audio, clip]),
        ] {
            let got = [rx.recv().await.unwrap(), rx.recv().await.unwrap()];
            assert!(expected.iter().all(|m| got.contains(m)));
        }
        Ok::<_, anyhow::Error>(())
    };
    timeout(SETUP, async {
        tokio::select! {
            r=host.run(a.connection.clone(),true)=>r,
            r=viewer.run(b.connection.clone(),false)=>r,
            r=exchange=>r,
        }
    })
    .await??;
    assert!(!viewer.live() && !host.live());
    assert!(matches!(to_host.try_recv(), Ok(Message::Close(None))));
    assert!(!viewer.file(Message::text("test")));
    assert!(host.route(Message::text("ping")).await.is_some());
    Ok(())
}
#[tokio::test]
#[ignore = "requires loopback STUN and a UDP rebind"]
async fn client_rebind_preserves_open_stream() -> Result<()> {
    let (mut host, mut viewer, _fixture) = timeout(SETUP, pair("127.0.0.1", "")).await??;
    let (_, mut read) = host.stream.take().unwrap();
    let (mut write, _) = viewer.stream.take().unwrap();
    let mut buf = [0; 3];
    write.write_all(b"one").await?;
    timeout(SETUP, read.read_exact(&mut buf)).await??;
    assert_eq!(&buf, b"one");
    let previous = viewer.endpoint.local_addr()?;
    let replacement = UdpSocket::bind("127.0.0.1:0").await?;
    let new_addr = replacement.local_addr()?;
    assert_ne!(previous, new_addr);
    viewer.endpoint.rebind(replacement.into_std()?)?;
    write.write_all(b"two").await?;
    timeout(SETUP, read.read_exact(&mut buf)).await??;
    assert_eq!(&buf, b"two");
    assert_eq!(host.connection.remote_address(), new_addr);
    Ok(())
}
#[test]
fn independent_listeners_are_bounded_and_filtered() {
    let a: SocketAddr = "127.0.0.1:3478".parse().unwrap();
    let b: SocketAddr = "127.0.0.1:3479".parse().unwrap();
    let third: SocketAddr = "127.0.0.1:3480".parse().unwrap();
    let nodes = [
        "192.168.1.1:8080",
        "127.0.0.1:53",
        "[::1]:3481",
        "127.0.0.1:3479",
    ]
    .map(str::to_string);
    assert_eq!(listeners(&[a, third, a], &nodes, true), vec![a, b, third]);
    assert_eq!(
        listeners(&[a], &nodes, false),
        vec!["[::1]:3481".parse::<SocketAddr>().unwrap()]
    );
}
#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
#[ignore = "switches between two OS loopback addresses during a QUIC transfer"]
async fn new_source_ip_keeps_file_and_control_streams() -> Result<()> {
    let (a, b, _fixture) = timeout(SETUP, pair("127.0.0.1", "")).await??;
    let (host, mut inbound) = crate::mux::Link::new();
    let (viewer, mut replies) = crate::mux::Link::new();
    let exchange = async {
        while !host.live() || !viewer.live() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let target = b.connection.remote_address().ip();
        let second: IpAddr = "127.0.0.2".parse()?;
        assert!(!move_client(&b.endpoint, target, b.endpoint.local_addr()?.ip()).await?);
        for seq in 0..10u8 {
            let mut chunk = crate::transfer::MAGIC.to_vec();
            chunk.resize(262144, seq);
            let file = Message::binary(chunk);
            assert!(viewer.file(file.clone()));
            if seq == 4 {
                assert!(move_client(&b.endpoint, target, second).await?);
            }
            assert_eq!(inbound.recv().await, Some(file));
            let reply = Message::text(format!(r#"{{"type":"pong","t":{seq}}}"#));
            assert!(host.route(reply.clone()).await.is_none());
            assert_eq!(replies.recv().await, Some(reply));
        }
        assert_eq!(a.connection.remote_address().ip(), second);
        assert!(host.live() && viewer.live());
        Ok::<_, anyhow::Error>(())
    };
    timeout(SETUP, async {
        tokio::select! {
            r=host.run(a.connection.clone(),true)=>r,
            r=viewer.run(b.connection.clone(),false)=>r,
            r=exchange=>r,
        }
    })
    .await??;
    Ok(())
}
