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
    let (mut a, left) = session(host.into(), [1; 32]);
    let (mut b, right) = session(
        host.into(),
        if mode == "wrong-token" {
            [2; 32]
        } else {
            [1; 32]
        },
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
