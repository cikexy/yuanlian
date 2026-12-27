//! User-initiated updates. GitHub CLI owns authentication; we never read its token.
use anyhow::{Context, Result, ensure};
use ring::digest::{Context as Digest, SHA256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};

const REPO: &str = "cikexy/yuanlian";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
struct Release {
    tag: String,
    asset: String,
    digest: String,
    size: u64,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Busy(&'static str),
    Current,
    Available(Release),
    Ready(Release, PathBuf),
    Installing,
    Error(String),
}

#[derive(Default)]
pub struct Updater {
    stage: Stage,
    rx: Option<mpsc::Receiver<Result<Stage>>>,
}

fn gh() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("gh.exe");
        command.creation_flags(0x0800_0000);
        command
    }
    #[cfg(not(windows))]
    {
        for path in ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"] {
            if Path::new(path).is_file() {
                return Command::new(path);
            }
        }
        Command::new("gh")
    }
}

fn version(s: &str) -> Result<[u32; 3]> {
    let mut n = [0; 3];
    let mut parts = s.split('.');
    for part in &mut n {
        let text = parts.next().context("版本号不完整")?;
        *part = text.parse()?;
        ensure!(text == part.to_string(), "无效版本号");
    }
    ensure!(parts.next().is_none(), "仅支持正式版");
    Ok(n)
}

fn select(info: &serde_json::Value) -> Result<Option<Release>> {
    let tag = info["tag_name"].as_str().context("未找到发布版本")?;
    let number = tag.strip_prefix('v').context("版本号格式错误")?;
    if version(number)? <= version(CURRENT)? {
        return Ok(None);
    }
    let asset = if cfg!(windows) {
        format!("YuanLian-Setup-{number}-x64.exe")
    } else {
        format!("YuanLian-{number}-macos-universal.pkg")
    };
    let entry = info["assets"]
        .as_array()
        .context("发布包列表为空")?
        .iter()
        .find(|a| a["name"] == asset)
        .context("没有匹配的安装包")?;
    let digest = entry["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .context("缺少 GitHub SHA-256 校验值")?;
    ensure!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的校验值"
    );
    let size = entry["size"].as_u64().context("缺少安装包大小")?;
    ensure!((1..=512 * 1024 * 1024).contains(&size), "安装包大小异常");
    Ok(Some(Release {
        tag: tag.into(),
        asset,
        digest: digest.to_ascii_lowercase(),
        size,
    }))
}

fn check() -> Result<Stage> {
    let out = gh()
        .args([
            "api",
            "--hostname",
            "github.com",
            &format!("repos/{REPO}/releases/latest"),
        ])
        .output()
        .context("未找到 GitHub CLI，请先安装 gh 并登录")?;
    ensure!(
        out.status.success(),
        "读取私有发布包失败，请检查网络、gh 登录和仓库权限"
    );
    Ok(select(&serde_json::from_slice(&out.stdout)?)?
        .map(Stage::Available)
        .unwrap_or(Stage::Current))
}

fn verify(release: &Release, path: &Path) -> Result<()> {
    let mut file = std::fs::File::open(path)?;
    ensure!(file.metadata()?.len() == release.size, "安装包大小不匹配");
    let mut hash = Digest::new(&SHA256);
    let mut buffer = [0; 65536];
    loop {
        let len = file.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        hash.update(&buffer[..len]);
    }
    let actual: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ensure!(actual == release.digest, "安装包校验失败，已阻止安装");
    Ok(())
}

fn download(release: Release) -> Result<Stage> {
    let base = crate::host_config::config_dir().join("updates");
    std::fs::create_dir_all(&base)?;
    let dir = base.join(format!("{:016x}", rand::random::<u64>()));
    std::fs::create_dir(&dir)?;
    let path = dir.join(&release.asset);
    let output = gh()
        .args([
            "release",
            "download",
            &release.tag,
            "--repo",
            "github.com/cikexy/yuanlian",
            "--pattern",
            &release.asset,
            "--dir",
        ])
        .arg(&dir)
        .output()?;
    ensure!(
        output.status.success(),
        "下载失败，请检查网络与 GitHub CLI 登录状态"
    );
    verify(&release, &path)?;
    Ok(Stage::Ready(release, path))
}

