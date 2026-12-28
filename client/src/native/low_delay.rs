//! VideoToolbox is configured with AllowFrameReordering=false. Some versions
//! omit this information in the SPS, so MF buffers a full reorder queue.
//! Only handle the progressive High-profile subset used by our Mac sender.
use std::borrow::Cow;

struct Bits {
    data: Vec<bool>,
    pos: usize,
}

impl Bits {
    fn read(&mut self, n: usize) -> Option<u32> {
        let slice = self.data.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(slice.iter().fold(0, |v, &b| v << 1 | u32::from(b)))
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.read(1)? != 0)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 24 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }
    fn append_ue(&mut self, n: u32) {
        let width = (n + 1).ilog2();
        self.data.extend(std::iter::repeat_n(false, width as usize));
        self.data
            .extend((0..=width).rev().map(|i| (n + 1) >> i & 1 != 0));
    }
}

fn rewrite(nal: &[u8]) -> Option<Vec<u8>> {
    if nal.len() > 256 || nal.first()? & 31 != 7 {
        return None;
    }
    let mut b = Bits {
        data: Vec::with_capacity(nal.len() * 8),
        pos: 0,
    };
    let mut zeros = 0;
    for (i, &byte) in nal.iter().enumerate().skip(1) {
        if zeros == 2 && byte == 3 {
            if *nal.get(i + 1)? > 3 {
                return None;
            }
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        b.data.extend((0..8).rev().map(|i| byte >> i & 1 != 0));
    }
    if b.read(8)? != 100 {
        return None;
    }
    b.read(16)?; // constraints and level
    if b.ue()? > 31 || b.ue()? != 1 || b.ue()? != 0 || b.ue()? != 0 || b.read(2)? != 0 {
        return None;
    }
    if b.ue()? > 12 {
        return None;
    }
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        2 => {}
        _ => return None,
    }
    let refs = b.ue()?;
    if !(1..=16).contains(&refs) {
        return None;
    }
    b.flag()?;
    b.ue()?;
    b.ue()?; // width, height in macroblocks
    if !b.flag()? {
        return None;
    } // interlaced
    b.flag()?;
    if b.flag()? {
        for _ in 0..4 {
            b.ue()?;
        }
    }
    if !b.flag()? {
        return None;
    } // VUI must be present
    if b.flag()? && b.read(8)? == 255 {
        b.read(32)?;
    }
    if b.flag()? {
        b.flag()?;
    }
    if b.flag()? {
        b.read(4)?;
        if b.flag()? {
            b.read(24)?;
        }
    }
    if b.flag()? {
        b.ue()?;
        b.ue()?;
    }
    if b.flag()? {
        b.read(32)?;
        b.read(32)?;
        b.flag()?;
    }
    if b.read(2)? != 0 {
        return None;
    } // HRD
    b.flag()?; // pic_struct_present_flag
    let restriction = b.pos;
    // Never replace existing restrictions or guess at unexpected syntax.
    if b.flag()? || !b.flag()? || b.data.len() - b.pos > 7 || b.data[b.pos..].contains(&true) {
        return None;
    }
    b.data.truncate(restriction);
    b.data.extend([true, true]); // bitstream_restriction, motion_vectors_over_pic_boundaries
    for field in [0, 0, 16, 16, 0, refs] {
        b.append_ue(field);
    }
    b.data.push(true);
    b.data.resize(b.data.len().next_multiple_of(8), false);
    let mut out = vec![nal[0]];
    for byte in b.data.chunks_exact(8) {
        let value = byte.iter().fold(0u8, |n, &v| n << 1 | u8::from(v));
        if value <= 3 && out.ends_with(&[0, 0]) {
            out.push(3);
        }
        out.push(value);
    }
    Some(out)
}

pub(super) fn videotoolbox(data: &[u8]) -> Cow<'_, [u8]> {
    let mut offset = 0;
    while let Some(i) = data[offset..].windows(3).position(|w| w == [0, 0, 1]) {
        offset += i + 3;
        let Some(&byte) = data.get(offset) else { break };
        match byte & 31 {
            1..=5 => break,
            7 => {
                let Some(n) = data[offset..].windows(3).position(|w| w == [0, 0, 1]) else {
                    break;
                };
                let mut end = offset + n;
                while end > offset && data[end - 1] == 0 {
                    end -= 1;
                }
                let Some(new) = rewrite(&data[offset..end]) else {
                    break;
                };
                let mut out = Vec::with_capacity(data.len() + new.len());
                out.extend_from_slice(&data[..offset]);
                out.extend(new);
                out.extend_from_slice(&data[end..]);
                return Cow::Owned(out);
            }
            _ => {}
        }
    }
    Cow::Borrowed(data)
}

#[test]
fn only_missing_reorder_hint_is_added() {
    let sps = [
        0x27, 0x64, 0, 0x2a, 0xac, 0x56, 0x80, 0x78, 2, 0x27, 0xe5, 0x9a, 0x81, 1, 0, 0x81,
    ];
    let tail = [0, 0, 0, 1, 0x28, 0xee, 0x3c, 0xb0, 0, 0, 1, 0x25, 0xb8];
    let sample = [&[0, 0, 0, 1][..], &sps, &tail].concat();
    let fixed = videotoolbox(&sample);
    assert!(fixed.len() > sample.len() && fixed.ends_with(&tail));
    assert!(matches!(videotoolbox(&fixed), Cow::Borrowed(_)));
    for len in 0..sps.len() {
        assert!(rewrite(&sps[..len]).is_none());
    }
    assert!(matches!(videotoolbox(&tail), Cow::Borrowed(_)));
}
