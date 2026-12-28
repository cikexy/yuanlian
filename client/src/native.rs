//! Native H.264 access units. Contexts never cross worker threads.
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8] = b"YLV2";
pub const LIMIT: usize = 12 * 1024 * 1024;
const HEADER: usize = 24;
pub fn enabled() -> bool {
    cfg!(any(all(windows, target_env = "msvc"), target_os = "macos"))
        && std::env::var_os("YUANLIAN_DISABLE_NATIVE_VIDEO").is_none()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub display: u32,
    pub width: u32,
    pub fps: u32,
    pub quality: u8,
}
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub backend: u32,
    pub capture_us: u32,
    pub encode_us: u32,
    pub read_us: Option<u32>,
    pub decode_us: u32,
}
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub nv12: Vec<u8>,
    pub stats: Stats,
    pub bytes: usize,
}
fn check_size(w: u32, h: u32) -> Result<()> {
    ensure!(
        (64..=3840).contains(&w)
            && (64..=8192).contains(&h)
            && (w | h) & 1 == 0
            && w * h <= 12_000_000,
        "invalid video dimensions"
    );
    Ok(())
}

#[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
mod ffi {
    use std::ffi::c_void;
    unsafe extern "C" {
        pub fn yl_encoder_open(
            id: u32,
            width: u32,
            fps: u32,
            q: u32,
            info: *mut u32,
        ) -> *mut c_void;
        pub fn yl_encoder_next(enc: *mut c_void, packet: *mut *const u8, times: *mut u32) -> i32;
        pub fn yl_encoder_close(enc: *mut c_void);
        pub fn yl_decoder_open(w: u32, h: u32) -> *mut c_void;
        pub fn yl_decode(dec: *mut c_void, data: *const u8, n: u32, out: *mut u8) -> i32;
        pub fn yl_decoder_close(dec: *mut c_void);
    }
}

pub struct Encoder {
    handle: *mut std::ffi::c_void,
    info: [u32; 3],
    seq: u32,
    last: Instant,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        unsafe {
            ffi::yl_encoder_close(self.handle);
        }
    }
}
impl Encoder {
    pub fn open(settings: Settings) -> Result<Self> {
        ensure!(enabled(), "native video unavailable");
        let mut info = [0; 3];
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        let handle = unsafe {
            ffi::yl_encoder_open(
                settings.display,
                settings.width,
                settings.fps,
                settings.quality.into(),
                info.as_mut_ptr(),
            )
        };
        #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
        let handle = std::ptr::null_mut::<std::ffi::c_void>();
        ensure!(!handle.is_null(), "hardware encoder unavailable");
        let encoder = Self {
            handle,
            info,
            seq: 0,
            last: Instant::now(),
        };
        check_size(info[0], info[1])?;
        Ok(encoder)
    }
    pub fn next(&mut self) -> Result<Option<Vec<u8>>> {
        let mut times = [0u32; 2];
        let mut data = std::ptr::null::<u8>();
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        let len = unsafe { ffi::yl_encoder_next(self.handle, &mut data, times.as_mut_ptr()) };
        #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
        let len = -1;
        if len == 0 && self.last.elapsed() < Duration::from_millis(1500) {
            return Ok(None);
        }
        ensure!(
            len > 0 && len as usize <= LIMIT - HEADER && !data.is_null(),
            "native capture stalled"
        );
        // The encoder owns this bitstream until the next call. Copy just
        // the compressed bytes before returning to the socket queue.
        let mut buf = Vec::with_capacity(HEADER + len as usize);
        buf.extend_from_slice(MAGIC);
        for field in [
            self.info[0] << 16 | self.info[1],
            self.info[2],
            self.seq,
            times[0],
            times[1],
        ] {
            buf.extend_from_slice(&field.to_be_bytes());
        }
        buf.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len as usize) });
        self.seq = self.seq.wrapping_add(1);
        self.last = Instant::now();
        Ok(Some(buf))
    }
}

