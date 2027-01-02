use super::*;
use std::{
    ffi::OsStr,
    mem::{size_of, transmute},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{
        Console::{COORD, HPCON},
        JobObjects::*,
        LibraryLoader::*,
        Pipes::CreatePipe,
        RemoteDesktop::*,
        SystemInformation::GetSystemDirectoryW,
        Threading::*,
    },
};
type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type Resize = unsafe extern "system" fn(HPCON, COORD) -> i32;
type Close = unsafe extern "system" fn(HPCON);
const UNSUPPORTED: &str = "当前系统不支持原生终端，可使用 SSH";
fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn check(v: i32) -> Result<()> {
    if v == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
fn coord(size: Size) -> COORD {
    COORD {
        X: size.cols as i16,
        Y: size.rows as i16,
    }
}
pub fn identity() -> Result<String> {
    // SAFETY: token data is read from an aligned buffer while the token is owned.
    unsafe {
        let mut session = 0;
        check(ProcessIdToSessionId(GetCurrentProcessId(), &mut session))?;
        ensure!(session != 0, "服务会话不能打开终端");
        let mut p = null_mut();
        let mut n = 0;
        check(WTSQuerySessionInformationW(
            null_mut(),
            session,
            WTSConnectState,
            &mut p,
            &mut n,
        ))?;
        let active = n >= 4 && !p.is_null() && p.cast::<i32>().read_unaligned() == WTSActive;
        WTSFreeMemory(p.cast());
        ensure!(active, "请从当前登录用户桌面打开终端");
        let mut h = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h))?;
        let token = File::from_raw_handle(h);
        let mut data = [0usize; 128];
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            &mut n,
        ))?;
        let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        ensure!(
            [WinLocalSystemSid, WinLocalServiceSid, WinNetworkServiceSid]
                .iter()
                .all(|&t| IsWellKnownSid(sid, t) == 0),
            "禁止服务身份执行终端"
        );
        let mut elevated = TOKEN_ELEVATION::default();
        check(GetTokenInformation(
            h,
            TokenElevation,
            (&mut elevated as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut n,
        ))?;
        ensure!(elevated.TokenIsElevated == 0, "{ELEVATED_NOTICE}");
        let mut stats = TOKEN_STATISTICS::default();
        check(GetTokenInformation(
            h,
            TokenStatistics,
            (&mut stats as *mut TOKEN_STATISTICS).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut n,
        ))?;
        Ok(format!(
            "{}:{}:{}",
            session, stats.AuthenticationId.HighPart, stats.AuthenticationId.LowPart
        ))
    }
}
struct Console(HPCON, Close, Resize);
impl Drop for Console {
    fn drop(&mut self) {
        unsafe { (self.1)(self.0) }
    }
}
pub struct Process {
    child: File,
    job: File,
    console: Option<Console>,
}
impl Process {
    pub fn status(&mut self) -> Result<Option<i32>> {
        unsafe {
            let h = self.child.as_raw_handle();
            if WaitForSingleObject(h, 0) == WAIT_TIMEOUT {
                return Ok(None);
            }
            let mut n = 0;
            check(GetExitCodeProcess(h, &mut n))?;
            Ok(Some(n as i32))
        }
    }
    pub fn resize(&mut self, size: Size) -> Result<()> {
        let c = self.console.as_ref().context("终端已关闭")?;
        ensure!(unsafe { (c.2)(c.0, coord(size)) } >= 0, "调整终端失败");
        Ok(())
    }
    pub fn stop(&mut self) {
        if self.console.is_some() {
            unsafe {
                TerminateJobObject(self.job.as_raw_handle(), 1);
                WaitForSingleObject(self.child.as_raw_handle(), 3000);
            }
            self.console.take();
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.stop()
    }
}
fn pipe() -> Result<(File, File)> {
    let (mut r, mut w) = (null_mut(), null_mut());
    unsafe {
        check(CreatePipe(&mut r, &mut w, null(), 0))?;
        Ok((File::from_raw_handle(r), File::from_raw_handle(w)))
    }
}
pub fn spawn(size: Size) -> Result<Pty> {
    let login = identity()?;
    // SAFETY: the system DLL lives for the lifetime of the process. Resolve
    // all three exports at runtime so Server 2016 can still load the desktop.
    unsafe {
        let k = GetModuleHandleW(wide("kernel32.dll").as_ptr());
        ensure!(!k.is_null(), UNSUPPORTED);
        let create: Create = transmute(
            GetProcAddress(k, c"CreatePseudoConsole".as_ptr().cast()).context(UNSUPPORTED)?,
        );
        let resize: Resize = transmute(
            GetProcAddress(k, c"ResizePseudoConsole".as_ptr().cast()).context(UNSUPPORTED)?,
        );
        let close: Close = transmute(
            GetProcAddress(k, c"ClosePseudoConsole".as_ptr().cast()).context(UNSUPPORTED)?,
        );
        let mut sys = [0u16; 512];
        let n = GetSystemDirectoryW(sys.as_mut_ptr(), 512) as usize;
        ensure!(n > 0 && n < 512);
        let system = PathBuf::from(String::from_utf16(&sys[..n])?);
        let root = system.parent().context("Windows 路径无效")?;
        let modern = root
            .parent()
            .context("系统卷无效")?
            .join(r"Program Files\PowerShell\7\pwsh.exe");
        let exe = if modern.is_file() {
            modern
        } else {
            system.join(r"WindowsPowerShell\v1.0\powershell.exe")
        };
        let shell = exe.file_name().unwrap().to_string_lossy().into_owned();
        ensure!(exe.is_file(), "未找到 PowerShell");
        let mut env = std::collections::BTreeMap::new();
        for key in [
            "APPDATA",
            "LOCALAPPDATA",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "USERNAME",
            "USERDOMAIN",
            "HOMEDRIVE",
            "HOMEPATH",
            "COMPUTERNAME",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "SYSTEMDRIVE",
            "PROCESSOR_ARCHITECTURE",
        ] {
            if let Ok(v) = std::env::var(key) {
                env.insert(key, v);
            }
        }
        // Without PATHEXT Windows PowerShell treats even absolute *.exe
        // paths as documents, preventing console programs from using the PTY.
        env.insert("PATHEXT", ".COM;.EXE;.BAT;.CMD".into());
        env.insert("SYSTEMROOT", root.display().to_string());
        env.insert("WINDIR", root.display().to_string());
        env.insert("COMSPEC", system.join("cmd.exe").display().to_string());
        env.insert(
            "PATH",
            format!(
                "{};{};{};{}",
                system.display(),
                root.display(),
                system.join("Wbem").display(),
                exe.parent().unwrap().display()
            ),
        );
        env.insert("TERM", "xterm-256color".into());
        env.insert("COLORTERM", "truecolor".into());
        env.insert("POWERSHELL_TELEMETRY_OPTOUT", "1".into());
        let home = wide(env.get("USERPROFILE").context("用户目录不可用")?);
        let vars: Vec<u16> = env
            .iter()
            .flat_map(|(k, v)| wide(format!("{k}={v}")))
            .chain([0])
            .collect();
        let mut cmd = wide(format!(
            "\"{}\" -NoLogo -NoProfile -NoExit -Command \"[Console]::InputEncoding=[Console]::OutputEncoding=$OutputEncoding=[Text.UTF8Encoding]::new($false); if (Get-Module PSReadLine) {{Set-PSReadLineOption -HistorySaveStyle SaveNothing}}\"",
            exe.display()
        ));
        let (input, writer) = pipe()?;
        let (reader, output) = pipe()?;
        let mut h = 0;
        ensure!(
            create(
                coord(size),
                input.as_raw_handle(),
                output.as_raw_handle(),
                0,
                &mut h
            ) >= 0,
            "创建伪控制台失败"
        );
        let console = Console(h, close, resize);
        drop(input);
        drop(output);
        let job = CreateJobObjectW(null(), null());
        ensure!(!job.is_null(), "无法创建终端作业");
        let job = File::from_raw_handle(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ))?;
        let mut bytes = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
        ensure!(bytes > 0);
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of_val(&si) as u32;
        // Clear inherited console/pipe handles so ConPTY owns all three streams.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        let attrs = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(attrs, 1, 0, &mut bytes))?;
        si.lpAttributeList = attrs;
        let mut pi = PROCESS_INFORMATION::default();
        let result = check(UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            h as _,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ))
        .and_then(|_| {
            check(CreateProcessW(
                wide(&exe).as_ptr(),
                cmd.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                vars.as_ptr().cast(),
                home.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            ))
        });
        DeleteProcThreadAttributeList(attrs);
        result?;
        let child = File::from_raw_handle(pi.hProcess);
        let thread = File::from_raw_handle(pi.hThread);
        // Never run an uncontained shell, even briefly.
        if AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0
            || ResumeThread(thread.as_raw_handle()) == u32::MAX
        {
            TerminateProcess(child.as_raw_handle(), 1);
            WaitForSingleObject(child.as_raw_handle(), 3000);
            anyhow::bail!("终端进程隔离失败");
        }
        Ok(Pty {
            reader,
            writer,
            process: Process {
                child,
                job,
                console: Some(console),
            },
            shell,
            login,
        })
    }
}
