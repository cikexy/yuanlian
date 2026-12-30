//! Native H.264, HEVC and AV1 access units. Contexts never cross worker threads.
pub mod codec;
use codec::Codec;
use std::sync::atomic::AtomicU32;
mod low_delay;
mod pacing;
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8] = b"YLV2";
pub const LIMIT: usize = 12 * 1024 * 1024;
const HEADER: usize = 24;
// Internal encoder command bit, outside the negotiated codec mask.
pub const REFRESH: u32 = 1 << 31;
// Only these short codes are shared with the paired viewer, never driver
// messages, addresses or other local details.
pub fn status_label(reason: &serde_json::Value) -> Option<&'static str> {
    Some(match reason.as_str()? {
        "capture" => "对方原生采集超时",
        "encoder" => "对方硬件编码不可用",
        "encode" => "对方硬件编码中断",
        "screen" => "对方屏幕采集未启动",
        "busy" => "对方发送队列拥堵",
        "failed" => "对方原生视频已中断",
        _ => return None,
    })
}

pub fn failure_code(error: &anyhow::Error) -> &'static str {
    match error.to_string().as_str() {
        "native capture stalled" => "capture",
        "hardware encoder unavailable" => "encoder",
        "native encode failed" => "encode",
        "screen capture unavailable" => "screen",
        "native LAN congested" | "native relay congested" => "busy",
        _ => "failed",
    }
}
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
    pub capture_cursor: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub codec: Codec,
    pub nvdec: bool,
    pub delivery: Option<crate::datagram::Delivery>,
    pub fallback: Option<&'static str>,
    pub software: bool,
    pub openh264: bool,
    pub recoveries: u32,
    pub backend: u32,
    pub capture_us: u32,
    pub encode_us: u32,
    pub read_us: Option<u32>,
    pub decode_us: u32,
}
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub nv12: Pixels,
    pub stats: Stats,
    pub bytes: usize,
}
// Each hardware picture owns a retained, immutable native surface. Only the
// CPU renderer and the compatibility upload path materialize NV12 bytes.
pub struct Pixels {
    pub(crate) surface: Option<Surface>,
    len: usize,
    cpu: std::sync::OnceLock<Vec<u8>>,
}
impl std::ops::Deref for Pixels {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.cpu.get_or_init(|| {
            let mut buf = vec![0; self.len];
            #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
            if let Some(surface) = &self.surface {
                if unsafe { ffi::yl_surface_copy(surface.0, buf.as_mut_ptr()) } == 0 {
                    eprintln!("[video] GPU surface readback failed");
                }
            }
            buf
        })
    }
}
pub(crate) struct Surface(pub(crate) *mut std::ffi::c_void);
// The native handle owns the texture. D3D11 is multithread protected,
// and VideoToolbox only hands off completed CVPixelBuffers for read access.
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}
impl Drop for Surface {
    fn drop(&mut self) {
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        unsafe {
            ffi::yl_surface_release(self.0)
        }
    }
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
            #[cfg(target_os = "macos")] capture_cursor: u32,
            codec: u32,
            info: *mut u32,
        ) -> *mut c_void;
        pub fn yl_encoder_next(enc: *mut c_void, packet: *mut *const u8, times: *mut u32) -> i32;
        pub fn yl_encoder_rate(enc: *mut c_void, bps: u32) -> i32;
        pub fn yl_encoder_close(enc: *mut c_void);
        pub fn yl_video_codecs() -> u32;
        #[cfg(windows)]
        pub fn yl_nvdec(d: *mut c_void) -> u32;
        pub fn yl_decoder_open(w: u32, h: u32, cpu: u32, codec: u32) -> *mut c_void;
        pub fn yl_decode(dec: *mut c_void, data: *const u8, n: u32, out: *mut u8) -> i32;
        pub fn yl_decoder_close(dec: *mut c_void);
        pub fn yl_take_surface(dec: *mut c_void) -> *mut c_void;
        pub fn yl_surface_copy(frame: *mut c_void, out: *mut u8) -> i32;
        pub fn yl_surface_release(frame: *mut c_void);
    }
}

pub struct Encoder {
    codec: Codec,
    pacing: pacing::Pacing,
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
    fn with_codec(settings: Settings, codec: Codec) -> Result<Self> {
        ensure!(enabled(), "native video unavailable");
        let mut info = [0; 3];
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        let handle = unsafe {
            ffi::yl_encoder_open(
                settings.display,
                settings.width,
                settings.fps,
                settings.quality.into(),
                #[cfg(target_os = "macos")]
                settings.capture_cursor.into(),
                codec as u32,
                info.as_mut_ptr(),
            )
        };
        #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
        let handle = std::ptr::null_mut::<std::ffi::c_void>();
        if handle.is_null() && info[2] == 2 {
            bail!("screen capture unavailable");
        }
        ensure!(!handle.is_null(), "hardware encoder unavailable");
        let encoder = Self {
            codec,
            pacing: pacing::Pacing::new(settings, info[0], info[1]),
            handle,
            info,
            seq: 0,
            last: Instant::now(),
        };
        check_size(info[0], info[1])?;
        Ok(encoder)
    }
    fn adjust(&mut self, free: usize, capacity: usize) {
        let now = Instant::now();
        if let Some(rate) = self.pacing.observe(now, capacity - free, capacity) {
            #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
            if unsafe { ffi::yl_encoder_rate(self.handle, rate) } != 0 {
                self.pacing.bitrate = rate;
            }
        }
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
        ensure!(len >= 0, "native encode failed");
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
            self.info[2] | ((self.codec as u32) << 8),
            self.seq,
            times[0],
            times[1],
        ] {
            buf.extend_from_slice(&field.to_be_bytes());
        }
        let access = unsafe { std::slice::from_raw_parts(data, len as usize) };
        if self.codec != Codec::H264 && self.seq == 0 {
            ensure!(
                self.codec.inspect(access)?.1,
                "missing initial codec headers"
            );
        }
        if self.codec == Codec::H264 && self.info[2] == 2 {
            buf.extend_from_slice(&low_delay::videotoolbox(access));
        } else {
            buf.extend_from_slice(access);
        }
        ensure!(buf.len() <= LIMIT, "native packet too large");
        self.seq = self.seq.wrapping_add(1);
        self.last = Instant::now();
        Ok(Some(buf))
    }
}

