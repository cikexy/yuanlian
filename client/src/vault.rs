//! Per-profile secrets. Never fall back to writing a password to a file.
#[cfg(any(test, not(any(target_os = "linux", target_os = "macos"))))]
use anyhow::Result;
use std::path::Path;

#[cfg(any(all(windows, test), target_os = "macos"))]
mod local;
#[cfg(target_os = "linux")]
#[path = "vault/linux.rs"]
pub(crate) mod linux;
#[cfg(all(target_os = "linux", not(test)))]
pub use linux::{get, put};
#[cfg(any(target_os = "macos", all(windows, test)))]
pub use local::unlock;
#[cfg(all(target_os = "macos", not(test)))]
pub use local::{get,put};

pub fn account(path: &Path, name: &str) -> String {
    #[cfg(target_os = "linux")]
    let hash = ring::digest::digest(&ring::digest::SHA256, path.as_os_str().as_encoded_bytes());
    #[cfg(not(target_os = "linux"))]
    let hash = ring::digest::digest(&ring::digest::SHA256, path.to_string_lossy().as_bytes());
    format!(
        "{}-{name}",
        data_encoding::HEXLOWER.encode(&hash.as_ref()[..16])
    )
}

#[cfg(windows)]
pub fn native_get(id: &str) -> Result<Option<String>> {
    match keyring::Entry::new("io.yuanlian.remote", id)?.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
#[cfg(windows)]
pub fn native_put(id: &str, value: Option<&str>) -> Result<()> {
    let entry = keyring::Entry::new("io.yuanlian.remote", id)?;
    match value {
        Some(password) => entry.set_password(password)?,
        None => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => (),
            Err(e) => return Err(e.into()),
        },
    }
    Ok(())
}

#[cfg(all(not(test), not(any(windows, target_os = "macos", target_os = "linux"))))]
pub fn get(_: &str) -> Result<Option<String>> {
    Ok(None)
}
#[cfg(all(not(test), not(any(windows, target_os = "macos", target_os = "linux"))))]
pub fn put(_: &str, _: Option<&str>) -> Result<()> {
    anyhow::bail!("系统凭据库不可用")
}

#[cfg(test)]
static MOCK: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
pub fn get(id: &str) -> Result<Option<String>> {
    Ok(MOCK.lock().unwrap().get(id).cloned())
}
#[cfg(test)]
pub fn put(id: &str, value: Option<&str>) -> Result<()> {
    let mut store = MOCK.lock().unwrap();
    if let Some(v) = value {
        store.insert(id.into(), v.into());
    } else {
        store.remove(id);
    }
    Ok(())
}

#[cfg(all(not(test), windows))]
pub use {native_get as get, native_put as put};

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires an unlocked native credential store, uses a disposable random test record"]
fn isolated_native_vault_roundtrip() -> Result<()> {
    let name = format!("vault-test-{}", rand::random::<u128>());
    let first = "密".repeat(950);
    assert_eq!(native_get(&name)?, None);
    native_put(&name, Some(&first))?;
    let result = (|| -> Result<()> {
        anyhow::ensure!(native_get(&name)?.as_deref() == Some(first.as_str()));
        native_put(&name, Some("更新后的测试验证码"))?;
        anyhow::ensure!(native_get(&name)?.as_deref() == Some("更新后的测试验证码"));
        Ok(())
    })();
    native_put(&name, None)?;
    assert_eq!(native_get(&name)?, None);
    result
}
