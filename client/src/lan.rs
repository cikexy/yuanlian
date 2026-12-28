//! One authenticated, video-only LAN stream per approved relay session.
//! The relay remains the authority for pairing, input, and disconnect.
use crate::{host_state::HostState, video};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{ClientConfig, RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer},
};
use tokio_tungstenite::tungstenite::Message;

const NAME: &str = "session.yuanlian.invalid";
const HANDSHAKE: Duration = Duration::from_secs(3);
const MAX_JPEG: usize = 32 * 1024 * 1024;

pub struct Raw {
    pub pixels: image::RgbaImage,
    pub max_width: u32,
    pub quality: u8,
    pub fps: u32,
}
pub type Frames = watch::Sender<Option<Arc<Raw>>>;
pub type Source = watch::Receiver<Option<Arc<Raw>>>;
pub async fn latest(source: &mut Source) -> Result<Arc<Raw>> {
    source.changed().await?;
    source
        .borrow_and_update()
        .clone()
        .ok_or_else(|| anyhow::anyhow!("empty capture"))
}
pub struct Host {
    pub local_ip: IpAddr,
    pub request: String,
    pub control: mpsc::Sender<Message>,
}

#[derive(Serialize, Deserialize)]
struct Offer {
    #[serde(default)]
    native: bool,
    address: SocketAddrV4,
    certificate: Vec<u8>,
    token: [u8; 32],
}

fn neighbors(local: Ipv4Addr, remote: Ipv4Addr) -> bool {
    local.is_private()
        && remote.is_private()
        && local != remote
        && local.octets()[..3] == remote.octets()[..3]
        && !matches!(remote.octets()[3], 0 | 255)
}

impl Host {
    pub async fn serve(self, frames: Frames, state: Arc<HostState>, route: crate::native::Route) {
        let IpAddr::V4(local) = self.local_ip else {
            return;
        };
        if !local.is_private() {
            return;
        }
        let mut allow_hardware = true;
        let mut native = crate::native::enabled();
        // Refresh the offer after a resolution change. Never loop on a broken
        // device or network. No subscriber during setup means JPEG via relay.
        for _ in 0..8 {
            let Ok(Ok((mut socket, hardware))) =
                timeout(HANDSHAKE, self.accept(local, native)).await
            else {
                return;
            };
            if hardware == 2 && native {
                native = false; // Never retry the same failing backend within a session.
                let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
                route.send_replace(Some(tx));
                let result = async {
                    socket.write_u8(2).await?;
                    while let Some(packet) = timeout(HANDSHAKE, rx.recv()).await? {
                        ensure!(!packet.is_empty(), "native encoder stopped");
                        timeout(Duration::from_secs(1), async {
                            socket.write_u32(packet.len() as u32).await?;
                            socket.write_all(&packet).await?;
                            socket.flush().await
                        })
                        .await??;
                        state.record_frame(packet.len());
                    }
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                route.send_replace(None);
                if let Err(error) = result {
                    state.log("info", format!("原生直连结束：{error}"));
                }
                continue;
            }
            let mut source = frames.subscribe();
            if hardware == 1 && allow_hardware {
                let Ok(first) = latest(&mut source).await else {
                    return;
                };
                if let Some(encoder) = video::encoder(&first) {
                    let result = video::send(encoder, first, source, &mut socket, |frames, n| {
                        state.record_video_chunk(frames, n)
                    })
                    .await;
                    if result.is_err() {
                        allow_hardware = false;
                        state.log("info", "硬件视频通道已关闭，尝试局域网 JPEG");
                    }
                    continue;
                }
            }
            let _ = send_jpeg(&mut socket, source, |n| state.record_frame(n)).await;
            state.log("info", "局域网画面通道已关闭，恢复中继传输");
            return;
        }
    }

    async fn accept(
        &self,
        local: Ipv4Addr,
        native: bool,
    ) -> Result<(tokio_rustls::server::TlsStream<TcpStream>, u8)> {
        let listener = TcpListener::bind((local, 0)).await?;
        let address = SocketAddrV4::new(local, listener.local_addr()?.port());
        let rcgen::CertifiedKey { cert, key_pair } =
            rcgen::generate_simple_self_signed(vec![NAME.to_owned()])?;
        let config = ServerConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
        )?;
        let offer = Offer {
            native,
            address,
            certificate: cert.der().to_vec(),
            token: rand::random(),
        };
        let message =
            serde_json::json!({"type":"lan_video","requestId":self.request,"offer":offer});
        self.control
            .try_send(Message::Text(message.to_string().into()))?;
        let (socket, peer) = listener.accept().await?;
        ensure!(
            matches!(peer.ip(),IpAddr::V4(ip) if neighbors(local,ip) || (cfg!(test) && ip.is_loopback() && local.is_loopback()))
        );
        socket.set_nodelay(true)?;
        let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket).await?;
        let mut token = [0; 32];
        stream.read_exact(&mut token).await?;
        ensure!(offer.token == token);
        let hardware = stream.read_u8().await?;
        ensure!(hardware <= 1 || (hardware == 2 && native));
        Ok((stream, hardware))
    }
}

