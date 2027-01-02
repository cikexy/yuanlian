use super::*;
use super::{
    actions::Edit,
    manager::{date, mark},
};
use anyhow::{Result, ensure};
use fsx::{Access, Client, Entry, Local, Query, Sort};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Local(PathBuf),
    Roots,
    Remote {
        key: String,
        alias: String,
        parts: Vec<String>,
    },
}
impl Place {
    pub fn label(&self) -> String {
        match self {
            Self::Local(p) => p
                .display()
                .to_string()
                .trim_start_matches(r"\\?\")
                .to_owned(),
            Self::Roots => "授权目录".into(),
            Self::Remote { alias, parts, .. } => std::iter::once(alias.clone())
                .chain(parts.clone())
                .collect::<Vec<_>>()
                .join("/"),
        }
    }
    pub fn location(&self) -> fsx::Location {
        if let Self::Remote { key, parts, .. } = self {
            fsx::Location {
                root_id: Some(key.clone()),
                components: parts.clone(),
            }
        } else {
            Default::default()
        }
    }
    pub fn child(&self, e: &Entry) -> Self {
        match self {
            Self::Local(p) => Self::Local(p.join(&e.name)),
            Self::Roots => Self::Remote {
                key: e.entry_id.clone(),
                alias: e.name.clone(),
                parts: vec![],
            },
            Self::Remote { .. } => {
                let mut next = self.clone();
                if let Self::Remote { parts, .. } = &mut next {
                    parts.push(e.name.clone());
                }
                next
            }
        }
    }
    fn up(&self) -> Self {
        match self {
            Self::Local(p) => Self::Local(p.parent().unwrap_or(p).to_owned()),
            Self::Remote { parts, .. } if !parts.is_empty() => {
                let mut next = self.clone();
                if let Self::Remote { parts, .. } = &mut next {
                    parts.pop();
                }
                next
            }
            _ => Self::Roots,
        }
    }
}
struct Answer {
    entries: Vec<Entry>,
    next: Option<String>,
    issues: usize,
    access: Option<Option<Access>>,
    navigation: bool,
}
fn folder(name: String, key: String) -> Entry {
    Entry {
        name,
        entry_id: key,
        stat: fsx::Stat {
            dir: true,
            mtime: 0,
            hidden: false,
            size: 0,
            revision: String::new(),
        },
    }
}
async fn read(
    at: Place,
    q: Query,
    id: String,
    c: Client,
    local: Arc<Mutex<Local>>,
) -> Result<Answer> {
    let page = match at {
        Place::Roots => {
            let listing = c.listing(Default::default()).await?;
            let mut entries = vec![];
            for row in listing.entries {
                if let Some(key) = row.root_id.filter(|k| crate::session_ext::valid_id(k))
                    && fsx::valid_name(&row.name)
                {
                    let label = listing
                        .drives
                        .get(&key)
                        .filter(|s| {
                            s.len() == 2
                                && s.ends_with(':')
                                && s.as_bytes()[0].is_ascii_alphabetic()
                        })
                        .map(|s| format!("{s}  {}", row.name))
                        .unwrap_or(row.name);
                    entries.push(folder(label, key))
                }
            }
            entries.sort_by_key(|e| e.name.to_lowercase());
            return Ok(Answer {
                entries,
                next: None,
                issues: 0,
                access: Some(listing.access),
                navigation: false,
            });
        }
        Place::Remote { .. } => c.page(id, q).await?,
        Place::Local(path) => {
            return tokio::task::spawn_blocking(move || {
                ensure!(
                    path.is_absolute()
                        && !path
                            .components()
                            .any(|s| matches!(s, std::path::Component::ParentDir)),
                    "请输入完整的本机路径"
                );
                // A drive or a profile is navigation-only. Never make it a transfer root.
                if path.parent().is_none()
                    || directories::UserDirs::new()
                        .is_some_and(|u| path == u.home_dir() || u.home_dir().starts_with(&path))
                {
                    let mut entries = vec![];
                    for e in std::fs::read_dir(&path)? {
                        let e = e?;
                        ensure!(entries.len() < 50000, "目录过大");
                        if e.file_type()?.is_dir()
                            && let Ok(n) = e.file_name().into_string()
                            && fsx::valid_name(&n)
                            && !n.starts_with('.')
                            && n.to_lowercase().contains(&q.name_filter.to_lowercase())
                        {
                            entries.push(folder(n.clone(), n))
                        }
                    }
                    entries.sort_by_key(|e| e.name.to_lowercase());
                    return Ok(Answer {
                        entries,
                        next: None,
                        issues: 0,
                        access: None,
                        navigation: true,
                    });
                }
                let p = local
                    .lock()
                    .unwrap()
                    .page(&path, q)
                    .map_err(fsx::local_error)?;
                Ok(Answer {
                    entries: p.entries,
                    next: p.next_cursor,
                    issues: p.issues,
                    access: None,
                    navigation: false,
                })
            })
            .await?;
        }
    };
    Ok(Answer {
        entries: page.entries,
        next: page.next_cursor,
        issues: page.issues,
        access: None,
        navigation: false,
    })
}

pub(super) struct Pane {
    pub at: Place,
    pub entries: Vec<Entry>,
    pub picks: BTreeSet<String>,
    back: Vec<Place>,
    forward: Vec<Place>,
    anchor: Option<usize>,
    path: String,
    pub query: Query,
    deadline: Option<Instant>,
    request: Option<(String, mpsc::Receiver<Result<Answer>>)>,
    pub error: String,
    issues: usize,
    next: Option<String>,
    fetch_more: bool,
    revision: u64,
    nav_only: bool,
    pub changed: bool,
}
impl Pane {
    pub fn new(at: Place) -> Self {
        Self {
            path: at.label(),
            at,
            entries: vec![],
            picks: Default::default(),
            back: vec![],
            forward: vec![],
            anchor: None,
            query: Default::default(),
            deadline: Some(Instant::now()),
            request: None,
            error: String::new(),
            issues: 0,
            next: None,
            fetch_more: false,
            revision: 0,
            nav_only: false,
            changed: true,
        }
    }
    pub fn usable(&self) -> bool {
        self.at != Place::Roots
            && !self.nav_only
            && self.deadline.is_none()
            && self.error.is_empty()
            && (self.request.is_none() || self.fetch_more)
    }
    fn drop_destination(&self, target: Option<Place>) -> Option<Place> {
        if (target.is_none() && self.nav_only) || !self.error.is_empty() || self.deadline.is_some()
        {
            return None;
        }
        let dest = target.unwrap_or_else(|| self.at.clone());
        (dest != Place::Roots).then_some(dest)
    }
    pub fn reload(&mut self, delay: bool) {
        self.deadline = Some(Instant::now() + Duration::from_millis(if delay { 250 } else { 0 }));
        self.error.clear();
        self.next = None;
        self.fetch_more = false;
        self.changed = true;
    }
    pub fn go(&mut self, to: Place, record: bool) {
        if record && to != self.at {
            self.back.push(self.at.clone());
            if self.back.len() > 100 {
                self.back.remove(0);
            }
            self.forward.clear();
        }
        self.at = to;
        self.path = self.at.label();
        self.picks.clear();
        self.anchor = None;
        self.entries.clear();
        self.query.name_filter.clear();
        self.revision += 1;
        self.reload(false)
    }
    pub(super) fn select(&mut self, i: usize, m: egui::Modifiers) {
        let multi = m.command || m.ctrl;
        if !multi {
            self.picks.clear()
        }
        if m.shift
            && let Some(start) = self.anchor.filter(|&s| s < self.entries.len())
        {
            for e in &self.entries[start.min(i)..=start.max(i)] {
                self.picks.insert(e.name.clone());
            }
        } else {
            let name = self.entries[i].name.clone();
            if !multi || !self.picks.remove(&name) {
                self.picks.insert(name);
            }
            self.anchor = Some(i);
        }
    }
    pub fn update(
        &mut self,
        rt: &Handle,
        client: &Client,
        local: Arc<Mutex<Local>>,
        available: bool,
    ) -> Option<Option<Access>> {
        let mut access = None;
        if let Some((id, rx)) = &self.request {
            if self.changed && !matches!(self.at, Place::Local(_)) {
                let c = client.clone();
                let id = id.clone();
                rt.spawn(async move {
                    let _ = c.cancel_query(&id).await;
                });
                self.changed = false;
            }
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(_) => Err(anyhow::anyhow!("目录请求已中断")),
            };
            self.request = None;
            if self.deadline.is_none() {
                match result {
                    Ok(ans) => {
                        access = ans.access;
                        if !self.fetch_more {
                            self.entries.clear();
                            self.anchor = None;
                        }
                        self.nav_only = ans.navigation;
                        self.entries.extend(ans.entries);
                        self.issues = ans.issues;
                        self.next = ans.next;
                        if self.next.is_none() {
                            let names: BTreeSet<_> = self.entries.iter().map(|e| &e.name).collect();
                            self.picks.retain(|s| names.contains(s));
                        }
                    }
                    Err(e) => {
                        self.error = e.to_string();
                        self.picks.clear();
                    }
                }
                self.fetch_more = false;
            }
        }
        if available && (self.fetch_more || self.deadline.is_some_and(|t| Instant::now() >= t)) {
            self.changed = false;
            self.deadline = None;
            if self.query.name_filter.len() > 128 {
                self.error = "搜索内容超过 128 字节".into();
                return access;
            }
            let (tx, rx) = mpsc::channel();
            let id = crate::session_ext::id();
            self.request = Some((id.clone(), rx));
            let mut q = self.query.clone();
            q.location = self.at.location();
            q.cursor = self.next.clone();
            let c = client.clone();
            let at = self.at.clone();
            rt.spawn(async move {
                let _ = tx.send(read(at, q, id, c, local).await);
            });
        }
        access
    }
}

