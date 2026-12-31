//! Saved devices: the device list ("我的设备"/"收藏设备") and the password
//! remembered for each device after a successful connection.
//!
//! Stored next to `config.json` as `history.json` (mode 0600). The file name is
//! kept for compatibility with older versions, which also stored connection
//! records here; those records are dropped on the next save.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::host_state::now_ms;

pub const MAX_DEVICES: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedDevice {
    pub id: String,
    /// Name reported by the remote client the last time it was seen.
    pub name: String,
    /// User-defined remark; shown instead of `name` when present.
    pub alias: String,
    pub platform: String,
    pub last_connected_at_ms: u64,
    pub connect_count: u32,
    pub favorite: bool,
    /// Last password that successfully connected to this device. Empty when unknown.
    #[serde(skip_serializing)]
    password: String,
    remembered: bool,
}

impl SavedDevice {
    pub fn display_name(&self) -> &str {
        let alias = self.alias.trim();
        if !alias.is_empty() {
            return alias;
        }
        let name = self.name.trim();
        if !name.is_empty() {
            return name;
        }
        "未知设备"
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct HistoryData {
    devices: Vec<SavedDevice>,
    pins: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    folders: std::collections::BTreeMap<String, FolderGrant>,
    // Unknown legacy fields (e.g. `records` written by older versions) are
    // ignored by serde and disappear the next time the file is saved.
}

#[derive(Clone,Debug,Serialize,Deserialize)]
struct FolderGrant {
    fingerprint: String,
    paths: Vec<PathBuf>,
}

pub struct HistoryStore {
    path: PathBuf,
    inner: Mutex<HistoryData>,
    write_lock: Mutex<()>,
}

/// Captured only after verifying the peer proof. Never derive these from
/// error strings received from a relay or from a retry on a different route.
#[derive(Clone)]
pub struct PinChange {
    pub key: String,
    pub previous: String,
    pub presented: String,
}

impl HistoryStore {
    /// Loads saved devices from `path`. Missing or corrupt files start empty; a
    /// corrupt file is kept as `history.json.bak` so it is not silently lost.
    pub fn load(path: PathBuf) -> Self {
        let mut data = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<HistoryData>(&text) {
                Ok(mut data) => {
                    data.sanitize();
                    data
                }
                Err(error) => {
                    eprintln!("[warn] 设备列表文件格式有误，将重新创建：{error}");
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    HistoryData::default()
                }
            },
            Err(_) => HistoryData::default(),
        };
        for d in &mut data.devices {
            let key = crate::vault::account(&path, &d.id);
            if !d.password.is_empty() {
                d.remembered = crate::vault::put(&key, Some(&d.password)).is_ok();
                if !d.remembered {
                    eprintln!("[warn] 无法迁移已保存密码，请解锁凭据库后重新连接");
                }
            }
        }
        let store = Self {
            path,
            inner: Mutex::new(data),
            write_lock: Mutex::new(()),
        };
        store.save();
        store
    }

    /// Saved devices sorted with favourites first, then most recently connected.
    pub fn devices(&self) -> Vec<SavedDevice> {
        let mut devices = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .clone();
        devices.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.last_connected_at_ms.cmp(&a.last_connected_at_ms))
                .then_with(|| a.display_name().cmp(b.display_name()))
        });
        devices
    }

    pub fn device(&self, id: &str) -> Option<SavedDevice> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .iter()
            .find(|device| device.id == id)
            .cloned()
    }

    /// Adds a device manually or updates the remark of an existing one.
    pub fn add_device(&self, id: &str, alias: &str) -> SavedDevice {
        let alias = alias.trim().chars().take(32).collect::<String>();
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let device = if let Some(existing) = data.devices.iter_mut().find(|device| device.id == id)
        {
            existing.alias = alias;
            existing.clone()
        } else {
            let device = SavedDevice {
                id: id.to_string(),
                alias,
                ..SavedDevice::default()
            };
            data.devices.push(device.clone());
            trim_devices(&mut data);
            device
        };
        drop(data);
        self.save();
        device
    }

    /// Records a successful outgoing connection: upserts the device and bumps
    /// its "last connected" time and counter.
    pub fn connected(&self, id: &str, peer_name: &str, platform: &str) {
        let now = now_ms();
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(device) = data.devices.iter_mut().find(|device| device.id == id) {
            if !peer_name.trim().is_empty() {
                device.name = peer_name.to_string();
            }
            if !platform.trim().is_empty() {
                device.platform = platform.to_string();
            }
            device.last_connected_at_ms = now;
            device.connect_count = device.connect_count.saturating_add(1);
        } else {
            data.devices.push(SavedDevice {
                id: id.to_string(),
                name: peer_name.to_string(),
                platform: platform.to_string(),
                last_connected_at_ms: now,
                connect_count: 1,
                ..SavedDevice::default()
            });
            trim_devices(&mut data);
        }
        drop(data);
        self.save();
    }

    /// Remembers the password that just authenticated a device, creating the
    /// saved device entry if it does not exist yet.
    pub fn remember_password(&self, id: &str, password: &str) {
        let password: String = password
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(64)
            .collect();
        if password.is_empty() {
            return;
        }
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if crate::vault::put(&crate::vault::account(&self.path, id), Some(&password)).is_err() {
            eprintln!("[warn] 无法记住密码，本机凭据库不可用");
            return;
        }
        if let Some(device) = data.devices.iter_mut().find(|device| device.id == id) {
            device.remembered = true;
            if device.password == password {
                return;
            }
            device.password = password;
        } else {
            data.devices.push(SavedDevice {
                id: id.to_string(),
                password,
                remembered: true,
                ..SavedDevice::default()
            });
            trim_devices(&mut data);
        }
        drop(data);
        self.save();
    }

    /// Returns the remembered connection password for `id`, when present.
    pub fn password_for(&self, id: &str) -> Option<String> {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let device = data.devices.iter_mut().find(|device| device.id == id)?;
        if device.remembered && device.password.is_empty() {
            let key = crate::vault::account(&self.path, id);
            match crate::vault::get(&key) {
                Ok(Some(value)) => device.password = value,
                Ok(None) => device.remembered = false,
                Err(_) => return None,
            }
        }
        let password = device.password.trim();
        (!password.is_empty()).then(|| password.to_owned())
    }

    pub fn remove_device(&self, id: &str) -> bool {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = data.devices.len();
        data.devices.retain(|device| device.id != id);
        let removed = data.devices.len() != before;
        drop(data);
        if removed {
            let _ = crate::vault::put(&crate::vault::account(&self.path, id), None);
            self.save();
        }
        removed
    }

    pub fn check_pin(&self, server: &str, id: &str, fingerprint: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::protocol::valid_device_id(id).as_deref() == Some(id),
            "设备 ID 无效"
        );
        let data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = data.pins.get(&format!("{server} · {id}")) {
            anyhow::ensure!(
                old == fingerprint,
                "设备 {id} 的证书已变化，已阻止连接。新指纹 SHA-256 为 {fingerprint}。请与对方本机核对，再到设置 → 设备身份移除旧记录。"
            );
        }
        Ok(())
    }
    pub fn pin(&self, server: &str, id: &str, fingerprint: &str) -> anyhow::Result<()> {
        self.check_pin(server, id, fingerprint)?;
        let key = format!("{server} · {id}");
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = data.pins.get(&key) {
            anyhow::ensure!(
                old == fingerprint,
                "设备 {id} 的证书已变化，已阻止连接。新指纹 SHA-256 为 {fingerprint}。请与对方本机核对，再到设置 → 设备身份移除旧记录。"
            );
            return Ok(());
        }
        anyhow::ensure!(data.pins.len() < 500, "请先清理可信设备记录");
        data.pins.insert(key.clone(), fingerprint.into());
        drop(data);
        if let Err(e) = self.try_save() {
            self.inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pins
                .remove(&key);
            return Err(e);
        }
        Ok(())
    }
    pub(crate) fn pinned(&self, key: &str, fingerprint: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins
            .get(key)
            .is_some_and(|s| s == fingerprint)
    }
    pub fn pins(&self) -> std::collections::BTreeMap<String, String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins
            .clone()
    }
    pub fn unpin(&self, key: &str) {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        data.pins.remove(key);
        data.folders.remove(key);
        drop(data);
        self.save();
    }

    pub fn replace_verified_pin(&self, change: &PinChange) -> anyhow::Result<()> {
        anyhow::ensure!(
            change.presented != change.previous && change.presented.len() == 64
                && change.presented.bytes().all(|b| b.is_ascii_hexdigit()),
            "新指纹无效"
        );
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(
            data.pins.get(&change.key) == Some(&change.previous),
            "设备记录已变化，请重新连接并核对"
        );
        let mut updated = data.clone();
        updated.pins.insert(change.key.clone(), change.presented.clone());
        updated.folders.remove(&change.key);
        self.write_history(&updated)?;
        *data = updated;
        Ok(())
    }

    pub fn folders(&self, key: &str, fingerprint: &str) -> Vec<PathBuf> {
        let data = self.inner.lock().unwrap_or_else(|e|e.into_inner());
        data.folders.get(key)
            .filter(|g| g.fingerprint == fingerprint && data.pins.get(key) == Some(&g.fingerprint))
            .map(|g|g.paths.clone()).unwrap_or_default()
    }

    pub fn set_folders(&self,key: &str,fingerprint:&str,paths:Vec<PathBuf>) -> anyhow::Result<()> {
        anyhow::ensure!(paths.len() <= 16, "每台设备最多授权 16 个目录");
        let mut data = self.inner.lock().unwrap_or_else(|e|e.into_inner());
        anyhow::ensure!(data.pins.get(key).map(String::as_str)==Some(fingerprint),"设备证书已变化");
        let old=data.folders.remove(key);
        if !paths.is_empty() {
            data.folders.insert(key.into(),FolderGrant{fingerprint:fingerprint.into(),paths});
        }
        drop(data);
        if let Err(e)=self.try_save(){
            let mut data=self.inner.lock().unwrap_or_else(|e|e.into_inner());
            data.folders.remove(key);
            if let Some(old)=old {data.folders.insert(key.into(),old);}
            return Err(e)
        }
        Ok(())
    }

    pub fn toggle_favorite(&self, id: &str) -> Option<bool> {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let device = data.devices.iter_mut().find(|device| device.id == id)?;
        device.favorite = !device.favorite;
        let favorite = device.favorite;
        drop(data);
        self.save();
        Some(favorite)
    }

    fn save(&self) {
        if let Err(e) = self.try_save() {
            eprintln!("[warn] 无法保存设备列表：{e}");
        }
    }
    fn try_save(&self) -> anyhow::Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_history(&self.inner.lock().unwrap_or_else(|e| e.into_inner()))
    }
    fn write_history(&self, data: &HistoryData) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(data)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(tmp, &self.path)?;
        Ok(())
    }

    #[cfg(test)]
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl HistoryData {
    fn sanitize(&mut self) {
        self.devices.retain(|device| !device.id.is_empty());
        for device in &mut self.devices {
            device.id = device
                .id
                .chars()
                .filter(|ch| ch.is_ascii_digit())
                .take(24)
                .collect();
            device.name = device
                .name
                .chars()
                .filter(|ch| !ch.is_control())
                .take(48)
                .collect();
            device.alias = device
                .alias
                .chars()
                .filter(|ch| !ch.is_control())
                .take(32)
                .collect();
            device.platform = device
                .platform
                .chars()
                .filter(|ch| !ch.is_control())
                .take(24)
                .collect();
            device.password = device
                .password
                .trim()
                .chars()
                .filter(|ch| !ch.is_control())
                .take(64)
                .collect();
        }
        // Drop duplicates (keeping the first) left over from older builds.
        let mut seen = std::collections::HashSet::new();
        self.devices.retain(|device| seen.insert(device.id.clone()));
        trim_devices(self);
        self.devices.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.last_connected_at_ms.cmp(&a.last_connected_at_ms))
        });
    }
}

