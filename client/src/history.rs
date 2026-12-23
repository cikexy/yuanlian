//! Persistent connection history and the device list derived from it.
//!
//! Stored next to `config.json` as `history.json` (mode 0600). Only device IDs,
//! display names, timestamps, durations and failure reasons are kept — never
//! connection passwords or session contents.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::host_state::now_ms;

pub const MAX_HISTORY_RECORDS: usize = 200;
pub const MAX_DEVICES: usize = 100;

pub const DIRECTION_OUT: &str = "out";
pub const DIRECTION_IN: &str = "in";

pub const STATUS_ACTIVE: &str = "active";
pub const STATUS_SUCCESS: &str = "success";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_CANCELLED: &str = "cancelled";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryRecord {
    pub id: String,
    /// `out` = this computer controlled another device, `in` = another device controlled this computer.
    pub direction: String,
    pub peer_id: String,
    pub peer_name: String,
    pub platform: String,
    pub started_at_ms: u64,
    pub connected_at_ms: Option<u64>,
    pub ended_at_ms: u64,
    pub duration_secs: u64,
    /// `active`, `success`, `failed` or `cancelled`.
    pub status: String,
    pub detail: String,
}

impl Default for HistoryRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            direction: DIRECTION_OUT.to_string(),
            peer_id: String::new(),
            peer_name: String::new(),
            platform: String::new(),
            started_at_ms: 0,
            connected_at_ms: None,
            ended_at_ms: 0,
            duration_secs: 0,
            status: STATUS_FAILED.to_string(),
            detail: String::new(),
        }
    }
}

impl HistoryRecord {
    pub fn is_outgoing(&self) -> bool {
        self.direction == DIRECTION_OUT
    }

    pub fn is_active(&self) -> bool {
        self.status == STATUS_ACTIVE
    }

    pub fn peer_display_name(&self) -> &str {
        let name = self.peer_name.trim();
        if name.is_empty() {
            "未知设备"
        } else {
            name
        }
    }

    pub fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            STATUS_ACTIVE => "连接中",
            STATUS_SUCCESS => "成功",
            STATUS_CANCELLED => "已取消",
            _ => "失败",
        }
    }
}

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
    records: Vec<HistoryRecord>,
    devices: Vec<SavedDevice>,
}

pub struct HistoryStore {
    path: PathBuf,
    inner: Mutex<HistoryData>,
    write_lock: Mutex<()>,
    seq: AtomicU64,
}