impl Manager {
    pub fn pane(&mut self, ui: &mut Ui, side: usize, w: f32, h: f32, modal: bool) {
        let remote = side == 1;
        let p = &mut self.panes[side];
        let peer = if remote { &self.peer[..] } else { "本机" };
        let mut nav = None;
        let mut edit = None;
        let mut target = None;
        let ctx = ui.ctx().clone();
        let active = !modal && (!remote || self.online);
        let access = self.access;
        let manage = active && p.usable() && (!remote || access.is_none_or(|a| a.manage));
        // Explorer reports a window-level drop, often without a current pointer.
        let system_drag =
            ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
        let external = remote && system_drag;
        let drag = !system_drag
            && self
                .drag
                .as_ref()
                .is_some_and(|d| d.0 == ctx.viewport_id() && d.1 != side);
        let frame =
            ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Min), |ui| {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(12)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(w - 26.);
                        ui.set_height(h - 26.);
                        ui.spacing_mut().item_spacing = egui::vec2(5., 6.);
                        ui.horizontal(|ui| {
                            let (r, _) =
                                ui.allocate_exact_size(egui::Vec2::splat(27.), Sense::hover());
                            ui.painter().rect_filled(r, 7., ACCENT_SOFT);
                            paint_icon(ui, Icon::Monitor, r.center(), 18., ACCENT, None);
                            let title_width = ui.available_width() - 144.;
                            ui.allocate_ui_with_layout(
                                egui::vec2(title_width, 26.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_width(title_width);
                                    ui.add(Label::new(title(peer, 16.)).truncate())
                                        .on_hover_text(peer);
                                },
                            );
                            if ui
                                .add_enabled(
                                    p.at != Place::Roots,
                                    egui::TextEdit::singleline(&mut p.query.name_filter)
                                        .hint_text(RichText::new("搜索此目录").color(DIM))
                                        .desired_width(122.)
                                        .margin(Margin::symmetric(7, 5)),
                                )
                                .changed()
                            {
                                p.picks.clear();
                                p.reload(true)
                            }
                        });
                        ui.horizontal(|ui| {
                            for (label, tip, ok) in [
                                ("←", "后退", !p.back.is_empty()),
                                ("→", "前进", !p.forward.is_empty()),
                                ("↑", "上级", p.at.up() != p.at),
                                ("主页", "返回主页", true),
                            ] {
                                if ui
                                    .add_enabled(
                                        ok,
                                        Button::new(label)
                                            .frame(false)
                                            .min_size(egui::vec2(20., 24.)),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    match label {
                                        "←" => {
                                            p.forward.push(p.at.clone());
                                            nav = p.back.pop().map(|x| (x, false))
                                        }
                                        "→" => {
                                            p.back.push(p.at.clone());
                                            nav = p.forward.pop().map(|x| (x, false))
                                        }
                                        "↑" => nav = Some((p.at.up(), true)),
                                        _ => {
                                            nav = Some((
                                                if remote {
                                                    Place::Roots
                                                } else {
                                                    Place::Local(self.root_path.clone())
                                                },
                                                true,
                                            ))
                                        }
                                    }
                                }
                            }
                            let address = ui.id().with(("address", side));
                            let length = ui.available_width() - 46.;
                            let focused = ui.memory(|m| m.has_focus(address));
                            if !focused && !ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                let full = p.at.label();
                                let mut shortened = full.clone();
                                if ui.fonts(|f| {
                                    f.layout_no_wrap(full, FontId::proportional(14.), TEXT)
                                        .size()
                                        .x
                                }) > length - 18.
                                {
                                    shortened = format!(
                                        "… / {}",
                                        shortened.rsplit(['/', '\\']).next().unwrap_or_default()
                                    );
                                }
                                p.path = shortened;
                            }
                            let t = ui
                                .add(
                                    egui::TextEdit::singleline(&mut p.path)
                                        .id(address)
                                        .desired_width(length)
                                        .margin(Margin::symmetric(5, 4)),
                                )
                                .on_hover_text(p.at.label());
                            if t.gained_focus() {
                                p.path = p.at.label();
                            }
                            if t.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                if remote {
                                    if p.path == "授权目录" {
                                        nav = Some((Place::Roots, true));
                                    } else if let Place::Remote { alias, key, .. } = &p.at {
                                        let mut parts = p.path.split('/');
                                        if parts.next() == Some(alias.as_str())
                                            && parts.clone().all(fsx::valid_name)
                                        {
                                            nav = Some((
                                                Place::Remote {
                                                    alias: alias.clone(),
                                                    key: key.clone(),
                                                    parts: parts.map(str::to_owned).collect(),
                                                },
                                                true,
                                            ));
                                        } else {
                                            self.error =
                                                "请从授权目录进入，路径各级用 / 分隔".into()
                                        }
                                    } else if let Some(e) =
                                        p.entries.iter().find(|e| e.name == p.path)
                                    {
                                        nav = Some((p.at.child(e), true))
                                    } else {
                                        self.error = "请输入已授权的目录名称".into();
                                    }
                                } else {
                                    nav = Some((Place::Local(p.path.clone().into()), true));
                                }
                            }

                            if icon_button(ui, Icon::Refresh, 24., "刷新").clicked() {
                                p.reload(false)
                            }
                        });
                        ui.horizontal(|ui| {
                            if !remote {
                                ui.menu_button("位置", |ui| {
                                    for (label, path) in &self.shortcuts {
                                        if ui.button(label).clicked() {
                                            nav = Some((Place::Local(path.clone()), true));
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            if remote && ui.button("授权目录").clicked() {
                                nav = Some((Place::Roots, true));
                            }
                            if ui
                                .add_enabled(
                                    p.at != Place::Roots
                                        && (!remote || access.is_some_and(|a| a.hidden)),
                                    egui::Checkbox::new(&mut p.query.show_hidden, "隐藏项"),
                                )
                                .changed()
                            {
                                p.picks.clear();
                                p.reload(false)
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 10.;
                                for (label, action, ok) in [
                                    ("删除", Edit::Delete, p.picks.len() == 1),
                                    ("重命名", Edit::Rename, p.picks.len() == 1),
                                    ("新建文件夹", Edit::Mkdir, true),
                                ] {
                                    let r = ui.add_enabled(
                                        manage && ok,
                                        Button::new(RichText::new(label).size(12.).color(
                                            if action == Edit::Delete {
                                                DANGER
                                            } else {
                                                ACCENT
                                            },
                                        ))
                                        .frame(false),
                                    );
                                    mark(ui, &format!("{side}-{label}"), r.rect);
                                    if r.clicked() {
                                        edit = Some(action)
                                    }
                                }
                            });
                        });
                        ui.separator();
                        let width = ui.available_width() - 12.;
                        let sizes = [width - 215., 53., 97., 65.];
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            for (i, label) in
                                ["名称", "类型", "修改时间", "大小"].iter().enumerate()
                            {
                                let which = [Sort::Name, Sort::Type, Sort::Modified, Sort::Size][i];
                                let selected = p.query.sort_by as usize == which as usize;
                                let arrow = if !selected {
                                    ""
                                } else if p.query.descending {
                                    " ↓"
                                } else {
                                    " ↑"
                                };
                                let (r, res) = ui
                                    .allocate_exact_size(egui::vec2(sizes[i], 18.), Sense::click());
                                let align = if i == 3 {
                                    Align2::RIGHT_CENTER
                                } else {
                                    Align2::LEFT_CENTER
                                };
                                ui.painter().text(
                                    if i == 3 {
                                        r.right_center()
                                    } else {
                                        r.left_center() + egui::vec2(5., 0.)
                                    },
                                    align,
                                    format!("{label}{arrow}"),
                                    FontId::proportional(12.),
                                    if res.hovered() || selected {
                                        ACCENT
                                    } else {
                                        MUTED
                                    },
                                );
                                if res.clicked() {
                                    p.query.descending = selected && !p.query.descending;
                                    p.query.sort_by = which;
                                    if p.at == Place::Roots {
                                        p.entries.sort_by_key(|e| e.name.to_lowercase());
                                        if p.query.descending {
                                            p.entries.reverse()
                                        }
                                    } else {
                                        p.reload(false)
                                    }
                                }
                            }
                        });
                        let height = (ui.available_height() - 32.).max(60.);
                        if p.entries.is_empty() {
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, height),
                                Layout::centered_and_justified(egui::Direction::TopDown),
                                |ui| {
                                    let msg = if remote
                                        && access.is_some_and(|a| !a.send)
                                        && p.at != Place::Roots
                                    {
                                        "此目录仅允许上传"
                                    } else if !p.error.is_empty() {
                                        p.error.as_str()
                                    } else if p.request.is_some() || p.deadline.is_some() {
                                        "正在读取目录…"
                                    } else if p.at == Place::Roots {
                                        "暂无授权目录，请在对方设置中授权文件夹"
                                    } else if !p.query.name_filter.is_empty() {
                                        "未找到匹配项"
                                    } else {
                                        "文件夹为空"
                                    };
                                    ui.label(
                                        RichText::new(msg).size(13.).color(if p.error.is_empty() {
                                            MUTED
                                        } else {
                                            DANGER
                                        }),
                                    );
                                },
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt(("items", side, p.revision))
                                .auto_shrink([false, false])
                                .max_height(height)
                                .show_rows(ui, 26., p.entries.len(), |ui, range| {
                                    if range.end == p.entries.len()
                                        && p.next.is_some()
                                        && p.request.is_none()
                                    {
                                        p.fetch_more = true;
                                    }
                                    for i in range {
                                        let (r, res) = ui.allocate_exact_size(
                                            egui::vec2(width, 26.),
                                            Sense::click_and_drag(),
                                        );
                                        let selected = p.picks.contains(&p.entries[i].name);
                                        let hover =
                                            res.contains_pointer() && drag && p.entries[i].stat.dir;
                                        if hover {
                                            target = Some(p.at.child(&p.entries[i]))
                                        }
                                        let e = &p.entries[i];
                                        mark(ui, &format!("{side}/{}", e.name), r);
                                        let painter = ui.painter();
                                        if selected || res.hovered() || hover {
                                            painter.rect_filled(
                                                r,
                                                5.,
                                                if selected || hover { ACCENT_SOFT } else { BG },
                                            );
                                        }
                                        let pos = r.left_center() + egui::vec2(5., 0.);
                                        if e.stat.dir {
                                            painter.rect_filled(
                                                Rect::from_min_size(
                                                    pos + egui::vec2(0., -7.),
                                                    egui::vec2(8., 7.),
                                                ),
                                                2.,
                                                ACCENT,
                                            );
                                            painter.rect_filled(
                                                Rect::from_min_size(
                                                    pos + egui::vec2(0., -5.),
                                                    egui::vec2(17., 12.),
                                                ),
                                                2.,
                                                ACCENT,
                                            );
                                        } else {
                                            painter.rect_stroke(
                                                Rect::from_min_size(
                                                    pos + egui::vec2(2., -7.),
                                                    egui::vec2(12., 15.),
                                                ),
                                                2.,
                                                Stroke::new(1.3_f32, MUTED),
                                                StrokeKind::Inside,
                                            );
                                            for y in [-1., 2.] {
                                                painter.line_segment(
                                                    [
                                                        pos + egui::vec2(5., y),
                                                        pos + egui::vec2(11., y),
                                                    ],
                                                    Stroke::new(1.0_f32, MUTED),
                                                );
                                            }
                                        }
                                        let kind = if e.stat.dir {
                                            "文件夹"
                                        } else {
                                            e.name.rsplit_once('.').map_or("文件", |v| v.1)
                                        };
                                        for (k, (text, x, max)) in [
                                            (e.name.as_str(), 24., sizes[0] - 30.),
                                            (kind, sizes[0], 48.),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        {
                                            let color = if k == 0 {
                                                if selected { ACCENT } else { TEXT }
                                            } else {
                                                MUTED
                                            };
                                            let mut job = egui::text::LayoutJob::simple_singleline(
                                                text.into(),
                                                FontId::proportional(if k == 0 {
                                                    13.5
                                                } else {
                                                    12.
                                                }),
                                                color,
                                            );
                                            job.wrap.max_rows = 1;
                                            job.wrap.max_width = max.max(16.);
                                            let g = painter.layout_job(job);
                                            painter.galley(
                                                pos + egui::vec2(x, -g.size().y * 0.5),
                                                g,
                                                color,
                                            );
                                        }
                                        painter.text(
                                            pos + egui::vec2(sizes[0] + sizes[1], 0.),
                                            Align2::LEFT_CENTER,
                                            date(e.stat.mtime),
                                            FontId::proportional(12.),
                                            MUTED,
                                        );
                                        painter.text(
                                            r.right_center(),
                                            Align2::RIGHT_CENTER,
                                            if e.stat.dir {
                                                "—".into()
                                            } else {
                                                fmt_bytes(e.stat.size)
                                            },
                                            FontId::proportional(12.),
                                            MUTED,
                                        );
                                        if active {
                                            if res.double_clicked() && e.stat.dir {
                                                nav = Some((p.at.child(e), true))
                                            } else if p.usable()
                                                && (res.clicked()
                                                    || res.secondary_clicked()
                                                    || (res.drag_started() && !selected))
                                            {
                                                p.select(i, ui.input(|i| i.modifiers));
                                            }
                                            if res.drag_started() && p.usable() {
                                                self.drag = Some((
                                                    ctx.viewport_id(),
                                                    side,
                                                    p.at.clone(),
                                                    p.picks.iter().cloned().collect(),
                                                ));
                                            }
                                            if manage {
                                                res.context_menu(|ui| {
                                                    for (name, op) in [
                                                        ("新建文件夹", Edit::Mkdir),
                                                        ("重命名", Edit::Rename),
                                                        ("删除", Edit::Delete),
                                                    ] {
                                                        if ui.button(name).clicked() {
                                                            edit = Some(op);
                                                            ui.close_menu();
                                                        }
                                                    }
                                                });
                                            }
                                        }
                                        res.on_hover_text(&p.entries[i].name);
                                    }
                                });
                        }
                        ui.separator();
                        let hint = if !p.error.is_empty() {
                            p.error.clone()
                        } else if p.at == Place::Roots {
                            "双击授权目录进入，或直接拖放到目录上".into()
                        } else if p.nav_only {
                            "请选择具体文件夹".into()
                        } else {
                            format!(
                                "{}{} 项    已选 {}{}{}",
                                p.entries.len(),
                                if p.next.is_some() { "+" } else { "" },
                                p.picks.len(),
                                if p.issues > 0 {
                                    format!("    {} 项不可读", p.issues)
                                } else {
                                    String::new()
                                },
                                if p.request.is_some() {
                                    "    读取中…"
                                } else {
                                    ""
                                }
                            )
                        };
                        ui.add(
                            Label::new(
                                RichText::new(&hint).size(12.).color(if p.error.is_empty() {
                                    MUTED
                                } else {
                                    DANGER
                                }),
                            )
                            .truncate(),
                        )
                        .on_hover_text(hint);
                    });
            });
        let rect = frame.response.rect;
        mark(ui, if remote { "remote" } else { "local" }, rect);
        if let Some((place, record)) = nav {
            p.go(place, record);
            return;
        }
        if let Some(op) = edit {
            self.edit(side, op);
            return;
        }
        if active
            && self.online
            && (external
                || (drag
                    && ctx.input(|i| i.pointer.latest_pos().is_some_and(|pos| rect.contains(pos)))))
        {
            let Some(dest) = p.drop_destination(target) else {
                if ctx.input(|i| i.pointer.any_released() || !i.raw.dropped_files.is_empty()) {
                    self.error = "请拖到有效的目标文件夹".into();
                }
                return;
            };
            ui.painter()
                .rect_stroke(rect, 12., Stroke::new(2.0_f32, ACCENT), StrokeKind::Inside);
            egui::show_tooltip_at_pointer(&ctx, ui.layer_id(), Id::new(("drop", side)), |ui| {
                ui.label(format!("保存到 {peer} · {}", dest.label()));
            });
            if external {
                let paths = ctx.input_mut(|i| {
                    i.raw
                        .dropped_files
                        .drain(..)
                        .filter_map(|f| f.path)
                        .collect::<Vec<_>>()
                });
                if !paths.is_empty() {
                    self.external(paths, dest);
                }
            } else if ctx.input(|i| i.pointer.any_released())
                && let Some((_, s, from, names)) = self.drag.take()
            {
                self.submit(s, from, names, dest);
            }
        }
    }
}

#[test]
fn navigation_accepts_only_a_ready_child_folder() {
    let mut p = Pane::new(Place::Local(std::env::temp_dir()));
    p.nav_only = true;
    let child = p.at.child(&folder("Downloads".into(), String::new()));
    assert!(p.drop_destination(Some(child.clone())).is_none());
    p.deadline = None;
    assert_eq!(p.drop_destination(Some(child.clone())), Some(child.clone()));
    assert!(p.drop_destination(None).is_none());
    assert!(p.drop_destination(Some(Place::Roots)).is_none());
    p.error = "读取失败".into();
    assert!(p.drop_destination(Some(child)).is_none());
}

impl Pane {
    pub fn receive_only(&mut self) {
        self.entries.clear();
        self.picks.clear();
        self.request = None;
        self.deadline = None;
        self.error.clear();
    }
}
