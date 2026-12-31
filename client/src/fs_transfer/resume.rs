//! Checkpoints are private to this OS profile. Peer-supplied paths are never
//! used for journals or for selecting a pre-existing temporary file.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    time::{SystemTime, UNIX_EPOCH},
};
use storage::Stage;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub(super) struct Point {
    pub offset: u64,
    pub next_block: u64,
    pub prefix_sha256: String,
}
impl Point {
    pub fn new(offset: u64, h: &Sha256) -> Self {
        Self {
            offset,
            next_block: offset.div_ceil(BLOCK as u64),
            prefix_sha256: data_encoding::HEXLOWER.encode(&h.clone().finalize()),
        }
    }
    pub fn verify(&self, file: &mut File, cancel: impl Fn() -> Result<()>) -> Result<Sha256> {
        ensure!(
            self.next_block == self.offset.div_ceil(BLOCK as u64)
                && file.metadata()?.len() >= self.offset,
            "HASH_MISMATCH"
        );
        file.rewind()?;
        let mut h = Sha256::new();
        let mut left = self.offset;
        let mut buf = vec![0u8; BLOCK];
        while left > 0 {
            cancel()?;
            let n = left.min(BLOCK as u64) as usize;
            file.read_exact(&mut buf[..n])?;
            h.update(&buf[..n]);
            left -= n as u64;
        }
        ensure!(
            self.prefix_sha256 == Point::new(self.offset, &h).prefix_sha256,
            "HASH_MISMATCH"
        );
        Ok(h)
    }
}
#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    pub temp: String,
    pub identity: String,
    pub source: String,
    pub target: String,
    pub replace: Option<String>,
    pub point: Point,
    pub modified: u64,
    pub committed: Option<String>,
}
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub(super) struct Journal(PathBuf);
impl Journal {
    fn folder(peer: &str, d: &Directory) -> Result<PathBuf> {
        let base = crate::host_config::config_dir().join("file-checkpoints");
        let bucket = base.join(hash(&serde_json::to_vec(&(peer, d.stable()?))?));
        for dir in [&base, &bucket] {
            fs::create_dir_all(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            ensure!(meta.is_dir() && !meta.is_symlink());
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes()
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                        == 0
                );
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(bucket)
    }
    // Lazy collection on the next authorized use of the same peer and directory.
    // No stored absolute path is ever followed, or unregistered .part scanned.
    pub fn reap(peer: &str, d: &Directory, check: impl Fn() -> Result<()>) -> Result<()> {
        for item in fs::read_dir(Self::folder(peer, d)?)? {
            check()?;
            let item = item?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let j = Self(item.path());
            let Ok(Some(r)) = j.load() else { continue };
            if now().saturating_sub(r.modified) <= 86400 {
                continue;
            }
            if r.committed.is_none() {
                let Ok(part) = j.open(d, &r) else { continue };
                drop(part);
            }
            j.clear();
        }
        Ok(())
    }
    pub fn new(peer: &str, job: &str, index: u32, d: &Directory, target: &str) -> Result<Self> {
        let dir = Self::folder(peer, d)?;
        let key = hash(&serde_json::to_vec(&(
            peer,
            job,
            index,
            d.stable()?,
            target,
        ))?);
        Ok(Self(dir.join(key)))
    }
    pub fn load(&self) -> Result<Option<Record>> {
        match fs::symlink_metadata(&self.0) {
            Ok(m) => {
                ensure!(m.is_file() && m.len() < 8192, "检查点异常");
                Ok(Some(serde_json::from_slice(&fs::read(&self.0)?)?))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&self, r: &Record) -> Result<()> {
        let tmp = self.0.with_extension(id());
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        let result = (|| {
            f.write_all(&serde_json::to_vec(r)?)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.0)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
    pub fn clear(&self) {
        let _ = fs::remove_file(&self.0);
    }
    pub fn open<'a>(&self, d: &'a Directory, r: &Record) -> Result<Stage<'a>> {
        let mut stage = d.stage_for(&r.target, r.replace.clone(), Some(&r.temp))?;
        // Fail closed on a replaced part without unlinking the unrelated object.
        stage.committed = true;
        ensure!(
            storage::identity(&stage.file)? == r.identity,
            "暂存文件身份变化"
        );
        stage.committed = false;
        Ok(stage)
    }
    pub fn checkpoint(&self, r: &mut Record, f: &File, offset: u64, h: &Sha256) -> Result<()> {
        f.sync_all()?;
        r.point = Point::new(offset, h);
        r.modified = now();
        self.save(r)
    }
}
