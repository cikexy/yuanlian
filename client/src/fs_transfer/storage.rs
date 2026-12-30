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
    let base = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let reserved = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|suffix| matches!(suffix, "¹" | "²" | "³"));
    crate::transfer::valid_name(s) && !reserved
}
pub struct Directory {
    path: PathBuf,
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
        info.dwFileAttributes & (win::FILE_ATTRIBUTE_REPARSE_POINT | win::FILE_ATTRIBUTE_HIDDEN)
            == 0
            || (dir && info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT == 0),
        "不支持链接或隐藏文件"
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
    pub fn list(&self) -> Result<Vec<Row>> {
        let mut rows = vec![];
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
            ensure!(i < 10000, "目录过大");
            let Ok(n) = n?.into_string() else { continue };
            if !name(&n) {
                continue;
            }
            #[cfg(windows)]
            let meta = fs::symlink_metadata(self.path.join(&n))?;
            #[cfg(windows)]
            if meta.file_attributes()
                & (win::FILE_ATTRIBUTE_REPARSE_POINT | win::FILE_ATTRIBUTE_HIDDEN)
                != 0
            {
                continue;
            }
            #[cfg(windows)]
            let dir = meta.is_dir();
            #[cfg(unix)]
            let dir = r::FileType::from_raw_mode(
                r::statat(self.handle(), n.as_str(), r::AtFlags::SYMLINK_NOFOLLOW)?.st_mode,
            ) == r::FileType::Directory;
            let (size, mtime) = if dir {
                (0, 0)
            } else {
                let Ok(f) = self.source(&n) else { continue };
                (f.metadata()?.len(), modified(&f)?)
            };
            ensure!(rows.len() < 200, "目录超过基础列表上限");
            rows.push(Row {
                name: n,
                dir,
                size,
                mtime,
                root_id: None,
            });
        }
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
        self.check_target(n)?;
        let temp = format!(".yl-{}.part", id());
        #[cfg(windows)]
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .access_mode(0xc0000000 | win::DELETE)
            .share_mode(0)
            .open(self.path.join(&temp))?;
        #[cfg(unix)]
        let file = File::from(r::openat(
            self.handle(),
            temp.as_str(),
            F::CREATE | F::EXCL | F::RDWR | F::NOFOLLOW | F::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?);
        Ok(Stage {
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
    temp: String,
    target: String,
    committed: bool,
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
        self.dir.check_target(&self.target)?;
        #[cfg(unix)]
        {
            ensure!(self.same(), "临时文件已变化");
            let d = self.dir.handle();
            r::renameat_with(
                d,
                self.temp.as_str(),
                d,
                self.target.as_str(),
                r::RenameFlags::NOREPLACE,
            )?;
        }
        #[cfg(windows)]
        {
            use std::{
                mem::{offset_of, size_of},
                os::windows::ffi::OsStrExt,
            };
            ordinary(&self.file, false)?;
            let dst: Vec<u16> = self
                .dir
                .path
                .join(&self.target)
                .as_os_str()
                .encode_wide()
                .collect();
            let bytes = dst.len() * 2;
            let len = size_of::<win::FILE_RENAME_INFO>() + bytes;
            let mut buf = vec![0usize; len.div_ceil(size_of::<usize>())];
            let ptr = buf.as_mut_ptr().cast::<win::FILE_RENAME_INFO>();
            // SAFETY: pointer-aligned storage holds the complete variable-length
            // structure. Zeroed flags select no replacement. Rename this handle.
            unsafe {
                (*ptr).FileNameLength = bytes as u32;
                std::ptr::copy_nonoverlapping(
                    dst.as_ptr(),
                    ptr.byte_add(offset_of!(win::FILE_RENAME_INFO, FileName))
                        .cast(),
                    dst.len(),
                );
                if win::SetFileInformationByHandle(
                    self.file.as_raw_handle(),
                    win::FileRenameInfo,
                    ptr.cast(),
                    len as u32,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
            }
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
