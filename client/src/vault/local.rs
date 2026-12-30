//! macOS credentials are unlocked once, before either side starts networking.
//! V1: magic | 16-byte salt | 12-byte random nonce | ciphertext and GCM tag.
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

impl Local {
    fn unlock(dir: &Path, password: &[u8], create: bool, initial: Secrets) -> Result<Self> {
        ensure!(!password.is_empty(), "请输入主密码");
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
                &header[..8] == MAGIC,
                "无法识别凭据文件，请检查版本或恢复备份"
            );
            salt.copy_from_slice(&header[8..24]);
        }
        let mut key = Zeroizing::new([0; 32]);
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(600_000).unwrap(),
            &salt,
            password,
            key.as_mut(),
        );
        let store = Self {
            path,
            salt,
            key,
            _lock: lock,
        };
        if create {
            store.save(&initial)?;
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
                && &data[..8] == MAGIC
                && data[8..24] == self.salt,
            "凭据文件已变化或损坏"
        );
        let (header, body) = data.split_at_mut(HEADER);
        let nonce = aead::Nonce::try_assume_unique_for_key(&header[24..]).unwrap();
        let plain = self
            .cipher()?
            .open_in_place(nonce, aead::Aad::from(&header[..]), body)
            .map_err(|_| anyhow::anyhow!("主密码错误或凭据文件已损坏。原文件未修改。"))?;
        Ok(Secrets(
            serde_json::from_slice(plain).context("凭据内容无法读取")?,
        ))
    }

    fn save(&self, values: &Secrets) -> Result<()> {
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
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
pub fn unlock(password: &str, create: bool) -> Result<()> {
    let dir = crate::host_config::config_dir();
    let cfg = crate::host_config::load_config(&crate::host_config::config_path());
    let store = open_profile(&dir, password, create, cfg.totp)?;
    STORE
        .set(std::sync::Mutex::new(store))
        .map_err(|_| anyhow::anyhow!("本机凭据已解锁"))
}

#[cfg(any(target_os = "macos", all(windows, test)))]
fn open_profile(dir: &Path, password: &str, create: bool, totp: bool) -> Result<Local> {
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
    let store = Local::unlock(dir, password.as_bytes(), create, initial)?;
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
        assert!(open_profile(&dir, pw, true, true).is_err());
        assert!(!dir.join("vault.bin").exists());
        let id = super::super::account(&dir, "identity-v1");
        let otp = super::super::account(&dir.join("config.json"), "totp-v1");
        let store = open_profile(&dir, pw, true, false)?;
        let identity = store.get(&id)?.unwrap();
        assert_ne!(identity, crate::secure::fresh_identity()?);
        drop(store);
        assert!(open_profile(&dir, pw, false, true).is_err());
        let store = open_profile(&dir, pw, false, false)?;
        store.put(&otp, Some("test-only:20"))?;
        drop(store);
        let store = open_profile(&dir, pw, false, true)?;
        assert_eq!(store.get(&id)?, Some(identity));
        assert_eq!(store.get(&otp)?.as_deref(), Some("test-only:20"));
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn locked_damaged_or_wrong_password_never_replaces_credentials() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("yl-safe-{}", rand::random::<u128>()));
        let open =
            |pw: &str, create| Local::unlock(&dir, pw.as_bytes(), create, Secrets::default());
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