impl HistoryStore {
    /// Loads history from `path`. Missing or corrupt files start empty; a
    /// corrupt file is kept as `history.json.bak` so it is not silently lost.
    pub fn load(path: PathBuf) -> Self {
        let mut data = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<HistoryData>(&text) {
                Ok(mut data) => {
                    data.sanitize();
                    data
                }
                Err(error) => {
                    eprintln!("[warn] 连接记录文件格式有误，将重新创建：{error}");
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    HistoryData::default()
                }
            },
            Err(_) => HistoryData::default(),
        };
        // A record still marked active belongs to a previous run that exited
        // unexpectedly (crash / force quit): surface it as interrupted.
        let now = now_ms();
        for record in &mut data.records {
            if record.is_active() {
                record.status = STATUS_FAILED.to_string();
                record.ended_at_ms = now;
                record.detail = "上次连接意外中断".to_string();
            }
        }
        let store = Self {
            path,
            inner: Mutex::new(data),
            write_lock: Mutex::new(()),
            seq: AtomicU64::new(0),
        };
        store.save();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn records(&self) -> Vec<HistoryRecord> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).records.clone()
    }

    /// Saved devices sorted with favourites first, then most recently connected.
    pub fn devices(&self) -> Vec<SavedDevice> {
        let mut devices = self.inner.lock().unwrap_or_else(|e| e.into_inner()).devices.clone();
        devices.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.last_connected_at_ms.cmp(&a.last_connected_at_ms))
                .then_with(|| a.display_name().cmp(b.display_name()))
        });
        devices
    }

    pub fn recent_devices(&self, limit: usize) -> Vec<SavedDevice> {
        let mut devices: Vec<SavedDevice> = self
            .devices()
            .into_iter()
            .filter(|device| !device.id.is_empty())
            .collect();
        devices.sort_by(|a, b| b.last_connected_at_ms.cmp(&a.last_connected_at_ms));
        devices.truncate(limit);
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

    pub fn clear_records(&self) {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        data.records.clear();
        drop(data);
        self.save();
    }

    /// Adds a device manually or updates the remark of an existing one.
    pub fn add_device(&self, id: &str, alias: &str) -> SavedDevice {
        let alias = alias.trim().chars().take(32).collect::<String>();
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let device = if let Some(existing) = data.devices.iter_mut().find(|device| device.id == id) {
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

    pub fn remove_device(&self, id: &str) -> bool {
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = data.devices.len();
        data.devices.retain(|device| device.id != id);
        let removed = data.devices.len() != before;
        drop(data);
        if removed {
            self.save();
        }
        removed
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

    /// Creates a placeholder record as soon as an outgoing attempt starts.
    pub fn create_outgoing(&self, target_id: &str) -> String {
        let now = now_ms();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let id = format!("{now:x}-{seq:x}");
        let record = HistoryRecord {
            id: id.clone(),
            direction: DIRECTION_OUT.to_string(),
            peer_id: target_id.to_string(),
            started_at_ms: now,
            status: STATUS_ACTIVE.to_string(),
            ..HistoryRecord::default()
        };
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        data.records.insert(0, record);
        trim_records(&mut data);
        drop(data);
        self.save();
        id
    }

    /// Marks an outgoing attempt as connected and upserts the remote device.
    pub fn mark_connected(&self, record_id: &str, peer_id: &str, peer_name: &str, platform: &str) {
        let now = now_ms();
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = data.records.iter_mut().find(|record| record.id == record_id) {
            if record.connected_at_ms.is_none() {
                record.connected_at_ms = Some(now);
            }
            record.peer_id = peer_id.to_string();
            record.peer_name = peer_name.to_string();
            record.platform = platform.to_string();
            record.status = STATUS_ACTIVE.to_string();
        }
        if let Some(device) = data.devices.iter_mut().find(|device| device.id == peer_id) {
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
                id: peer_id.to_string(),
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

    /// Finalizes an outgoing record (`success`, `failed` or `cancelled`).
    pub fn finish(&self, record_id: &str, status: &str, detail: &str) {
        let now = now_ms();
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = data.records.iter_mut().find(|record| record.id == record_id) else {
            return;
        };
        if !record.is_active() {
            return;
        }
        record.ended_at_ms = now;
        record.status = status.to_string();
        record.detail = detail.chars().take(240).collect();
        record.duration_secs = record
            .connected_at_ms
            .map(|connected| now.saturating_sub(connected) / 1000)
            .unwrap_or(0);
        drop(data);
        self.save();
    }

    /// Records a session where another device controlled this computer.
    pub fn record_incoming(
        &self,
        peer_id: &str,
        peer_name: &str,
        platform: &str,
        connected_at_ms: u64,
        ended_at_ms: u64,
        detail: &str,
    ) {
        let record = HistoryRecord {
            id: format!("{ended_at_ms:x}-in"),
            direction: DIRECTION_IN.to_string(),
            peer_id: peer_id.to_string(),
            peer_name: peer_name.to_string(),
            platform: platform.to_string(),
            started_at_ms: connected_at_ms,
            connected_at_ms: Some(connected_at_ms),
            ended_at_ms,
            duration_secs: ended_at_ms.saturating_sub(connected_at_ms) / 1000,
            status: STATUS_SUCCESS.to_string(),
            detail: detail.chars().take(240).collect(),
        };
        let mut data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        data.records.insert(0, record);
        trim_records(&mut data);
        drop(data);
        self.save();
    }

    fn save(&self) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let json = {
            let data = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match serde_json::to_string_pretty(&*data) {
                Ok(json) => json,
                Err(error) => {
                    eprintln!("[warn] 无法序列化连接记录：{error}");
                    return;
                }
            }
        };
        if let Some(parent) = self.path.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                eprintln!("[warn] 无法创建配置目录 {}：{error}", parent.display());
                return;
            }
        }
        let tmp = self.path.with_extension("json.tmp");
        if let Err(error) = fs::write(&tmp, json) {
            eprintln!("[warn] 无法写入连接记录 {}：{error}", tmp.display());
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        if let Err(error) = fs::rename(&tmp, &self.path) {
            eprintln!("[warn] 无法保存连接记录 {}：{error}", self.path.display());
        }
    }
}

impl HistoryData {
    fn sanitize(&mut self) {
        self.records.truncate(MAX_HISTORY_RECORDS);
        for record in &mut self.records {
            record.peer_id = record.peer_id.chars().filter(|ch| !ch.is_control()).take(24).collect();
            record.peer_name = record.peer_name.chars().filter(|ch| !ch.is_control()).take(48).collect();
            record.platform = record.platform.chars().filter(|ch| !ch.is_control()).take(24).collect();
            record.detail = record.detail.chars().filter(|ch| !ch.is_control()).take(240).collect();
            if !matches!(
                record.status.as_str(),
                STATUS_ACTIVE | STATUS_SUCCESS | STATUS_FAILED | STATUS_CANCELLED
            ) {
                record.status = STATUS_FAILED.to_string();
            }
        }
        self.devices.retain(|device| !device.id.is_empty());
        for device in &mut self.devices {
            device.id = device.id.chars().filter(|ch| ch.is_ascii_digit()).take(24).collect();
            device.name = device.name.chars().filter(|ch| !ch.is_control()).take(48).collect();
            device.alias = device.alias.chars().filter(|ch| !ch.is_control()).take(32).collect();
            device.platform = device.platform.chars().filter(|ch| !ch.is_control()).take(24).collect();
        }
        trim_devices(self);
        self.devices.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.last_connected_at_ms.cmp(&a.last_connected_at_ms))
        });
    }
}

