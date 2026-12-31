//! Private, bounded file-operation audit. Never accept paths or exception text as events.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

static WRITE: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 5 * 1024 * 1024;

pub fn file_event(dir: &Path, peer: &str, event: &'static str) -> Result<()> {
    record(dir, peer, event, None)
}
pub fn terminal_event(dir: &Path, peer: &str, event: &str, exit: Option<i32>) -> Result<()> {
    record(dir, peer, event, exit)
}
fn record(dir: &Path, peer: &str, event: &str, exit: Option<i32>) -> Result<()> {
    let _lock = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join("file-events.log");
    let line = serde_json::to_vec(&serde_json::json!({
    "time":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    "peer":data_encoding::HEXLOWER.encode(&Sha256::digest(peer.as_bytes())[..8]),
    "event":event,"exit_code":exit
    }))?;
    if fs::symlink_metadata(&path).is_ok_and(|m| m.len() + line.len() as u64 + 1 > LIMIT) {
        let prev = dir.join("file-events.1.log");
        if prev.try_exists()? {
            fs::rename(&prev, dir.join("file-events.2.log"))?;
        }
        fs::rename(&path, prev)?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(
            rustix::fs::OFlags::NOFOLLOW.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(path)?;
    let m = file.metadata()?;
    ensure!(m.is_file() && !m.is_symlink());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1 && m.mode() & 0o077 == 0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem as win;
        let mut info = win::BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: both the file and the output structure remain alive.
        ensure!(
            m.file_attributes() & win::FILE_ATTRIBUTE_REPARSE_POINT == 0
                && unsafe { win::GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                && info.nNumberOfLinks == 1
        );
    }
    file.write_all(&line)?;
    file.write_all(b"\n")?;
    Ok(())
}

#[test]
fn private_rotation() -> Result<()> {
    let dir = std::env::temp_dir().join(crate::session_ext::id());
    fs::create_dir(&dir)?;
    let path = dir.join("file-events.log");
    for _ in 0..4 {
        file_event(&dir, "test-secret", "test")?;
        assert!(!fs::read_to_string(&path)?.contains("test-secret"));
        fs::OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_len(LIMIT)?;
    }
    assert_eq!(fs::read_dir(&dir)?.count(), 3);
    fs::remove_dir_all(dir)?;
    Ok(())
}
