//! Host paths come only from certificate grants. Keep directory handles
//! alive through commit; never use a manifest name to choose a destination.
use super::*;
#[cfg(unix)]
use rustix::fs::{self as r, Mode, OFlags as F};
use std::{
    fs::{self, File},
    path::{Component, Path},
};
#[cfg(windows)]
use {
    std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    windows_sys::Win32::Storage::FileSystem as win,
};

pub fn name(s: &str) -> bool {
    let visible = s.strip_prefix('.').unwrap_or(s);
    let base = visible
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let reserved = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|suffix| matches!(suffix, "¹" | "²" | "³"));
    crate::transfer::valid_name(visible)
        && s.encode_utf16().count() <= 255
        && !reserved
        && !s.to_ascii_lowercase().starts_with(".yl-")
        && !s.eq_ignore_ascii_case("io.yuanlian.remote.keys")
}
pub struct Directory {
    pub(super) path: PathBuf,
    handles: Vec<File>,
}
#[cfg(windows)]
fn ordinary(f: &File, dir: bool) -> Result<()> {
    let mut info = win::BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: f owns the live handle, info is a writable structure.
    ensure!(
        unsafe { win::GetFileInformationByHandle(f.as_raw_handle(), &mut info) } != 0,
        "无法核对文件身份"
    );
    ensure!(
        info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "不支持链接"
    );
    ensure!(
        if dir {
            f.metadata()?.is_dir()
        } else {
            f.metadata()?.is_file() && info.nNumberOfLinks == 1
        },
        "拒绝硬链接或特殊文件"
    );
    Ok(())
}
impl Directory {
    pub fn open(root: &Path, parts: &[String]) -> Result<Self> {
        ensure!(
            parts.len() <= 64 && parts.iter().all(|p| name(p)),
            "目录路径无效"
        );
        let root = crate::transfer::approved_root(root)?;
        let mut path = root.clone();
        path.extend(parts);
        let mut handles: Vec<File> = vec![];
        let mut current = PathBuf::new();
        for component in path.components() {
            current.push(component);
            if !matches!(component, Component::Normal(_)) {
                continue;
            }
            #[cfg(windows)]
            {
                // Deny delete sharing on every ancestor (rename/junction swap).
                let f = fs::OpenOptions::new()
                    .access_mode(win::FILE_READ_ATTRIBUTES)
                    .share_mode(3)
                    .custom_flags(
                        win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT,
                    )
                    .open(&current)?;
                ordinary(&f, true)?;
                handles.push(f);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let flags = F::RDONLY | F::DIRECTORY | F::NOFOLLOW | F::CLOEXEC;
                let f = File::from(if let Some(parent) = handles.last() {
                    r::openat(parent, component.as_os_str(), flags, Mode::empty())?
                } else {
                    r::open(&current, flags, Mode::empty())?
                });
                if current != root && current.starts_with(&root) {
                    ensure!(
                        f.metadata()?.dev() == handles.last().unwrap().metadata()?.dev(),
                        "不能跨越挂载点"
                    );
                }
                handles.push(f);
            }
        }
        ensure!(!handles.is_empty());
        Ok(Self { path, handles })
    }
    pub fn local(path: &Path) -> Result<(Self, String)> {
        let leaf = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| name(s))
            .context("文件名无效")?;
        Ok((
            Self::open(path.parent().context("不是文件路径")?, &[])?,
            leaf.into(),
        ))
    }
    fn handle(&self) -> &File {
        self.handles.last().unwrap()
    }
    pub fn names(&self, mut visit: impl FnMut(String) -> Result<()>) -> Result<()> {
        self.visit_names(|n| visit(n.context("名称编码不受支持")?))
    }
    pub fn visit_names(&self, mut visit: impl FnMut(Option<String>) -> Result<()>) -> Result<()> {
        #[cfg(windows)]
        let items = fs::read_dir(&self.path)?.map(|e| Ok::<_, anyhow::Error>(e?.file_name()));
        #[cfg(unix)]
        let items = r::Dir::read_from(self.handle())?.map(|e| {
            use std::os::unix::ffi::OsStrExt;
            Ok::<_, anyhow::Error>(
                std::ffi::OsStr::from_bytes(e?.file_name().to_bytes()).to_owned(),
            )
        });
        for (i, n) in items.enumerate() {
            ensure!(i < 100_002, "DIR_LIMIT");
            let n = n?;
            if n != "." && n != ".." {
                visit(n.into_string().ok())?;
            }
        }
        Ok(())
    }
    pub fn list(&self) -> Result<Vec<Row>> {
        let mut rows = vec![];
        self.names(|n| {
            if name(&n)
                && let Ok(Some(st)) = self.stat(&n)
                && !st.hidden
            {
                ensure!(rows.len() < 200, "目录超过基础列表上限");
                rows.push(Row {
                    name: n,
                    dir: st.dir,
                    size: st.size,
                    mtime: st.mtime / 1_000_000_000,
                    root_id: None,
                });
            }
            Ok(())
        })?;
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(rows)
    }
    pub fn source(&self, n: &str) -> Result<File> {
        ensure!(name(n), "文件名无效");
        #[cfg(windows)]
        {
            let f = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(n))?;
            ordinary(&f, false)?;
            Ok(f)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = r::statat(self.handle(), n, r::AtFlags::SYMLINK_NOFOLLOW)?;
            ensure!(r::FileType::from_raw_mode(m.st_mode) == r::FileType::RegularFile);
            let f = File::from(r::openat(
                self.handle(),
                n,
                F::RDONLY | F::NOFOLLOW | F::NONBLOCK | F::CLOEXEC,
                Mode::empty(),
            )?);
            let meta = f.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.nlink() == 1
                    && meta.dev() == self.handle().metadata()?.dev(),
                "拒绝特殊文件或硬链接"
            );
            Ok(f)
        }
    }
    pub fn check_target(&self, n: &str) -> Result<()> {
        ensure!(
            name(n) && !self.handle().metadata()?.permissions().readonly(),
            "目录只读或文件名非法"
        );
        #[cfg(windows)]
        let missing = fs::symlink_metadata(self.path.join(n))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        #[cfg(unix)]
        let missing = r::statat(self.handle(), n, r::AtFlags::SYMLINK_NOFOLLOW)
            .is_err_and(|e| e == rustix::io::Errno::NOENT);
        ensure!(missing, "目标已存在或无法写入");
        Ok(())
    }
    pub fn stage(&self, n: &str) -> Result<Stage<'_>> {
        self.stage_for(n, None, None)
    }
    pub fn stage_for(
        &self,
        n: &str,
        replace: Option<String>,
        existing: Option<&str>,
    ) -> Result<Stage<'_>> {
        self.verify_target(n, replace.as_deref())?;
        let temp = existing
            .map(str::to_owned)
            .unwrap_or_else(|| format!(".yl-{}.part", id()));
        ensure!(
            temp.strip_prefix(".yl-")
                .and_then(|t| t.strip_suffix(".part"))
                .is_some_and(valid_id)
        );
        #[cfg(windows)]
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(existing.is_none())
            .custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT)
            .access_mode(0xc0000000 | win::DELETE)
            .share_mode(0)
            .open(self.path.join(&temp))?;
        #[cfg(unix)]
        let file = File::from(r::openat(
            self.handle(),
            temp.as_str(),
            (if existing.is_some() {
                F::empty()
            } else {
                F::CREATE | F::EXCL
            }) | F::RDWR
                | F::NOFOLLOW
                | F::CLOEXEC
                | F::NONBLOCK,
            Mode::from_raw_mode(0o600),
        )?);
        #[cfg(windows)]
        ordinary(&file, false)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = file.metadata()?;
            ensure!(m.is_file() && m.nlink() == 1);
            file.try_lock()?;
        }
        Ok(Stage {
            replace,
            dir: self,
            file,
            temp,
            target: n.into(),
            committed: false,
        })
    }
}
pub fn modified(f: &File) -> Result<u64> {
    Ok(f.metadata()?
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs())
}
pub struct Stage<'a> {
    dir: &'a Directory,
    pub file: File,
    #[cfg_attr(windows, allow(dead_code))]
    pub(super) temp: String,
    replace: Option<String>,
    target: String,
    pub(super) committed: bool,
}
impl Stage<'_> {
    #[cfg(unix)]
    fn same(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Ok(info) = r::statat(
            self.dir.handle(),
            self.temp.as_str(),
            r::AtFlags::SYMLINK_NOFOLLOW,
        ) else {
            return false;
        };
        self.file.metadata().is_ok_and(|m| {
            m.ino() == info.st_ino as u64 && m.dev() == info.st_dev as u64 && m.nlink() == 1
        })
    }
    pub fn commit(&mut self) -> Result<()> {
        self.dir
            .verify_target(&self.target, self.replace.as_deref())?;
        #[cfg(unix)]
        {
            ensure!(self.same(), "临时文件已变化");
            let d = self.dir.handle();
            r::renameat_with(
                d,
                self.temp.as_str(),
                d,
                self.target.as_str(),
                if self.replace.is_some() {
                    r::RenameFlags::empty()
                } else {
                    r::RenameFlags::NOREPLACE
                },
            )?;
        }
        #[cfg(windows)]
        {
            ordinary(&self.file, false)?;
            rename(
                &self.file,
                &self.dir.path.join(&self.target),
                self.replace.is_some(),
            )?;
        }
        self.committed = true;
        Ok(())
    }
}
impl Drop for Stage<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        #[cfg(windows)]
        {
            let info = win::FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: delete only our still-open, exclusively held temporary file.
            unsafe {
                win::SetFileInformationByHandle(
                    self.file.as_raw_handle(),
                    win::FileDispositionInfo,
                    (&raw const info).cast(),
                    std::mem::size_of_val(&info) as u32,
                );
            }
        }
        #[cfg(unix)]
        if self.same() {
            let _ = r::unlinkat(self.dir.handle(), self.temp.as_str(), r::AtFlags::empty());
        }
    }
}

