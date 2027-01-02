use super::resume::{Journal, Point};
use super::*;
use std::collections::{HashMap, HashSet};
use storage::Stat;

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Item {
    pub file_index: u32,
    pub path: Vec<String>,
    pub stat: Stat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<u32>,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Accepted {
    pub file_index: u32,
    pub skip: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub too_long: bool,
    pub effective: Vec<String>,
    pub point: Option<Point>,
    #[serde(skip)]
    pub replace: Option<String>,
}
pub(super) struct Plan {
    pub job: String,
    pub manifest: String,
    pub root: PathBuf,
    pub base: Vec<String>,
    pub sender: bool,
    // Older receivers reject unknown item fields. Only send them after opt-in.
    name_errors: bool,
}
impl Plan {
    pub fn parent(&self, path: &[String]) -> Result<Directory> {
        let mut components = self.base.clone();
        components.extend_from_slice(&path[..path.len() - 1]);
        Directory::open(&self.root, &components)
    }
}
fn key(path: &[String]) -> String {
    browse::folded(&path.join("/"))
}
fn validate(paths: &[String]) -> Result<()> {
    ensure!(
        !paths.is_empty()
            && paths.len() <= 64
            && paths.iter().all(|n| storage::name(n))
            && paths.iter().map(|s| s.len() + 1).sum::<usize>() <= 4096,
        "PATH_INVALID"
    );
    Ok(())
}
fn validate_items(items: &[Item], selected: &[String]) -> Result<u64> {
    let mut seen = HashMap::new();
    let mut total = 0u64;
    let mut roots = HashSet::new();
    ensure!(!items.is_empty() && items.len() <= 100000, "DIR_LIMIT");
    for (i, it) in items.iter().enumerate() {
        validate(&it.path)?;
        ensure!(
            it.file_index == i as u32
                && it.stat.revision.len() == 64
                && (!it.stat.dir || it.stat.size == 0)
        );
        if it.path.len() == 1 {
            roots.insert(it.path[0].clone());
        } else {
            ensure!(
                seen.get(&key(&it.path[..it.path.len() - 1])) == Some(&true),
                "缺少父目录"
            );
        }
        ensure!(
            seen.insert(key(&it.path), it.stat.dir).is_none(),
            "清单路径重复"
        );
        total = total.checked_add(it.stat.size).context("DIR_LIMIT")?;
        ensure!(total <= 1 << 40, "DIR_LIMIT");
    }
    ensure!(
        selected.len() == roots.len() && selected.iter().cloned().collect::<HashSet<_>>() == roots,
        "清单与请求不符"
    );
    Ok(total)
}
pub(super) fn children(
    dir: &Directory,
    name_errors: bool,
    check: impl Fn() -> Result<()>,
) -> Result<(Vec<String>, u32)> {
    let mut names = vec![];
    let mut unsupported = 0;
    dir.visit_names(|n| {
        check()?;
        if let Some(n) = n.filter(|n| storage::name(n) && (name_errors || n.len() <= 200)) {
            names.push(n);
        } else {
            unsupported += 1;
        }
        ensure!(names.len() + unsupported as usize <= 100000, "DIR_LIMIT");
        Ok(())
    })?;
    names.sort();
    Ok((names, unsupported))
}

fn exceeds_byte_limit(name: &str, linux: bool) -> bool {
    linux && name.len() > 255
}

fn scan(
    b: &Backend,
    p: &Plan,
    path: &mut Vec<String>,
    items: &mut Vec<Item>,
    budget: &mut usize,
) -> Result<()> {
    b.check_access(&p.root, true)?;
    validate(path)?;
    let d = p.parent(path)?;
    let stat = d.stat(path.last().unwrap())?.context("源文件不存在")?;
    ensure!(b.access().hidden || !stat.hidden, "DENIED");
    let dir = stat.dir;
    *budget += 256 + path.iter().map(|s| s.len() + 24).sum::<usize>();
    ensure!(
        items.len() < 100000 && *budget <= 64 * 1024 * 1024,
        "DIR_LIMIT"
    );
    let index = items.len();
    items.push(Item {
        file_index: index as u32,
        path: path.clone(),
        stat,
        unsupported: None,
    });
    if dir {
        let mut parts = p.base.clone();
        parts.extend_from_slice(path);
        let d = Directory::open(&p.root, &parts)?;
        let (children, unsupported) = children(&d, p.name_errors, || b.check())?;
        ensure!(items.len() + children.len() <= 100000, "DIR_LIMIT");
        if unsupported > 0 {
            if p.name_errors {
                items[index].unsupported = Some(unsupported);
            } else {
                b.control.name_failure(
                    unsupported as usize,
                    format!("{} 中有当前版本不支持的文件名", path.join("/")),
                );
            }
        }
        for n in children {
            path.push(n);
            scan(b, p, path, items, budget)?;
            path.pop();
        }
    }
    Ok(())
}
impl Backend {
    pub(super) fn initiate(&self, s: Batch) -> Result<()> {
        self.check()?;
        let nonce = id();
        let sender = s.direction == Direction::Upload;
        let (source, target) = if sender {
            (json!(id()), json!(s.remote))
        } else {
            (json!(s.remote), json!(id()))
        };
        let mut base = vec![];
        let root = Local::split(&s.local, &mut base)?;
        Directory::open(&root, &base)?;
        self.send("",ALL,json!({"kind":"TransferRequest","request_nonce":nonce,"batch_key":s.key,"direction":s.direction,"source":source,"target":target,"selection":s.selection,"name_errors":true}))?;
        let reply = self.recv("", "TransferRequested", ALL)?;
        ensure!(
            reply.body["accepted"] == true
                && reply.body["request_nonce"] == nonce
                && valid_id(&reply.job)
        );
        self.batch(
            Plan {
                job: reply.job,
                manifest: String::new(),
                root,
                base,
                sender,
                name_errors: reply.body["name_errors"] == true,
            },
            s.selection,
        )
    }
    pub(super) fn accept_batch(&mut self, v: Value) -> Result<()> {
        ensure!(v.to_string().len() <= 256 * 1024);
        let sender = self.lane == 2;
        let direction: Direction = serde_json::from_value(v["direction"].clone())?;
        ensure!(sender == (direction == Direction::Download));
        let (remote, reference) = if sender {
            (&v["source"], &v["target"])
        } else {
            (&v["target"], &v["source"])
        };
        let loc: Location = serde_json::from_value(remote.clone())?;
        let root = self.root(&loc)?;
        self.check_access(&root, sender)?;
        Directory::open(&root, &loc.components)?;
        let nonce = v["request_nonce"]
            .as_str()
            .filter(|k| valid_id(k))
            .context("无效请求")?;
        let key = v["batch_key"]
            .as_str()
            .filter(|k| valid_id(k))
            .context("无效任务")?;
        ensure!(valid_id(reference.as_str().unwrap_or_default()));
        let selection: Vec<String> = serde_json::from_value(v["selection"].clone())?;
        ensure!(
            !selection.is_empty()
                && selection.len() <= 100000
                && selection.iter().all(|n| storage::name(n)),
            "PATH_INVALID"
        );
        let job = hash(&serde_json::to_vec(&(
            &self.peer,
            self.lane,
            key,
            &root,
            &loc.components,
            &selection,
        ))?)[..32]
            .to_string();
        let name_errors = v["name_errors"] == true;
        let mut reply = json!({"kind":"TransferRequested","request_nonce":nonce,"accepted":true});
        if name_errors {
            reply["name_errors"] = json!(true);
        }
        {
            let mut requests = self.nonce_cache.lock().unwrap();
            if let Some((prior, known)) = requests.get(nonce) {
                ensure!(prior == &json!(hash(&serde_json::to_vec(&v)?)) && known == &job);
                return self.send(&job, ALL, reply);
            }
            ensure!(requests.len() < 4096, "RATE_LIMITED");
            requests.insert(
                nonce.into(),
                (json!(hash(&serde_json::to_vec(&v)?)), job.clone()),
            );
        }
        self.send(&job, ALL, reply)?;
        self.batch(
            Plan {
                job,
                manifest: String::new(),
                root,
                base: loc.components,
                sender,
                name_errors,
            },
            selection,
        )
    }
    fn pages<T: Serialize>(&self, p: &Plan, kind: &str, items: &[T]) -> Result<()> {
        let mut pos = 0;
        while pos < items.len() {
            let mut end = (pos + 200).min(items.len());
            while serde_json::to_vec(&items[pos..end])?.len() > 250 * 1024 {
                ensure!(end > pos + 1);
                end = pos + (end - pos) / 2;
            }
            let last = end == items.len();
            self.send(&p.job,ALL,json!({"kind":kind,"manifest_id":p.manifest,"page":pos,"last":last,"items":&items[pos..end],"count":items.len(),"decision_rev":1}))?;
            if !last {
                let receipt = self.recv(&p.job, kind, ALL)?;
                ensure!(
                    receipt.body["received"] == end && receipt.body["manifest_id"] == p.manifest
                );
            }
            pos = end;
        }
        Ok(())
    }
    fn receive_pages<T: serde::de::DeserializeOwned>(
        &self,
        p: &mut Plan,
        kind: &str,
    ) -> Result<Vec<T>> {
        let mut all = vec![];
        let mut bytes = 0;
        let mut count = None;
        loop {
            let msg = self.recv(&p.job, kind, ALL)?.body;
            ensure!(
                msg.as_object()
                    .is_some_and(|obj| obj.keys().all(|k| matches!(
                        k.as_str(),
                        "kind"
                            | "manifest_id"
                            | "page"
                            | "last"
                            | "items"
                            | "count"
                            | "decision_rev"
                    ))),
                "清单包含未知字段"
            );
            if p.manifest.is_empty() {
                p.manifest = msg["manifest_id"]
                    .as_str()
                    .filter(|s| valid_id(s))
                    .context("清单标识无效")?
                    .into();
            }
            let n = msg["count"].as_u64().context("清单项数错误")?;
            ensure!(
                n <= 100000
                    && *count.get_or_insert(n) == n
                    && msg["manifest_id"] == p.manifest
                    && msg["page"] == all.len()
                    && msg["decision_rev"] == 1
            );
            bytes += msg.to_string().len();
            ensure!(bytes <= 64 * 1024 * 1024, "DIR_LIMIT");
            let part: Vec<T> = serde_json::from_value(msg["items"].clone())?;
            ensure!((1..=200).contains(&part.len()));
            all.extend(part);
            ensure!(all.len() <= n as usize);
            if msg["last"] == true {
                ensure!(all.len() == n as usize);
                break;
            }
            self.send(
                &p.job,
                ALL,
                json!({"kind":kind,"received":all.len(),"manifest_id":p.manifest}),
            )?;
        }
        Ok(all)
    }
    fn batch(&self, mut p: Plan, selection: Vec<String>) -> Result<()> {
        self.port.active.lock().unwrap().job = p.job.clone();
        if let Some(policy) = &self.policy {
            (policy.audit)(if p.sender {
                "开始发送文件"
            } else {
                "开始接收文件"
            });
        }
        {
            let mut info = self.control.info.lock().unwrap();
            info.job_id = p.job.clone();
            info.state = "扫描".into();
        }
        let items: Vec<Item> = if p.sender {
            let mut list = vec![];
            let mut budget = 0;
            for n in &selection {
                scan(self, &p, &mut vec![n.clone()], &mut list, &mut budget)?;
            }
            validate_items(&list, &selection)?;
            p.manifest = id();
            self.pages(&p, "TransferOffer", &list)?;
            list
        } else {
            self.receive_pages(&mut p, "TransferOffer")?
        };
        let total = validate_items(&items, &selection)?;
        let mut failed = 0usize;
        for it in &items {
            if let Some(count) = it.unsupported {
                ensure!(p.name_errors && it.stat.dir && count > 0 && count <= 100000);
                failed += count as usize;
                ensure!(failed + items.len() <= 100000, "DIR_LIMIT");
                self.control.name_failure(
                    count as usize,
                    format!("{} 中有 {count} 个不支持的名称", it.path.join("/")),
                );
            }
        }
        if !self.access().hidden {
            ensure!(
                items
                    .iter()
                    .all(|it| !it.path.iter().any(|p| p.starts_with('.'))),
                "DENIED"
            );
        }
        self.control.info.lock().unwrap().total = total;
        let accepted: Vec<Accepted> = if p.sender {
            self.receive_pages(&mut p, "TransferAccept")?
        } else {
            let a = self.decisions(&p, &items)?;
            self.pages(&p, "TransferAccept", &a)?;
            a
        };
        ensure!(accepted.len() == items.len());
        for (it, a) in items.iter().zip(&accepted) {
            validate(&a.effective)?;
            ensure!(it.file_index == a.file_index && (!it.stat.dir || a.point.is_none()));
            if a.too_long {
                ensure!(
                    p.name_errors
                        && a.skip
                        && a.point.is_none()
                        && a.effective.last().unwrap().len() > 255
                );
                failed += 1;
                self.control.name_failure(
                    1,
                    format!(
                        "{} 的文件名超过目标文件系统的 255 字节限制",
                        a.effective.join("/")
                    ),
                );
            }
            if let Some(point) = &a.point {
                ensure!(
                    point.offset <= it.stat.size
                        && (point.offset == it.stat.size || point.offset % BLOCK as u64 == 0)
                );
            }
        }
        self.route(&p.job, &p.manifest)?;
        self.control.info.lock().unwrap().state = "传输中".into();
        let mut dirs = vec![];
        let (mut bytes, mut files, mut skipped) = (0u64, 0usize, 0usize);
        for (it, a) in items.iter().zip(&accepted) {
            self.check_access(&p.root, p.sender)?;
            if a.skip {
                if a.too_long {
                    continue;
                }
                skipped += 1;
                self.control.info.lock().unwrap().skipped += 1;
                continue;
            }
            self.port.active.lock().unwrap().committed = false;
            self.control.info.lock().unwrap().current = it.path.join("/");
            if it.stat.dir {
                if !p.sender {
                    let d = p.parent(&a.effective)?;
                    let n = a.effective.last().unwrap();
                    if let Some(expected) = &a.replace {
                        ensure!(
                            d.stat(n)?.is_some_and(|s| s.dir && s.revision == *expected),
                            "目标目录变化"
                        );
                    } else {
                        d.mkdir(n)?;
                    }
                }
                let created = if !p.sender && a.replace.is_none() {
                    let mut parts = p.base.clone();
                    parts.extend_from_slice(&a.effective);
                    let d = Directory::open(&p.root, &parts)?;
                    Some((parts, d.stable()?))
                } else {
                    None
                };
                dirs.push((it, created));
                continue;
            }
            self.file(&p, it, a)?;
            files += 1;
            bytes += it.stat.size;
            self.control.info.lock().unwrap().completed += 1;
        }
        for (it, created) in dirs.iter().rev() {
            self.check_access(&p.root, p.sender)?;
            if let Some((path, expected)) = created {
                let d = Directory::open(&p.root, path)?;
                ensure!(d.stable()? == *expected, "目标目录变化");
                d.restore_time(it.stat.mtime)?;
            }
            self.done(
                &p.job,
                it.file_index,
                json!({"kind":"TransferDone","scope":"dir","size":0}),
                p.sender,
            )?;
            self.control.info.lock().unwrap().completed += 1;
        }
        self.check_access(&p.root, p.sender)?;
        self.done(&p.job,ALL,json!({"kind":"TransferDone","scope":"job","size":bytes,"counts":{"files":files,"dirs":dirs.len(),"skipped":skipped,"failed":failed,"cancelled":0}}),p.sender)
    }
    fn decisions(&self, p: &Plan, items: &[Item]) -> Result<Vec<Accepted>> {
        let mut reaped = HashSet::new();
        let mut parents = HashMap::new();
        let mut choices: HashMap<(bool, bool), Decision> = HashMap::new();
        let mut used = HashSet::new();
        let mut result = vec![];
        for it in items {
            self.check_access(&p.root, false)?;
            let (n, ancestors) = it.path.split_last().unwrap();
            let (mut effective, mut skip, parent_exists) = if ancestors.is_empty() {
                (vec![], false, true)
            } else {
                parents
                    .get(&key(ancestors))
                    .cloned()
                    .context("父目录缺失")?
            };
            effective.push(n.clone());
            let mut too_long = !skip && exceeds_byte_limit(n, cfg!(target_os = "linux"));
            skip |= too_long;
            let mut point = None;
            let mut replace = None;
            let mut exists = false;
            if !skip && parent_exists {
                let d = p.parent(&effective)?;
                if !it.stat.dir && reaped.insert(d.stable()?) {
                    Journal::reap(&self.peer, &d, || self.check_access(&p.root, false))?;
                }
                let journal = Journal::new(&self.peer, &p.job, it.file_index, &d, n)?;
                if let Some(old) = journal.load()? {
                    ensure!(old.target == *n);
                    if let Some(committed) = old.committed {
                        if old.source == it.stat.revision
                            && d.stat(n)?.is_some_and(|s| s.revision == committed)
                        {
                            skip = true
                        }
                    } else {
                        let mut stage = journal.open(&d, &old)?;
                        if old.source != it.stat.revision
                            || resume::now().saturating_sub(old.modified) > 86400
                        {
                            journal.clear();
                            anyhow::bail!("SOURCE_CHANGED")
                        }
                        if let Err(e) = old.point.verify(&mut stage.file, || self.check()) {
                            journal.clear();
                            return Err(e);
                        }
                        stage.file.set_len(old.point.offset)?;
                        stage.committed = true;
                        replace = old.replace;
                        point = Some(old.point);
                    }
                }
                if !skip
                    && point.is_none()
                    && let Some(dst) = d.stat(n)?
                {
                    ensure!(self.access().send, "DENIED");
                    ensure!(self.access().hidden || !dst.hidden, "DENIED");
                    let category = (it.stat.dir, dst.dir);
                    let decision = if let Some(a) = choices.get(&category) {
                        a.clone()
                    } else {
                        let c = queue::Conflict {
                            conflict_id: id(),
                            file_index: it.file_index,
                            components: effective.clone(),
                            src_stat: it.stat.clone(),
                            dst_stat: dst.clone(),
                        };
                        let (decision, all) = if self.policy.is_some() {
                            self.send(
                                &p.job,
                                it.file_index,
                                json!({"kind":"TransferConflict","conflict":c}),
                            )?;
                            let reply = self.recv(&p.job, "TransferDecision", it.file_index)?.body;
                            ensure!(reply["id"] == c.conflict_id);
                            (
                                serde_json::from_value(reply["action"].clone())?,
                                reply["all"] == true,
                            )
                        } else {
                            self.wait_decision(c)?
                        };
                        if all && !matches!(decision, Decision::Rename(_)) {
                            choices.insert(category, decision.clone());
                        }
                        decision
                    };
                    match decision {
                        Decision::Skip => skip = true,
                        Decision::Overwrite => {
                            ensure!(
                                self.access().overwrite && !it.stat.dir && !dst.dir,
                                "DENIED"
                            );
                            replace = Some(dst.revision)
                        }
                        Decision::Merge => {
                            ensure!(dst.dir && it.stat.dir);
                            exists = true;
                            replace = Some(dst.revision)
                        }
                        Decision::Rename(new) => {
                            ensure!(self.access().hidden || !new.starts_with('.'), "DENIED");
                            ensure!(storage::name(&new), "PATH_INVALID");
                            too_long = exceeds_byte_limit(&new, cfg!(target_os = "linux"));
                            if too_long {
                                skip = true;
                            } else {
                                d.check_target(&new)?;
                            }
                            *effective.last_mut().unwrap() = new;
                        }
                    }
                }
            }
            if too_long && !p.name_errors {
                self.control.name_failure(
                    1,
                    format!(
                        "{} 的文件名超过目标文件系统的 255 字节限制",
                        effective.join("/")
                    ),
                );
            }
            if !skip {
                ensure!(used.insert(key(&effective)), "目标名称重复");
            }
            if it.stat.dir {
                parents.insert(key(&it.path), (effective.clone(), skip, exists));
            }
            result.push(Accepted {
                file_index: it.file_index,
                skip,
                too_long: too_long && p.name_errors,
                effective,
                point,
                replace,
            });
        }
        Ok(result)
    }
}

#[test]
fn legacy_manifest_items_round_trip_without_new_fields() -> Result<()> {
    let item = json!({
        "file_index": 0, "path": ["dir"],
        "stat": {"dir": true, "size": 0, "mtime": 0, "hidden": false, "revision": "a".repeat(64)}
    });
    let accepted = json!({
        "file_index": 0, "skip": false, "effective": ["dir"], "point": null
    });
    let offer: Item = serde_json::from_value(item.clone())?;
    let decision: Accepted = serde_json::from_value(accepted.clone())?;
    assert_eq!(serde_json::to_value(offer)?, item);
    assert_eq!(serde_json::to_value(decision)?, accepted);
    Ok(())
}

#[test]
fn linux_byte_limit_is_destination_specific() {
    assert!(!exceeds_byte_limit(&"文".repeat(85), true));
    assert!(exceeds_byte_limit(&"文".repeat(86), true));
    assert!(!exceeds_byte_limit(&"文".repeat(86), false));
}
