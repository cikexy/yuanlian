use super::*;
use data_encoding::HEXLOWER;
use ring::hkdf::{HKDF_SHA256, Prk};
use sha2::{Digest, Sha256};

mod compat {
    use super::*;

    // Frozen base-only peer. Do not build these offers from current constants.
    fn base() -> Value {
        json!(["fs_base_v2", "relay_blocks_v1", "direct_ext_v1"])
    }
    fn limits() -> Value {
        json!({"block":131072,"relay_fragment":4096,"direct_fragment":16384})
    }
    async fn next(rx: &mut mpsc::Receiver<Message>) -> Result<Value> {
        let msg = timeout(Duration::from_secs(2), rx.recv())
            .await?
            .context("missing reply")?;
        Ok(serde_json::from_str(msg.to_text()?)?)
    }

    #[tokio::test]
    async fn base_viewer_retry_is_idempotent_and_scoped() -> Result<()> {
        let (link, _inbox) = crate::mux::Link::new();
        let (tx, mut rx) = mpsc::channel(4);
        let host = Session::start(
            "active",
            &link,
            tx,
            "test",
            Some(Policy {
                access: Arc::new(Default::default),
                roots: Arc::new(Vec::new),
                audit: Arc::new(|_| {}),
            }),
        );
        let mut hello = json!({"type":"yl_ext","kind":"ExtHello","request_id":"active","hello_id":id(),
            "versions":[1],"features":base(),"limits":limits()});
        let mut stale = hello.clone();
        stale["request_id"] = json!("prior");
        host.signal(stale, false);
        host.signal(hello.clone(), true);
        hello["hello_id"] = json!(id());
        host.signal(hello.clone(), false);
        let reply = next(&mut rx).await?;
        assert_eq!(reply["hello_id"], hello["hello_id"]);
        assert_eq!(reply["selected"], base());
        assert_eq!(reply["pty_v1"], false);
        assert!(valid_id(reply["epoch"].as_str().unwrap()));
        host.signal(hello, false);
        assert_eq!(next(&mut rx).await?, reply);
        assert_eq!(host.terminal.direct(), None);
        Ok(())
    }

    #[tokio::test]
    async fn base_host_cannot_enable_unsupported_features() -> Result<()> {
        let (link, _inbox) = crate::mux::Link::new();
        let (tx, mut rx) = mpsc::channel(4);
        let viewer = Session::with_terminal("active", &link, tx, "test", None, None, true);
        let hello = next(&mut rx).await?;
        let mut reply = json!({"type":"yl_ext","kind":"ExtReady","request_id":"active","hello_id":id(),
            "epoch":id(),"selected":base(),"limits":limits(),"pty_v1":true});
        viewer.signal(reply.clone(), false);
        reply["hello_id"] = hello["hello_id"].clone();
        viewer.signal(reply, false);
        timeout(Duration::from_secs(2), async {
            while viewer.client.direct().is_none() {
                tokio::task::yield_now().await
            }
        })
        .await?;
        assert_eq!(viewer.client.direct(), Some(false));
        assert!(!viewer.client.advanced());
        assert_eq!(viewer.terminal.direct(), None);
        Ok(())
    }

