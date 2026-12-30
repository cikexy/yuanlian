use super::dashboard::{fmt_bytes, small_primary, small_secondary};
use super::*;
use crate::transfer::{Endpoint, Entry, receive_dir};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Default)]
pub(crate) struct Browser {
    folder: PathBuf,
    remote: String,
    local_items: Vec<Entry>,
    read: Option<std::sync::mpsc::Receiver<Result<Vec<Entry>, String>>>,
    picks: [BTreeSet<String>; 2],
    filter: [String; 2],
    sort: [usize; 2],
    reverse: [bool; 2],
    error: String,
    key: u32,
    dropped: Vec<PathBuf>,
}
struct Drag(bool);
impl Browser {
    fn open(&mut self, path: PathBuf) {
        self.folder = path.clone();
        self.picks[0].clear();
        self.dropped.clear();
        self.local_items.clear();
        self.error.clear();
        self.filter[0].clear();
        let (tx, rx) = std::sync::mpsc::channel();
        self.read = Some(rx);
        std::thread::spawn(move || {
            let list = std::fs::read_dir(path)
                .map(|dir| {
                    dir.flatten()
                        .filter_map(|e| crate::transfer::entry(&e.path()).ok())
                        .take(10000)
                        .collect()
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(list);
        });
    }
    fn select_remote(&mut self, path: String) {
        self.remote = path;
        self.filter[1].clear();
        self.picks[1].clear();
    }
    fn local(&self) -> Vec<PathBuf> {
        if !self.dropped.is_empty() {
            return self.dropped.clone();
        }
        self.local_items
            .iter()
            .filter(|e| self.picks[0].contains(&e.path))
            .map(|e| e.local.clone())
            .collect()
    }
    fn pane(
        &mut self,
        ui: &mut Ui,
        side: usize,
        peer: &str,
        items: &[Entry],
        width: f32,
        height: f32,
    ) -> bool {
        let remote = side == 1;
        let mut nav = None;
        let mut up = false;
        let panel = Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(12)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(width - 26.);
                    ui.spacing_mut().item_spacing = egui::vec2(5., 6.);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(28., 28.), Sense::hover());
                        ui.painter().rect_filled(r, 7., ACCENT_SOFT);
                        paint_icon(ui, Icon::Monitor, r.center(), 18., ACCENT, None);
                        let name = if remote { peer } else { "本机" };
                        ui.add(
                            Label::new(title(name.chars().take(12).collect::<String>(), 16.))
                                .truncate(),
                        )
                        .on_hover_text(name);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.filter[side])
                                    .hint_text("搜索")
                                    .desired_width(86.)
                                    .margin(Margin::symmetric(6, 4)),
                            );
                        });
                    });
                    ui.horizontal(|ui| {
                        if remote {
                            if small_secondary(ui, "共享根目录").clicked() {
                                self.select_remote(String::new());
                            }
                            ui.label(
                                RichText::new(format!("远端 · {} 项", items.len()))
                                    .size(12.)
                                    .color(MUTED),
                            );
                        } else if let Some(user) = directories::UserDirs::new() {
                            for (name, path) in [
                                ("桌面", user.desktop_dir()),
                                ("下载", user.download_dir()),
                                ("文档", user.document_dir()),
                            ] {
                                if let Some(p) = path
                                    && ui.selectable_label(self.folder == p, name).clicked()
                                {
                                    self.open(p.into());
                                }
                            }
                            if icon_button(ui, Icon::Refresh, 22., "重新读取目录").clicked() {
                                self.open(self.folder.clone());
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("上级").clicked() {
                            up = true;
                        }
                        let path = if remote {
                            format!("共享 / {}", self.remote.replace('/', " / "))
                        } else {
                            self.folder.display().to_string()
                        };
                        ui.add(Label::new(RichText::new(&path).size(13.).color(MUTED)).truncate())
                            .on_hover_text(path);
                    });
                    ui.separator();
                    let w = ui.available_width() - 10.;
                    let time = if w >= 324. { 94. } else { 0. };
                    let name = w - time - 78.;
                    ui.horizontal(|ui| {
                        for (i, (text, size)) in [("名称", name), ("修改时间", time), ("大小", 78.)]
                            .into_iter()
                            .enumerate()
                        {
                            if size == 0. {
                                continue;
                            }
                            let arrow = if self.sort[side] != i {
                                ""
                            } else if self.reverse[side] {
                                " ↓"
                            } else {
                                " ↑"
                            };
                            if ui
                                .add_sized(
                                    [size - 5., 20.],
                                    Button::new(
                                        RichText::new(format!("{text}{arrow}"))
                                            .size(12.)
                                            .color(MUTED),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                self.reverse[side] = self.sort[side] == i && !self.reverse[side];
                                self.sort[side] = i;
                            }
                        }
                    });
                    let filter = self.filter[side].to_lowercase();
                    let source = if remote { items } else { &self.local_items };
                    let mut rows: Vec<_> = source
                        .iter()
                        .filter(|e| {
                            let (dir, file) = e.path.rsplit_once('/').unwrap_or(("", &e.path));
                            (!remote || self.remote == dir) && file.to_lowercase().contains(&filter)
                        })
                        .collect();
                    rows.sort_by(|a, b| {
                        let order = match self.sort[side] {
                            1 => a.modified.cmp(&b.modified),
                            2 => a.size.cmp(&b.size),
                            _ => a.path.cmp(&b.path),
                        };
                        b.dir.cmp(&a.dir).then(if self.reverse[side] {
                            order.reverse()
                        } else {
                            order
                        })
                    });
                    let selected = &mut self.picks[side];
                    let viewport = egui::ScrollArea::vertical()
                        .id_salt(("table", side))
                        .max_height(height)
                        .auto_shrink([false, false]);
                    if rows.is_empty() {
                        viewport.show(ui, |ui| {
                            ui.add_space(height * 0.31);
                            ui.vertical_centered(|ui| {
                                let message = if !filter.is_empty() {
                                    "没有匹配的项目"
                                } else if remote {
                                    "对方还没有共享文件"
                                } else if self.read.is_some() {
                                    "正在读取…"
                                } else {
                                    "文件夹为空"
                                };
                                ui.label(RichText::new(message).color(MUTED));
                                if remote && filter.is_empty() {
                                    ui.label(
                                        RichText::new("仅显示对方主动共享的项目")
                                            .size(12.)
                                            .color(MUTED),
                                    );
                                }
                            });
                        });
                    } else {
                        viewport.show_rows(ui, 30., rows.len(), |ui, range| {
                            for i in range {
                                let e = rows[i];
                                let (r, res) = ui.allocate_exact_size(
                                    egui::vec2(w, 30.),
                                    Sense::click_and_drag(),
                                );
                                let on = selected.contains(&e.path);
                                let painter = ui.painter();
                                if on || res.hovered() {
                                    painter.rect_filled(r, 6., if on { ACCENT_SOFT } else { BG });
                                }
                                let x = r.left();
                                let y = r.center().y;
                                let pos = |dx: f32, dy: f32| egui::pos2(x + dx, y + dy);
                                if e.dir {
                                    painter.rect_filled(
                                        Rect::from_min_max(pos(6., -7.), pos(14., 0.)),
                                        2.,
                                        ACCENT,
                                    );
                                    painter.rect_filled(
                                        Rect::from_min_max(pos(6., -5.), pos(23., 7.)),
                                        2.,
                                        ACCENT,
                                    );
                                } else {
                                    painter.rect_stroke(
                                        Rect::from_min_max(pos(8., -8.), pos(20., 8.)),
                                        2.,
                                        Stroke::new(1.4_f32, MUTED),
                                        StrokeKind::Inside,
                                    );
                                    for dy in [-2., 2.] {
                                        painter.line_segment(
                                            [pos(11., dy), pos(17., dy)],
                                            Stroke::new(1.0_f32, MUTED),
                                        );
                                    }
                                }
                                let filename = e.path.rsplit('/').next().unwrap();
                                let font = FontId::proportional(13.5);
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    filename.into(),
                                    font,
                                    if on { ACCENT } else { TEXT },
                                );
                                job.wrap.max_width = (name - 32.).max(20.);
                                job.wrap.max_rows = 1;
                                let galley = painter.layout_job(job);
                                painter.galley(pos(30., -galley.size().y / 2.), galley, TEXT);
                                if time > 0.
                                    && let Some(d) = chrono::DateTime::from_timestamp(e.modified, 0)
                                {
                                    painter.text(
                                        pos(name + time / 2., 0.),
                                        Align2::CENTER_CENTER,
                                        d.with_timezone(&chrono::Local).format("%m-%d %H:%M"),
                                        FontId::proportional(12.),
                                        MUTED,
                                    );
                                }
                                if !e.dir {
                                    painter.text(
                                        pos(w - 3., 0.),
                                        Align2::RIGHT_CENTER,
                                        fmt_bytes(e.size),
                                        FontId::proportional(12.),
                                        MUTED,
                                    );
                                }
                                if res.double_clicked() && e.dir {
                                    nav = Some((e.local.clone(), e.path.clone()));
                                } else if res.clicked() || (res.drag_started() && !on) {
                                    if !remote {
                                        self.dropped.clear();
                                    }
                                    let multi = ui.input(|i| {
                                        i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift
                                    });
                                    if !multi {
                                        selected.clear();
                                    }
                                    if multi && on {
                                        selected.remove(&e.path);
                                    } else {
                                        selected.insert(e.path.clone());
                                    }
                                }
                                res.dnd_set_drag_payload(Drag(remote));
                                res.on_hover_text(&e.path);
                            }
                        });
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(format!("{} 项     已选 {}", rows.len(), selected.len()))
                            .size(12.)
                            .color(MUTED),
                    );
                })
            });
        if up {
            if remote {
                self.select_remote(self.remote.rsplit_once('/').map_or("", |v| v.0).to_owned());
            } else if let Some(p) = self.folder.parent() {
                self.open(p.to_owned());
            }
        } else if let Some((path, name)) = nav {
            if remote {
                self.select_remote(name);
            } else {
                self.open(path);
            }
        }
        panel
            .response
            .dnd_release_payload::<Drag>()
            .is_some_and(|d| d.0 != remote)
    }
}
impl WindowUi {
    pub(super) fn ui_files(
        &mut self,
        ctx: &Context,
        endpoint: Option<&Endpoint>,
        can_send: bool,
        peer: &str,
    ) {
        let Some(files) = endpoint else {
            self.files_open = false;
            self.browser = Default::default();
            return;
        };
        let state = files.status();
        self.files_open |= state.pending.is_some();
        files.focus(self.files_open);
        if !self.files_open {
            return;
        }
        let b = &mut self.browser;
        if b.folder.as_os_str().is_empty() {
            let user = directories::UserDirs::new();
            b.open(
                user.as_ref()
                    .map(|d| d.download_dir().unwrap_or(d.home_dir()).to_owned())
                    .unwrap_or_else(receive_dir),
            );
        }
        if let Some(rx) = &b.read
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(list) => b.local_items = list,
                Err(e) => b.error = e,
            }
            b.read = None;
        }
        if state.key != b.key {
            b.key = state.key;
            b.select_remote(String::new());
        }
        let ready = files.direct();
        let enabled = ready && !state.active && can_send;
        if can_send && !state.active {
            let drops = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            if !drops.is_empty() {
                b.picks[0].clear();
                b.dropped = drops;
            }
        }
        let screen = ctx.screen_rect();
        let width = (screen.width() - 64.).clamp(650., 1030.);
        let height = (screen.height() - 430.).clamp(60., 370.);
        let mut open = true;
        egui::Window::new("文件传输")
            .id(Id::new(("files", ctx.viewport_id())))
            .title_bar(false)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .resizable(false)
            .collapsible(false)
            .frame(Frame::window(&ctx.style()).fill(BG).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().interact_size.y = 23.;
                ui.spacing_mut().item_spacing.y = 5.;
                ui.horizontal(|ui| {
                    ui.label(title("文件传输", 19.));
                    ui.label(
                        RichText::new(format!(
                            "  /  {}",
                            peer.chars().take(22).collect::<String>()
                        ))
                        .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::WindowClose, 25., "关闭文件窗口，传输继续")
                            .clicked()
                        {
                            open = false;
                        }
                        Frame::new()
                            .fill(TEXT)
                            .corner_radius(14)
                            .inner_margin(Margin::symmetric(11, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.set_width(88.);
                                    ui.set_height(18.);
                                    let (dot, _) =
                                        ui.allocate_exact_size(egui::vec2(8., 8.), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        4.,
                                        if ready { OK } else { MUTED },
                                    );
                                    ui.label(
                                        RichText::new(if ready {
                                            "P2P 直连"
                                        } else {
                                            "等待直连"
                                        })
                                        .color(CARD)
                                        .size(12.),
                                    );
                                });
                            });
                    });
                });
                ui.add_space(9.);
                let w = (width - 96.) / 2.;
                let (mut send, mut get) = (false, false);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.;
                    get = b.pane(ui, 0, peer, &state.remote, w, height);
                    ui.vertical(|ui| {
                        ui.set_width(80.);
                        ui.add_space(height * 0.5 + 21.);
                        ui.add_enabled_ui(
                            enabled && (!b.picks[0].is_empty() || !b.dropped.is_empty()),
                            |ui| {
                                send = ui
                                    .add_sized(
                                        [78., 44.],
                                        Button::new(RichText::new("发送  →").color(CARD))
                                            .fill(ACCENT)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked();
                            },
                        );
                        ui.add_space(6.);
                        ui.add_enabled_ui(enabled && !b.picks[1].is_empty(), |ui| {
                            get |= ui
                                .add_sized([78., 44.], Button::new("←  获取").fill(CARD))
                                .clicked();
                        });
                    });
                    send |= b.pane(ui, 1, peer, &state.remote, w, height);
                });
                if enabled && send && !b.local().is_empty() {
                    if files.send_many(b.local()) {
                        b.dropped.clear();
                    }
                }
                if enabled && get && !b.picks[1].is_empty() {
                    let indices = state
                        .remote
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| {
                            b.picks[1].iter().any(|s| {
                                s == &e.path
                                    || e.path
                                        .strip_prefix(s.as_str())
                                        .is_some_and(|v| v.starts_with('/'))
                            })
                        })
                        .map(|(i, _)| i)
                        .collect();
                    files.get(b.key, indices);
                }
                ui.add_space(9.);
                if let Some(id) = state.pending {
                    ui.horizontal(|ui| {
                        if small_primary(ui, "接收并保存").clicked() {
                            files.accept(id);
                        }
                        if small_secondary(ui, "拒绝").clicked() {
                            files.cancel();
                        }
                        ui.menu_button(format!("清单 · {} 项", state.incoming.len()), |ui| {
                            ui.set_max_width(430.);
                            egui::ScrollArea::vertical()
                                .max_height(220.)
                                .show(ui, |ui| {
                                    for e in state.incoming.iter() {
                                        let size = if e.dir {
                                            "文件夹".into()
                                        } else {
                                            fmt_bytes(e.size)
                                        };
                                        ui.label(format!("{}  ·  {}", e.path, size));
                                    }
                                });
                        });
                        ui.add(
                            Label::new(format!("{}  ·  {}", state.name, fmt_bytes(state.total)))
                                .truncate(),
                        )
                        .on_hover_text(&state.name);
                    });
                } else if state.active {
                    ui.horizontal(|ui| {
                        if small_secondary(ui, "暂停").clicked() {
                            files.pause();
                        }
                        if small_secondary(ui, "取消传输").clicked() {
                            files.cancel();
                        }
                        ui.add(
                            egui::ProgressBar::new(state.done as f32 / state.total.max(1) as f32)
                                .desired_width(width - 200.)
                                .show_percentage(),
                        );
                    });
                } else {
                    ui.horizontal(|ui| {
                        if enabled
                            && state.can_resume
                            && small_primary(ui, "继续发送")
                                .on_hover_text(&state.name)
                                .clicked()
                        {
                            files.resume();
                        }
                        if state.sharing > 0 {
                            if small_secondary(ui, "停止共享").clicked() {
                                files.share(vec![]);
                            }
                        } else {
                            ui.add_enabled_ui(
                                enabled && (!b.picks[0].is_empty() || !b.dropped.is_empty()),
                                |ui| {
                                    if small_secondary(ui, "共享所选")
                                        .on_hover_text("允许对方在本次连接中查看和取回所选文件")
                                        .clicked()
                                    {
                                        if files.share(b.local()) {
                                            b.dropped.clear();
                                        }
                                    }
                                },
                            );
                        }
                        let tip = if !ready {
                            "文件仅通过 P2P 传输，直连尚未建立".into()
                        } else if !b.dropped.is_empty() {
                            format!("已拖入 {} 项 · 点击发送", b.dropped.len())
                        } else if !b.error.is_empty() {
                            b.error.clone()
                        } else if state.message.is_empty() {
                            "拖入文件或文件夹，按 Ctrl / ⌘ 多选".into()
                        } else {
                            state.message.clone()
                        };
                        ui.add(Label::new(tip).truncate());
                    });
                }
                let footer = if state.active && state.pending.is_none() {
                    format!(
                        "{}   {} / {}",
                        state.message,
                        fmt_bytes(state.done),
                        fmt_bytes(state.total)
                    )
                } else {
                    format!("接收位置    {}", receive_dir().display())
                };
                ui.add(Label::new(RichText::new(&footer).size(12.).color(MUTED)).truncate())
                    .on_hover_text(footer);
            });
        if !open {
            if state.pending.is_some() {
                files.cancel();
            }
            self.files_open = false;
            files.focus(false);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
}
