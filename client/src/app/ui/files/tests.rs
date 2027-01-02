use super::*;

use super::pane::{Pane, Place};
use crate::session_ext::id;
use crate::{control, host_state::HostState};
use anyhow::{Result, ensure};
use egui::{Event, Modifiers, PointerButton};
use std::ops::{Deref, DerefMut};
use std::{fs, path::Path, sync::Arc, time::Duration};

struct Harness {
    ctx: Context,
    b: Browser,
    time: f64,
    size: egui::Vec2,
}
impl Deref for Harness {
    type Target = Manager;
    fn deref(&self) -> &Manager {
        self.b.manager.as_ref().unwrap()
    }
}
impl DerefMut for Harness {
    fn deref_mut(&mut self) -> &mut Manager {
        self.b.manager.as_mut().unwrap()
    }
}
impl Harness {
    fn new(m: Manager) -> Self {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::app::ui::configure_style(&ctx);
        Self {
            ctx,
            b: Browser {
                manager: Some(m),
                visible: true,
                ..Default::default()
            },
            time: 0.,
            size: egui::vec2(1120., 720.),
        }
    }
    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        self.input(input);
    }
    fn input(&mut self, mut input: egui::RawInput) {
        // Only the session polls a closed window. Visible windows must make
        // progress from their own draw callback without any home/session frames.
        if !self.b.visible {
            self.tick(true);
            return;
        }
        self.time += 0.03;
        input.time = Some(self.time);
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
        let _ = self.ctx.run(input, |ctx| self.b.draw_manager(ctx, true));
    }
    fn rect(&self, key: &str) -> Rect {
        self.ctx
            .data(|d| d.get_temp(Id::new(("files-hit", key))))
            .unwrap_or_else(|| panic!("missing {key}"))
    }
    fn point(&self, key: &str) -> Pos2 {
        self.rect(key).center()
    }
    fn pointer(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn click(&mut self, key: &str) {
        self.frame(vec![]);
        self.frame(vec![]);
        let pos = self.point(key);
        self.frame(vec![Event::PointerMoved(pos)]);
        self.pointer(pos, true);
        self.pointer(pos, false);
    }
    fn drag_to(&mut self, key: &str, target: &str) {
        self.frame(vec![]);
        let a = self.point(key);
        let b = self.point(target);
        self.frame(vec![Event::PointerMoved(a)]);
        self.pointer(a, true);
        self.frame(vec![Event::PointerMoved(a + egui::vec2(18., 0.))]);
        self.frame(vec![Event::PointerMoved(b)]);
        self.pointer(b, false);
    }
    async fn until(&mut self, label: &str, ok: impl Fn(&Manager) -> bool) -> Result<()> {
        for _ in 0..800 {
            self.frame(vec![]);
            if ok(self) {
                self.frame(vec![]);
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
        anyhow::bail!(
            "timeout {label}: {:?}, panes=({},{}), jobs={:?}",
            self.error,
            self.panes[0].error,
            self.panes[1].error,
            self.jobs
                .iter()
                .map(|j| &j.progress.state)
                .collect::<Vec<_>>()
        )
    }
    async fn route(&mut self, direct: bool) -> Result<()> {
        if !direct {
            self.until("relay choice", |m| {
                m.jobs.last().is_some_and(|j| j.progress.relay)
            })
            .await?;
            self.click("等待直连");
            ensure!(self.jobs.last().unwrap().waiting);
            self.click("限速中继");
        }
        Ok(())
    }
    async fn complete(&mut self, direct: bool) -> Result<()> {
        self.route(direct).await?;
        self.until("completion", |m| {
            m.jobs.last().is_some_and(|j| j.ticket.is_none())
        })
        .await?;
        let j = self.jobs.last().unwrap();
        ensure!(j.progress.state == "完成", "{:?}", j.progress);
        Ok(())
    }
}

#[test]
fn range_and_history() {
    let mut p = Pane::new(Place::Roots);
    for n in ["a", "b", "c", "d"] {
        p.entries.push(fsx::Entry {
            name: n.into(),
            entry_id: id(),
            stat: fsx::Stat {
                dir: true,
                size: 0,
                hidden: false,
                mtime: 0,
                revision: id(),
            },
        });
    }
    p.select(0, Modifiers::NONE);
    p.select(2, Modifiers::SHIFT);
    assert_eq!(p.picks.len(), 3);
    p.select(1, Modifiers::CTRL);
    assert_eq!(p.picks.len(), 2);
    let remote = p.at.child(&p.entries[0]);
    assert_eq!(
        remote.location().root_id.as_ref(),
        Some(&p.entries[0].entry_id)
    );
    p.go(remote, true);
    assert!(p.picks.is_empty());
}
#[test]
fn narrow_and_wide_layout() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (_publisher, c) = fsx::channel("fixture");
    let mut h = Harness::new(Manager::new(c, rt.handle().clone(), "测试设备".into()));
    h.initial = None;
    for size in [[900., 590.], [1120., 720.], [1550., 880.]] {
        h.size = size.into();
        h.frame(vec![]);
        h.frame(vec![]);
        assert!(h.rect("remote").right() <= size[0] && h.rect("local").bottom() <= size[1]);
        assert!(h.rect("local").right() < h.rect("发送 →").left());
        assert!(h.rect("remote").left() > h.rect("发送 →").right());
    }
}

#[test]
fn waiting_jobs_cancel_and_clear_without_a_backend() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (_publisher, c) = fsx::channel("waiting-fixture");
    let mut h = Harness::new(Manager::new(c, rt.handle().clone(), "测试设备".into()));
    h.initial = None;
    h.direct = Some(false);
    h.access = Some(fsx::Access {
        relay: false,
        ..Default::default()
    });
    let local = Place::Local(std::env::temp_dir());
    let remote = Place::Remote {
        key: id(),
        alias: "共享".into(),
        parts: vec![],
    };
    h.submit(0, local.clone(), vec!["upload.txt".into()], remote.clone());
    h.submit(1, remote, vec!["download.txt".into()], local);
    assert!(h.error.is_empty(), "{}", h.error);
    assert_eq!(h.jobs.len(), 2);
    assert!(h.jobs.iter().all(|j| j.waiting && j.ticket.is_none()));

    // No live backend: the queue must still render and allow cancellation.
    // Rows are drawn newest first, so the hit marker selects the oldest row.
    h.click("取消任务");
    assert!(!h.jobs[0].waiting && h.jobs[0].progress.state == "已取消");
    h.click("清除已结束");
    assert_eq!(h.jobs.len(), 1);
    assert!(h.jobs[0].waiting && h.jobs[0].batch.direction == fsx::Direction::Download);
    h.click("取消任务");
    h.direct = Some(true);
    h.poll_jobs();
    assert!(!h.jobs[0].waiting && h.jobs[0].ticket.is_none());
    assert_eq!(h.jobs[0].progress.state, "已取消");
}

