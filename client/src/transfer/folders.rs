use super::*;

// A grant comes exclusively from the host's settings, never a network message.
// The peer sees only the final component, never a drive or absolute path.
pub fn approved_root(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute() && path.parent().is_some(),
        "请指定本机的普通文件夹"
    );
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "请选择本地文件夹"
    );
    ensure!(
        !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir)),
        "目录无效"
    );
    let canonical = fs::canonicalize(path)?;
    let config = crate::host_config::config_dir();
    let config = fs::canonicalize(&config).unwrap_or(config);
    ensure!(
        !config.starts_with(&canonical) && !canonical.starts_with(&config),
        "不能共享远联配置目录或其上级目录"
    );
    if let Some(user) = directories::UserDirs::new() {
        #[cfg(target_os = "macos")]
        {
            let keys = user.home_dir().join("Library/Application Support/io.yuanlian.remote.keys");
            let keys = fs::canonicalize(&keys).unwrap_or(keys);
            ensure!(!keys.starts_with(&canonical) && !canonical.starts_with(&keys), "禁止共享凭据目录");
        }
        ensure!(
            !fs::canonicalize(user.home_dir())?.starts_with(&canonical),
            "请选择具体文件夹，不可共享整个用户目录"
        );
    }
    for parent in path.ancestors() {
        ensure!(ordinary(parent)?.is_dir(), "目录含链接或重解析点");
        if let Some(name) = parent.file_name() {
            ensure!(!name.to_string_lossy().starts_with('.'), "不支持隐藏目录");
        }
    }
    ensure!(entry(path)?.dir);
    Ok(canonical)
}

fn resolve(roots: &[PathBuf], path: &str) -> Result<PathBuf> {
    ensure!(!path.is_empty() && path.len() <= 4096 && path.split('/').count() <= 64);
    let mut parts = path.split('/');
    let name = parts.next().unwrap();
    ensure!(valid_name(name));
    let root = roots
        .iter()
        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some(name))
        .context("目录未授权")?;
    let mut dir = approved_root(root)?;
    for part in parts {
        ensure!(valid_name(part));
        dir.push(part);
        ensure!(ordinary(&dir)?.is_dir(), "不支持链接或特殊目录");
    }
    ensure!(fs::canonicalize(&dir)?.starts_with(fs::canonicalize(root)?));
    Ok(dir)
}

fn list(roots: &[PathBuf], path: &str) -> Result<Vec<Entry>> {
    ensure!(!roots.is_empty(), "尚未授权");
    let mut items: Vec<Entry> = if path.is_empty() {
        roots
            .iter()
            .filter_map(|p| approved_root(p).and_then(|p| entry(&p)).ok())
            .collect()
    } else {
        fs::read_dir(resolve(roots, path)?)?
            .flatten()
            .filter_map(|e| entry(&e.path()).ok())
            .take(MAX_ITEMS + 1)
            .collect()
    };
    ensure!(
        items.len() <= MAX_ITEMS && serde_json::to_vec(&items)?.len() <= 1_500_000,
        "目录项目过多"
    );
    for item in &mut items {
        item.local.clear();
    }
    Ok(items)
}

pub(super) fn handles(event: &Event) -> bool {
    matches!(
        event,
        Event::Browse(_)
            | Event::Pull(..)
            | Event::Upload(..)
            | Event::Peer(Wire {
                packet: Packet::Browse { .. }
                    | Packet::Listing { .. }
                    | Packet::Unavailable
                    | Packet::Upload { .. }
                    | Packet::Pull { .. }
                    | Packet::Delivery { .. },
                ..
            })
    )
}

impl Transfer {
    pub(super) fn upload_items(
        &mut self,
        path: String,
        items: Vec<Entry>,
    ) -> Result<Option<Packet>> {
        ensure!(!path.is_empty() && self.roots.is_none());
        self.id = rand::random();
        self.start(items, false)?;
        self.upload = Some(path.clone());
        self.info.message = "正在准备直传".into();
        Ok(Some(Packet::Upload {
            path,
            items: self.items.clone(),
        }))
    }

    fn direct_receive(&mut self, items: Vec<Entry>, folder: PathBuf) -> Result<Option<Packet>> {
        self.start(items, true)?;
        self.info.pending = None;
        self.info.incoming = Default::default();
        self.dest = Some(folder.clone());
        self.next_file(&folder)
    }

