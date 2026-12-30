//! macOS credentials are unlocked once, before either side starts networking.
//! V1 derives a key from a master password. V2 uses a separate per-profile
//! owner-only random key. Both formats: magic | 16-byte salt | 12-byte random nonce | ciphertext and GCM tag.
//! All writes replace the whole authenticated file. Never reset on a read error.
use anyhow::{Context, Result, ensure};
use rand::{RngCore, rngs::OsRng};
use ring::{aead, pbkdf2};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"YLVLT001";
const AUTO: &[u8; 8] = b"YLVLT002";
const HEADER: usize = 8 + 16 + 12;
const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default)]
struct Secrets(BTreeMap<String, String>);
impl Drop for Secrets {
    fn drop(&mut self) {
        for v in self.0.values_mut() {
            v.zeroize();
        }
    }
}

struct Local {
    path: PathBuf,
    magic: &'static [u8; 8],
    salt: [u8; 16],
    key: Zeroizing<[u8; 32]>,
    _lock: File,
}

fn open_private(path: &Path, exclusive: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .read(true)
        .create(true)
        .create_new(exclusive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

enum Access<'a> {
    Legacy(&'a [u8]),
    Automatic(&'a Path),
}

fn read_key(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let meta = fs::symlink_metadata(path)
        .context("找不到本机自动登录密钥，请恢复原密钥。不会重置证书。")?;
    ensure!(meta.is_file() && meta.len() == 32, "本机密钥文件异常");
    let mut file = File::open(path)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        let opened = file.metadata()?;
        ensure!(
            meta.dev() == opened.dev()
                && meta.ino() == opened.ino()
                && opened.nlink() == 1
                && opened.uid() == unsafe { geteuid() }
                && opened.mode() & 0o077 == 0,
            "本机密钥只允许当前用户读写，请检查文件权限"
        );
    }
    let mut key = Zeroizing::new([0; 32]);
    file.read_exact(key.as_mut())?;
    Ok(key)
}

// Commit the key first. If interrupted before the vault rename, V1 is
// still intact and the user can retry the migration with the old password.
fn create_key(path: &Path, migrating: bool) -> Result<Zeroizing<[u8; 32]>> {
    let dir = path.parent().context("本机密钥目录无效")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    ensure!(fs::symlink_metadata(dir)?.is_dir(), "本机密钥目录无效");
    ensure!(
        migrating || !path.try_exists()?,
        "缺少本机凭据库，请恢复原 vault.bin，避免重置证书"
    );
    let mut key = Zeroizing::new([0; 32]);
    OsRng.fill_bytes(key.as_mut());
    let tmp = path.with_extension(format!("tmp-{:032x}", rand::random::<u128>()));
    let mut f = open_private(&tmp, true)?;
    let result = (|| -> Result<_> {
        f.write_all(key.as_ref())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        // Some file systems do not support fsync on directories.
        #[cfg(unix)]
        let _ = File::open(dir).and_then(|f| f.sync_all());
        read_key(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

impl Local {
    fn unlock(dir: &Path, access: Access<'_>, create: bool, initial: Secrets) -> Result<Self> {
        let magic = match access {
            Access::Legacy(_) => MAGIC,
            Access::Automatic(_) => AUTO,
        };
        fs::create_dir_all(dir)?;
        let lock = open_private(&dir.join("vault.lock"), false)?;
        lock.try_lock()
            .context("远联凭据已由另一进程使用，请先退出另一个远联")?;
        let path = dir.join("vault.bin");
        ensure!(
            path.try_exists()? != create,
            "凭据文件状态已变化，请重新启动远联"
        );
        let mut salt = [0; 16];
        if create {
            OsRng.fill_bytes(&mut salt);
        } else {
            let mut header = [0; HEADER];
            File::open(&path)?
                .read_exact(&mut header)
                .context("凭据文件不完整，请恢复备份")?;
            ensure!(
                &header[..8] == magic,
                "无法识别凭据文件，请检查版本或恢复备份"
            );
            salt.copy_from_slice(&header[8..24]);
        }
        let key = match access {
            Access::Automatic(path) if create => create_key(path, false)?,
            Access::Automatic(path) => read_key(path)?,
            Access::Legacy(password) => {
                ensure!(!password.is_empty(), "请输入旧版远联主密码");
                let mut key = Zeroizing::new([0; 32]);
                pbkdf2::derive(
                    pbkdf2::PBKDF2_HMAC_SHA256,
                    NonZeroU32::new(600_000).unwrap(),
                    &salt,
                    password,
                    key.as_mut(),
                );
                key
            }
        };
        let store = Self {
            magic,
            path,
            salt,
            key,
            _lock: lock,
        };
        if create {
            if let Err(error) = store.save(&initial) {
                if let Access::Automatic(path) = access {
                    let _ = fs::remove_file(path);
                }
                return Err(error);
            }
        } else {
            store.read()?;
        }
        Ok(store)
    }

    fn cipher(&self) -> Result<aead::LessSafeKey> {
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, self.key.as_ref())
            .map_err(|_| anyhow::anyhow!("初始化本机凭据失败"))?;
        Ok(aead::LessSafeKey::new(key))
    }

    fn read(&self) -> Result<Secrets> {
        let mut data = Zeroizing::new(Vec::new());
        File::open(&self.path)?
            .take(LIMIT + 1)
            .read_to_end(&mut data)?;
        ensure!(
            data.len() >= HEADER + aead::AES_256_GCM.tag_len()
                && data.len() as u64 <= LIMIT
                && &data[..8] == self.magic
                && data[8..24] == self.salt,
            "凭据文件已变化或损坏"
        );
        let (header, body) = data.split_at_mut(HEADER);
        let nonce = aead::Nonce::try_assume_unique_for_key(&header[24..]).unwrap();
        let plain = self
            .cipher()?
            .open_in_place(nonce, aead::Aad::from(&header[..]), body)
            .map_err(|_| {
                if self.magic == AUTO {
                    anyhow::anyhow!("本机密钥与凭据不匹配，请恢复配套备份。原文件未修改。")
                } else {
                    anyhow::anyhow!("主密码错误或凭据文件已损坏。原文件未修改。")
                }
            })?;
        Ok(Secrets(
            serde_json::from_slice(plain).context("凭据内容无法读取")?,
        ))
    }

    fn save(&self, values: &Secrets) -> Result<()> {
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(self.magic);
        header[8..24].copy_from_slice(&self.salt);
        OsRng.fill_bytes(&mut header[24..]);
        let nonce = aead::Nonce::try_assume_unique_for_key(&header[24..]).unwrap();
        let mut data = Zeroizing::new(serde_json::to_vec(&values.0)?);
        self.cipher()?
            .seal_in_place_append_tag(nonce, aead::Aad::from(&header[..]), &mut *data)
            .map_err(|_| anyhow::anyhow!("凭据加密失败"))?;
        ensure!((HEADER + data.len()) as u64 <= LIMIT, "凭据文件过大");
        let tmp = self
            .path
            .with_extension(format!("tmp-{:032x}", rand::random::<u128>()));
        let mut f = open_private(&tmp, true)?;
        let result = (|| -> Result<()> {
            f.write_all(&header)?;
            f.write_all(&data)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    fn get(&self, id: &str) -> Result<Option<String>> {
        Ok(self.read()?.0.remove(id))
    }

    fn put(&self, id: &str, value: Option<&str>) -> Result<()> {
        let mut values = self.read()?;
        if values.0.get(id).map(String::as_str) == value {
            return Ok(());
        }
        if let Some(mut old) = values.0.remove(id) {
            old.zeroize();
        }
        if let Some(v) = value {
            values.0.insert(id.to_owned(), v.to_owned());
        }
        self.save(&values)
    }
}

#[cfg(any(target_os = "macos", all(windows, test)))]
static STORE: std::sync::OnceLock<std::sync::Mutex<Local>> = std::sync::OnceLock::new();

#[cfg(any(target_os = "macos", all(windows, test)))]
pub fn unlock(password: Option<&str>) -> Result<bool> {
    let dir = crate::host_config::config_dir();
    let cfg = crate::host_config::load_config(&crate::host_config::config_path());
    let key = directories::BaseDirs::new()
        .context("找不到用户目录")?
        .home_dir()
        .join("Library/Application Support/io.yuanlian.remote.keys")
        .join(super::account(&dir, "vault.key"));
    let Some(store) = automatic_profile(&dir, &key, password, cfg.totp)? else {
        return Ok(false);
    };
    STORE
        .set(std::sync::Mutex::new(store))
        .map_err(|_| anyhow::anyhow!("本机凭据已解锁"))?;
    Ok(true)
}

#[cfg(any(target_os = "macos", all(windows, test)))]
fn automatic_profile(
    dir: &Path,
    key: &Path,
    password: Option<&str>,
    totp: bool,
) -> Result<Option<Local>> {
    let vault = dir.join("vault.bin");
    let create = !vault.try_exists()?;
    if !create {
        let mut magic = [0; 8];
        File::open(&vault)?
            .read_exact(&mut magic)
            .context("凭据不完整，请恢复备份")?;
        if &magic == MAGIC {
            let Some(pw) = password else { return Ok(None) };
            let mut store = open_profile(dir, Access::Legacy(pw.as_bytes()), false, totp)?;
            let records = store.read()?;
            store.key = create_key(key, true)?;
            OsRng.fill_bytes(&mut store.salt);
            store.magic = AUTO;
            store.save(&records)?;
            return Ok(Some(store));
        }
        ensure!(&magic == AUTO, "无法识别凭据文件，请检查版本或恢复备份");
    }
    ensure!(password.is_none(), "凭据已变化，请重启远联");
    open_profile(dir, Access::Automatic(key), create, totp).map(Some)
}

#[cfg(any(target_os = "macos", all(windows, test)))]
fn open_profile(dir: &Path, access: Access<'_>, create: bool, totp: bool) -> Result<Local> {
    ensure!(
        !(create && totp),
        "旧版动态码仍已开启。请先在旧版中验证并关闭动态码，再用新版重新绑定。若已创建过凭据库，请恢复原 vault.bin。"
    );
    let mut initial = Secrets::default();
    let id = super::account(dir, "identity-v1");
    if create {
        initial
            .0
            .insert(id.clone(), crate::secure::fresh_identity()?);
    }
    let store = Local::unlock(dir, access, create, initial)?;
    let records = store.read()?;
    ensure!(
        records.0.contains_key(&id),
        "未找到此配置的设备证书，请检查凭据文件与配置目录"
    );
    if totp {
        ensure!(
            records
                .0
                .contains_key(&super::account(&dir.join("config.json"), "totp-v1")),
            "找不到动态码密钥，请恢复原凭据文件。"
        );
    }
    Ok(store)
}

#[cfg(all(target_os = "macos", not(test)))]
fn store() -> Result<std::sync::MutexGuard<'static, Local>> {
    STORE
        .get()
        .context("请先解锁远联")?
        .lock()
        .map_err(|_| anyhow::anyhow!("请重启并解锁远联"))
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn get(id: &str) -> Result<Option<String>> {
    store()?.get(id)
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn put(id: &str, value: Option<&str>) -> Result<()> {
    store()?.put(id, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn new_identity_survives_restart_and_totp_never_silently_resets() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("yl-profile-{}", rand::random::<u128>()));
        let pw = "profile-local-phrase";
        assert!(open_profile(&dir, Access::Legacy(pw.as_bytes()), true, true).is_err());
        assert!(!dir.join("vault.bin").exists());
        let id = super::super::account(&dir, "identity-v1");
        let otp = super::super::account(&dir.join("config.json"), "totp-v1");
        let store = open_profile(&dir, Access::Legacy(pw.as_bytes()), true, false)?;
        let identity = store.get(&id)?.unwrap();
        assert_ne!(identity, crate::secure::fresh_identity()?);
        drop(store);
        assert!(open_profile(&dir, Access::Legacy(pw.as_bytes()), false, true).is_err());
        let store = open_profile(&dir, Access::Legacy(pw.as_bytes()), false, false)?;
        store.put(&otp, Some("test-only:20"))?;
        drop(store);
        let store = open_profile(&dir, Access::Legacy(pw.as_bytes()), false, true)?;
        assert_eq!(store.get(&id)?, Some(identity));
        assert_eq!(store.get(&otp)?.as_deref(), Some("test-only:20"));
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn auto_open_and_migration_preserve_identity_and_never_reset() -> Result<()> {
        for legacy in [true, false] {
            let dir = std::env::temp_dir().join(format!("yl-migrate-{}", rand::random::<u128>()));
            let key = dir.join("keys/profile.key");
            let id = super::super::account(&dir, "identity-v1");
            let vault = dir.join("vault.bin");
            let open = |pw| automatic_profile(&dir, &key, pw, false);
            let store = if legacy {
                let old = open_profile(&dir, Access::Legacy(b"once-only"), true, false)?;
                old.put("saved", Some("saved-code"))?;
                let before = old.get(&id)?;
                drop(old);
                assert!(open(None)?.is_none());
                assert!(open(Some("wrong")).is_err());
                assert!(!key.exists());
                let new = open(Some("once-only"))?.unwrap();
                assert_eq!(new.get(&id)?, before);
                assert_eq!(new.get("saved")?.as_deref(), Some("saved-code"));
                new
            } else {
                open(None)?.unwrap()
            };
            let expected = store.get(&id)?;
            drop(store);
            assert_eq!(open(None)?.unwrap().get(&id)?, expected);
            let bytes = fs::read(&vault)?;
            assert_eq!(&bytes[..8], AUTO);
            fs::write(&key, [0; 32])?;
            assert!(open(None).is_err());
            fs::remove_file(&key)?;
            assert!(open(None).is_err());
            assert_eq!(fs::read(vault)?, bytes);
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    #[test]
    fn locked_damaged_or_wrong_password_never_replaces_credentials() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("yl-safe-{}", rand::random::<u128>()));
        let open = |pw: &str, create| {
            Local::unlock(
                &dir,
                Access::Legacy(pw.as_bytes()),
                create,
                Secrets::default(),
            )
        };
        let pw = "测试主密码-strong-passphrase";
        let store = open(pw, true)?;
        assert!(open(pw, true).is_err());
        let path = store.path.clone();
        store.put("identity-v1", Some("not-a-real-private-key"))?;
        let first = fs::read(&path)?;
        store.put("totp-v1", Some("test-seed:1"))?;
        let saved = fs::read(&path)?;
        assert_ne!(&first[24..36], &saved[24..36]);
        for secret in ["identity-v1", "not-a-real-private-key", "test-seed:1", pw] {
            assert!(!saved.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        drop(store);
        assert!(open("wrong password", false).is_err());
        assert!(open(pw, true).is_err());
        assert_eq!(fs::read(&path)?, saved);
        let store = open(pw, false)?;
        assert_eq!(
            store.get("identity-v1")?.as_deref(),
            Some("not-a-real-private-key")
        );
        store.put("totp-v1", None)?;
        assert!(store.get("totp-v1")?.is_none());
        let mut damaged = fs::read(&path)?;
        damaged[HEADER] ^= 1;
        fs::write(&path, &damaged)?;
        assert!(store.put("identity-v1", None).is_err());
        drop(store);
        assert!(open(pw, false).is_err());
        assert_eq!(fs::read(&path)?, damaged);
        fs::write(&path, b"short")?;
        assert!(open(pw, false).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