fn launch(release: &Release, path: &Path) -> Result<()> {
    verify(release, path)?;
    if cfg!(windows) {
        Command::new(path).spawn()?;
    } else {
        Command::new("/usr/bin/open").arg(path).spawn()?;
    }
    Ok(())
}

impl Updater {
    pub fn installing(&self) -> bool {
        matches!(self.stage, Stage::Installing)
    }

    fn start(
        &mut self,
        label: &'static str,
        work: impl FnOnce() -> Result<Stage> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.stage = Stage::Busy(label);
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        if let Some(rx) = &self.rx {
            let result = match rx.try_recv() {
                Ok(stage) => Some(stage.unwrap_or_else(|e| Stage::Error(e.to_string()))),
                Err(mpsc::TryRecvError::Disconnected) => Some(Stage::Error("更新任务中断".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(stage) = result {
                self.stage = stage;
                self.rx = None;
            }
        }
        ui.label(format!(
            "当前版本 v{CURRENT}  ·  使用本机已登录的 GitHub CLI 读取私有发布包"
        ));
        match &self.stage {
            Stage::Idle | Stage::Current | Stage::Error(_) => {
                if let Stage::Error(msg) = &self.stage {
                    ui.colored_label(crate::app::DANGER, msg);
                }
                if matches!(self.stage, Stage::Current) {
                    ui.label("已是最新正式版");
                }
                if ui.button("检查更新").clicked() {
                    self.start("正在检查更新…", check);
                }
            }
            Stage::Installing => {}
            Stage::Busy(msg) => {
                ui.label(*msg);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
            Stage::Available(r) => {
                if ui
                    .button(format!(
                        "下载 {} 并校验（{:.1} MB）",
                        r.tag,
                        r.size as f64 / 1048576.
                    ))
                    .clicked()
                {
                    let release = r.clone();
                    self.start("正在下载并校验安装包…", move || {
                        download(release)
                    });
                }
            }
            Stage::Ready(r, path) => {
                ui.label(format!(
                    "{} 已通过 SHA-256 校验。安装会退出远联并打开系统安装向导。",
                    r.tag
                ));
                if busy {
                    ui.label("请先结束远程会话并关闭连接窗口。");
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("退出并安装更新"))
                    .clicked()
                {
                    match launch(r, path) {
                        Ok(()) => {
                            self.stage = Stage::Installing;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => self.stage = Stage::Error(e.to_string()),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_newer_exact_platform_installers_with_digest() {
        let mut v = serde_json::json!({"tag_name":"v0.9.9"});
        assert!(select(&v).unwrap().is_none());
        for bad in ["v9.0.0-beta", "v1.2.3/other", "9.1.0", "v1.02.3"] {
            v["tag_name"] = bad.into();
            assert!(select(&v).is_err());
        }
        v["tag_name"] = "v99.1.2".into();
        let name = if cfg!(windows) {
            "YuanLian-Setup-99.1.2-x64.exe"
        } else {
            "YuanLian-99.1.2-macos-universal.pkg"
        };
        v["assets"] = serde_json::json!([{"name":name,"size":3}]);
        assert!(select(&v).is_err());
        v["assets"][0]["digest"] =
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into();
        let r = select(&v).unwrap().unwrap();
        let file = std::env::temp_dir().join(format!("yl-update-{}", rand::random::<u64>()));
        std::fs::write(&file, "abc").unwrap();
        verify(&r, &file).unwrap();
        std::fs::write(&file, "abd").unwrap();
        assert!(verify(&r, &file).is_err());
        std::fs::remove_file(file).unwrap();
    }
    #[test]
    #[ignore = "requires a GitHub CLI login with repository access"]
    fn private_release_check() {
        check().unwrap();
    }
}