    #[tokio::test]
    async fn unsupported_version_leaves_desktop_queue_available() -> Result<()> {
        let (link, _inbox) = crate::mux::Link::new();
        let (tx, mut rx) = mpsc::channel(4);
        let host = Session::start(
            "active",
            &link,
            tx.clone(),
            "test",
            Some(Policy {
                access: Arc::new(Default::default),
                roots: Arc::new(Vec::new),
                audit: Arc::new(|_| {}),
            }),
        );
        host.signal(
            json!({"type":"yl_ext","kind":"ExtHello","request_id":"active","hello_id":id(),
            "versions":[999],"features":base(),"limits":limits()}),
            false,
        );
        timeout(Duration::from_secs(2), async {
            while !host.task.is_finished() {
                tokio::task::yield_now().await
            }
        })
        .await?;
        assert_eq!(host.client.direct(), None);
        let ping = Message::text(r#"{"type":"ping","t":123}"#);
        tx.try_send(ping.clone())?;
        assert_eq!(rx.try_recv()?, ping);
        Ok(())
    }
}

#[tokio::test]
async fn read_split_coalesced_truncated_and_oversize() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let (mut writer, mut reader) = tokio::io::duplex(256);
    let b = [23u8; 32];
    let send = async {
        writer.write_all(&[0]).await?;
        tokio::task::yield_now().await;
        writer.write_all(&[0, 0, 32]).await?;
        writer.write_all(&b).await?;
        writer
            .write_all(&[&32u32.to_be_bytes()[..], &b, &32u32.to_be_bytes(), &b[..8]].concat())
            .await?;
        writer.shutdown().await
    };
    let receive = async {
        assert_eq!(wire::read(&mut reader).await?, b);
        assert_eq!(wire::read(&mut reader).await?, b);
        assert!(wire::read(&mut reader).await.is_err());
        Ok::<_, anyhow::Error>(())
    };
    let (sent, received) = tokio::join!(send, receive);
    sent?;
    received?;
    for bad in [0u32, 8, 32769, u32::MAX] {
        assert!(wire::read(&mut &bad.to_be_bytes()[..]).await.is_err());
    }
    Ok(())
}
#[test]
fn block_needs_job_and_bind_never_uses_relay() -> Result<()> {
    let c = context(false);
    let p = Packet::new("", u32::MAX, json!({"kind":"ExtBind"}));
    let mut bad = block(12);
    bad.job.clear();
    for item in [p, bad] {
        let (frame, _) = wire::Frames::new(&c, item)?.next()?;
        assert!(wire::Assembly::default().push(&c, &frame).is_err());
    }
    Ok(())
}
#[test]
fn exporter_vector_and_binding_validation() {
    fn expand(secret: &[u8], label: &[u8], ctx: &[u8]) -> [u8; 32] {
        let mut info = vec![0, 32, (6 + label.len()) as u8];
        info.extend(b"tls13 ");
        info.extend(label);
        info.push(32);
        info.extend(ctx);
        let mut out = [0; 32];
        Prk::new_less_safe(HKDF_SHA256, secret)
            .expand(&[&info], HKDF_SHA256)
            .unwrap()
            .fill(&mut out)
            .unwrap();
        out
    }
    let empty = Sha256::digest([]);
    let d = expand(&(0..32).collect::<Vec<u8>>(), binding::LABEL, &empty);
    assert_eq!(
        HEXLOWER.encode(&d),
        "e92150da88296b5933df00bc57645981dc592858d933788e91ac09b175cf36b5"
    );
    let expected = expand(&d, b"exporter", &empty);
    let hex = HEXLOWER.encode(&expected);
    assert_eq!(
        hex,
        "34a93b1dd3c2b63ebc1bced0d7d37ade4e53c057e4d368578a5bef73771e2a1b"
    );
    assert!(binding::matches_binding(&json!(hex), &expected));
    for bad in [
        hex.to_uppercase(),
        hex[2..].into(),
        hex.replacen('3', "2", 1),
        "zz".repeat(32),
    ] {
        assert!(!binding::matches_binding(&json!(bad), &expected));
    }
}
fn context(direct: bool) -> wire::Context {
    wire::Context {
        request: "req".into(),
        epoch: id(),
        generation: 2,
        direct,
    }
}
fn block(n: usize) -> Packet {
    let mut p = Packet::new(&id(), 0, json!({"kind":"TransferBlock"}));
    p.bytes = vec![7; n];
    p
}
#[test]
fn fragment_limits_offsets_and_epochs() -> Result<()> {
    for direct in [true, false] {
        let c = context(direct);
        let mut frames = wire::Frames::new(&c, block(BLOCK))?;
        let mut assembly = wire::Assembly::default();
        let (first, n) = frames.next()?;
        assert_eq!(n, c.slice());
        assert!(assembly.push(&context(direct), &first).is_err());
        assert!(assembly.push(&c, &first[..9]).is_err());
        assert!(assembly.push(&c, &first)?.is_none());
        assert!(assembly.push(&c, &first).is_err());
        let (second, _) = frames.next()?;
        assert!(wire::Assembly::default().push(&c, &second).is_err());
        assert!(assembly.push(&c, &second)?.is_none());
        while !frames.done() {
            let (b, n) = frames.next()?;
            assert!(n <= c.slice());
            let p = assembly.push(&c, &b)?;
            assert_eq!(p.is_some(), frames.done());
            if let Some(p) = p {
                assert_eq!(p.bytes, vec![7; BLOCK]);
            }
        }
        assert!(wire::Frames::new(&c, block(BLOCK + 1)).is_err());
        assert!(wire::Frames::new(&c, block(0)).is_err());
    }
    Ok(())
}
#[tokio::test]
async fn p0_preempts_relay_fragments() -> Result<()> {
    let c = context(false);
    let (out, queues) = scheduler::queues();
    let (tx, mut rx) = mpsc::channel(1);
    let stop = Stop::default();
    out.send(block(BLOCK), &stop)?;
    let pump = tokio::spawn(async move {
        scheduler::pump(&c, queues, &tx, None, &mut Default::default()).await
    });
    let first = rx.recv().await.unwrap();
    assert!(first.len() < 8192);
    out.send(
        Packet::new(&id(), u32::MAX, json!({"kind":"TransferCancel"})),
        &stop,
    )?;
    let mut found = false;
    for _ in 0..4 {
        let data = rx.recv().await.unwrap().into_data();
        if data.windows(14).any(|s| s == b"TransferCancel") {
            found = true;
            break;
        }
    }
    assert!(found);
    pump.abort();
    Ok(())
}
#[tokio::test]
async fn compat_old_host_gets_only_two_identical_probes() {
    let (link, _) = crate::mux::Link::new();
    let (tx, mut rx) = mpsc::channel(3);
    let session = Session::start("legacy", &link, tx, "legacy", None);
    let first = rx.recv().await.unwrap();
    let now = tokio::time::Instant::now();
    let second = rx.recv().await.unwrap();
    assert_eq!(first, second);
    assert!(now.elapsed() >= Duration::from_secs(5));
    assert!(rx.recv().await.is_none());
    assert_eq!(session.client.direct(), None);
    assert!(now.elapsed() >= Duration::from_secs(10));
}