async fn waiting_without_relay(
    h: &mut Harness,
    state: &Arc<HostState>,
    home: &Path,
    remote: &Path,
    direct: bool,
) -> Result<()> {
    let old_access = state.config_snapshot().file_access;
    state.config.lock().unwrap().file_access.relay = false;
    h.access.as_mut().unwrap().relay = false;
    let upload = "WaitingUpload.txt";
    let download = "Notes.txt";
    fs::write(home.join(upload), b"waiting upload")?;
    let downloads = home.join("WaitingDownloads");
    fs::create_dir(&downloads)?;
    let target = h.panes[1].at.clone();
    h.jobs.clear();
    for side in [0, 1] {
        // Simulate the UI observing no direct path, then let the next tick
        // observe the real fixture path. LAN/WAN exercise real file I/O;
        // the relay fixture must remain queued without sending a batch.
        h.direct = Some(false);
        let (source, names, dest) = if side == 0 {
            (
                Place::Local(home.into()),
                vec![upload.into()],
                target.clone(),
            )
        } else {
            (
                target.clone(),
                vec![download.into()],
                Place::Local(downloads.clone()),
            )
        };
        h.submit(side, source, names, dest);
        ensure!(h.error.is_empty(), "{}", h.error);
        ensure!(h.jobs.len() == 1);
        ensure!(h.jobs[0].waiting && h.jobs[0].ticket.is_none());
        ensure!(h.jobs[0].progress.state == "等待直连");
        ensure!(!remote.join(upload).exists() || side == 1);
        ensure!(!downloads.join(download).exists());
        if direct {
            h.b.visible = false;
            h.until("waiting job completes in background", |m| {
                !m.jobs[0].waiting && m.jobs[0].ticket.is_none()
            })
            .await?;
            ensure!(
                h.jobs[0].progress.state == "完成",
                "{:?}",
                h.jobs[0].progress
            );
            h.b.visible = true;
            if side == 0 {
                ensure!(fs::read(remote.join(upload))? == b"waiting upload");
            } else {
                ensure!(fs::read(downloads.join(download))? == fs::read(remote.join(download))?);
            }
        } else {
            for _ in 0..10 {
                h.frame(vec![]);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            ensure!(h.jobs[0].waiting && h.jobs[0].ticket.is_none());
            ensure!(!remote.join(upload).exists() && !downloads.join(download).exists());
            h.click("取消任务");
            ensure!(!h.jobs[0].waiting && h.jobs[0].progress.state == "已取消");
            h.click("重试");
            ensure!(h.jobs[0].waiting && h.jobs[0].ticket.is_none());
            h.click("取消任务");
        }
        h.jobs.clear();
    }
    state.config.lock().unwrap().file_access = old_access;
    h.access = Some(old_access);
    eprintln!(
        "UI waiting without relay direct={direct}: upload/download, background or cancel/retry OK"
    );
    Ok(())
}

async fn open_from_session(
    state: &Arc<HostState>,
    client: fsx::Client,
    home: &Path,
) -> Result<Manager> {
    let ctx = Context::default();
    ctx.set_embed_viewports(false);
    crate::fonts::install(&ctx);
    crate::app::ui::configure_style(&ctx);
    let session = egui::ViewportId::from_hash_of("remote-session");
    let mut ui = WindowUi::new(state.clone());
    ui.files_open = true;
    let mut input = egui::RawInput::default();
    input.viewport_id = session;
    input.viewports.entry(session).or_default();
    let show = |ui: &mut WindowUi| {
        ctx.run(input.clone(), |ctx| {
            ui.ui_files(
                ctx,
                None,
                Some((client.clone(), tokio::runtime::Handle::current())),
                true,
                "Mac mini",
            );
        })
    };
    let output = show(&mut ui);
    let files = egui::ViewportId::from_hash_of(("file-transfer", session));
    let viewport = &output.viewport_output[&files];
    ensure!(viewport.parent == session && !ui.files_open);
    for visible in [true, false] {
        ui.browser.lock().unwrap().visible = visible;
        ui.files_open = true;
        let reopened = show(&mut ui);
        let commands = &reopened.viewport_output[&files].commands;
        ensure!(
            commands
                .iter()
                .any(|c| matches!(c, ViewportCommand::Minimized(false)))
        );
        ensure!(commands.iter().any(|c| matches!(c, ViewportCommand::Focus)));
    }
    let draw = viewport.viewport_ui_cb.as_ref().unwrap();
    {
        let mut b = ui.browser.lock().unwrap();
        let m = b.manager.as_mut().unwrap();
        m.initial = None;
        m.root_path = home.to_owned();
        m.panes[0] = Pane::new(Place::Local(home.to_owned()));
    }
    // No redraw of the home or session window while the directory arrives.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut input = egui::RawInput::default();
            input.viewport_id = files;
            input.viewports.entry(files).or_default().parent = Some(session);
            input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1120., 720.)));
            let _ = ctx.run(input, |ctx| draw(ctx));
            if ui.browser.lock().unwrap().manager.as_ref().unwrap().panes[1]
                .entries
                .len()
                == 1
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(ui.browser.lock().unwrap().manager.take().unwrap())
}

