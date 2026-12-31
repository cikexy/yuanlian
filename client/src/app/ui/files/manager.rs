use super::*;
use super::{
    actions::Dialog,
    pane::{Pane, Place},
    queue::Job,
};
use fsx::{Access, Batch, Client, Direction, Location};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use tokio::runtime::Handle;

pub(super) struct Manager {
    pub client: Client,
    pub rt: Handle,
    pub peer: String,
    pub online: bool,
    pub panes: [Pane; 2],
    pub access: Option<Access>,
    pub local: Arc<Mutex<fsx::Local>>,
    pub jobs: Vec<Job>,
    pub dialog: Option<Dialog>,
    pub error: String,
    pub decision: Option<super::conflicts::Choice>,
    pub operation: Option<mpsc::Receiver<anyhow::Result<fsx::OpResult>>>,
    pub drag: Option<(egui::ViewportId, usize, Place, Vec<String>)>,
    pub root_path: PathBuf,
    pub shortcuts: Vec<(String, PathBuf)>,
    pub initial: Option<mpsc::Receiver<Vec<(String, PathBuf)>>>,
    pub direct: Option<bool>,
}
impl Manager {
    pub fn new(client: Client, rt: Handle, peer: String) -> Self {
        let (tx, rx) = mpsc::channel();
        rt.spawn_blocking(move || {
            let mut list = vec![];
            if let Some(user) = directories::UserDirs::new() {
                for (name, path) in [
                    ("下载", user.download_dir()),
                    ("桌面", user.desktop_dir()),
                    ("文档", user.document_dir()),
                ] {
                    if let Some(p) = path.filter(|p| p.is_dir()) {
                        list.push((name.to_string(), p.to_owned()));
                    }
                }
            }
            if list.is_empty() {
                list.push(("接收目录".into(), receive_dir()));
            }
            #[cfg(windows)]
            {
                // SAFETY: reads the system drive bitmap, no arguments or pointers.
                let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
                for i in 0..26 {
                    if drives & (1 << i) != 0 {
                        let label = format!("{}:", (b'A' + i) as char);
                        list.push((label.clone(), PathBuf::from(format!("{label}\\"))))
                    }
                }
            }
            #[cfg(unix)]
            list.push(("根目录".into(), "/".into()));
            let _ = tx.send(list);
        });
        Self {
            direct: client.direct(),
            online: true,
            client,
            rt,
            peer,
            panes: [
                Pane::new(Place::Local(PathBuf::new())),
                Pane::new(Place::Roots),
            ],
            access: None,
            local: Default::default(),
            jobs: vec![],
            dialog: None,
            error: String::new(),
            decision: None,
            operation: None,
            drag: None,
            root_path: Default::default(),
            shortcuts: vec![],
            initial: Some(rx),
        }
    }
    pub fn tick(&mut self, connected: bool) {
        if let Some(rx) = &self.initial
            && let Ok(list) = rx.try_recv()
        {
            self.root_path = list[0].1.clone();
            self.panes[0] = Pane::new(Place::Local(self.root_path.clone()));
            self.shortcuts = list;
            self.initial = None;
        }
        let current = connected.then(|| self.client.direct()).flatten();
        self.online = current.is_some() && self.client.advanced();
        if self.direct != current {
            self.direct = current;
            self.panes[1].reload(false);
            self.drag = None;
        }
        self.poll_operation();
        self.poll_jobs();
        for side in 0..2 {
            if side == 1 && !self.online || side == 0 && self.initial.is_some() {
                continue;
            }
            if side == 1 && self.access.is_some_and(|a| !a.send) && self.panes[1].at != Place::Roots
            {
                self.panes[1].receive_only();
                continue;
            }
            if let Some(a) = self.panes[side].update(
                &self.rt,
                &self.client,
                self.local.clone(),
                self.operation.is_none(),
            ) {
                self.access = a;
            }
        }
    }
    pub fn submit(&mut self, side: usize, source: Place, names: Vec<String>, dest: Place) {
        self.error.clear();
        if !self.online || names.is_empty() {
            self.error = "请选择文件并等待连接就绪".into();
            return;
        }
        let (local, remote) = if side == 0 {
            (source, dest)
        } else {
            (dest, source)
        };
        let (Place::Local(path), Place::Remote { key, alias, parts }) = (local, remote) else {
            self.error = "请先打开远端授权目录".into();
            return;
        };
        if self
            .access
            .is_some_and(|a| if side == 0 { !a.receive } else { !a.send })
        {
            self.error = "对方未允许此方向的传输".into();
            return;
        }
        if self.direct == Some(false) && self.access.is_some_and(|a| !a.relay) {
            self.error = "对方未允许经中继传输，请等待直连后重试".into();
            return;
        }
        if self.jobs.len() >= 128 {
            self.error = "任务过多，请清除已结束项".into();
            return;
        }
        let label = std::iter::once(alias)
            .chain(parts.clone())
            .collect::<Vec<_>>()
            .join("/");
        let batch = Batch {
            key: crate::session_ext::id(),
            local: path,
            remote: Location {
                root_id: Some(key),
                components: parts,
            },
            selection: names,
            direction: if side == 0 {
                Direction::Upload
            } else {
                Direction::Download
            },
        };
        match Job::submit(&self.client, batch, label) {
            Ok(job) => self.jobs.push(job),
            Err(e) => self.error = e.to_string(),
        }
    }
    fn selected(&mut self, side: usize) {
        let p = &self.panes[side];
        self.submit(
            side,
            p.at.clone(),
            p.picks.iter().cloned().collect(),
            self.panes[1 - side].at.clone(),
        );
    }
    pub fn external(&mut self, paths: Vec<PathBuf>, dest: Place) {
        let mut groups = std::collections::BTreeMap::<PathBuf, BTreeSet<String>>::new();
        for p in paths {
            let Some(parent) = p.parent().filter(|p| p.is_absolute()) else {
                self.error = "无法识别拖入路径".into();
                return;
            };
            let Some(n) = p
                .file_name()
                .and_then(|v| v.to_str())
                .filter(|n| fsx::valid_name(n))
            else {
                self.error = "拖入项名称不受支持".into();
                return;
            };
            groups
                .entry(parent.to_owned())
                .or_default()
                .insert(n.into());
        }
        for (dir, items) in groups {
            self.submit(
                0,
                Place::Local(dir),
                items.into_iter().collect(),
                dest.clone(),
            );
        }
    }
    fn hint(&self, ui: &mut Ui) {
        const HINT: &str =
            "双击打开文件夹，按 Ctrl / ⌘ 多选，按 Shift 连选。可直接拖至另一栏或目标文件夹";
        let (msg, color) = if !self.error.is_empty() {
            (self.error.clone(), DANGER)
        } else if !self.online {
            (
                "连接已断开，保留上次列表。请重新连接并核对目录".into(),
                WARN,
            )
        } else if let Some((_, s, _, items)) = &self.drag {
            (
                format!("{} 项 → {}", items.len(), self.panes[1 - *s].at.label()),
                ACCENT,
            )
        } else {
            (HINT.into(), MUTED)
        };
        ui.add(Label::new(RichText::new(&msg).size(12.).color(color)).truncate())
            .on_hover_text(msg);
    }
    pub fn draw(&mut self, ctx: &Context) {
        let modal = self.dialog.is_some() || self.decision.is_some();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(14))
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 26.;
                ui.spacing_mut().button_padding = egui::vec2(8., 5.);
                ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
                ui.horizontal(|ui| {
                    ui.label(title("文件传输", 19.));
                    ui.label(RichText::new("/").color(DIM));
                    ui.add(Label::new(RichText::new(&self.peer).color(MUTED)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (text, color) = match self.direct {
                            Some(true) => ("P2P 直连", OK),
                            Some(false) => ("加密中继 · 512 KiB/s", WARN),
                            None => ("已断开 · 列表已过期", DIM),
                        };
                        Frame::new()
                            .corner_radius(18)
                            .fill(TEXT)
                            .inner_margin(Margin::symmetric(12, 5))
                            .show(ui, |ui| {
                                ui.label(RichText::new(text).size(12.).color(CARD));
                                let (r, _) =
                                    ui.allocate_exact_size(egui::vec2(9., 10.), Sense::hover());
                                ui.painter().circle_filled(r.center(), 4., color);
                            });
                        if let Some(a) = self.access {
                            ui.label(
                                RichText::new(match (a.send, a.receive, a.manage) {
                                    (true, true, true) => "可读写及管理",
                                    (true, true, _) => "可上传与下载",
                                    (true, false, _) => "仅下载",
                                    (false, true, _) => "仅上传",
                                    _ => "未授权",
                                })
                                .size(12.)
                                .color(MUTED),
                            );
                        }
                    });
                });
                let queue_h = if self.jobs.is_empty() {
                    44.
                } else {
                    (ui.available_height() * 0.26).clamp(112., 216.)
                };
                let h = (ui.available_height() - queue_h - 48.).max(280.);
                let w = (ui.available_width() - 100.) / 2.;
                ui.horizontal_top(|ui| {
                    self.pane(ui, 0, w, h, modal);
                    ui.allocate_ui_with_layout(
                        egui::vec2(84., h),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.set_width(84.);
                            ui.add_space((h - 112.) * 0.5);
                            for (side, label) in [(0, "发送 →"), (1, "← 获取")] {
                                let p = &self.panes[side];
                                let dst = &self.panes[1 - side];
                                let active = self.online
                                    && !modal
                                    && p.usable()
                                    && dst.usable()
                                    && !p.picks.is_empty()
                                    && self
                                        .access
                                        .is_none_or(|a| if side == 0 { a.receive } else { a.send });
                                let button = ui.add_enabled(
                                    active,
                                    Button::new(RichText::new(label).color(if active {
                                        CARD
                                    } else {
                                        MUTED
                                    }))
                                    .min_size(egui::vec2(80., 46.))
                                    .fill(if active { ACCENT } else { BORDER_SOFT })
                                    .corner_radius(10),
                                );
                                mark(ui, label, button.rect);
                                if button
                                    .on_hover_text(format!(
                                        "保存到 {} · {}",
                                        if side == 0 { &self.peer } else { "本机" },
                                        dst.at.label()
                                    ))
                                    .clicked()
                                {
                                    self.selected(side)
                                }
                            }
                        },
                    );
                    self.pane(ui, 1, w, h, modal);
                });
                if ctx.input(|i| i.pointer.any_released() || !i.pointer.any_down()) {
                    self.drag = None;
                }
                ui.horizontal(|ui| {
                    self.hint(ui);
                });
                self.queue(ui, queue_h);
            });
        self.dialogs(ctx);
        ctx.request_repaint_after(Duration::from_millis(80));
    }
}

// The headless egui fixture sends pointer events to the same painted controls.
pub(super) fn mark(ui: &Ui, key: &str, rect: Rect) {
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new(("files-hit", key)), rect));
    #[cfg(not(test))]
    let _ = (ui, key, rect);
}
pub(super) fn date(n: u64) -> String {
    if n == 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp((n / 1_000_000_000) as i64, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