#[derive(Default)]
pub struct Decoder {
    handle: *mut std::ffi::c_void,
    size: (u32, u32),
    next: u32,
    misses: u32,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        if !self.handle.is_null() {
            unsafe {
                ffi::yl_decoder_close(self.handle);
            }
        }
    }
}
impl Decoder {
    pub fn decode(&mut self, packet: &[u8], read_us: Option<u32>) -> Result<Option<Picture>> {
        ensure!(
            packet.starts_with(MAGIC) && packet.len() > HEADER && packet.len() <= LIMIT,
            "invalid video packet"
        );
        let field = |i: usize| u32::from_be_bytes(packet[i..i + 4].try_into().unwrap());
        let (w, h) = (field(4) >> 16, field(4) & 65535);
        check_size(w, h)?;
        let seq = field(12);
        let data = &packet[HEADER..];
        ensure!(
            data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]),
            "expected Annex B"
        );
        let start = Instant::now();
        if seq == 0 || self.size != (w, h) || seq != self.next {
            *self = Self::default();
            ensure!(seq == 0, "interrupted H.264 stream");
            #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
            unsafe {
                self.handle = ffi::yl_decoder_open(w, h);
            }
            ensure!(!self.handle.is_null(), "native decoder unavailable");
            self.size = (w, h);
        }
        self.next = seq.wrapping_add(1);
        let mut nv12 = vec![0u8; (w * h * 3 / 2) as usize];
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        let result = unsafe {
            ffi::yl_decode(
                self.handle,
                data.as_ptr(),
                data.len() as u32,
                nv12.as_mut_ptr(),
            )
        };
        #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
        let result = -1;
        if result < 0 {
            bail!("native decode failed");
        }
        if result == 0 {
            self.misses += 1;
            ensure!(self.misses < 8, "native decoder stalled");
            return Ok(None);
        }
        self.misses = 0;
        let stats = Stats {
            backend: field(8),
            capture_us: field(16),
            encode_us: field(20),
            read_us,
            decode_us: start.elapsed().as_micros() as u32,
        };
        Ok(Some(Picture {
            w,
            h,
            nv12,
            stats,
            bytes: packet.len(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_native_frames() {
        let mut d = Decoder::default();
        for (w, h) in [(0, 1920), (3840, 8192), (1919, 1080), (65535, 65535)] {
            assert!(check_size(w, h).is_err());
        }
        for len in 0..40 {
            assert!(d.decode(&vec![0; len], None).is_err());
        }
        let mut packet = vec![0u8; 32];
        packet[..4].copy_from_slice(MAGIC);
        packet[4..8].copy_from_slice(&[5, 0, 2, 208]);
        packet[15] = 1;
        packet[26] = 1;
        assert!(d.decode(&packet, None).is_err());
    }

    #[test]
    #[ignore = "requires interactive desktop and hardware video drivers; no file or network output"]
    fn desktop_roundtrip() -> Result<()> {
        let (monitor, _) = crate::host_capture::resolve_monitor(None)?;
        let start = Instant::now();
        let mut enc = Encoder::open(Settings {
            display: monitor.id()?,
            width: 1920,
            fps: 60,
            quality: 72,
        })?;
        eprintln!("encoder ready {:?} {:?}", enc.info, start.elapsed());
        let mut dec = Decoder::default();
        let mut frames = 0;
        for _ in 0..160 {
            if let Some(packet) = enc.next()? {
                if let Some(p) = dec.decode(&packet, None)? {
                    ensure!(
                        p.nv12.len() == (p.w * p.h * 3 / 2) as usize
                            && p.nv12.iter().any(|x| *x != 0)
                    );
                    if frames == 0 || frames == 9 {
                        eprintln!(
                            "frame {} {:?}, {:?}, {} bytes",
                            frames,
                            start.elapsed(),
                            p.stats,
                            p.bytes
                        );
                    }
                    frames += 1;
                    if frames >= 10 {
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(14));
        }
        ensure!(frames >= 3, "no decoded desktop");
        Ok(())
    }
}

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{mpsc, watch};
pub type Route = watch::Sender<Option<mpsc::Sender<Vec<u8>>>>;

pub struct Pipeline {
    pub route: watch::Receiver<Option<mpsc::Sender<Vec<u8>>>>,
    pub relay: Arc<AtomicBool>,
    blocked: bool,
    current: Option<(Settings, bool, Encoder)>,
}
impl Pipeline {
    pub fn new(
        route: watch::Receiver<Option<mpsc::Sender<Vec<u8>>>>,
        relay: Arc<AtomicBool>,
    ) -> Self {
        Self {
            route,
            relay,
            current: None,
            blocked: false,
        }
    }
    // Ok(true) = native path owns this frame. On failure resume JPEG immediately.
    pub fn capture(
        &mut self,
        settings: Settings,
        legacy: bool,
        send: impl FnOnce(Vec<u8>) -> bool,
        record: impl FnOnce(usize),
    ) -> Result<bool> {
        let changed = self.route.has_changed().unwrap_or(false);
        let direct = self
            .route
            .borrow_and_update()
            .clone()
            .filter(|s| !s.is_closed());
        if changed {
            self.blocked = false;
        }
        let lan = direct.is_some();
        if legacy || self.blocked || (!lan && !self.relay.load(Ordering::Acquire)) {
            self.current = None;
            return Ok(false);
        }
        if changed
            || !self
                .current
                .as_ref()
                .is_some_and(|(s, path, _)| *s == settings && *path == lan)
        {
            self.current = None;
        }
        let result = (|| -> Result<bool> {
            if self.current.is_none() {
                self.current = Some((settings, lan, Encoder::open(settings)?));
            }
            if let Some(packet) = self.current.as_mut().unwrap().2.next()? {
                let len = packet.len();
                if let Some(channel) = &direct {
                    ensure!(channel.try_send(packet).is_ok(), "native LAN congested");
                } else {
                    ensure!(send(packet), "native relay congested");
                    record(len);
                }
            }
            Ok(true)
        })();
        if result.is_err() {
            self.current = None;
            self.relay.store(false, Ordering::Release);
            if let Some(channel) = direct {
                let _ = channel.try_send(Vec::new());
                // Wait for the receiver to close instead of retrying the driver per frame.
                self.blocked = true;
            }
        }
        result
    }
}

pub type Input = mpsc::Sender<(Vec<u8>, Option<u32>)>;
pub fn worker() -> (Input, watch::Receiver<Option<std::sync::Arc<Picture>>>) {
    let (tx, mut rx) = mpsc::channel::<(Vec<u8>, Option<u32>)>(4);
    let (frames, out) = watch::channel(None);
    tokio::task::spawn_blocking(move || {
        let mut d = Decoder::default();
        while let Some((packet, read)) = rx.blocking_recv() {
            if frames.is_closed() {
                break;
            }
            match d.decode(&packet, read) {
                Ok(Some(p)) => {
                    if frames.send(Some(Arc::new(p))).is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("[video] {e}");
                    break;
                }
            }
        }
    });
    (tx, out)
}
