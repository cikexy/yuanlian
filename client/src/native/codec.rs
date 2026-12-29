//! YLV2 keeps the low byte of the backend word for the capture source.
//! Higher bytes select the bitstream. Zero is the original H.264 format.
use anyhow::{Result, ensure};
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
#[repr(u32)]
pub enum Codec {
    #[default]
    H264 = 0,
    Hevc = 1,
    Av1 = 2,
}
impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
    pub fn from_backend(field: u32) -> Result<Self> {
        match field >> 8 {
            0 => Ok(Self::H264),
            1 => Ok(Self::Hevc),
            2 => Ok(Self::Av1),
            _ => anyhow::bail!("未知视频编码"),
        }
    }
    pub fn best(mask: u32) -> Self {
        if mask & 2 != 0 {
            Self::Av1
        } else if mask & 1 != 0 {
            Self::Hevc
        } else {
            Self::H264
        }
    }
    pub fn inspect(self, data: &[u8]) -> Result<(bool, bool)> {
        match self {
            Self::Hevc => hevc(data),
            Self::Av1 => av1(data),
            Self::H264 => unreachable!(),
        }
    }
}
pub fn preferences(s: &str) -> u32 {
    match s {
        "h264" => 0,
        "hevc" => 1,
        "av1" => 2,
        _ => 3,
    }
}
pub fn local_mask() -> u32 {
    preferences(
        &std::env::var("YUANLIAN_VIDEO_CODEC")
            .unwrap_or_default()
            .to_ascii_lowercase(),
    )
}
pub fn decoders() -> u32 {
    if !super::enabled() || std::env::var_os("YUANLIAN_FORCE_OPENH264").is_some() {
        return 0;
    }
    #[cfg(any(all(windows, target_env = "msvc"), target_os = "macos"))]
    {
        static CAPS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        local_mask() & *CAPS.get_or_init(|| unsafe { super::ffi::yl_video_codecs() })
    }
    #[cfg(not(any(all(windows, target_env = "msvc"), target_os = "macos")))]
    {
        0
    }
}
// Encoders repeat VPS, SPS and PPS before IRAP pictures. Only such units
// can open a decoder or restart a stream after a sequence gap.
fn hevc(mut data: &[u8]) -> Result<(bool, bool)> {
    ensure!(
        data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]),
        "HEVC 需要 Annex B"
    );
    let mut params = 0;
    while let Some(i) = data.windows(3).position(|p| p == [0, 0, 1]) {
        data = &data[i + 3..];
        ensure!(
            data.len() >= 3 && data[0] & 128 == 0 && data[1] & 7 != 0,
            "HEVC NAL 无效"
        );
        let kind = (data[0] >> 1) & 63;
        if kind <= 31 {
            return Ok((true, params == 7 && (16..=21).contains(&kind)));
        }
        if (32..=34).contains(&kind) {
            params |= 1 << (kind - 32);
        }
        data = &data[2..];
    }
    Ok((false, false))
}
// Low-overhead AV1, main profile, one temporal unit per packet. Sequence
// headers plus a displayed KEY_FRAME permit recovery; never feed AV1 to AVC.
fn av1(mut data: &[u8]) -> Result<(bool, bool)> {
    let mut seq = false;
    let mut picture = false;
    let mut sync = false;
    while !data.is_empty() {
        let header = data[0];
        ensure!(header & 0x83 == 2, "AV1 OBU 头无效");
        let kind = (header >> 3) & 15;
        data = data
            .get(if header & 4 != 0 { 2.. } else { 1.. })
            .ok_or_else(|| anyhow::anyhow!("AV1 扩展头截断"))?;
        let mut length = 0u64;
        for i in 0..8 {
            let Some((&b, rest)) = data.split_first() else {
                anyhow::bail!("AV1 长度截断")
            };
            data = rest;
            length |= ((b & 127) as u64) << (7 * i);
            if b < 128 {
                break;
            }
            ensure!(i < 7, "AV1 长度溢出");
        }
        ensure!(length <= data.len() as u64, "AV1 OBU 不完整");
        let (payload, rest) = data.split_at(length as usize);
        data = rest;
        if kind == 1 {
            ensure!(
                !payload.is_empty() && payload[0] & 0xe8 == 0,
                "AV1 需要 Main 视频"
            );
            seq = true;
        }
        if kind == 3 || kind == 6 {
            ensure!(!payload.is_empty(), "AV1 空帧");
            picture = true;
            sync |= seq && payload[0] & 0xf0 == 0x10;
        }
    }
    Ok((picture, sync))
}
#[test]
fn stream_boundaries() {
    assert_eq!(Codec::best(3), Codec::Av1);
    assert_eq!(Codec::best(1), Codec::Hevc);
    assert_eq!(Codec::best(0), Codec::H264);
    assert!(Codec::from_backend(0x302).is_err());
    let mut nal = vec![];
    for kind in [32, 33, 34, 19] {
        nal.extend([0, 0, 0, 1, kind << 1, 1, 0x80]);
    }
    assert_eq!(hevc(&nal).unwrap(), (true, true));
    assert_eq!(hevc(&nal[7..]).unwrap(), (true, false));
    assert!(hevc(&[0, 0, 1, 0]).is_err());
    let obus = [0x12, 0, 0x0a, 1, 0, 0x32, 1, 0x10];
    assert_eq!(av1(&obus).unwrap(), (true, true));
    assert_eq!(av1(&obus[5..]).unwrap(), (true, false));
    assert!(av1(&obus[..7]).is_err());
    assert!(av1(&[10, 255, 255, 255, 255, 255, 255, 255, 255]).is_err());
}