fn trim_records(data: &mut HistoryData) {
    if data.records.len() > MAX_HISTORY_RECORDS {
        data.records.truncate(MAX_HISTORY_RECORDS);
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
    use std::sync::atomic::AtomicU32;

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
    fn outgoing_attempt_tracks_connect_and_finish() {
        let path = temp_path("out");
        let store = HistoryStore::load(path.clone());
        let id = store.create_outgoing("123456789");
        assert_eq!(store.records().len(), 1);
        assert!(store.records()[0].is_active());

        store.mark_connected(&id, "123456789", "办公室 Mac", "macos");
        let record = store.records().remove(0);
        assert!(record.connected_at_ms.is_some());
        assert_eq!(record.peer_name, "办公室 Mac");
        assert_eq!(record.status, "active");

        store.finish(&id, STATUS_SUCCESS, "对方已断开本次会话");
        let record = store.records().remove(0);
        assert_eq!(record.status, "success");
        assert!(!record.is_active());
        assert_eq!(record.detail, "对方已断开本次会话");
        // Finishing twice must not overwrite a terminal record.
        store.finish(&id, STATUS_FAILED, "ignored");
        assert_eq!(store.records()[0].status, "success");

        // Device list is updated and persisted.
        let devices = store.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "123456789");
        assert_eq!(devices[0].name, "办公室 Mac");
        assert_eq!(devices[0].connect_count, 1);

        // A fresh store reads the same data back.
        let reloaded = HistoryStore::load(path.clone());
        assert_eq!(reloaded.records().len(), 1);
        assert_eq!(reloaded.records()[0].status, "success");
        assert_eq!(reloaded.devices()[0].display_name(), "办公室 Mac");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn active_records_from_a_crashed_run_become_interrupted() {
        let path = temp_path("crash");
        let store = HistoryStore::load(path.clone());
        store.create_outgoing("123456789");
        drop(store);
        let reloaded = HistoryStore::load(path.clone());
        let record = reloaded.records().remove(0);
        assert_eq!(record.status, "failed");
        assert!(record.detail.contains("意外中断"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn records_incoming_sessions_and_clears() {
        let path = temp_path("in");
        let store = HistoryStore::load(path.clone());
        store.record_incoming("987654321", "家里的 Windows", "windows", 1_000, 66_000, "对方已断开连接");
        let record = store.records().remove(0);
        assert_eq!(record.direction, "in");
        assert!(!record.is_outgoing());
        assert_eq!(record.duration_secs, 65);
        assert_eq!(record.status, "success");
        assert_eq!(record.peer_display_name(), "家里的 Windows");
        assert_eq!(record.status_label(), "成功");
        // Incoming sessions do not add reachable devices.
        assert!(store.devices().is_empty());

        store.create_outgoing("123456789");
        assert_eq!(store.records().len(), 2);
        store.clear_records();
        assert!(store.records().is_empty());
        let reloaded = HistoryStore::load(path.clone());
        assert!(reloaded.records().is_empty());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn device_alias_favorites_and_removal() {
        let path = temp_path("devices");
        let store = HistoryStore::load(path.clone());
        let id = store.create_outgoing("123456789");
        store.mark_connected(&id, "123456789", "办公室 Mac", "macos");
        store.finish(&id, STATUS_SUCCESS, "");

        let id2 = store.create_outgoing("222333444");
        store.mark_connected(&id2, "222333444", "客厅 PC", "windows");
        store.finish(&id2, STATUS_SUCCESS, "");

        // Most recently connected first until something is marked favourite.
        assert_eq!(store.devices()[0].id, "222333444");
        assert_eq!(store.toggle_favorite("123456789"), Some(true));
        assert_eq!(store.devices()[0].id, "123456789");
        assert_eq!(store.devices()[0].favorite, true);

        // Manual devices and remarks.
        let added = store.add_device("555666777", "  办公室备用机  ");
        assert_eq!(added.alias, "办公室备用机");
        assert_eq!(store.device("555666777").unwrap().display_name(), "办公室备用机");
        let renamed = store.add_device("555666777", "研发机");
        assert_eq!(renamed.alias, "研发机");
        assert_eq!(store.devices().len(), 3);

        assert!(store.remove_device("555666777"));
        assert!(!store.remove_device("555666777"));
        assert_eq!(store.devices().len(), 2);

        let reloaded = HistoryStore::load(path.clone());
        assert_eq!(reloaded.devices()[0].favorite, true);
        assert_eq!(reloaded.devices()[0].alias, "");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_history_is_backed_up_instead_of_crashing() {
        let path = temp_path("corrupt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ not json").unwrap();
        let store = HistoryStore::load(path.clone());
        assert!(store.records().is_empty());
        assert!(path.with_extension("json.bak").is_file());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn formats_timestamps_and_limits_history() {
        assert!(format_timestamp(0).contains("1970") || format_timestamp(0) == "—" || format_timestamp(0).contains('-'));
        let now = now_ms();
        let text = format_timestamp(now);
        assert!(text.starts_with("今天 "), "unexpected timestamp: {text}");

        let path = temp_path("limit");
        let store = HistoryStore::load(path.clone());
        for _ in 0..(MAX_HISTORY_RECORDS + 5) {
            store.record_incoming("123456789", "设备", "macos", 1, 2, "");
        }
        assert_eq!(store.records().len(), MAX_HISTORY_RECORDS);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
