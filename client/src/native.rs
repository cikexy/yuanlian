//! Native H.264 access units. Contexts never cross worker threads.
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8] = b"YLV2";
pub const LIMIT: usize = 12 * 1024 * 1024;
const HEADER: usize = 24;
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
    pub input_fps: Option<u32>,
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
            #[cfg(target_os = "macos")] capture_cursor: u32,
            info: *mut u32,
        ) -> *mut c_void;
        pub fn yl_encoder_next(enc: *mut c_void, packet: *mut *const u8, times: *mut u32) -> i32;
        pub fn yl_encoder_close(enc: *mut c_void);
        pub fn yl_decoder_open(w: u32, h: u32, cpu: u32) -> *mut c_void;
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
                #[cfg(target_os = "macos")]
                settings.capture_cursor.into(),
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
    rate: Option<(Instant, u32)>,
    input_fps: Option<u32>,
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
        #[cfg(windows)]
        if self.software && !self.skip_independent {
            self.independent = openh264::decoder::Decoder::new().ok();
            if self.independent.is_some() {
                return;
            }
        }
        #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
        unsafe {
            self.handle = ffi::yl_decoder_open(self.size.0, self.size.1, self.software.into());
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
                nv12.as_mut_ptr(),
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
            "H.264 包长度或标识异常"
        );
        let field = |i: usize| u32::from_be_bytes(packet[i..i + 4].try_into().unwrap());
        let (w, h) = (field(4) >> 16, field(4) & 65535);
        check_size(w, h).map_err(|_| anyhow::anyhow!("H.264 分辨率异常"))?;
        let seq = field(12);
        let data = &packet[HEADER..];
        ensure!(
            data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]),
            "H.264 帧格式异常"
        );
        let start = Instant::now();
        if seq == 0 || self.size != (w, h) {
            self.close();
            self.recovering = None;
            self.params = ParameterSets::default();
            self.rate = None;
            self.input_fps = None;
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
        let unit = self.params.inspect(data)?;
        self.received = self.received.saturating_add(1);
        self.keyframes = self.keyframes.saturating_add(u32::from(unit.idr));
        if !unit.picture || (!self.is_open() && (!unit.idr || !self.params.complete())) {
            let (since, reason) = *self.recovering.get_or_insert((start, "未收到完整关键帧"));
            if since.elapsed() >= RECOVERY_LIMIT {
                if !self.params.complete() && (unit.idr || reason == "未收到完整关键帧") {
                    bail!("缺少 SPS/PPS 解码参数");
                }
                bail!(reason);
            }
            return Ok(None);
        }
        let (since, count) = self.rate.get_or_insert((start, 0));
        *count = count.saturating_add(1);
        let elapsed = start.duration_since(*since);
        if elapsed >= Duration::from_secs(1) {
            self.input_fps =
                Some((count.saturating_sub(1) as f32 / elapsed.as_secs_f32()).round() as u32);
            self.rate = Some((start, 1));
        }
        let data = self.params.with_headers(&unit, data);
        if !self.is_open() {
            #[cfg(windows)]
            if std::env::var_os("YUANLIAN_FORCE_OPENH264").is_some() {
                self.software = true;
            }
            self.open();
            if !self.is_open() && !self.software {
                self.fallback = Some("硬解初始化失败");
                self.software = true;
                self.open();
            }
            ensure!(self.is_open(), "系统 H.264 解码不可用");
        }
        let mut nv12 = vec![0u8; (w * h * 3 / 2) as usize];
        let mut result = self.feed(&data, &mut nv12);
        if result <= 0 && !self.software {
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
            input_fps: self.input_fps,
            fallback: self.fallback,
            software: self.software,
            openh264: self.using_openh264(),
            recoveries: self.recoveries,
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
    fn packet(seq: u32, stream: &[u8]) -> Vec<u8> {
        let mut p = MAGIC.to_vec();
        for n in [(320u32 << 16) | 180, 2, seq, 0, 0] {
            p.extend(n.to_be_bytes());
        }
        p.extend_from_slice(stream);
        p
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
            input.relay(&[seq as u8]).unwrap();
        }
        assert!(input.relay(&[1]).is_err());
        for seq in 0..STARTUP_PACKETS {
            assert_eq!(rx.try_recv().unwrap().0, [seq as u8]);
        }
        assert_eq!(input.budget.available_permits(), QUEUE_BYTES);
        let _held = input
            .budget
            .clone()
            .try_acquire_many_owned(QUEUE_BYTES as u32)
            .unwrap();
        assert!(input.relay(&[1]).is_err());
        drop(_held);
        input.ready.store(true, Ordering::Release);
        for _ in 0..RUNNING_PACKETS {
            input.relay(&[1]).unwrap();
        }
        assert!(input.relay(&[1]).is_err());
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
            capture_cursor: false,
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

// Keep the WebSocket reader responsive while D3D11/VideoToolbox starts.
// Encoded packets must stay in order. Only decoded pictures may be skipped.
const STARTUP_PACKETS: usize = 32;
const RUNNING_PACKETS: usize = 8;
const QUEUE_BYTES: usize = 16 * 1024 * 1024;
type Packet = (
    Vec<u8>,
    Option<u32>,
    Option<tokio::sync::OwnedSemaphorePermit>,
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
    pub fn relay(&self, data: &[u8]) -> Result<(), &'static str> {
        if data.len() > LIMIT {
            return Err("H.264 画面包过大");
        }
        if self.ready.load(Ordering::Acquire)
            && self.tx.capacity() <= STARTUP_PACKETS - RUNNING_PACKETS
        {
            return Err("解码队列拥堵");
        }
        let permit = self
            .budget
            .clone()
            .try_acquire_many_owned(data.len() as u32)
            .map_err(|_| "解码缓冲区已满")?;
        self.tx
            .try_send((data.to_vec(), None, Some(permit)))
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => "解码队列拥堵",
                mpsc::error::TrySendError::Closed(_) => "H.264 解码中断",
            })
    }
    pub async fn direct(&self, packet: Vec<u8>, elapsed: u32) -> Result<()> {
        self.tx
            .send((packet, Some(elapsed), None))
            .await
            .map_err(|_| anyhow::anyhow!("decoder stopped"))
    }
}
fn queue(size: usize) -> (Input, mpsc::Receiver<Packet>) {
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
pub fn worker(direct: bool) -> (Input, watch::Receiver<Option<Arc<Picture>>>) {
    let (tx, mut rx) = queue(if direct { 4 } else { STARTUP_PACKETS });
    let ready = tx.ready.clone();
    let failure = tx.failure.clone();
    let (frames, out) = watch::channel(None);
    tokio::task::spawn_blocking(move || {
        let mut d = Decoder::default();
        while let Some((packet, read, _permit)) = rx.blocking_recv() {
            if frames.is_closed() {
                break;
            }
            match d.decode(&packet, read) {
                Ok(Some(p)) => {
                    if rx.len() < RUNNING_PACKETS / 2 {
                        ready.store(true, Ordering::Release);
                    }
                    if frames.send(Some(Arc::new(p))).is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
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