    pub(super) fn folder_event(&mut self, event: Event) -> Result<Option<Packet>> {
        match event {
            Event::Browse(path) if !self.info.active && self.roots.is_none() => {
                self.id = rand::random();
                self.listing = Some((self.id, path.clone()));
                self.info.browse_error.clear();
                Ok(Some(Packet::Browse { path }))
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Browse { path },
            }) if !self.info.active => {
                let Some(roots) = self.roots.as_ref() else {
                    return Ok(None);
                };
                self.id = id;
                Ok(Some(match list(roots, &path) {
                    Ok(items) => Packet::Listing { path, items },
                    Err(_) => Packet::Unavailable,
                }))
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Listing { path, items },
            }) if self.roots.is_none() && !self.info.active => {
                if !self
                    .listing
                    .as_ref()
                    .is_some_and(|(n, p)| *n == id && *p == path)
                {
                    return Ok(None);
                }
                ensure!(items.len() <= MAX_ITEMS && items.iter().all(|e| valid_name(&e.path)));
                self.listing = None;
                self.info.directory = Some(path);
                self.info.remote = Arc::new(items);
                self.info.key = id;
                self.info.browse_error.clear();
                Ok(None)
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Unavailable,
            }) if self.roots.is_none() => {
                if self.info.active && self.id == id {
                    self.end("远端目录不可用，文件可能已移动或无权访问");
                } else if self.listing.as_ref().is_some_and(|(n, _)| *n == id) {
                    self.listing = None;
                    self.info.browse_error =
                        "目录不可用，请检查被控端「设置 → 文件直通」授权或目录权限".into();
                }
                Ok(None)
            }
            Event::Upload(path, paths) if !self.info.active && self.roots.is_none() => {
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
                ensure!(
                    self.info.directory.as_ref().is_some_and(|current| {
                        current == &path
                            || (parent == current
                                && self.info.remote.iter().any(|e| e.dir && name == e.path))
                    }),
                    "请先打开远端目录"
                );
                self.upload_items(path, collect(paths)?)
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Upload { path, items },
            }) if self.roots.is_some() => {
                ensure!(!self.info.active, "文件通道忙");
                self.id = id;
                let Ok(folder) = resolve(self.roots.as_ref().unwrap(), &path) else {
                    return Ok(Some(Packet::Unavailable));
                };
                self.direct_receive(items, folder)
            }
            Event::Pull(path, names, dest) if !self.info.active && self.roots.is_none() => {
                ensure!(!path.is_empty() && self.info.directory.as_ref() == Some(&path));
                ensure!(!names.is_empty() && names.len() <= MAX_ITEMS);
                ensure!(
                    names
                        .iter()
                        .all(|name| self.info.remote.iter().any(|e| e.path == *name))
                );
                ensure!(
                    dest.is_absolute() && ordinary(&dest)?.is_dir(),
                    "请选择本地接收目录"
                );
                self.id = rand::random();
                self.pull = names.clone();
                self.dest = Some(dest);
                self.info.active = true;
                self.info.can_resume = false;
                self.paused.clear();
                self.upload = None;
                self.info.message = "正在获取文件清单".into();
                self.info.done = 0;
                self.info.total = 0;
                Ok(Some(Packet::Pull { path, names }))
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Pull { path, names },
            }) if self.roots.is_some() => {
                ensure!(!self.info.active, "文件通道忙");
                self.id = id;
                let files = (|| -> Result<Vec<Entry>> {
                    let base = resolve(self.roots.as_ref().unwrap(), &path)?;
                    ensure!(
                        !names.is_empty()
                            && names.len() <= MAX_ITEMS
                            && names.iter().all(|n| valid_name(n))
                    );
                    collect(names.iter().map(|name| base.join(name)).collect())
                })();
                let Ok(items) = files else {
                    return Ok(Some(Packet::Unavailable));
                };
                self.start(items, false)?;
                self.delivery = true;
                self.info.message = "正在准备文件".into();
                Ok(Some(Packet::Delivery {
                    items: self.items.clone(),
                }))
            }
            Event::Peer(Wire {
                id,
                packet: Packet::Delivery { items },
            }) if self.roots.is_none()
                && self.id == id
                && self.info.active
                && !self.pull.is_empty() =>
            {
                // A download must match the exact items selected locally. Never accept
                // a second offer, an unsolicited sibling, or a file disguised as a folder.
                check(&items)?;
                let requested: std::collections::HashSet<_> =
                    self.pull.iter().map(String::as_str).collect();
                let mut dirs = std::collections::HashSet::new();
                let mut count = 0;
                for item in &items {
                    if let Some((parent, _)) = item.path.rsplit_once('/') {
                        ensure!(dirs.contains(parent), "目录清单不匹配");
                    } else {
                        ensure!(
                            requested.contains(item.path.as_str())
                                && self.info.remote.iter().any(|e| e.path == item.path
                                    && e.dir == item.dir
                                    && e.size == item.size
                                    && e.modified == item.modified),
                            "远端文件已变化，请刷新目录"
                        );
                        count += 1;
                    }
                    if item.dir {
                        dirs.insert(item.path.as_str());
                    }
                }
                ensure!(count == requested.len(), "文件清单不完整");
                self.pull.clear();
                let dest = self.dest.take().context("接收目录无效")?;
                self.direct_receive(items, dest)
            }
            _ => Ok(None),
        }
    }
}
