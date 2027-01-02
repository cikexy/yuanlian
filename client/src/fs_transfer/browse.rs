use super::*;
use caseless::Caseless;
use unicode_normalization::UnicodeNormalization;
pub(super) fn folded(s: &str) -> String {
    s.chars().nfd().default_case_fold().nfc().collect()
}
#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug)]
pub enum Sort {
    #[default]
    Name,
    Type,
    Size,
    Modified,
}
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    pub location: Location,
    pub show_hidden: bool,
    pub sort_by: Sort,
    pub descending: bool,
    pub page_size: usize,
    pub name_filter: String,
    pub cursor: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub entry_id: String,
    pub name: String,
    pub stat: storage::Stat,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub issues: usize,
    pub snapshot_id: String,
    pub next_cursor: Option<String>,
    pub revision: String,
    pub ttl_secs: u64,
}
struct Snapshot {
    key: String,
    revision: String,
    entries: Vec<Entry>,
    at: Instant,
    next: usize,
    cursor: String,
    issues: usize,
    id: String,
}
#[derive(Default)]
pub(super) struct Catalog {
    current: Option<Snapshot>,
    searches: std::collections::VecDeque<Instant>,
}
impl Catalog {
    pub(super) fn page(
        &mut self,
        dir: &Directory,
        mut q: Query,
        active: impl Fn() -> bool,
    ) -> Result<Page> {
        ensure!(q.name_filter.len() <= 128, "QUERY_TOO_LONG");
        let cursor = q.cursor.take();
        let key = hash(&serde_json::to_vec(&(dir.stable()?, &q))?);
        let revision = dir.revision()?;
        if let Some(cursor) = cursor {
            ensure!(
                self.current
                    .as_ref()
                    .is_some_and(|s| s.at.elapsed() < Duration::from_secs(180)
                        && s.key == key
                        && s.cursor == cursor
                        && s.revision == revision),
                "STALE_CURSOR"
            );
        } else {
            self.current = None;
            if !q.name_filter.is_empty() {
                self.searches
                    .retain(|at| at.elapsed() < Duration::from_secs(1));
                ensure!(self.searches.len() < 4, "RATE_LIMITED");
                self.searches.push_back(Instant::now());
            }
            let needle = folded(&q.name_filter);
            let mut entries = vec![];
            let mut issues = 0;
            let mut bytes = 0;
            let mut count = 0;
            dir.visit_names(|n| {
                ensure!(active(), "CANCELLED");
                count += 1;
                ensure!(count <= 100000, "DIR_LIMIT");
                let Some(n) = n else {
                    issues += 1;
                    return Ok(());
                };
                if !q.show_hidden && n.starts_with('.') {
                    return Ok(());
                }
                if !storage::name(&n) {
                    issues += 1;
                    return Ok(());
                }
                let key = folded(&n);
                if !key.contains(&needle) {
                    return Ok(());
                }
                let Ok(Some(stat)) = dir.stat(&n) else {
                    if q.show_hidden {
                        issues += 1
                    }
                    return Ok(());
                };
                if stat.hidden && !q.show_hidden {
                    return Ok(());
                }
                bytes += 256 + n.len() + key.len();
                ensure!(
                    entries.len() < 50000 && bytes <= 32 * 1024 * 1024,
                    "DIR_LIMIT"
                );
                let entry_id = hash(format!("{}:{}", n, stat.revision).as_bytes());
                entries.push((
                    key,
                    Entry {
                        entry_id,
                        name: n,
                        stat,
                    },
                ));
                Ok(())
            })?;
            ensure!(dir.revision()? == revision, "STALE_CURSOR");
            entries.sort_by(|(x, a), (y, b)| {
                let primary = match q.sort_by {
                    Sort::Name => x.cmp(y),
                    Sort::Size => a.stat.size.cmp(&b.stat.size),
                    Sort::Modified => a.stat.mtime.cmp(&b.stat.mtime),
                    Sort::Type => x
                        .rsplit_once('.')
                        .map(|v| v.1)
                        .cmp(&y.rsplit_once('.').map(|v| v.1)),
                };
                b.stat
                    .dir
                    .cmp(&a.stat.dir)
                    .then(if q.descending {
                        primary.reverse()
                    } else {
                        primary
                    })
                    .then(x.cmp(y))
                    .then(a.name.cmp(&b.name))
            });
            self.current = Some(Snapshot {
                key,
                revision: revision.clone(),
                entries: entries.into_iter().map(|x| x.1).collect(),
                at: Instant::now(),
                next: 0,
                cursor: id(),
                issues,
                id: id(),
            });
        }
        let s = self.current.as_mut().context("STALE_CURSOR")?;
        let mut entries = vec![];
        let mut bytes = 0;
        let limit = if q.page_size == 0 {
            200
        } else {
            q.page_size.min(200)
        };
        for item in s.entries.iter().skip(s.next).take(limit) {
            bytes += serde_json::to_vec(item)?.len() + 1;
            if bytes > 250 * 1024 {
                break;
            }
            entries.push(item.clone())
        }
        s.next += entries.len();
        s.at = Instant::now();
        s.cursor = id();
        ensure!(active(), "CANCELLED");
        Ok(Page {
            entries,
            issues: s.issues,
            snapshot_id: s.id.clone(),
            next_cursor: (s.next < s.entries.len()).then(|| s.cursor.clone()),
            revision,
            ttl_secs: 180,
        })
    }
}
#[allow(dead_code)]
#[derive(Default)]
pub struct Local {
    catalog: Catalog,
    ops: ops::Operations,
}
#[allow(dead_code)]
impl Local {
    // Only the local picker accepts an absolute path. Keep dot folders as
    // validated children of an ordinary root, never as share grants.
    pub(super) fn split(path: &std::path::Path, parts: &mut Vec<String>) -> Result<PathBuf> {
        ensure!(
            path.is_absolute()
                && !path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "目录无效"
        );
        let Some(root) = path
            .ancestors()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with('.'))
            })
            .last()
            .and_then(|p| p.parent())
        else {
            return Ok(path.to_owned());
        };
        let mut base = path
            .strip_prefix(root)?
            .iter()
            .map(|s| {
                s.to_str()
                    .filter(|s| storage::name(s))
                    .map(str::to_owned)
                    .context("目录名称无效")
            })
            .collect::<Result<Vec<_>>>()?;
        base.append(parts);
        *parts = base;
        Ok(root.to_owned())
    }
    pub fn page(&mut self, root: &std::path::Path, q: Query) -> Result<Page> {
        let mut q = q;
        let root = Self::split(root, &mut q.location.components)?;
        let dir = Directory::open(&root, &q.location.components)?;
        self.catalog.page(&dir, q, || true)
    }
    pub fn operate(&mut self, root: &std::path::Path, op: Operation) -> Result<OpResult> {
        let mut op = op;
        let root = Self::split(root, &mut op.parent.components)?;
        self.ops.apply(&root, op, true, || true)
    }
}
impl Backend {
    pub(super) fn rpc(&self, v: Value) -> Result<Value> {
        let req = v["query_id"].clone();
        let kind = if v["kind"] == "FsOp" {
            "FsOpResult"
        } else {
            "DirListResp"
        };
        self.send("", ALL, v)?;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(15) {
            self.check()?;
            match self.rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Event::Wire(p)) if p.body["query_id"] == req => {
                    if p.kind() == "TransferError" {
                        anyhow::bail!("{}", message(p.body["code"].as_str().unwrap_or("")))
                    }
                    ensure!(p.kind() == kind && p.job.is_empty());
                    return Ok(p.body["result"].clone());
                }
                Ok(Event::Rpc(_, reply)) => {
                    let _ = reply.send(Err(anyhow::anyhow!("请求繁忙")));
                }
                _ => {}
            }
        }
        anyhow::bail!("目录请求超时")
    }
    fn query(&mut self, v: &Value) -> Result<Value> {
        let query = v["query_id"]
            .as_str()
            .filter(|s| valid_id(s))
            .context("PATH_INVALID")?;
        let access = self.access();
        ensure!(access.send, "DENIED");
        if v["kind"] == "FsOp" {
            ensure!(access.manage && access.receive, "DENIED");
            let op: Operation = serde_json::from_value(v["op"].clone())?;
            let root = self.root(&op.parent)?;
            let policy = self.policy.clone().unwrap();
            let result = self.operations.apply(&root, op, access.hidden, || {
                let a = (policy.access)();
                a.send && a.receive && a.manage && (policy.roots)().contains(&root)
            })?;
            self.catalog.current = None;
            return Ok(serde_json::to_value(result)?);
        }
        let q: Query = serde_json::from_value(v["query"].clone())?;
        ensure!(!q.show_hidden || access.hidden, "DENIED");
        let root = self.root(&q.location)?;
        let dir = Directory::open(&root, &q.location.components)?;
        let page = self.catalog.page(&dir, q, || {
            self.port.search.lock().unwrap().as_deref() == Some(query)
                && !self.port.closed.load(Ordering::Acquire)
        })?;
        self.authorized(&root)?;
        ensure!(self.access().send, "DENIED");
        Ok(serde_json::to_value(page)?)
    }
    pub(super) fn handle_rpc(&mut self, v: Value) {
        if v["kind"] == "DirListCancel" {
            self.catalog.current = None;
            return;
        }
        if v["kind"] != "FsOp" && v["kind"] != "DirListReq" {
            return;
        }
        let r = self.query(&v);
        if let Some(policy) = &self.policy {
            (policy.audit)(if r.is_err() {
                "目录操作失败"
            } else if v["kind"] == "FsOp" {
                "文件管理操作完成"
            } else {
                "已读取授权目录"
            });
        }
        let body = match r {
            Ok(x) => {
                json!({"kind":if v["kind"]=="FsOp"{"FsOpResult"}else{"DirListResp"},"query_id":v["query_id"],"result":x})
            }
            Err(e) => {
                self.catalog.current = None;
                json!({"kind":"TransferError","query_id":v["query_id"],"code":code(&e)})
            }
        };
        let _ = self.send("", ALL, body);
    }
}
pub(super) fn code(e: &anyhow::Error) -> &'static str {
    let s = e.to_string();
    for key in [
        "STALE_CURSOR",
        "RATE_LIMITED",
        "QUERY_TOO_LONG",
        "DIR_LIMIT",
        "CANCELLED",
        "DENIED",
        "PATH_INVALID",
        "CONFIRM_REQUIRED",
        "LINK_BLOCKED",
        "SOURCE_CHANGED",
        "HASH_MISMATCH",
        "RELAY_DENIED",
    ] {
        if s == key {
            return key;
        }
    }
    if s.contains("链接") || s.contains("重解析") {
        return "LINK_BLOCKED";
    }
    if s.contains("只读") {
        return "READ_ONLY";
    }
    if let Some(i) = e.downcast_ref::<std::io::Error>() {
        match i.kind() {
            std::io::ErrorKind::StorageFull => return "NO_SPACE",
            std::io::ErrorKind::PermissionDenied => return "DENIED",
            _ => {}
        }
    }
    "IO_ERROR"
}
pub(super) fn message(s: &str) -> &'static str {
    match s {
        "STALE_CURSOR" => "目录已变化或已过期，请刷新",
        "RATE_LIMITED" => "搜索过快，请稍后重试",
        "QUERY_TOO_LONG" => "搜索内容超过 128 字节",
        "DIR_LIMIT" => "目录过大，请缩小范围",
        "CANCELLED" => "已取消",
        "DENIED" => "没有访问权限，请核对目录授权",
        "PATH_INVALID" => "路径不合法",
        "CONFIRM_REQUIRED" => "确认已过期或目标变化，请重新预览",
        "LINK_BLOCKED" => "目录包含链接，无法访问",
        "READ_ONLY" => "目标只读",
        "NO_SPACE" => "磁盘空间不足，请释放空间",
        "SOURCE_CHANGED" => "源文件已变化，请重新选择",
        "HASH_MISMATCH" => "文件校验失败，未替换原文件",
        "RELAY_DENIED" => "当前策略禁止中继传输文件内容",
        _ => "读写失败，请检查目标和权限",
    }
}

pub(crate) fn local_error(e: anyhow::Error) -> anyhow::Error {
    let key = code(&e);
    if key != "IO_ERROR" || e.downcast_ref::<std::io::Error>().is_some() {
        anyhow::anyhow!(message(key))
    } else {
        e
    }
}