async fn send_jpeg(
    mut socket: impl tokio::io::AsyncWrite + Unpin,
    mut source: Source,
    mut record: impl FnMut(usize),
) -> Result<()> {
    socket.write_u8(0).await?;
    loop {
        let raw = latest(&mut source).await?;
        let jpeg = tokio::task::spawn_blocking(move || {
            crate::host_capture::encode_capture(&raw.pixels, raw.max_width, raw.quality)
        })
        .await??;
        ensure!(jpeg.jpeg.len() <= MAX_JPEG, "oversized JPEG");
        timeout(Duration::from_secs(1), async {
            socket.write_u32(jpeg.jpeg.len() as u32).await?;
            socket.write_all(&jpeg.jpeg).await?;
            socket.flush().await
        })
        .await??;
        record(jpeg.jpeg.len());
    }
}

async fn connect(offer: Offer, hardware: u8) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    ensure!(offer.certificate.len() <= 2048);
    let mut roots = RootCertStore::empty();
    roots.add(offer.certificate.clone().into())?;
    let config = ClientConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let socket = TcpStream::connect(offer.address).await?;
    socket.set_nodelay(true)?;
    let mut stream = TlsConnector::from(Arc::new(config))
        .connect(NAME.try_into()?, socket)
        .await?;
    ensure!(
        stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certs| certs.first())
            .is_some_and(|c| c.as_ref() == offer.certificate)
    );
    stream.write_all(&offer.token).await?;
    stream.write_u8(hardware).await?;
    stream.flush().await?;
    Ok(stream)
}

pub async fn receive(
    local: IpAddr,
    value: serde_json::Value,
    display: impl FnMut(video::Decoded),
    native_display: impl FnMut(Arc<crate::native::Picture>),
) -> Result<()> {
    let offer: Offer = serde_json::from_value(value)?;
    ensure!(offer.address.port() >= 1024);
    ensure!(matches!(local,IpAddr::V4(ip) if neighbors(ip,*offer.address.ip())));
    let decoder = video::decoder();
    let mode = if offer.native && crate::native::enabled() {
        2
    } else {
        decoder.is_some() as u8
    };
    let stream = timeout(HANDSHAKE, connect(offer, mode)).await??;
    if mode != 2 {
        return receive_stream(stream, decoder, display).await;
    }
    receive_native(stream, native_display).await
}