#[test]
fn compressed_fragments_charge_original_length() -> Result<()> {
    for len in [1, 1024, 4097, 65535, BLOCK] {
        let mut p = block(len);
        p.body["raw_len"] = json!(BLOCK);
        let mut f = wire::Frames::new(&context(false), p)?;
        let mut total = 0;
        while !f.done() {
            total += f.charge();
            f.next()?;
        }
        assert_eq!(total, BLOCK);
    }
    Ok(())
}

#[tokio::test]
async fn terminal_keys_and_file_fairness() -> Result<()> {
    let c = context(false);
    let (out, queues) = scheduler::queues();
    let (tx, mut rx) = mpsc::channel(16);
    let stop = Stop::default();
    let addr = crate::terminal::wire::Address::tab(&id());
    use crate::terminal::wire::Direction;
    out.send(block(4096), &stop)?;
    for offset in 0..6 {
        out.send(
            addr.data(Direction::Output, offset, b"a", false, false)?,
            &stop,
        )?;
    }
    out.send(addr.data(Direction::Input, 0, b"b", false, true)?, &stop)?;
    let context = c.clone();
    let task = tokio::spawn(async move {
        scheduler::pump(&context, queues, &tx, None, &mut Default::default()).await
    });
    let mut a = wire::Assembly::default();
    for i in 0..8 {
        let b = rx.recv().await.unwrap().into_data();
        let p = a.push(&c, &b)?.unwrap();
        if i == 0 {
            assert_eq!(p.bytes, b"b")
        } else if i == 5 {
            assert_eq!(p.kind(), "TransferBlock")
        } else {
            assert_eq!(p.bytes, b"a")
        }
    }
    task.abort();
    Ok(())
}
#[tokio::test]
async fn congested_writer_recovers_even_if_idle() -> Result<()> {
    let c = context(false);
    let (out, queues) = scheduler::queues();
    let stop = Stop::default();
    let (tx, mut rx) = mpsc::channel(1);
    for _ in 0..4 {
        out.send(
            Packet::new("", u32::MAX, json!({"kind":"TerminalList"})),
            &stop,
        )?;
    }
    let task = tokio::spawn(async move {
        scheduler::pump(&c, queues, &tx, None, &mut Default::default()).await
    });
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(90)).await;
        rx.recv().await.unwrap();
    }
    rx.recv().await.unwrap();
    assert!(out.congested());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(!out.congested());
    task.abort();
    Ok(())
}
