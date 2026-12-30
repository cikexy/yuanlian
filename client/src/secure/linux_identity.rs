//! Serialize first use across processes. Only the public certificate digest is stored on disk.
use super::{Identity, decode, fingerprint};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

const RESTORE: &str = "设备凭据缺失或与本机指纹不符，请恢复原密钥环，已阻止自动换证";
const INVALID: &str = "设备证书或私钥损坏，请恢复原凭据";

pub(super) fn load(
    dir: &Path,
    read: impl Fn(&str) -> Result<Option<String>>,
    create: impl Fn(&str, &str) -> Result<()>,
) -> Result<Identity> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(dir)
        .context("无法创建身份目录")?;
    let dir = dir.canonicalize().context("无法打开身份目录")?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let st = dir.metadata()?;
        ensure!(
            st.uid() == unsafe { libc::geteuid() } && st.mode() & 0o022 == 0,
            "身份目录必须归当前用户所有，且不能由其他用户写入"
        );
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut marker = options
        .open(dir.join("identity-v1.sha256"))
        .context("无法访问本机身份标记")?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let st = marker.metadata()?;
        ensure!(
            st.is_file()
                && st.nlink() == 1
                && st.uid() == unsafe { libc::geteuid() }
                && st.mode() & 0o077 == 0,
            "身份标记文件权限异常"
        );
    }
    marker.lock().context("无法锁定本机身份标记")?;
    let mut prior = Vec::new();
    (&mut marker).take(65).read_to_end(&mut prior)?;
    ensure!(prior.is_empty() || prior.len() == 64, "{RESTORE}");
    let id = crate::vault::account(&dir, "identity-v1");
    let stored = match read(&id)? {
        Some(data) => Zeroizing::new(data),
        None => {
            ensure!(prior.is_empty(), "{RESTORE}");
            let first = Zeroizing::new(serde_json::to_string(&Identity::new()?)?);
            create(&id, &first)?;
            let saved = Zeroizing::new(read(&id)?.context("设备凭据写入后无法读回")?);
            ensure!(*saved == *first, "设备凭据写入校验失败");
            saved
        }
    };
    let identity: Identity = serde_json::from_str(&stored).map_err(|_| anyhow::anyhow!(INVALID))?;
    let cert = decode(&identity.cert).map_err(|_| anyhow::anyhow!(INVALID))?;
    // rustls checks that the private key matches this certificate.
    identity
        .tls(&cert, true)
        .map_err(|_| anyhow::anyhow!(INVALID))?;
    let fp = fingerprint(&cert);
    if prior.is_empty() {
        marker.write_all(fp.as_bytes())?;
        marker.sync_all()?;
        #[cfg(target_os = "linux")]
        fs::File::open(&dir)?.sync_all()?;
    } else {
        ensure!(prior == fp.as_bytes(), "{RESTORE}");
    }
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::Mutex};

    struct Profile(PathBuf);
    impl Profile {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("yl-vault-{:032x}", rand::random::<u128>())))
        }
        fn marker(&self) -> Vec<u8> {
            fs::read(self.0.join("identity-v1.sha256")).unwrap()
        }
    }
    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("identity-v1.sha256"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn existing_marker_rejects_loss_substitution_and_damage() {
        let p = Profile::new();
        let original = Identity::new().unwrap();
        let data = serde_json::to_string(&original).unwrap();
        let open = |s: Option<String>| {
            load(
                &p.0,
                |_| Ok(s.clone()),
                |_, _| panic!("unexpected creation"),
            )
        };
        open(Some(data.clone())).unwrap();
        let before = p.marker();
        assert_eq!(
            before,
            fingerprint(&decode(&original.cert).unwrap()).as_bytes()
        );
        assert!(open(None).is_err());
        assert!(open(Some("not json".into())).is_err());
        let mut other = Identity::new().unwrap();
        assert!(open(Some(serde_json::to_string(&other).unwrap())).is_err());
        other.cert = original.cert;
        assert!(open(Some(serde_json::to_string(&other).unwrap())).is_err());
        assert_eq!(p.marker(), before);
        open(Some(data)).unwrap();
    }

    #[test]
    fn failure_or_incomplete_write_cannot_publish_a_fingerprint() {
        let p = Profile::new();
        assert!(load(&p.0, |_| anyhow::bail!("locked"), |_, _| panic!()).is_err());
        assert!(load(&p.0, |_| Ok(None), |_, _| anyhow::bail!("denied")).is_err());
        assert!(load(&p.0, |_| Ok(None), |_, _| Ok(())).is_err());
        assert!(p.marker().is_empty());
        let saved = Mutex::new(None);
        assert!(
            load(
                &p.0,
                |_| Ok(None),
                |_, v| {
                    *saved.lock().unwrap() = Some(v.to_owned());
                    anyhow::bail!("interrupted")
                }
            )
            .is_err()
        );
        assert!(p.marker().is_empty());
        load(&p.0, |_| Ok(saved.lock().unwrap().clone()), |_, _| panic!()).unwrap();
        assert_eq!(p.marker().len(), 64);
    }

    #[test]
    fn corrupted_marker_or_failed_readback_never_replaces_identity() {
        let p = Profile::new();
        let missing = std::cell::Cell::new(true);
        assert!(
            load(
                &p.0,
                |_| Ok(if missing.replace(false) {
                    None
                } else {
                    Some("other".into())
                }),
                |_, _| Ok(())
            )
            .is_err()
        );
        assert!(p.marker().is_empty());
        fs::write(p.0.join("identity-v1.sha256"), b"partial").unwrap();
        assert!(load(&p.0, |_| Ok(None), |_, _| panic!()).is_err());
        assert_eq!(p.marker(), b"partial");
    }

    #[test]
    fn concurrent_first_use_creates_only_one_identity() {
        let p = Profile::new();
        let saved = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    load(
                        &p.0,
                        |_| Ok(saved.lock().unwrap().clone()),
                        |_, secret| {
                            assert!(saved.lock().unwrap().replace(secret.to_owned()).is_none());
                            Ok(())
                        },
                    )
                    .unwrap();
                });
            }
        });
        assert_eq!(p.marker().len(), 64);
    }
}
