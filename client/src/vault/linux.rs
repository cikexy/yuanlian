//! Use only the current desktop user's persistent Secret Service collection.
use anyhow::{Context, Result, bail, ensure};
use secret_service::{EncryptionType, Error, blocking::SecretService};
use std::{
    collections::HashMap,
    env, fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
};
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "无法建立设备身份，请启动当前用户的 Secret Service 后重试";
const LOCKED: &str = "系统凭据库已锁定，请先解锁当前用户的默认密钥环";
const DENIED: &str = "系统凭据库拒绝访问，请检查当前用户的授权";
const DAMAGED: &str = "系统凭据已损坏，请恢复原凭据";
const DUPLICATE: &str = "系统凭据库存在重复条目，请核对后重试";

pub fn check_desktop() -> Result<()> {
    ensure!(
        ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|key| env::var_os(key).is_some_and(|s| !s.is_empty())),
        "无法建立设备身份，请先登录 Linux 图形桌面"
    );
    Ok(())
}

fn user() -> Result<String> {
    check_desktop()?;
    // These libc accessors take no pointers and have no preconditions.
    let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    ensure!(uid != 0 && uid == euid, "{DENIED}");
    // Do not follow a forwarded, system-wide, or fallback list of buses.
    let addr = env::var("DBUS_SESSION_BUS_ADDRESS").context(UNAVAILABLE)?;
    validate_bus(&addr, uid)?;
    Ok(uid.to_string())
}

fn validate_bus(addr: &str, uid: u32) -> Result<()> {
    let path = addr.strip_prefix("unix:path=").context(DENIED)?;
    let path = match path.split_once(",guid=") {
        Some((p, g)) if g.len() == 32 && g.bytes().all(|b| b.is_ascii_hexdigit()) => p,
        _ => path,
    };
    ensure!(
        path.starts_with('/') && !path.contains([';', ',', '%']),
        "{DENIED}"
    );
    let st = fs::symlink_metadata(path).context(UNAVAILABLE)?;
    ensure!(st.file_type().is_socket() && st.uid() == uid, "{DENIED}");
    Ok(())
}

fn diagnostic(e: Error) -> anyhow::Error {
    // Never pass provider error strings or item contents to the UI/logs.
    let message = match e {
        Error::Locked => LOCKED,
        Error::Prompt => DENIED,
        Error::Crypto(_) => DAMAGED,
        Error::NoResult => "未找到可用的默认密钥环，请检查 Secret Service",
        _ if e.to_string().contains("AccessDenied") || e.to_string().contains("NotAuthorized") => {
            DENIED
        }
        _ if e.to_string().contains("IsLocked") => LOCKED,
        _ => UNAVAILABLE,
    };
    anyhow::anyhow!(message)
}

enum Op<'a> {
    Read,
    Set(&'a str),
    Create(&'a str),
    Delete,
}

fn access(id: &str, op: Op<'_>) -> Result<Option<String>> {
    let uid = user()?;
    let attrs = HashMap::from([
        ("application", "io.yuanlian.remote"),
        ("uid", &uid),
        ("account", id),
    ]);
    let service = SecretService::connect(EncryptionType::Dh).map_err(diagnostic)?;
    let collection = service.get_default_collection().map_err(diagnostic)?;
    collection.ensure_unlocked().map_err(diagnostic)?;
    let mut items = collection.search_items(attrs.clone()).map_err(diagnostic)?;
    ensure!(items.len() <= 1, "{DUPLICATE}");
    if let Some(item) = items.pop() {
        item.ensure_unlocked().map_err(diagnostic)?;
        match op {
            Op::Read => {
                let bytes = Zeroizing::new(item.get_secret().map_err(diagnostic)?);
                let text = std::str::from_utf8(&bytes).context(DAMAGED)?;
                return Ok(Some(text.to_owned()));
            }
            Op::Create(_) => bail!("设备身份已存在，已阻止覆盖"),
            Op::Set(value) => item
                .set_secret(value.as_bytes(), "text/plain")
                .map_err(diagnostic)?,
            Op::Delete => item.delete().map_err(diagnostic)?,
        }
    } else if let Op::Set(value) | Op::Create(value) = op {
        collection
            .create_item(
                "远联",
                attrs,
                value.as_bytes(),
                matches!(op, Op::Set(_)),
                "text/plain",
            )
            .map_err(diagnostic)?;
    }
    Ok(None)
}

pub fn get(id: &str) -> Result<Option<String>> {
    access(id, Op::Read)
}

pub fn put(id: &str, value: Option<&str>) -> Result<()> {
    access(id, value.map_or(Op::Delete, Op::Set)).map(drop)
}

pub(crate) fn create_identity(id: &str, value: &str) -> Result<()> {
    access(id, Op::Create(value)).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_must_be_local_and_owned_by_login_user() {
        let path = env::temp_dir().join(format!("yl-{:x}", rand::random::<u64>()));
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let uid = path.metadata().unwrap().uid();
        let addr = format!("unix:path={}", path.display());
        assert!(validate_bus(&addr, uid).is_ok());
        for other in [
            "tcp:host=localhost",
            "unix:path=relative",
            "unix:path=/tmp/a;unix:path=/tmp/b",
        ] {
            assert_eq!(validate_bus(other, uid).unwrap_err().to_string(), DENIED);
        }
        assert_eq!(
            validate_bus(&addr, uid.wrapping_add(1))
                .unwrap_err()
                .to_string(),
            DENIED
        );
        fs::remove_file(&path).unwrap();
        assert_eq!(
            validate_bus(&addr, uid).unwrap_err().to_string(),
            UNAVAILABLE
        );
    }

    #[test]
    fn account_separates_profiles_and_purposes() {
        let a = std::path::Path::new("/example/a");
        let b = std::path::Path::new("/example/b");
        assert_ne!(
            super::super::account(a, "totp-v1"),
            super::super::account(b, "totp-v1")
        );
        assert_ne!(
            super::super::account(a, "totp-v1"),
            super::super::account(a, "identity-v1")
        );
    }

    #[test]
    fn errors_do_not_disclose_provider_details_or_look_like_missing_items() {
        for (e, expected) in [
            (Error::Prompt, DENIED),
            (Error::Locked, LOCKED),
            (Error::Crypto("private"), DAMAGED),
            (Error::Unavailable, UNAVAILABLE),
        ] {
            assert_eq!(diagnostic(e).to_string(), expected);
        }
    }
}
