use super::*;
#[derive(Default)]
pub struct Tail {
    bytes: VecDeque<u8>,
    pub end: u64,
}
impl Tail {
    pub fn append(&mut self, b: &[u8]) {
        self.end += b.len() as u64;
        self.bytes.extend(&b[b.len().saturating_sub(8192)..]);
        self.bytes.drain(..self.bytes.len().saturating_sub(8192));
    }
    pub fn snapshot(&self, offset: u64) -> Result<(u64, VecDeque<u8>)> {
        ensure!(offset <= self.end, "重放位置无效");
        let first = self.end - self.bytes.len() as u64;
        let start = offset.max(first);
        Ok((
            start,
            self.bytes
                .iter()
                .skip((start - first) as usize)
                .copied()
                .collect(),
        ))
    }
}