// Accept parameter sets that arrive separately from the first usable IDR.
// Keep at most one SPS/PPS pair for this stream and resolution, never a desktop.
#[derive(Default)]
struct ParameterSets {
    sps: Vec<u8>,
    pps: Vec<u8>,
}

#[derive(Default)]
struct AccessUnit {
    idr: bool,
    picture: bool,
    sps: bool,
    pps: bool,
}

impl ParameterSets {
    fn inspect(&mut self, bytes: &[u8]) -> Result<AccessUnit> {
        let mut unit = AccessUnit::default();
        let mut rest = bytes;
        while let Some(i) = rest.windows(3).position(|w| w == [0, 0, 1]) {
            let payload = &rest[i + 3..];
            let Some(&header) = payload.first() else {
                break;
            };
            let kind = header & 31;
            ensure!(kind != 0 && header & 0x80 == 0, "H.264 帧格式异常");
            if (1..=5).contains(&kind) {
                unit.picture = true;
                unit.idr = kind == 5;
                break;
            }
            if kind == 7 || kind == 8 {
                let end = payload
                    .windows(3)
                    .position(|w| w == [0, 0, 1])
                    .unwrap_or(payload.len());
                let mut nal = &payload[..end];
                while nal.last() == Some(&0) {
                    nal = &nal[..nal.len() - 1];
                }
                ensure!(nal.len() <= 4096, "H.264 参数超长");
                if kind == 7 {
                    unit.sps = true;
                    if self.sps != nal {
                        self.pps.clear();
                        self.sps = nal.to_vec();
                    }
                } else {
                    unit.pps = true;
                    self.pps = nal.to_vec();
                }
                rest = &payload[end..];
            } else {
                rest = payload;
            }
        }
        Ok(unit)
    }

    fn complete(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty()
    }

    fn with_headers<'a>(&self, unit: &AccessUnit, data: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        if !unit.idr || (unit.sps && unit.pps) || !self.complete() {
            return std::borrow::Cow::Borrowed(data);
        }
        let mut buf = Vec::with_capacity(self.sps.len() + self.pps.len() + 8 + data.len());
        for param in [&self.sps, &self.pps] {
            buf.extend_from_slice(&[0, 0, 0, 1]);
            buf.extend_from_slice(param);
        }
        buf.extend_from_slice(data);
        std::borrow::Cow::Owned(buf)
    }
}

// Only small inter-predicted pictures are eligible for unordered delivery.
pub fn is_delta(packet: &[u8]) -> bool {
    if packet.len() <= HEADER || !packet.starts_with(MAGIC) || packet[12..16] == [0; 4] {
        return false;
    }
    let Ok(codec) = Codec::from_backend(u32::from_be_bytes(packet[8..12].try_into().unwrap()))
    else {
        return false;
    };
    let data = &packet[HEADER..];
    match codec {
        Codec::H264 => ParameterSets::default()
            .inspect(data)
            .is_ok_and(|u| u.picture && !u.idr && !u.sps && !u.pps),
        _ => matches!(codec.inspect(data), Ok((true, false))),
    }
}

#[cfg(test)]
fn independent(data: &[u8]) -> bool {
    ParameterSets::default()
        .inspect(data)
        .is_ok_and(|u| u.idr && u.sps && u.pps)
}

// Only retain a bounded, contiguous run of compressed startup samples until
// the first picture. A second decoder needs the same IDR and references.
#[derive(Default)]
struct Startup {
    packets: Vec<Vec<u8>>,
    bytes: usize,
}
impl Startup {
    fn remember(&mut self, data: &[u8], idr: bool) {
        if idr {
            *self = Self::default();
        }
        if !idr && self.packets.is_empty() {
            return;
        }
        if self.bytes + data.len() > LIMIT || self.packets.len() >= 8 {
            *self = Self::default();
            return;
        }
        self.packets.push(data.to_vec());
        self.bytes += data.len();
    }
}

const RECOVERY_LIMIT: Duration = Duration::from_millis(2500);

// Media Foundation's hardware and software paths share the same H.264 parser.
// Replay complete access units with a separate decoder when it produces no picture.
#[cfg(windows)]
fn decode_openh264(
    decoder: &mut openh264::decoder::Decoder,
    size: (u32, u32),
    data: &[u8],
    nv12: &mut [u8],
) -> Result<bool> {
    use openh264::formats::YUVSource;
    let Some(image) = decoder.decode(data)? else {
        return Ok(false);
    };
    let (w, h) = image.dimensions();
    ensure!(
        (w, h) == (size.0 as usize, size.1 as usize),
        "OpenH264 输出尺寸不匹配"
    );
    let (ys, us, vs) = image.strides();
    ensure!(
        ys >= w
            && us >= w / 2
            && vs >= w / 2
            && image.y().len() >= ys * h
            && image.u().len() >= us * (h / 2)
            && image.v().len() >= vs * (h / 2),
        "OpenH264 平面长度异常"
    );
    let (y, uv) = nv12.split_at_mut(w * h);
    for (to, from) in y.chunks_exact_mut(w).zip(image.y().chunks_exact(ys)) {
        to.copy_from_slice(&from[..w]);
    }
    for ((row, u), v) in uv
        .chunks_exact_mut(w)
        .zip(image.u().chunks_exact(us))
        .zip(image.v().chunks_exact(vs))
    {
        for ((dst, &a), &b) in row.chunks_exact_mut(2).zip(u).zip(v) {
            dst[0] = a;
            dst[1] = b;
        }
    }
    Ok(true)
}

#[derive(Default)]
pub struct Decoder {
    codec: Codec,
    nvdec: bool,
    share: bool,