pub(crate) async fn exercise(
    dir: &Path,
    state: &Arc<HostState>,
    viewer: &control::State,
    direct: bool,
) -> Result<()> {
    let key = format!("{} · 987654321", state.config_snapshot().server);
    let fp = state.history.pins()[&key].clone();
    let home = dir.join("Local");
    let remote = dir.join("Shared");
    fs::create_dir_all(home.join("Photos/Empty"))?;
    fs::create_dir_all(remote.join("Projects"))?;
    fs::write(home.join("Photos/frame.txt"), "yl-synthetic-file-body")?;
    fs::write(home.join("Report.txt"), "new")?;
    fs::write(home.join("Summary.txt"), "newer")?;
    fs::write(remote.join("Summary.txt"), "original")?;
    fs::write(remote.join("Notes.txt"), "download")?;
    fs::write(remote.join("Report.txt"), "old")?;
    state
        .history
        .set_folders(&key, &fp, vec![crate::transfer::approved_root(&remote)?])?;
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.file_access.overwrite = true;
        cfg.file_access.manage = true;
    }
    let client = viewer.lock().unwrap().file_backend.clone().unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while client.direct() != Some(direct) || !client.advanced() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await?;
    let m = open_from_session(state, client, &home).await?;
    let mut h = Harness::new(m);
    h.until("roots", |m| {
        m.panes[1].entries.len() == 1 && m.panes[0].entries.len() == 3
    })
    .await?;
    let row = format!("1/{}", h.panes[1].entries[0].name);
    h.click(&row);
    h.click(&row);
    h.until("open", |m| m.panes[1].entries.len() == 4).await?;

    h.drag_to("0/Photos", "1/Projects");
    ensure!(h.jobs.len() == 1, "upload drag: {}", h.error);
    h.route(direct).await?;
    let mut close = egui::RawInput::default();
    close
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    h.input(close);
    ensure!(!h.b.visible);
    h.until("background", |m| m.jobs[0].ticket.is_none())
        .await?;
    ensure!(
        remote.join("Projects/Photos/Empty").is_dir(),
        "{:?}",
        h.jobs[0].progress
    );
    h.b.visible = true;
    h.frame(vec![]);
    ensure!(h.jobs.len() == 1);
    h.until("refresh", |m| m.panes[1].usable()).await?;
    h.drag_to("1/Notes.txt", "0/Photos");
    ensure!(h.jobs.len() == 2, "download drag: {}", h.error);
    h.complete(direct).await?;
    ensure!(fs::read(home.join("Photos/Notes.txt"))? == b"download");
    h.until("local refresh", |m| m.panes[0].usable()).await?;
    h.click("0/Report.txt");
    let pos = h.point("0/Summary.txt");
    let modifiers = Modifiers::CTRL;
    for pressed in [true, false] {
        h.input(egui::RawInput {
            modifiers,
            events: vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ],
            ..Default::default()
        });
    }
    ensure!(h.panes[0].picks.len() == 2);
    h.click("发送 →");
    h.until("conflict", |m| m.decision.is_some()).await?;
    h.frame(vec![]);
    h.frame(vec![]);
    h.click("全部");
    h.click("跳过");
    h.complete(direct).await?;
    ensure!(
        fs::read(remote.join("Report.txt"))? == b"old"
            && fs::read(remote.join("Summary.txt"))? == b"original"
            && h.jobs.last().unwrap().progress.skipped == 2
    );
    if direct {
        h.click("0/Report.txt");
        for action in ["冲突重命名", "覆盖或合并"] {
            h.until("prepare conflict", |m| m.panes[1].usable()).await?;
            h.click("发送 →");
            h.until("conflict choices", |m| m.decision.is_some())
                .await?;
            if action == "冲突重命名" {
                h.click("新名称");
                h.frame(vec![Event::Text("renamed.txt".into())]);
            }
            h.click(action);
            h.complete(true).await?;
        }
        ensure!(
            fs::read(remote.join("Report.txt"))? == b"new"
                && fs::read(remote.join("renamed.txt"))? == b"new"
        );
        h.until("ready to manage", |m| m.panes[1].usable()).await?;
        ensure!(h.panes[1].entries.iter().any(|e| e.name == "renamed.txt"));
        h.click("1-新建文件夹");
        h.click("输入名称");
        h.frame(vec![Event::Text("newfolder".into())]);
        h.click("确定操作");
        h.until("new directory", |m| {
            m.panes[1].entries.iter().any(|e| e.name == "newfolder")
        })
        .await?;
        h.click("1/newfolder");
        h.click("1-删除");
        h.until("preview only", |m| {
            m.dialog.is_some() && m.operation.is_none()
        })
        .await?;
        ensure!(remote.join("newfolder").exists());
        h.click("取消操作");
        ensure!(remote.join("newfolder").exists());
        h.click("1-删除");
        h.until("confirm delete", |m| {
            m.dialog.is_some() && m.operation.is_none()
        })
        .await?;
        h.click("确定操作");
        h.until("empty after delete", |m| {
            m.dialog.is_none() && m.panes[1].usable()
        })
        .await?;
        ensure!(!remote.join("newfolder").exists());
    }
    let extra = dir.join("External.txt");
    fs::write(&extra, vec![23; 2 * 1024 * 1024])?;
    h.until("remote refresh", |m| m.panes[1].usable()).await?;
    // Explorer may leave a stale subfolder position or no pointer at all.
    if direct {
        h.frame(vec![Event::PointerMoved(h.point("1/Projects"))]);
    } else {
        h.frame(vec![Event::PointerGone]);
    }
    h.input(egui::RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(extra.clone()),
            ..Default::default()
        }],
        ..Default::default()
    });
    h.frame(vec![]);
    ensure!(
        h.jobs.len() == if direct { 6 } else { 4 },
        "external drag: {}",
        h.error
    );
    if !direct {
        h.until("relay cancel", |m| m.jobs.last().unwrap().progress.relay)
            .await?;
        h.click("取消任务");
        h.until("cancelled", |m| m.jobs.last().unwrap().ticket.is_none())
            .await?;
        ensure!(!remote.join("External.txt").exists());
        h.click("重试");
        h.route(false).await?;
        h.until("sender progress", |m| {
            let p = &m.jobs.last().unwrap().progress;
            p.bytes > 512 * 1024 && p.speed > 0.0
        })
        .await?;
        h.click("暂停");
        h.until("paused", |m| m.jobs.last().unwrap().ticket.is_none())
            .await?;
        ensure!(
            h.jobs.last().unwrap().progress.state == "已暂停",
            "{:?}",
            h.jobs.last().unwrap().progress
        );
        h.click("继续");
    }
    h.complete(direct).await?;
    if !direct {
        let p = &h.jobs.last().unwrap().progress;
        eprintln!("UI resumed={} new={}", p.resumed, p.bytes);
        ensure!(p.resumed > 0 && p.resumed + p.bytes == 2097152);
    }
    ensure!(!remote.join("Projects/External.txt").exists());
    ensure!(fs::read(remote.join("External.txt"))? == fs::read(extra)?);
    waiting_without_relay(&mut h, state, &home, &remote, direct).await?;
    eprintln!(
        "egui direct={direct}: double-click, drag both ways, viewport close, conflict, external drop OK"
    );
    Ok(())
}