async fn receive_native(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    mut native_display: impl FnMut(Arc<crate::native::Picture>),
) -> Result<()> {
    ensure!(timeout(HANDSHAKE, stream.read_u8()).await?? == 2);
    let (input, mut frames) = crate::native::worker();
    let read = async {
        loop {
            let len = timeout(HANDSHAKE, stream.read_u32()).await?? as usize;
            ensure!(
                len > 0 && len <= crate::native::LIMIT,
                "oversized native packet"
            );
            let mut packet = vec![0; len];
            let start = std::time::Instant::now();
            timeout(HANDSHAKE, stream.read_exact(&mut packet)).await??;
            let elapsed = start.elapsed().as_micros() as u32;
            timeout(HANDSHAKE, input.send((packet, Some(elapsed)))).await??;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let render = async {
        while frames.changed().await.is_ok() {
            if let Some(p) = frames.borrow_and_update().clone() {
                native_display(p);
            }
        }
        bail!("hardware decode stopped")
    };
    tokio::select! {r=read=>r,r=render=>r}
}

async fn receive_stream(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    decoder: Option<tokio::process::Command>,
    mut display: impl FnMut(video::Decoded),
) -> Result<()> {
    match timeout(HANDSHAKE, stream.read_u8()).await?? {
        0 => {
            // Read while decoding so a slow viewer never builds up a queue of old desktops.
            let (tx, mut rx) = watch::channel(None);
            let read = async {
                let mut total = 0usize;
                loop {
                    let bytes = timeout(HANDSHAKE, async {
                        let len = stream.read_u32().await? as usize;
                        ensure!(len > 0 && len <= MAX_JPEG);
                        let mut bytes = vec![0; len];
                        stream.read_exact(&mut bytes).await?;
                        Ok::<_, anyhow::Error>(bytes)
                    })
                    .await??;
                    total = total.wrapping_add(bytes.len());
                    if tx.send(Some((Arc::new(bytes), total))).is_err() {
                        break;
                    }
                }
                Ok::<(), anyhow::Error>(())
            };
            let decode = async {
                let mut previous = 0;
                while rx.changed().await.is_ok() {
                    let Some((bytes, total)) = rx.borrow_and_update().clone() else {
                        continue;
                    };
                    let len = total.wrapping_sub(previous);
                    previous = total;
                    let start = std::time::Instant::now();
                    let image = tokio::task::spawn_blocking(move || {
                        let mut decoder = image::ImageReader::with_format(
                            std::io::Cursor::new(bytes.as_slice()),
                            image::ImageFormat::Jpeg,
                        );
                        let mut limits = image::Limits::default();
                        limits.max_image_width = Some(3840);
                        limits.max_image_height = Some(8192);
                        limits.max_alloc = Some(128 * 1024 * 1024);
                        decoder.limits(limits);
                        decoder.decode().map(|img| img.into_rgba8())
                    })
                    .await??;
                    display(video::Decoded {
                        image,
                        bytes: len,
                        decode_ms: Some(start.elapsed().as_millis() as u32),
                    });
                }
                Ok::<(), anyhow::Error>(())
            };
            tokio::select! {r=read=>r, r=decode=>r}
        }
        1 if decoder.is_some() => video::receive(decoder.unwrap(), stream, display).await,
        _ => bail!("unsupported LAN stream"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offers_stay_on_the_local_private_network() {
        let local = Ipv4Addr::new(10, 10, 10, 25);
        assert!(neighbors(local, Ipv4Addr::new(10, 10, 10, 24)));
        for target in [
            local,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(10, 10, 11, 24),
            Ipv4Addr::new(10, 10, 10, 255),
            Ipv4Addr::new(8, 8, 8, 8),
        ] {
            assert!(!neighbors(local, target));
        }
    }
    #[tokio::test]
    async fn direct_jpeg_releases_capture_to_relay_on_disconnect() {
        let (tx, source) = watch::channel(None);
        let (host, viewer) = tokio::io::duplex(2048);
        let frame = Arc::new(Raw {
            pixels: image::RgbaImage::from_pixel(800, 600, image::Rgba([25, 170, 65, 255])),
            max_width: 640,
            quality: 70,
            fps: 60,
        });
        let sender = tokio::spawn(send_jpeg(host, source, |_| {}));
        tx.send(Some(frame.clone())).unwrap();
        let (ready, mut received) = mpsc::channel(1);
        let reader = tokio::spawn(receive_stream(viewer, None, move |frame| {
            ready.try_send(frame.image.dimensions()).unwrap()
        }));
        assert_eq!(
            timeout(HANDSHAKE, received.recv()).await.unwrap(),
            Some((640, 480))
        );
        reader.abort();
        let _ = reader.await;
        tx.send(Some(frame)).unwrap();
        assert!(timeout(HANDSHAKE, sender).await.unwrap().unwrap().is_err());
        assert!(tx.is_closed());
    }
    #[tokio::test]
    #[ignore = "requires local hardware encoder, decoder and FFmpeg"]
    async fn hardware_roundtrip() -> Result<()> {
        let (control, mut rx) = mpsc::channel(1);
        let host = Host {
            control,
            request: "test".into(),
            local_ip: Ipv4Addr::LOCALHOST.into(),
        };
        let task = tokio::spawn(async move { host.accept(Ipv4Addr::LOCALHOST, false).await });
        let msg = rx.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text().unwrap())?;
        let mut client = connect(serde_json::from_value(value["offer"].clone())?, 1).await?;
        let (server, hw) = task.await??;
        assert_eq!(hw, 1);
        let (tx, source) = watch::channel(None);
        let frame = Arc::new(Raw {
            pixels: image::RgbaImage::from_pixel(1920, 1080, image::Rgba([25, 170, 65, 255])),
            max_width: 1920,
            quality: 70,
            fps: 60,
        });
        let encoder = video::encoder(&frame).expect("encoder");
        let decoder = video::decoder().expect("decoder");
        let start = std::time::Instant::now();
        let mut count = 0;
        let mut first = None;
        let mut last = None;
        let receive = async {
            ensure!(client.read_u8().await? == 1);
            video::receive(decoder, client, |out| {
                assert_eq!(out.image.dimensions(), (1920, 1080));
                assert!(out.image.get_pixel(20, 20)[1].abs_diff(170) < 10);
                first.get_or_insert(start.elapsed());
                last = Some(start.elapsed());
                count += 1;
            })
            .await
        };
        let send = video::send(encoder, frame.clone(), source, server, |_, _| {});
        let feed = async {
            let mut tick = tokio::time::interval(Duration::from_micros(16667));
            loop {
                tick.tick().await;
                if start.elapsed() >= Duration::from_secs(4) {
                    break;
                }
                tx.send(Some(frame.clone())).unwrap();
            }
        };
        tokio::select! {
            r=send=>r?,
            r=receive=>r?,
            _=feed=>{},
        }
        println!("TLS + H264 1080p: {count} frames, first {first:?}, last {last:?}");
        assert!(count >= 20);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_native_length_closes_before_allocation() {
        let (mut sender, receiver) = tokio::io::duplex(16);
        sender.write_u8(2).await.unwrap();
        sender.write_u32(u32::MAX).await.unwrap();
        let result = receive_native(receiver, |_| panic!("unexpected frame")).await;
        assert!(result.unwrap_err().to_string().contains("oversized"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires hardware H.264 decoder, sends only a synthetic green frame over loopback"]
    async fn native_tls_roundtrip() -> Result<()> {
        let (control, mut rx) = mpsc::channel(1);
        let host = Host {
            control,
            request: "local-test".into(),
            local_ip: Ipv4Addr::LOCALHOST.into(),
        };
        let task = tokio::spawn(async move { host.accept(Ipv4Addr::LOCALHOST, true).await });
        let msg = rx.recv().await.unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
        let offer: Offer = serde_json::from_value(value["offer"].clone())?;
        ensure!(offer.native);
        let client = connect(offer, 2).await?;
        let (mut sender, mode) = task.await??;
        ensure!(mode == 2);
        sender.write_u8(mode).await?;
        let (ready, mut output) = mpsc::channel(1);
        let reader = tokio::spawn(receive_native(client, move |p| {
            let _ = ready.try_send(p);
        }));
        for seq in 0u32..4 {
            let mut packet = b"YLV2".to_vec();
            for v in [(320 << 16) | 180, 1, seq, 123, 456] {
                packet.extend(v.to_be_bytes());
            }
            packet.extend(include_bytes!("testdata/green.h264"));
            sender.write_u32(packet.len() as u32).await?;
            sender.write_all(&packet).await?;
            sender.flush().await?;
        }
        let frame = timeout(HANDSHAKE, output.recv())
            .await?
            .ok_or_else(|| anyhow::anyhow!("decoder stopped"))?;
        reader.abort();
        assert_eq!((frame.w, frame.h), (320, 180));
        assert_eq!((frame.stats.capture_us, frame.stats.encode_us), (123, 456));
        assert!(frame.stats.read_us.is_some());
        let rgb = crate::video_render::rgb(&frame);
        assert!(
            rgb.pixels
                .iter()
                .all(|p| p.g() > 180 && p.r() < 60 && p.b() < 60)
        );
        Ok(())
    }

    #[tokio::test]
    async fn paired_stream_requires_session_token() {
        for valid in [false, true] {
            let (control, mut rx) = mpsc::channel(1);
            let host = Host {
                control,
                request: "test".into(),
                local_ip: Ipv4Addr::LOCALHOST.into(),
            };
            let task = tokio::spawn(async move { host.accept(Ipv4Addr::LOCALHOST, false).await });
            let msg = rx.recv().await.unwrap();
            let value: serde_json::Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            let mut offer: Offer = serde_json::from_value(value["offer"].clone()).unwrap();
            if !valid {
                offer.token[0] ^= 1;
            }
            let _client = connect(offer, 1).await.unwrap();
            assert_eq!(task.await.unwrap().is_ok(), valid);
        }
    }
}