    fallback: Option<&'static str>,
    #[cfg(all(windows, test))]
    simulate_hardware_stall: bool,
    #[cfg(windows)]
    independent: Option<openh264::decoder::Decoder>,
    independent_error: Option<i64>,
    skip_independent: bool,
    params: ParameterSets,
    startup: Startup,
    received: u32,
    keyframes: u32,
    handle: *mut std::ffi::c_void,
    size: (u32, u32),
    next: u32,
    misses: u32,
    software: bool,
    recovering: Option<(Instant, &'static str)>,
    recoveries: u32,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        self.close();
    }
}
impl Decoder {
    fn using_openh264(&self) -> bool {
        #[cfg(windows)]
        {
            self.independent.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn is_open(&self) -> bool {
        self.using_openh264() || !self.handle.is_null()
    }

    fn close(&mut self) {
        #[cfg(windows)]
        {
            self.independent = None;
        }
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        if !self.handle.is_null() {
            unsafe {
                ffi::yl_decoder_close(self.handle);
            }
        }
        self.handle = std::ptr::null_mut();
        self.startup = Startup::default();
        self.misses = 0;
    }

    fn open(&mut self) {
        debug_assert!(!self.is_open());
        self.share = !self.software && std::env::var_os("YUANLIAN_DISABLE_GPU_SHARE").is_none();
        #[cfg(windows)]
        if self.software && !self.skip_independent {
            self.independent = openh264::decoder::Decoder::new().ok();
            if self.independent.is_some() {
                return;
            }
        }
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        unsafe {
            self.handle = ffi::yl_decoder_open(
                self.size.0,
                self.size.1,
                self.software.into(),
                self.codec as u32,
            );
            #[cfg(windows)]
            {
                self.nvdec = !self.handle.is_null() && ffi::yl_nvdec(self.handle) != 0;
                self.share &= !self.nvdec && !crate::windows_startup::compatible();
            }
        }
    }

    fn feed(&mut self, data: &[u8], nv12: &mut [u8]) -> i32 {
        #[cfg(windows)]
        if let Some(decoder) = self.independent.as_mut() {
            return match decode_openh264(decoder, self.size, data, nv12) {
                Ok(true) => {
                    self.misses = 0;
                    1
                }
                Ok(false) => {
                    self.misses += 1;
                    0
                }
                Err(e) => {
                    self.independent_error = Some(
                        e.downcast_ref::<openh264::Error>()
                            .map_or(-1, |e| e.native_code()),
                    );
                    eprintln!("[video] OpenH264: {e}");
                    -1
                }
            };
        }
        debug_assert!(!self.handle.is_null());
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        let result = unsafe {
            ffi::yl_decode(
                self.handle,
                data.as_ptr(),
                data.len() as u32,
                if nv12.is_empty() {
                    std::ptr::null_mut()
                } else {
                    nv12.as_mut_ptr()
                },
            )
        };
        #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
        let result = -1;
        #[cfg(all(windows, test))]
        let result = if self.simulate_hardware_stall && !self.software {
            0
        } else {
            result
        };
        if result == 0 {
            self.misses += 1;
        } else {
            self.misses = 0;
        }
        result
    }

    fn recover(&mut self, reason: &'static str) {
        self.close();
        self.recovering.get_or_insert((Instant::now(), reason));
    }

    fn retry_software(&mut self, reason: &'static str, nv12: &mut [u8]) -> Result<bool> {
        let retry = std::mem::take(&mut self.startup);
        self.software = true;
        self.recover(reason);
        if retry.packets.is_empty() {
            return Ok(false);
        }
        loop {
            self.open();
            ensure!(self.is_open(), "系统 H.264 软解不可用");
            let mut produced = false;
            for sample in &retry.packets {
                let result = self.feed(sample, nv12);
                if result < 0 && self.using_openh264() {
                    produced = false;
                    break;
                }
                ensure!(result >= 0, "H.264 起始帧软解失败");
                produced |= result > 0;
            }
            if produced || !self.using_openh264() {
                return Ok(produced);
            }
            // Try Windows software decoding if this stream is unsupported by OpenH264.
            self.skip_independent = true;
            self.close();
        }
    }

    pub fn decode(&mut self, packet: &[u8], read_us: Option<u32>) -> Result<Option<Picture>> {
        ensure!(
            packet.starts_with(MAGIC) && packet.len() > HEADER && packet.len() <= LIMIT,
            "视频包长度或标识异常"
        );
        let field = |i: usize| u32::from_be_bytes(packet[i..i + 4].try_into().unwrap());
        let (w, h) = (field(4) >> 16, field(4) & 65535);
        check_size(w, h).map_err(|_| anyhow::anyhow!("视频分辨率异常"))?;
        let codec = Codec::from_backend(field(8))?;
        let seq = field(12);
        let data = &packet[HEADER..];
        ensure!(
            codec != Codec::H264 || data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]),
            "H.264 帧格式异常"
        );
        let start = Instant::now();
        if self.codec != codec {
            self.close();
            self.codec = codec;
            self.software = false;
            self.skip_independent = false;
            self.fallback = None;
            self.size = (0, 0);
        }
        if seq == 0 || self.size != (w, h) {
            self.close();
            self.recovering = None;
            self.params = ParameterSets::default();

            self.received = 0;
            self.keyframes = 0;
            self.size = (w, h);
            if seq != 0 {
                self.recover("缺帧后未等到关键帧");
            }
        } else if seq != self.next {
            self.recover("缺帧后未等到关键帧");
        }
        self.next = seq.wrapping_add(1);
        let unit = if codec == Codec::H264 {
            self.params.inspect(data)?
        } else {
            let (picture, idr) = codec.inspect(data)?;
            AccessUnit {
                picture,
                idr,
                sps: true,
                pps: true,
            }
        };
        self.received = self.received.saturating_add(1);
        self.keyframes = self.keyframes.saturating_add(u32::from(unit.idr));
        if !unit.picture
            || (!self.is_open() && (!unit.idr || (codec == Codec::H264 && !self.params.complete())))
        {
            let (since, reason) = *self.recovering.get_or_insert((start, "未收到完整关键帧"));
            if since.elapsed() >= RECOVERY_LIMIT {
                if codec == Codec::H264
                    && !self.params.complete()
                    && (unit.idr || reason == "未收到完整关键帧")
                {
                    bail!("缺少 SPS/PPS 解码参数");
                }
                bail!(reason);
            }
            return Ok(None);
        }
        let data = if codec == Codec::H264 {
            self.params.with_headers(&unit, data)
        } else {
            std::borrow::Cow::Borrowed(data)
        };
        // Older Mac hosts did not signal zero reorder depth.
        #[cfg(windows)]
        let data = if field(8) == 2 && unit.idr {
            low_delay::videotoolbox(&data)
        } else {
            std::borrow::Cow::Borrowed(data.as_ref())
        };
        if !self.is_open() {
            #[cfg(windows)]
            if codec == Codec::H264 && std::env::var_os("YUANLIAN_FORCE_OPENH264").is_some() {
                self.software = true;
            }
            self.open();
            ensure!(
                codec == Codec::H264 || self.is_open(),
                "{} 硬件解码不可用",
                codec.label()
            );
            if !self.is_open() && !self.software {
                self.fallback = Some("硬解初始化失败");
                self.software = true;
                self.open();
            }
            ensure!(self.is_open(), "系统 H.264 解码不可用");
        }
        let len = (w * h * 3 / 2) as usize;
        let mut nv12 = if self.share {
            Vec::new()
        } else {
            vec![0u8; len]
        };
        let mut result = self.feed(&data, &mut nv12);
        if result <= 0 && !self.software {
            if codec != Codec::H264 {
                ensure!(
                    result == 0 && self.misses < 8,
                    "{} 硬解失败，改用 H.264",
                    codec.label()
                );
                return Ok(None);
            }
            self.startup.remember(&data, unit.idr);
            if result == 0 && self.misses < 8 {
                return Ok(None);
            }
            let reason = if result < 0 {
                self.fallback = Some("硬解处理失败");
                "硬解失败，等待关键帧超时"
            } else {
                self.fallback = Some("硬解连续 8 帧无输出");
                "硬解无输出，等待关键帧超时"
            };
            nv12.resize(len, 0);
            if !self.retry_software(reason, &mut nv12)? {
                return Ok(None);
            }
            result = 1;
        }
        if self.using_openh264() {
            ensure!(result >= 0, "OpenH264 解码失败");
            ensure!(self.misses < 16, "OpenH264 无输出");
        }
        ensure!(result >= 0, "系统 H.264 软解失败");
        if result == 0 {
            ensure!(self.misses < 16, "H.264 软解无输出");
            return Ok(None);
        }
        self.startup = Startup::default();
        if self.recovering.take().is_some() {
            self.recoveries = self.recoveries.saturating_add(1);
        }
        self.misses = 0;
        let stats = Stats {
            delivery: None,
            fallback: self.fallback,
            software: self.software,
            openh264: self.using_openh264(),
            recoveries: self.recoveries,
            backend: field(8) & 255,
            codec,
            nvdec: self.nvdec,
            capture_us: field(16),
            encode_us: field(20),
            read_us,
            decode_us: start.elapsed().as_micros() as u32,
        };
        let mut pixels = Pixels {
            surface: None,
            len,
            cpu: std::sync::OnceLock::new(),
        };
        if self.share {
            #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
            {
                let ptr = unsafe { ffi::yl_take_surface(self.handle) };
                ensure!(!ptr.is_null(), "decoder returned no surface");
                pixels.surface = Some(Surface(ptr));
            }
        } else {
            pixels.cpu = nv12.into();
        }
        Ok(Some(Picture {
            w,
            h,
            nv12: pixels,
            stats,
            bytes: packet.len(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(seq: u32, stream: &[u8]) -> Vec<u8> {
        let mut p = MAGIC.to_vec();
        for n in [(320u32 << 16) | 180, 2, seq, 0, 0] {
            p.extend(n.to_be_bytes());
        }
        p.extend_from_slice(stream);
        p
    }

    #[tokio::test]
    async fn missing_reference_requests_one_keyframe() -> Result<()> {
        let (tx, mut messages) = mpsc::unbounded_channel();
        let (input, _frames) = worker(true, Some(tx.downgrade()));
        for seq in 23..26 {
            input.direct(packet(seq, &[0, 0, 0, 1, 65, 22]), 0).await?;
        }
        drop(input);
        let msg = tokio::time::timeout(Duration::from_secs(2), messages.recv())
            .await?
            .unwrap();
        let action: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
        assert_eq!(action["action"], "request_keyframe");
        drop(tx);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), messages.recv())
                .await?
                .is_none()
        );
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn downgrade_once_without_closing_video() -> Result<()> {
        for direct in [true, false] {
            let (tx, mut messages) = mpsc::unbounded_channel();
            let (input, mut frames) = worker(direct, Some(tx.downgrade()));
            let mut broken = packet(0, &[0x0a, 0xff]);
            broken[10] = 2;
            for _ in 0..3 {
                input.direct(broken.clone(), 0).await?;
            }
            let msg = tokio::time::timeout(Duration::from_secs(2), messages.recv())
                .await?
                .unwrap();
            let action: serde_json::Value = serde_json::from_str(msg.to_text()?)?;
            assert_eq!(action["action"], "codec_fallback");
            #[cfg(windows)]
            {
                for seq in 0..4 {
                    input
                        .direct(packet(seq, include_bytes!("testdata/green.h264")), 0)
                        .await?;
                }
                tokio::time::timeout(Duration::from_secs(5), frames.changed()).await??;
                assert_eq!(frames.borrow().as_ref().unwrap().stats.codec, Codec::H264);
            }
            assert!(messages.try_recv().is_err());
        }
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "set YUANLIAN_VT_BARS to the VideoToolbox CI bars.bin on a D3D11 machine"]
    fn videotoolbox_interop() -> Result<()> {
        let fixture = std::fs::read(std::env::var("YUANLIAN_VT_BARS")?)?;
        let mut bytes = fixture.as_slice();
        let mut d = Decoder::default();
        let mut shown = 0;
        let mut first = None;
        let mut retained = None;
        let mut last = 0;
        for seq in 0..60 {
            ensure!(bytes.len() >= 4);
            let len = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
            ensure!(len <= bytes.len() - 4);
            let mut data = packet(seq, &bytes[4..4 + len]);
            data[4..8].copy_from_slice(&[7, 128, 4, 56]);
            bytes = &bytes[4 + len..];
            if let Some(frame) = d.decode(&data, None)? {
                first.get_or_insert(seq);
                let row = &frame.nv12[540 * 1920..541 * 1920];
                let pos = row
                    .iter()
                    .position(|&p| p > 150)
                    .expect("missing bright bar");
                assert!(
                    pos >= last && pos.abs_diff(seq as usize * 30) <= 90,
                    "seq={seq} bar={pos}"
                );
                last = pos;
                shown += 1;
                retained = Some(frame);
            }
        }
        eprintln!(
            "VideoToolbox → D3D11: first {first:?}, {shown}/60, fallback {:?}",
            d.fallback
        );
        assert!(bytes.is_empty() && shown >= 57 && !d.software);
        // Simulate closing a session before the UI drops the last picture.
        drop(d);
        std::thread::spawn(move || drop(retained)).join().unwrap();
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "two minute D3D11 backpressure soak, requires YUANLIAN_VT_BARS"]
    fn video_congestion_soak() -> Result<()> {
        let fixture = std::fs::read(std::env::var("YUANLIAN_VT_BARS")?)?;
        let mut bytes = fixture.as_slice();
        let mut frames = Vec::new();
        while bytes.len() >= 4 {
            let size = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
            ensure!(size <= bytes.len() - 4);
            frames.push(&bytes[4..4 + size]);
            bytes = &bytes[4 + size..];
        }
        ensure!(frames.len() == 60 && bytes.is_empty());
        let (tx, mut rx) = mpsc::channel(4);
        let mut pacing = pacing::Pacing::new(
            Settings {
                display: 0,
                width: 1920,
                fps: 60,
                quality: 70,
                capture_cursor: false,
            },
            1920,
            1080,
        );
        let mut d = Decoder::default();
        let mut seq = 0;
        let mut received = 0;
        let mut blocked = 0;
        let mut low = 60;
        let start = Instant::now();
        let mut due = start;
        while start.elapsed() < Duration::from_secs(120) {
            let now = Instant::now();
            let _ = pacing.observe(now, 4 - tx.capacity(), 4);
            low = low.min(pacing.fps());
            let sent = submit_frame(&tx, || {
                let mut data = packet(seq, frames[seq as usize % 60]);
                data[4..8].copy_from_slice(&[7, 128, 4, 56]);
                seq += 1;
                Ok(Some(data))
            })?;
            if !sent {
                blocked += 1;
            }
            let ms = start.elapsed().as_millis();
            if !(15000..15850).contains(&(ms % 30000)) {
                while let Ok(data) = rx.try_recv() {
                    let p = d.decode(&data, Some(0))?.expect("missing picture");
                    assert!(!p.stats.software && p.stats.recoveries == 0);
                    if received % 60 == 0 {
                        assert!(p.nv12[540 * 1920 + 48] > 140);
                    }
                    received += 1;
                }
            }
            due += Duration::from_secs_f64(1. / pacing.fps() as f64);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        eprintln!(
            "H.264 decoded={received}, full queue ticks={blocked}, min target={low}, recovered={}",
            pacing.fps()
        );
        assert!(
            received == seq && received > 4800 && blocked > 0 && low < 60 && pacing.fps() == 60
        );
        Ok(())
    }

    #[test]
    fn split_headers_are_cached_within_one_stream_only() {
        let mut d = Decoder::default();
        let sp = [0, 0, 0, 1, 103, 66, 1];
        let pp = [0, 0, 1, 104, 77];
        let idr = [0, 0, 0, 1, 101, 67];
        for (i, part) in [sp.as_slice(), pp.as_slice()].into_iter().enumerate() {
            assert!(d.decode(&packet(i as u32, part), None).unwrap().is_none());
        }
        let unit = d.params.inspect(&idr).unwrap();
        assert!(independent(&d.params.with_headers(&unit, &idr)));
        d.recover("test");
        assert!(d.params.complete());
        assert!(d.decode(&packet(0, &idr), None).unwrap().is_none());
        assert!(!d.params.complete());
        d.params.inspect(&sp).unwrap();
        d.params.inspect(&pp).unwrap();
        d.params.inspect(&[0, 0, 1, 103, 1, 2, 3]).unwrap();
        assert!(!d.params.complete());
    }

    #[test]
    fn startup_replay_requires_contiguous_bounded_prefix() {
        let mut retry = Startup::default();
        retry.remember(&[9], false);
        assert!(retry.packets.is_empty());
        for seq in 0..8 {
            retry.remember(&[seq], seq == 0);
        }
        assert_eq!(retry.packets.concat(), (0..8u8).collect::<Vec<_>>());
        retry.remember(&[8], false);
        assert!(retry.packets.is_empty());
        retry.remember(&[9], true);
        retry.remember(&[10], true);
        assert_eq!(retry.packets.concat(), [10]);
    }

    #[test]
    #[ignore = "requires OS H.264 decoder"]
    fn split_real_sps_pps_and_idr_decode_after_gap() -> Result<()> {
        let stream = include_bytes!("testdata/green.h264");
        let idr = stream
            .windows(4)
            .position(|v| v[..3] == [0, 0, 1] && v[3] & 31 == 5)
            .unwrap();
        let mut d = Decoder::default();
        assert!(d.decode(&packet(0, &stream[..idr]), None)?.is_none());
        for seq in 8..16 {
            if let Some(p) = d.decode(&packet(seq, &stream[idr..]), None)? {
                assert_eq!(p.stats.recoveries, 1);
                assert!(
                    crate::video_render::rgb(&p)
                        .pixels
                        .iter()
                        .all(|p| p.g() > 180 && p.r() < 60 && p.b() < 60)
                );
                return Ok(());
            }
        }
        bail!("no frame after reattaching SPS/PPS")
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires Windows Media Foundation"]
    fn hardware_stall_automatically_switches_to_openh264() -> Result<()> {
        let data = include_bytes!("testdata/startup.h264");
        let mut offsets: Vec<_> = data
            .windows(5)
            .enumerate()
            .filter_map(|(i, b)| (b == [0, 0, 0, 1, 9]).then_some(i))
            .collect();
        offsets.push(data.len());
        let mut d = Decoder::default();
        d.simulate_hardware_stall = true;
        for (i, pair) in offsets.windows(2).enumerate() {
            let frame = d.decode(&packet(i as u32, &data[pair[0]..pair[1]]), None)?;
            if i < 7 {
                assert!(frame.is_none() && !d.software);
            } else {
                let frame = frame.expect("the eighth frame must recover without another IDR");
                assert!(frame.stats.openh264);
                assert_eq!(frame.stats.fallback, Some("硬解连续 8 帧无输出"));
                assert_eq!(frame.stats.recoveries, 1);
                assert!(
                    crate::video_render::rgb(&frame)
                        .pixels
                        .iter()
                        .all(|p| p.g() > 180 && p.r() < 60 && p.b() < 60)
                );
            }
        }
        assert!(d.using_openh264());
        Ok(())
    }

    #[test]
    #[ignore = "requires OS H.264 decoder"]
    fn replays_eight_startup_frames_before_next_idr() -> Result<()> {
        // Eight synthetic lime frames, one IDR and seven P frames, each with AUD.
        let data = include_bytes!("testdata/startup.h264");
        let mut offsets: Vec<_> = data
            .windows(5)
            .enumerate()
            .filter_map(|(i, b)| (b == [0, 0, 0, 1, 9]).then_some(i))
            .collect();
        assert_eq!(offsets.len(), 8);
        offsets.push(data.len());
        let mut d = Decoder::default();
        d.size = (320, 180);
        for (i, pair) in offsets.windows(2).enumerate() {
            let access = &data[pair[0]..pair[1]];
            assert_eq!(independent(access), i == 0);
            d.startup.remember(access, i == 0);
        }
        let mut nv12 = vec![0u8; 320 * 180 * 3 / 2];
        assert!(d.retry_software("test", &mut nv12)?);
        assert!(nv12[..320 * 180].iter().all(|&y| y > 120 && y < 190));
        assert!(d.software && d.startup.packets.is_empty());
        #[cfg(windows)]
        assert!(
            d.using_openh264(),
            "startup should not reuse the same Windows parser"
        );
        Ok(())
    }

    #[test]
    fn gap_skips_predictive_frames_until_self_contained_idr_or_timeout() {
        assert!(independent(include_bytes!("testdata/green.h264")));
        assert!(independent(&[0, 0, 1, 103, 0, 0, 0, 1, 104, 0, 0, 1, 101]));
        assert!(!independent(&[0, 0, 1, 101]));
        assert!(!independent(&[0, 0, 1, 103, 0, 0, 1, 104, 0, 0, 1, 65]));
        let mut d = Decoder::default();
        let p = packet(23, &[0, 0, 0, 1, 65, 22]);
        assert!(d.decode(&p, None).unwrap().is_none());
        d.recovering.as_mut().unwrap().0 -= RECOVERY_LIMIT;
        assert_eq!(
            d.decode(&p, None).err().unwrap().to_string(),
            "缺帧后未等到关键帧"
        );
    }

    #[test]
    #[ignore = "requires OS H.264 decoder"]
    fn software_resumes_at_nonzero_keyframe() -> Result<()> {
        let mut d = Decoder::default();
        d.software = true;
        d.skip_independent = true;
        let p = packet(20, &[0, 0, 1, 65, 22]);
        assert!(d.decode(&p, None)?.is_none());
        for seq in 60..68 {
            if let Some(frame) =
                d.decode(&packet(seq, include_bytes!("testdata/green.h264")), None)?
            {
                assert!(frame.stats.software);
                assert_eq!(frame.stats.recoveries, 1);
                assert!(
                    crate::video_render::rgb(&frame)
                        .pixels
                        .iter()
                        .all(|p| p.g() > 180 && p.r() < 60 && p.b() < 60)
                );
                return Ok(());
            }
        }
        bail!("no software frame")
    }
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
    fn relay_startup_burst_preserves_order_and_limits_memory() {
        let (input, mut rx) = queue(STARTUP_PACKETS);
        for seq in 0..STARTUP_PACKETS {
            assert_eq!(input.relay(&[seq as u8]), Ok(true));
        }
        assert_eq!(input.relay(&[1]), Ok(false));
        for seq in 0..STARTUP_PACKETS {
            assert_eq!(rx.try_recv().unwrap().0, [seq as u8]);
        }
        assert_eq!(input.budget.available_permits(), QUEUE_BYTES);
        let _held = input
            .budget
            .clone()
            .try_acquire_many_owned(QUEUE_BYTES as u32)
            .unwrap();
        assert_eq!(input.relay(&[1]), Ok(false));
        drop(_held);
        input.ready.store(true, Ordering::Release);
        for _ in 0..RUNNING_PACKETS {
            assert_eq!(input.relay(&[1]), Ok(true));
        }
        assert_eq!(input.relay(&[1]), Ok(false));
        drop(rx);
        assert!(input.relay(&[1]).is_err());
    }

    #[test]
    #[ignore = "requires interactive desktop and hardware video drivers; no file or network output"]
    fn desktop_roundtrip() -> Result<()> {
        let (monitor, _) = crate::host_capture::resolve_monitor(None)?;
        let start = Instant::now();
        let codec = match std::env::var("YUANLIAN_TEST_CODEC").as_deref() {
            Ok("hevc") => Codec::Hevc,
            Ok("av1") => Codec::Av1,
            _ => Codec::H264,
        };
        if codec != Codec::H264 {
            ensure!(
                codec::decoders() & codec as u32 != 0,
                "decoder not advertised"
            );
        }
        let mut enc = Encoder::with_codec(
            Settings {
                display: monitor.id()?,
                width: 1920,
                fps: 60,
                quality: 72,
                capture_cursor: false,
            },
            codec,
        )?;
        eprintln!("encoder ready {:?} {:?}", enc.info, start.elapsed());
        let mut dec = Decoder::default();
        let mut frames = 0;
        for _ in 0..160 {
            if let Some(packet) = enc.next()? {
                if let Some(p) = dec.decode(&packet, None)? {
                    ensure!(
                        p.stats.codec == codec
                            && (codec == Codec::H264 || !p.stats.software)
                            && p.nv12.len() == (p.w * p.h * 3 / 2) as usize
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

// Only sample the desktop once the writer has room. A full queue is normal
// flow control, never a codec error. Reserving first preserves H.264 references.
fn submit_frame<T>(
    tx: &mpsc::Sender<T>,
    produce: impl FnOnce() -> Result<Option<T>>,
) -> Result<bool> {
    match tx.try_reserve() {
        Ok(permit) => {
            if let Some(frame) = produce()? {
                permit.send(frame);
            }
            Ok(true)
        }
        Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
        Err(mpsc::error::TrySendError::Closed(_)) => Ok(false),
    }
}

#[test]
fn congestion_skips_capture_without_losing_references() {
    let (tx, mut rx) = mpsc::channel(4);
    let mut seq = 0u32;
    let mut pump = || {
        submit_frame(&tx, || {
            let packet = seq;
            seq += 1;
            Ok(Some(packet))
        })
        .unwrap()
    };
    for _ in 0..4 {
        assert!(pump());
    }
    for _ in 0..240 {
        assert!(!pump());
    }
    for n in 0..600 {
        assert_eq!(rx.try_recv().unwrap(), n);
        assert!(pump());
    }
    drop(rx);
    assert!(!pump());
}

pub struct Pipeline {
    pub route: watch::Receiver<Option<mpsc::Sender<Vec<u8>>>>,
    pub relay: Arc<AtomicBool>,
    codecs: Arc<AtomicU32>,
    blocked: bool,
    current: Option<(Settings, bool, Encoder)>,
}
impl Pipeline {
    pub fn target(&self) -> Option<(u32, u32)> {
        self.current
            .as_ref()
            .map(|(_, _, enc)| (enc.pacing.fps(), enc.pacing.bitrate))
    }
    pub fn new(
        route: watch::Receiver<Option<mpsc::Sender<Vec<u8>>>>,
        relay: Arc<AtomicBool>,
        codecs: Arc<AtomicU32>,
    ) -> Self {
        Self {
            route,
            relay,
            codecs,
            current: None,
            blocked: false,
        }
    }
    pub fn suspend(&mut self) {
        self.current = None;
        self.blocked = false;
    }
    // Ok(true) = native path owns this frame. On failure resume JPEG immediately.
    pub fn capture(
        &mut self,
        settings: Settings,
        legacy: bool,
        relay_tx: &mpsc::Sender<tokio_tungstenite::tungstenite::Message>,
        record: impl FnOnce(usize),
    ) -> Result<bool> {
        let changed = self.route.has_changed().unwrap_or(false);
        let direct = self
            .route
            .borrow_and_update()
            .clone()
            .filter(|s| !s.is_closed());
        if changed {
            // If a direct decoder went away, resume with the baseline codec.
            if direct.is_none() {
                self.codecs.store(0, Ordering::Release);
            }
            self.blocked = false;
        }
        let lan = direct.is_some();
        if legacy || self.blocked || (!lan && !self.relay.load(Ordering::Acquire)) {
            self.current = None;
            return Ok(false);
        }
        // A fresh encoder starts at sequence zero with a full keyframe.
        let refresh = self.codecs.fetch_and(!REFRESH, Ordering::AcqRel) & REFRESH != 0;
        if changed
            || refresh
            || self.current.as_ref().is_some_and(|(_, _, e)| {
                e.codec != Codec::best(self.codecs.load(Ordering::Acquire))
            })
            || !self
                .current
                .as_ref()
                .is_some_and(|(s, path, _)| *s == settings && *path == lan)
        {
            self.current = None;
        }
        let result = (|| -> Result<bool> {
            if self.current.is_none() {
                loop {
                    let codec = Codec::best(self.codecs.load(Ordering::Acquire));
                    match Encoder::with_codec(settings, codec) {
                        Ok(enc) => {
                            self.current = Some((settings, lan, enc));
                            break;
                        }
                        Err(e) if codec == Codec::H264 => return Err(e),
                        Err(_) => {
                            self.codecs.fetch_and(!(codec as u32), Ordering::AcqRel);
                        }
                    }
                }
            }
            let (free, capacity) = match &direct {
                Some(channel) => (channel.capacity(), channel.max_capacity()),
                None => (relay_tx.capacity(), relay_tx.max_capacity()),
            };
            let enc = &mut self.current.as_mut().unwrap().2;
            enc.adjust(free, capacity);
            let available = if let Some(channel) = &direct {
                submit_frame(channel, || enc.next())?
            } else {
                let mut sent = 0;
                let ok = submit_frame(relay_tx, || {
                    Ok(enc.next()?.map(|packet| {
                        sent = packet.len();
                        tokio_tungstenite::tungstenite::Message::Binary(packet.into())
                    }))
                })?;
                if sent > 0 {
                    record(sent);
                }
                ok
            };
            if !available {
                // A stalled LAN writer has its own timeout. The capture worker
                // only waits until the next route/stop check, not indefinitely.
                enc.last = Instant::now();
                std::thread::sleep(Duration::from_millis(4));
            }
            Ok(true)
        })();
        if result.is_err() {
            if let Some((_, _, enc)) = self.current.take()
                && enc.codec != Codec::H264
            {
                self.codecs.fetch_and(!(enc.codec as u32), Ordering::AcqRel);
                return Ok(true);
            }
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

// Keep the WebSocket reader responsive while D3D11/VideoToolbox starts.
// Preserve order. A burst that exceeds either budget requires IDR recovery.
const STARTUP_PACKETS: usize = 32;
const RUNNING_PACKETS: usize = 8;
const QUEUE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) type Packet = (
    Vec<u8>,
    Option<u32>,
    Option<tokio::sync::OwnedSemaphorePermit>,
    Option<crate::datagram::Delivery>,
);
pub struct Input {
    tx: mpsc::Sender<Packet>,
    budget: Arc<tokio::sync::Semaphore>,
    ready: Arc<AtomicBool>,
    failure: Arc<std::sync::OnceLock<String>>,
}
impl Input {
    pub fn failure(&self) -> &str {
        self.failure
            .get()
            .map(String::as_str)
            .unwrap_or("解码线程已结束")
    }
    /// Ok(false) drops a burst packet. The decoder resumes at the next IDR.
    pub fn relay(&self, data: &[u8]) -> Result<bool, &'static str> {
        if data.len() > LIMIT {
            return Err("视频包过大");
        }
        if self.tx.is_closed() {
            return Err("视频解码中断");
        }
        if self.ready.load(Ordering::Acquire)
            && self.tx.capacity() <= STARTUP_PACKETS - RUNNING_PACKETS
        {
            return Ok(false);
        }
        let Ok(permit) = self
            .budget
            .clone()
            .try_acquire_many_owned(data.len() as u32)
        else {
            return Ok(false);
        };
        match self.tx.try_send((data.to_vec(), None, Some(permit), None)) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => Err("视频解码中断"),
        }
    }
    pub async fn direct(&self, packet: Vec<u8>, elapsed: u32) -> Result<()> {
        self.deliver(packet, elapsed, None).await
    }
    pub async fn deliver(
        &self,
        packet: Vec<u8>,
        elapsed: u32,
        delivery: Option<crate::datagram::Delivery>,
    ) -> Result<()> {
        self.tx
            .send((packet, Some(elapsed), None, delivery))
            .await
            .map_err(|_| anyhow::anyhow!("decoder stopped"))
    }
}
pub(crate) fn queue(size: usize) -> (Input, mpsc::Receiver<Packet>) {
    let (tx, rx) = mpsc::channel(size);
    (
        Input {
            tx,
            budget: Arc::new(tokio::sync::Semaphore::new(QUEUE_BYTES)),
            ready: Arc::new(AtomicBool::new(false)),
            failure: Arc::default(),
        },
        rx,
    )
}
// The weak sender lets the video worker request an in-place downgrade over
// the authenticated control channel without keeping the session alive.
pub type Feedback = Option<mpsc::WeakUnboundedSender<tokio_tungstenite::tungstenite::Message>>;
pub fn worker(direct: bool, feedback: Feedback) -> (Input, watch::Receiver<Option<Arc<Picture>>>) {
    let (tx, mut rx) = queue(if direct { 4 } else { STARTUP_PACKETS });
    let ready = tx.ready.clone();
    let failure = tx.failure.clone();
    let (frames, out) = watch::channel(None);
    tokio::task::spawn_blocking(move || {
        let mut d = Decoder::default();
        let mut downgrade: Option<Instant> = None;
        let mut last_refresh: Option<Instant> = None;
        while let Some((packet, read, _permit, delivery)) = rx.blocking_recv() {
            if frames.is_closed() {
                break;
            }
            if let Some(since) = downgrade {
                if packet.get(8..11) != Some(&[0, 0, 0]) {
                    if since.elapsed() < Duration::from_secs(4) {
                        continue;
                    }
                    let _ = failure.set("等待 H.264 回退超时".into());
                    break;
                }
            }
            match d.decode(&packet, read) {
                Ok(Some(mut p)) => {
                    p.stats.delivery = delivery;
                    if rx.len() < RUNNING_PACKETS / 2 {
                        ready.store(true, Ordering::Release);
                    }
                    if frames.send(Some(Arc::new(p))).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    // A gap can leave only inter-predicted frames. Ask for a new
                    // keyframe while keeping the existing recovery deadline.
                    if d.recovering.is_some()
                        && !d.is_open()
                        && last_refresh.is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
                        && let Some(tx) = feedback.as_ref().and_then(|weak| weak.upgrade())
                    {
                        last_refresh = Some(Instant::now());
                        let msg = serde_json::json!({"type":"control","action":"request_keyframe"});
                        let _ = tx.send(tokio_tungstenite::tungstenite::Message::text(
                            msg.to_string(),
                        ));
                    }
                }
                Err(e) => {
                    if d.codec != Codec::H264 {
                        let msg = serde_json::json!({"type":"control","action":"codec_fallback"});
                        let Some(tx) = feedback.as_ref().and_then(|weak| weak.upgrade()) else {
                            break;
                        };
                        if tx
                            .send(tokio_tungstenite::tungstenite::Message::Text(
                                msg.to_string().into(),
                            ))
                            .is_err()
                        {
                            break;
                        }
                        downgrade = Some(Instant::now());
                        d = Decoder::default();
                        d.fallback = Some("新编码硬解失败，已改用 H.264");
                        ready.store(false, Ordering::Release);
                        continue;
                    }
                    let parameters = match (d.params.sps.is_empty(), d.params.pps.is_empty()) {
                        (false, false) => "参数齐全",
                        (true, true) => "缺 SPS/PPS",
                        (true, false) => "缺 SPS",
                        (false, true) => "缺 PPS",
                    };
                    let extra = match d.independent_error {
                        Some(code) => format!("\nOpenH264 错误 {code}"),
                        None if d.skip_independent => "\nOpenH264 无输出".to_owned(),
                        None => String::new(),
                    };
                    let _ = failure.set(format!(
                        "{e}\n{} 包 · {} 关键帧 · {parameters}{extra}",
                        d.received, d.keyframes
                    ));
                    eprintln!("[video] {e}");
                    break;
                }
            }
        }
    });
    (tx, out)
}
