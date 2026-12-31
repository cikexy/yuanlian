use super::*;
use manifest::{Accepted, Item, Plan};
use resume::{Journal, Point, Record};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};

pub(super) fn compress(name: &str, data: &[u8]) -> Result<(Vec<u8>, bool)> {
    let ext = name
        .rsplit_once('.')
        .map(|x| x.1.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "xz" | "gz" | "zip" | "7z" | "rar" | "bz2" | "tgz" | "png" | "jpg"
    ) {
        let packed = zstd::bulk::compress(data, 1)?;
        if packed.len() < data.len() {
            return Ok((packed, true));
        }
    }
    Ok((data.to_vec(), false))
}
pub(super) fn unpack(p: Packet, offset: u64, n: usize) -> Result<Vec<u8>> {
    let h = p.body;
    ensure!(
        n <= BLOCK
            && n > 0
            && h["raw_len"] == n
            && h["offset"] == offset
            && h["block_id"] == offset / BLOCK as u64
            && h["wire_len"] == p.bytes.len(),
        "块长度或偏移错误"
    );
    let data = if h["compressed"] == true {
        ensure!(
            p.bytes.len() < n
                && zstd::zstd_safe::find_frame_compressed_size(&p.bytes) == Ok(p.bytes.len()),
            "压缩帧无效"
        );
        let mut decoder = zstd::bulk::Decompressor::new()?;
        decoder.set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(17))?;
        decoder.decompress(&p.bytes, n)?
    } else {
        ensure!(h["compressed"] == false);
        p.bytes
    };
    ensure!(
        data.len() == n && h["block_sha256"] == hash(&data),
        "HASH_MISMATCH"
    );
    Ok(data)
}
impl Backend {
    pub(super) fn file(&self, p: &Plan, it: &Item, a: &Accepted) -> Result<()> {
        let point = a
            .point
            .clone()
            .unwrap_or_else(|| Point::new(0, &Sha256::new()));
        self.control.info.lock().unwrap().resumed += point.offset;
        if a.point.is_some() {
            if let Some(policy) = &self.policy {
                (policy.audit)("从检查点恢复文件");
            }
            let msg = json!({"kind":"TransferResume","scope":"file","manifest_id":p.manifest,"source_revision":it.stat.revision,"checkpoint":point});
            if p.sender {
                ensure!(self.recv(&p.job, "TransferResume", it.file_index)?.body == msg)
            } else {
                self.send(&p.job, it.file_index, msg)?
            }
        }
        if p.sender {
            self.send_file(p, it, point)
        } else {
            self.receive_file(p, it, a, point)
        }
    }
    fn pause_file(&self, p: &Plan, it: &Item, offset: u64, h: &Sha256) -> Result<()> {
        if self.control.pause.load(Ordering::Acquire) {
            self.send(&p.job,it.file_index,json!({"kind":"TransferPause","scope":"file","manifest_id":p.manifest,"source_revision":it.stat.revision,"checkpoint":Point::new(offset,h)}))?;
            anyhow::bail!("已暂停")
        }
        Ok(())
    }
    fn send_file(&self, p: &Plan, it: &Item, point: Point) -> Result<()> {
        let d = p.parent(&it.path)?;
        let n = it.path.last().unwrap();
        let mut f = d.source(n)?;
        ensure!(d.stat(n)?.as_ref() == Some(&it.stat), "SOURCE_CHANGED");
        let mut h = point.verify(&mut f, || self.check_access(&p.root, true))?;
        let size = it.stat.size;
        let mut offset = point.offset;
        let mut until = offset;
        while offset < size {
            let end = (offset + BLOCK as u64).min(size);
            while until < end {
                let c = self.recv(&p.job, "TransferCredit", it.file_index)?.body;
                let bound = c["send_until"].as_u64().context("额度错误")?;
                ensure!(
                    c["manifest_id"] == p.manifest
                        && c["route_generation"] == self.generation
                        && bound >= until
                        && bound <= size
                        && bound <= offset + 4 * BLOCK as u64
                );
                until = bound;
            }
            self.pause_file(p, it, offset, &h)?;
            self.check_access(&p.root, true)?;
            let mut data = vec![0; (end - offset) as usize];
            f.read_exact(&mut data)?;
            h.update(&data);
            self.check()?;
            let (bytes, compressed) = compress(n, &data)?;
            let mut packet = Packet::new(
                &p.job,
                it.file_index,
                json!({"kind":"TransferBlock","lane":self.lane,"raw_len":data.len(),"wire_len":bytes.len(),"compressed":compressed,"block_id":offset/BLOCK as u64,"offset":offset,"block_sha256":hash(&data)}),
            );
            let wire = bytes.len();
            packet.bytes = bytes;
            self.check_access(&p.root, true)?;
            self.out
                .send(packet, &self.port.active.lock().unwrap().stop)?;
            self.control
                .progress(offset / BLOCK as u64, end - offset, wire);
            offset = end;
        }
        ensure!(d.stat(n)?.as_ref() == Some(&it.stat), "SOURCE_CHANGED");
        self.done(&p.job,it.file_index,json!({"kind":"TransferDone","scope":"file","size":size,"sha256":Point::new(size,&h).prefix_sha256}),true)
    }
    fn receive_file(&self, p: &Plan, it: &Item, a: &Accepted, point: Point) -> Result<()> {
        let d = p.parent(&a.effective)?;
        let n = a.effective.last().unwrap();
        ensure!(a.replace.is_none() || self.access().overwrite, "DENIED");
        let journal = Journal::new(&self.peer, &p.job, it.file_index, &d, n)?;
        let mut dest = if a.point.is_some() {
            let old = journal.load()?.context("缺少检查点")?;
            ensure!(old.source == it.stat.revision && old.target == *n && old.replace == a.replace);
            journal.open(&d, &old)?
        } else {
            d.stage_for(n, a.replace.clone(), None)?
        };
        let mut h = point
            .verify(&mut dest.file, || self.check_access(&p.root, false))
            .inspect_err(|_| journal.clear())?;
        let mut r = Record {
            identity: storage::identity(&dest.file)?,
            source: it.stat.revision.clone(),
            point: point.clone(),
            target: n.into(),
            temp: dest.temp.clone(),
            modified: resume::now(),
            replace: a.replace.clone(),
            committed: None,
        };
        let mut offset = point.offset;
        let size = it.stat.size;
        let mut until = offset;
        let mut last = Instant::now();
        let result = (|| -> Result<()> {
            journal.checkpoint(&mut r, &dest.file, offset, &h)?;
            while offset < size {
                self.check_access(&p.root, false)?;
                self.pause_file(p, it, offset, &h)?;
                if until < size {
                    until = (offset + 4 * BLOCK as u64).min(size);
                    self.send(&p.job,it.file_index,json!({"kind":"TransferCredit","manifest_id":p.manifest,"route_generation":self.generation,"send_until":until}))?;
                }
                let block = self.recv(&p.job, "TransferBlock", it.file_index)?;
                let wire = block.bytes.len();
                let n = (size - offset).min(BLOCK as u64);
                ensure!(offset + n <= until);
                let data = unpack(block, offset, n as usize)?;
                self.check_access(&p.root, false)?;
                #[cfg(test)]
                if self.control.disk_gate.load(Ordering::Acquire) == 1 {
                    self.control.disk_gate.store(2, Ordering::Release);
                    let deadline = Instant::now() + Duration::from_secs(30);
                    while Instant::now() < deadline {
                        self.check_access(&p.root, false)?;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    anyhow::bail!("测试磁盘超时")
                }
                #[cfg(test)]
                if offset > 0 && self.control.fail_on.load(Ordering::Acquire) == offset {
                    dest.file.write_all(&data[..data.len() / 2])?;
                    anyhow::bail!(std::io::Error::from(std::io::ErrorKind::StorageFull))
                }
                dest.file.write_all(&data)?;
                h.update(&data);
                self.control.progress(offset / BLOCK as u64, n, wire);
                offset += n;
                #[cfg(test)]
                if self.control.interrupt.load(Ordering::Acquire) == offset {
                    self.port.fault.notify_one();
                    while !self.port.closed.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    anyhow::bail!("模拟文件链路中断")
                }
                if offset == size
                    || offset - r.point.offset >= 4 * 1024 * 1024
                    || last.elapsed() >= Duration::from_secs(1)
                {
                    journal.checkpoint(&mut r, &dest.file, offset, &h)?;
                    last = Instant::now();
                    self.control.info.lock().unwrap().durable = offset;
                    self.send(&p.job,it.file_index,json!({"kind":"TransferAck","manifest_id":p.manifest,"next_block":r.point.next_block,"durable_offset":offset,"prefix_sha256":r.point.prefix_sha256}))?;
                }
            }
            let mut finish = self.recv(&p.job, "TransferDone", it.file_index)?.body;
            ensure!(
                finish
                    == json!({"kind":"TransferDone","scope":"file","phase":"finish","size":size,"sha256":r.point.prefix_sha256}),
                "HASH_MISMATCH"
            );
            r.point
                .verify(&mut dest.file, || self.check_access(&p.root, false))?;
            ensure!(dest.file.metadata()?.len() == size, "HASH_MISMATCH");
            self.check_access(&p.root, false)?;
            ensure!(a.replace.is_none() || self.access().overwrite, "DENIED");
            {
                let mut active = self.port.active.lock().unwrap();
                ensure!(
                    !active.stop.load(Ordering::Acquire) && !self.control.cancelled(),
                    "CANCELLED"
                );
                active.committing = true;
            }
            let commit = dest
                .file
                .set_modified(std::time::UNIX_EPOCH + Duration::from_nanos(it.stat.mtime))
                .map_err(anyhow::Error::from)
                .and_then(|_| dest.commit());
            {
                let mut active = self.port.active.lock().unwrap();
                active.committing = false;
                active.committed = commit.is_ok();
            }
            commit?;
            r.committed = Some(storage::version(&dest.file, n)?.revision);
            journal.save(&r)?;
            finish["phase"] = json!("committed");
            self.send(&p.job, it.file_index, finish)
        })();
        if result.is_err() && !dest.committed {
            if (self.port.closed.load(Ordering::Acquire)
                || self.control.pause.load(Ordering::Acquire))
                && !self.control.cancelled()
            {
                dest.file.set_len(offset)?;
                dest.file.seek(SeekFrom::Start(offset))?;
                journal
                    .checkpoint(&mut r, &dest.file, offset, &h)
                    .inspect_err(|_| journal.clear())?;
                dest.committed = true;
            } else {
                journal.clear()
            }
        }
        result
    }
}