fn trim_devices(data: &mut HistoryData) {
    while data.devices.len() > MAX_DEVICES {
        let Some(index) = data
            .devices
            .iter()
            .enumerate()
            .filter(|(_, device)| !device.favorite)
            .min_by_key(|(_, device)| device.last_connected_at_ms)
            .map(|(index, _)| index)
        else {
            break;
        };
        data.devices.remove(index);
    }
}

/// Formats a Unix millisecond timestamp as local `YYYY-MM-DD HH:MM`.
pub fn format_timestamp(ms: u64) -> String {
    let Some(local) = Local.timestamp_millis_opt(ms as i64).single() else {
        return "—".to_string();
    };
    let now = Local::now();
    let date = local.date_naive();
    let today = now.date_naive();
    let clock = local.format("%H:%M").to_string();
    if date == today {
        format!("今天 {clock}")
    } else if Some(date) == today.pred_opt() {
        format!("昨天 {clock}")
    } else if date.year() == today.year() {
        format!("{} {clock}", local.format("%m-%d"))
    } else {
        format!("{} {clock}", local.format("%Y-%m-%d"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_path(tag: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yuanlian-history-test-{}-{}-{}",
            std::process::id(),
            tag,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        dir.join("history.json")
    }

    #[test]
    fn certificate_change_is_explicit_atomic_and_revokes_old_folder_access() -> anyhow::Result<()> {
        let path = temp_path("pin-change");
        let store = HistoryStore::load(path.clone());
        let server = "ws://localhost";
        let id = "123456789";
        let change = PinChange {
            key: format!("{server} · {id}"),
            previous: "A".repeat(64),
            presented: "B".repeat(64),
        };
        store.pin(server, id, &change.previous)?;
        store.set_folders(&change.key, &change.previous, vec![path.clone()])?;
        assert!(store.pin(server, id, &change.presented).is_err());
        fs::create_dir(path.with_extension("json.tmp"))?;
        assert!(store.replace_verified_pin(&change).is_err());
        assert_eq!(store.pins()[&change.key], change.previous);
        fs::remove_dir(path.with_extension("json.tmp"))?;
        store.replace_verified_pin(&change)?;
        assert!(store.replace_verified_pin(&change).is_err());
        let saved = HistoryStore::load(path.clone());
        assert!(saved.check_pin(server, id, &change.previous).is_err());
        assert_eq!(saved.pins()[&change.key], change.presented);
        assert!(saved.inner.lock().unwrap().folders.is_empty());
        fs::remove_dir_all(path.parent().unwrap())?;
        Ok(())
    }

    #[test]
    fn devices_are_upserted_on_connect_and_persisted() {
        let path = temp_path("connect");
        let store = HistoryStore::load(path.clone());
        store.connected("123456789", "办公室 Mac", "macos");
        store.connected("123456789", "办公室 Mac（新名称）", "macos");
        let devices = store.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "123456789");
        assert_eq!(devices[0].name, "办公室 Mac（新名称）");
        assert_eq!(devices[0].connect_count, 2);
        assert!(devices[0].last_connected_at_ms > 0);

        let reloaded = HistoryStore::load(path.clone());
        assert_eq!(reloaded.devices().len(), 1);
        assert_eq!(reloaded.devices()[0].connect_count, 2);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn device_alias_favorites_and_removal() {
        let path = temp_path("devices");
        let store = HistoryStore::load(path.clone());
        store.connected("123456789", "办公室 Mac", "macos");
        // Make sure the second connection gets a strictly newer millisecond.
        std::thread::sleep(std::time::Duration::from_millis(3));
        store.connected("222333444", "客厅 PC", "windows");

        // Most recently connected first until something is marked favourite.
        assert_eq!(store.devices()[0].id, "222333444");
        assert_eq!(store.toggle_favorite("123456789"), Some(true));
        assert_eq!(store.devices()[0].id, "123456789");
        assert_eq!(store.devices()[0].favorite, true);

        // Manual devices and remarks.
        let added = store.add_device("555666777", "  办公室备用机  ");
        assert_eq!(added.alias, "办公室备用机");
        assert_eq!(
            store.device("555666777").unwrap().display_name(),
            "办公室备用机"
        );
        let renamed = store.add_device("555666777", "研发机");
        assert_eq!(renamed.alias, "研发机");
        assert_eq!(store.devices().len(), 3);

        // Manual entry never invents connection metadata.
        assert_eq!(store.device("555666777").unwrap().connect_count, 0);

        assert!(store.remove_device("555666777"));
        assert!(!store.remove_device("555666777"));
        assert_eq!(store.devices().len(), 2);

        let reloaded = HistoryStore::load(path.clone());
        assert_eq!(reloaded.devices()[0].favorite, true);
        assert_eq!(reloaded.devices()[0].alias, "");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn old_password_is_migrated_without_plaintext() {
        let path = temp_path("legacy-vault");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"devices":[{"id":"123456789","password":"migrate-me"}]}"#,
        )
        .unwrap();
        let store = HistoryStore::load(path.clone());
        assert_eq!(
            store.password_for("123456789").as_deref(),
            Some("migrate-me")
        );
        assert!(!fs::read_to_string(&path).unwrap().contains("migrate-me"));
        assert_eq!(
            HistoryStore::load(path.clone())
                .password_for("123456789")
                .as_deref(),
            Some("migrate-me")
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn remembers_device_passwords_across_reloads() {
        let path = temp_path("passwords");
        let store = HistoryStore::load(path.clone());
        store.connected("123456789", "办公室 Mac", "macos");
        assert_eq!(store.password_for("123456789"), None);

        store.remember_password("123456789", "  s3cret-pw  ");
        assert_eq!(
            store.password_for("123456789").as_deref(),
            Some("s3cret-pw")
        );
        // Unknown devices are added when their password becomes known.
        store.remember_password("222333444", "other-pw");
        assert_eq!(store.password_for("222333444").as_deref(), Some("other-pw"));
        assert_eq!(store.devices().len(), 2);
        // Re-connecting with a new password replaces the remembered one.
        store.remember_password("123456789", "new-pw");
        assert_eq!(store.password_for("123456789").as_deref(), Some("new-pw"));

        assert!(!fs::read_to_string(&path).unwrap().contains("new-pw"));
        store.pin("ws://local", "123456789", "one").unwrap();
        let reloaded = HistoryStore::load(path.clone());
        assert!(reloaded.pin("ws://local", "123456789", "two").is_err());
        assert_eq!(
            reloaded.password_for("123456789").as_deref(),
            Some("new-pw")
        );
        assert_eq!(
            reloaded.password_for("222333444").as_deref(),
            Some("other-pw")
        );

        // Removing a device forgets its password too.
        assert!(reloaded.remove_device("123456789"));
        assert_eq!(reloaded.password_for("123456789"), None);
        // Blank values are ignored.
        reloaded.remember_password("333444555", "   ");
        assert_eq!(reloaded.password_for("333444555"), None);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_history_is_backed_up_instead_of_crashing() {
        let path = temp_path("corrupt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ not json").unwrap();
        let store = HistoryStore::load(path.clone());
        assert!(store.devices().is_empty());
        assert!(path.with_extension("json.bak").is_file());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn legacy_connection_records_are_dropped_but_devices_kept() {
        let path = temp_path("legacy");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
              "records": [{"id": "old", "direction": "out", "peerId": "123456789",
                           "peerName": "旧设备", "status": "success"}],
              "devices": [{"id": "123456789", "name": "办公室 Mac", "password": "pw-1234"}]
            }"#,
        )
        .unwrap();
        let store = HistoryStore::load(path.clone());
        assert_eq!(store.path(), path.as_path());
        assert_eq!(store.devices().len(), 1);
        assert_eq!(store.password_for("123456789").as_deref(), Some("pw-1234"));
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            !saved.contains("records"),
            "legacy records should be removed: {saved}"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn device_list_is_capped_for_non_favorites() {
        let path = temp_path("limit");
        let store = HistoryStore::load(path.clone());
        store.connected("111111111", "收藏设备", "macos");
        store.toggle_favorite("111111111");
        for index in 0..(MAX_DEVICES + 6) {
            let id = format!("2{:08}", index);
            store.add_device(&id, "");
        }
        let devices = store.devices();
        assert_eq!(devices.len(), MAX_DEVICES);
        assert!(devices.iter().any(|device| device.id == "111111111"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn formats_timestamps() {
        assert!(
            format_timestamp(0).contains("1970")
                || format_timestamp(0) == "—"
                || format_timestamp(0).contains('-')
        );
        let now = now_ms();
        let text = format_timestamp(now);
        assert!(text.starts_with("今天 "), "unexpected timestamp: {text}");
    }
}
