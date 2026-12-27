//! Optional persistent hardware H.264 pipeline. Never drop compressed chunks:
//! skip stale captures before encoding and display the newest complete output.
use crate::lan::{Raw, Source, latest};
use anyhow::{Result, bail, ensure};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, Command},
    time::timeout,
};

pub struct Decoded {
    pub image: image::RgbaImage,
    pub bytes: usize,
    pub decode_ms: Option<u32>,
}

fn executable() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("YUANLIAN_FFMPEG") {
        let path = PathBuf::from(path);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let bundled = std::env::current_exe().ok()?.with_file_name(name);
    if bundled.is_file() {
        return Some(bundled);
    }
    #[cfg(target_os = "macos")]
    for path in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
        let file = PathBuf::from(path);
        if file.is_file() {
            return Some(file);
        }
    }
    None
}

fn command() -> Option<Command> {
    let mut cmd = Command::new(executable()?);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-filter_threads",
            "2",
        ]);
    Some(cmd)
}

fn dimensions(raw: &Raw) -> (u32, u32) {
    let (w, h) = raw.pixels.dimensions();
    let out = w.min(raw.max_width) & !1;
    (
        out,
        ((u64::from(h) * u64::from(out) / u64::from(w.max(1))) as u32) & !1,
    )
}

pub fn encoder(raw: &Raw) -> Option<Child> {
    let mut cmd = command()?;
    let (w, h) = raw.pixels.dimensions();
    let (width, height) = dimensions(raw);
    if width < 64 || height < 64 || height > 8192 {
        return None;
    }
    let fps = raw.fps;
    let bitrate = (u64::from(width) * u64::from(height) * u64::from(fps) * u64::from(raw.quality)
        / 500)
        .clamp(1_000_000, 80_000_000);
    cmd.args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        &format!("{w}x{h}"),
        "-r",
        &fps.to_string(),
        "-i",
        "pipe:0",
        "-an",
        "-vf",
        &format!("scale={width}:{height}:flags=fast_bilinear,format=nv12"),
    ]);
    if cfg!(target_os = "macos") {
        cmd.args([
            "-c:v",
            "h264_videotoolbox",
            "-realtime",
            "1",
            "-allow_sw",
            "0",
        ]);
    } else if cfg!(windows) {
        cmd.args([
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p1",
            "-tune",
            "ull",
            "-zerolatency",
            "1",
            "-delay",
            "0",
        ]);
    } else {
        return None;
    }
    cmd.args([
        "-bf",
        "0",
        "-g",
        &fps.to_string(),
        "-b:v",
        &bitrate.to_string(),
        "-flush_packets",
        "1",
        "-f",
        "h264",
        "pipe:1",
    ])
    .spawn()
    .ok()
}

pub fn decoder() -> Option<Command> {
    let mut cmd = command()?;
    let accel = if cfg!(target_os = "macos") {
        "videotoolbox"
    } else if cfg!(windows) {
        "d3d11va"
    } else {
        return None;
    };
    cmd.args([
        "-hwaccel",
        accel,
        "-probesize",
        "32",
        "-analyzeduration",
        "1",
        "-flags",
        "low_delay",
        "-threads",
        "1",
        "-f",
        "h264",
        "-i",
        "pipe:0",
        "-an",
        "-fps_mode",
        "passthrough",
    ]);
    Some(cmd)
}

pub async fn send(
    mut child: Child,
    first: Arc<Raw>,
    mut source: Source,
    mut socket: impl AsyncWrite + Unpin,
    record: impl Fn(u64, usize) + Sync,
) -> Result<()> {
    let (width, height) = dimensions(&first);
    socket.write_u8(1).await?;
    socket.write_u32(width).await?;
    socket.write_u32(height).await?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let feed = async {
        let input_size = first.pixels.dimensions();
        let quality = first.quality;
        let mut frame = first;
        loop {
            if frame.pixels.dimensions() != input_size
                || dimensions(&frame) != (width, height)
                || frame.quality != quality
            {
                return Ok::<(), anyhow::Error>(());
            }
            timeout(
                Duration::from_secs(2),
                input.write_all(frame.pixels.as_raw()),
            )
            .await??;
            record(1, 0);
            frame = latest(&mut source).await?;
        }
    };
    let transmit = async {
        let mut buf = vec![0; 64 * 1024];
        loop {
            let n = timeout(Duration::from_secs(3), output.read(&mut buf)).await??;
            if n == 0 {
                break;
            }
            timeout(Duration::from_secs(1), async {
                socket.write_all(&buf[..n]).await?;
                socket.flush().await
            })
            .await??;
            record(0, n);
        }
        Err(anyhow::anyhow!("hardware encoder stopped"))
    };
    tokio::select! {
        r=feed=>r,
        r=transmit=>r,
        _=child.wait()=>bail!("encoder stopped"),
    }
}

pub async fn receive(
    mut cmd: Command,
    mut stream: impl AsyncRead + Unpin,
    mut display: impl FnMut(Decoded),
) -> Result<()> {
    let mut size = [0; 8];
    timeout(Duration::from_secs(2), stream.read_exact(&mut size)).await??;
    let width = u32::from_be_bytes(size[..4].try_into()?);
    let height = u32::from_be_bytes(size[4..].try_into()?);
    ensure!(
        (64..=3840).contains(&width)
            && (64..=8192).contains(&height)
            && width * height <= 12_000_000
    );
    let mut child = cmd
        .args([
            "-vf",
            &format!("scale={width}:{height}:flags=fast_bilinear"),
            "-pix_fmt",
            "rgba",
            "-flush_packets",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let bytes = std::sync::atomic::AtomicUsize::new(0);
    let feed = async {
        let mut buf = vec![0; 64 * 1024];
        loop {
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            bytes.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            input.write_all(&buf[..n]).await?;
        }
        Err(anyhow::anyhow!("LAN stream closed"))
    };
    let render = async {
        loop {
            let mut image = image::RgbaImage::new(width, height);
            if timeout(Duration::from_secs(3), output.read_exact(&mut image))
                .await?
                .is_err()
            {
                break;
            }
            display(Decoded {
                image,
                bytes: bytes.swap(0, std::sync::atomic::Ordering::Relaxed),
                decode_ms: None,
            });
        }
        Err(anyhow::anyhow!("decoder stopped"))
    };
    tokio::select! {
        r=feed=>r,
        r=render=>r,
        _=child.wait()=>bail!("decoder stopped"),
    }
}