#[cfg(windows)]
fn rename(file: &File, target: &Path, replace: bool) -> Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::ffi::OsStrExt,
    };

    let dst: Vec<u16> = target.as_os_str().encode_wide().collect();
    let bytes = dst.len() * 2;
    let len = size_of::<win::FILE_RENAME_INFO>() + bytes;
    let mut buf = vec![0usize; len.div_ceil(size_of::<usize>())];
    let ptr = buf.as_mut_ptr().cast::<win::FILE_RENAME_INFO>();
    // SAFETY: pointer-aligned storage holds the complete variable-length
    // structure. Only replace a checked target. Rename this handle.
    unsafe {
        (*ptr).Anonymous.ReplaceIfExists = replace;
        (*ptr).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            dst.as_ptr(),
            ptr.byte_add(offset_of!(win::FILE_RENAME_INFO, FileName))
                .cast(),
            dst.len(),
        );
        if win::SetFileInformationByHandle(
            file.as_raw_handle(),
            win::FileRenameInfo,
            ptr.cast(),
            len as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Stat {
    pub dir: bool,
    pub size: u64,
    pub mtime: u64,
    pub hidden: bool,
    pub revision: String,
}
pub fn identity(f: &File) -> Result<String> {
    #[cfg(windows)]
    {
        let mut i = win::BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the borrowed file stays open for the call.
        ensure!(unsafe { win::GetFileInformationByHandle(f.as_raw_handle(), &mut i) } != 0);
        Ok(format!(
            "{}-{}-{}-{}-{}",
            i.dwVolumeSerialNumber,
            i.nFileIndexHigh,
            i.nFileIndexLow,
            i.ftCreationTime.dwHighDateTime,
            i.ftCreationTime.dwLowDateTime
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = f.metadata()?;
        Ok(format!("{}-{}", m.dev(), m.ino()))
    }
}
pub(super) fn version(f: &File, n: &str) -> Result<Stat> {
    let m = f.metadata()?;
    let mtime = m
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64;
    let dir = m.is_dir();
    let size = if dir { 0 } else { m.len() };
    let hidden = n.starts_with('.');
    #[cfg(windows)]
    let hidden = hidden || m.file_attributes() & win::FILE_ATTRIBUTE_HIDDEN != 0;
    Ok(Stat {
        dir,
        size,
        mtime,
        hidden,
        revision: super::hash(format!("{}:{mtime}:{size}:{dir}", identity(f)?).as_bytes()),
    })
}
impl Directory {
    pub fn revision(&self) -> Result<String> {
        Ok(version(self.handle(), "")?.revision)
    }
    pub fn stable(&self) -> Result<String> {
        identity(self.handle())
    }
    pub fn restore_time(&self, stamp: u64) -> Result<()> {
        #[cfg(windows)]
        let f = fs::OpenOptions::new()
            .access_mode(win::FILE_WRITE_ATTRIBUTES | win::FILE_READ_ATTRIBUTES)
            .share_mode(3)
            .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        #[cfg(unix)]
        let f = self.handle();
        ensure!(identity(&f)? == self.stable()?);
        f.set_modified(std::time::UNIX_EPOCH + Duration::from_nanos(stamp))?;
        Ok(())
    }
    fn child(&self, n: &str, delete: bool) -> Result<File> {
        ensure!(name(n), "PATH_INVALID");
        #[cfg(windows)]
        {
            let f = fs::OpenOptions::new()
                .access_mode(win::FILE_READ_ATTRIBUTES | if delete { win::DELETE } else { 0 })
                .share_mode(if delete { 1 } else { 7 })
                .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(n))?;
            ordinary(&f, f.metadata()?.is_dir())?;
            Ok(f)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = delete;
            let m = r::statat(self.handle(), n, r::AtFlags::SYMLINK_NOFOLLOW)?;
            ensure!(
                matches!(
                    r::FileType::from_raw_mode(m.st_mode),
                    r::FileType::Directory | r::FileType::RegularFile
                ),
                "LINK_BLOCKED"
            );
            let f = File::from(r::openat(
                self.handle(),
                n,
                F::RDONLY | F::NONBLOCK | F::NOFOLLOW | F::CLOEXEC,
                Mode::empty(),
            )?);
            let m = f.metadata()?;
            ensure!(
                (m.is_dir() || m.is_file() && m.nlink() == 1)
                    && m.dev() == self.handle().metadata()?.dev(),
                "LINK_BLOCKED"
            );
            Ok(f)
        }
    }
    pub fn stat(&self, n: &str) -> Result<Option<Stat>> {
        ensure!(name(n), "PATH_INVALID");
        #[cfg(windows)]
        if fs::symlink_metadata(self.path.join(n))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        #[cfg(unix)]
        if r::statat(self.handle(), n, r::AtFlags::SYMLINK_NOFOLLOW)
            .is_err_and(|e| e == rustix::io::Errno::NOENT)
        {
            return Ok(None);
        }
        Ok(Some(version(&self.child(n, false)?, n)?))
    }
    fn verify_target(&self, n: &str, replace: Option<&str>) -> Result<()> {
        if let Some(r) = replace {
            ensure!(
                self.stat(n)?.is_some_and(|s| !s.dir && s.revision == r),
                "目标已变化"
            );
        } else {
            self.check_target(n)?
        }
        Ok(())
    }
    pub fn mkdir(&self, n: &str) -> Result<()> {
        self.check_target(n)?;
        #[cfg(windows)]
        fs::create_dir(self.path.join(n))?;
        #[cfg(unix)]
        r::mkdirat(self.handle(), n, Mode::from_raw_mode(0o700))?;
        Ok(())
    }
    pub fn change(&self, n: &str, expected: &str, new: Option<&str>) -> Result<()> {
        if let Some(dst) = new {
            self.check_target(dst)?;
        }
        let file = self.child(n, true)?;
        let current = version(&file, n)?;
        ensure!(current.revision == expected, "目标已变化，请刷新后重试");
        #[cfg(windows)]
        {
            if let Some(dst) = new {
                rename(&file, &self.path.join(dst), false)?
            } else {
                let info = win::FILE_DISPOSITION_INFO { DeleteFile: true };
                // SAFETY: only dispose the object on the checked, pinned handle.
                ensure!(
                    unsafe {
                        win::SetFileInformationByHandle(
                            file.as_raw_handle(),
                            win::FileDispositionInfo,
                            (&raw const info).cast(),
                            std::mem::size_of_val(&info) as u32,
                        )
                    } != 0,
                    "删除失败"
                );
            }
        }
        #[cfg(unix)]
        {
            ensure!(self.stat(n)?.as_ref() == Some(&current), "目标已变化");
            if let Some(dst) = new {
                r::renameat_with(
                    self.handle(),
                    n,
                    self.handle(),
                    dst,
                    r::RenameFlags::NOREPLACE,
                )?
            } else {
                r::unlinkat(
                    self.handle(),
                    n,
                    if current.dir {
                        r::AtFlags::REMOVEDIR
                    } else {
                        r::AtFlags::empty()
                    },
                )?
            }
        }
        Ok(())
    }
}
