//! A session-local workspace. The host owns the processes. Hiding this view
//! keeps parsing background output; only closing a live tab sends Close.
use super::*;
use crate::{
    terminal::{Client, wire::Info},
    terminal_pty::Size,
};
mod grid;
mod input;
mod restore;
mod tabs;
#[cfg(test)]
pub(crate) mod tests;
use input::Prompt;
use tabs::{Phase, Pos, Tab};
const SUBTLE: Color32 = Color32::from_rgb(153, 170, 195);
const STRIP: Color32 = Color32::from_rgb(25, 33, 47);
const BLUE: Color32 = Color32::from_rgb(119, 181, 255);
const OK: Color32 = Color32::from_rgb(62, 202, 153);

pub(crate) struct Workspace {
    pub visible: bool,
    client: Option<Client>,
    route: Option<crate::session_ext::Stop>,
    tabs: Vec<Tab>,
    active: usize,
    size: Size,
    saved: Vec<Info>,
    restore: bool,
    loading: bool,
    reveal: bool,
    prompt: Option<Prompt>,
    focused: bool,
    error: String,
    zoom: i8,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            visible: false,
            client: None,
            route: None,
            tabs: vec![],
            active: 0,
            size: Size { rows: 25, cols: 80 },
            saved: vec![],
            restore: false,
            loading: false,
            reveal: false,
            prompt: None,
            focused: false,
            error: String::new(),
            zoom: 0,
        }
    }
}
pub(super) fn system_font(ui: &Ui) -> Option<egui::FontFamily> {
    let family = egui::FontFamily::Name("terminal_mono".into());
    ui.fonts(|f| f.families().contains(&family))
        .then_some(family)
}
fn hit(r: egui::Response, _key: &str) -> egui::Response {
    #[cfg(test)]
    r.ctx
        .data_mut(|d| d.insert_temp(Id::new(("pty-hit", _key)), r.rect));
    r
}
fn action(ui: &mut Ui, label: &str, key: &str, enabled: bool) -> egui::Response {
    let enabled = enabled && ui.is_enabled();
    let primary = matches!(key, "new" | "approve");
    let (rect, r) = ui.allocate_exact_size(
        egui::vec2(
            (ui.fonts(|f| {
                f.layout_no_wrap(label.to_owned(), FontId::proportional(13.), grid::INK)
                    .size()
                    .x
            }) + 16.)
                .max(26.),
            25.,
        ),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let tint = if !enabled {
        Color32::from_rgb(108, 126, 149)
    } else if primary {
        Color32::WHITE
    } else {
        grid::INK
    };
    let bg = if !enabled {
        STRIP
    } else if primary {
        if r.hovered() {
            Color32::from_rgb(52, 133, 255)
        } else {
            ACCENT
        }
    } else if r.hovered() {
        Color32::from_rgb(54, 72, 97)
    } else {
        Color32::from_rgb(38, 49, 68)
    };
    ui.painter().rect_filled(rect, 5, bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.),
        tint,
    );
    let r = if enabled {
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        r
    };
    hit(r, key)
}
impl Workspace {
    fn strip(&mut self, ui: &mut Ui) {
        let narrow = ui.available_width() < 680.;
        let ready = self.client.is_some();
        ui.spacing_mut().item_spacing.x = 6.;
        if action(ui, "← 桌面", "desktop", true).clicked() {
            self.hide()
        }
        if action(
            ui,
            if narrow {
                "＋ 新建"
            } else {
                "＋ 新建标签"
            },
            "new",
            ready && self.tabs.len() < 8,
        )
        .clicked()
        {
            self.open_tab(None);
        }
        if action(ui, if narrow { "恢复" } else { "恢复会话" }, "list", ready).clicked() {
            self.list();
        }
        let tab_w = ((ui.available_width() - 10.) / 2.).clamp(117., 155.);
        let mut clicked = None;
        let mut close = None;
        ui.add_space(3.);
        egui::ScrollArea::horizontal()
            .id_salt("pty-tabs")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    for (i, t) in self.tabs.iter().enumerate() {
                        let selected = self.active == i && !self.restore;
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(tab_w, 30.), Sense::hover());
                        let name = Rect::from_min_max(rect.min, rect.max - egui::vec2(26., 0.));
                        let choose = hit(
                            ui.interact(name, ui.id().with(("tab", i)), Sense::click()),
                            &format!("tab{i}"),
                        );
                        if selected && self.reveal {
                            choose.scroll_to_me(None);
                            self.reveal = false;
                        }
                        if choose.clicked() {
                            clicked = Some(i)
                        }
                        let x = Rect::from_center_size(
                            rect.right_center() - egui::vec2(14., 0.),
                            Vec2::splat(21.),
                        );
                        let can_close = !matches!(t.state, Phase::Opening | Phase::Closing);
                        let del = hit(
                            ui.interact(
                                x,
                                ui.id().with(("x", i)),
                                if can_close {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                },
                            ),
                            &format!("close{i}"),
                        );
                        if del.clicked() {
                            close = Some(i)
                        }
                        let p = ui.painter_at(rect);
                        if selected || choose.hovered() {
                            p.rect_filled(
                                rect,
                                5,
                                if selected {
                                    STAGE_BG
                                } else {
                                    Color32::from_gray(55)
                                },
                            );
                        }
                        if selected {
                            p.hline(rect.x_range(), rect.bottom() - 1., Stroke::new(2_f32, BLUE));
                        }
                        p.circle_filled(
                            rect.left_center() + egui::vec2(12., 0.),
                            3.,
                            if t.unread {
                                BLUE
                            } else if t.writable() {
                                OK
                            } else {
                                SUBTLE
                            },
                        );
                        let label = if tab_w < 140. {
                            t.label.clone()
                        } else {
                            format!("{}  {}", i + 1, t.label)
                        };
                        ui.painter_at(name).text(
                            rect.left_center() + egui::vec2(22., 0.),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.),
                            if selected { Color32::WHITE } else { SUBTLE },
                        );
                        if can_close {
                            paint_icon_at(
                                &p,
                                Icon::WindowClose,
                                x.center(),
                                13.,
                                if del.hovered() {
                                    Color32::WHITE
                                } else {
                                    SUBTLE
                                },
                                None,
                            );
                            del.on_hover_text(if matches!(t.state, Phase::Lost | Phase::Ended) {
                                "移除标签"
                            } else {
                                "关闭标签并结束远程进程"
                            });
                        }
                    }
                });
            });
        if let Some(i) = clicked {
            self.select(i)
        }
        if let Some(i) = close {
            self.close_tab(i)
        }
    }
    fn footer(&mut self, ui: &mut Ui, pt: u8) {
        ui.spacing_mut().item_spacing.x = 6.;
        let path = self.client.as_ref().and_then(Client::direct);
        status_dot(ui, if path.is_some() { OK } else { SUBTLE });
        ui.label(
            RichText::new(match path {
                Some(true) => "P2P 直连",
                Some(false) => "加密中继",
                None => "终端未启用",
            })
            .color(grid::INK)
            .size(12.),
        );
        if let Some(t) = self.tabs.get_mut(self.active) {
            if ui.available_width() > 465. {
                ui.label(
                    RichText::new(format!("{} × {}", t.size.cols, t.size.rows))
                        .monospace()
                        .color(SUBTLE)
                        .size(12.),
                );
            }
            let live = t.writable() && self.prompt.is_none() && !self.restore;
            if action(ui, if t.ctrl { "Ctrl ✓" } else { "Ctrl" }, "ctrl", live).clicked() {
                t.ctrl = !t.ctrl;
            }
            if action(ui, if t.alt { "Alt ✓" } else { "Alt" }, "alt", live).clicked() {
                t.alt = !t.alt;
            }
            if action(ui, "复制", "copy", t.selection.is_some())
                .on_hover_text("Ctrl+Shift+C 复制选区，Ctrl+C 中断")
                .clicked()
            {
                t.copy(ui.ctx());
            }
            if action(ui, "粘贴", "paste", live)
                .on_hover_text("多行文本粘贴前预览")
                .clicked()
            {
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            }
            if t.parser.screen().scrollback() > 0 && action(ui, "回到底部", "end", true).clicked()
            {
                t.parser.screen_mut().set_scrollback(0);
                t.selection = None;
            }
        }
        if ui.available_width() > 105. {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if action(ui, "＋", "plus", pt < 26).clicked() {
                    self.zoom += 1;
                }
                ui.label(RichText::new(format!("{pt} pt")).color(SUBTLE).size(12.));
                if action(ui, "−", "minus", pt > 11).clicked() {
                    self.zoom -= 1;
                }
            });
        }
    }
    fn confirmation(&mut self, ui: &mut Ui) {
        let Some(prompt) = &self.prompt else { return };
        let (title, text, label) = match prompt {
            Prompt::Paste(s) => (
                "向当前终端粘贴多行文本？换行可能直接执行命令。",
                s,
                "确认粘贴",
            ),
            Prompt::Copy(s) => ("远程程序请求写入本机剪贴板", s, "允许一次"),
        };
        ui.label(RichText::new(title).size(15.).color(grid::INK));
        ui.add_space(6.);
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 50.).max(20.))
            .show(ui, |ui| {
                let mut preview = String::with_capacity(text.len());
                for c in text.chars() {
                    match c {
                        '\r' => preview.push('\n'),
                        '\n' | '\t' => preview.push(c),
                        _ if c.is_control() => preview.extend(c.escape_default()),
                        _ => preview.push(c),
                    }
                }
                ui.add(egui::Label::new(RichText::new(preview).monospace().color(SUBTLE)).wrap());
            });
        ui.add_space(8.);
        ui.horizontal(|ui| {
            if action(ui, "取消", "cancel", true).clicked() {
                self.prompt = None
            }
            if action(ui, label, "approve", true).clicked() {
                if let Some(t) = self.tabs.get_mut(self.active)
                    && t.writable()
                {
                    match self.prompt.take() {
                        Some(Prompt::Copy(s)) => ui.ctx().copy_text(s),
                        Some(Prompt::Paste(s)) => t.paste(&s),
                        _ => {}
                    }
                }
            }
        });
    }
    pub fn show(&mut self, ui: &mut Ui, enabled: bool, cfg: &Config) {
        let rect = ui.available_rect_before_wrap();
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0, STAGE_BG);
        if rect.width() < 100. || rect.height() < 100. {
            return;
        }
        let pt =
            (cfg.terminal_font_size.clamp(11, 26) as i16 + self.zoom as i16).clamp(11, 26) as u8;
        let family = if cfg.terminal_system_font {
            system_font(ui)
        } else {
            None
        }
        .unwrap_or(egui::FontFamily::Monospace);
        let font = FontId::new(pt as f32, family);
        let top = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 40.));
        let foot = Rect::from_min_max(rect.left_bottom() - egui::vec2(0., 35.), rect.max);
        let mut body = Rect::from_min_max(
            top.left_bottom() + egui::vec2(14., 10.),
            foot.right_top() - egui::vec2(14., 9.),
        );
        let (size, step) = grid::metrics(ui, body, &font);
        self.size = size;
        let before = self.tabs.get(self.active).map(|t| t.id.clone());
        let modal = self.restore || self.prompt.is_some();
        for (bar, header) in [(top, true), (foot, false)] {
            p.rect_filled(bar, 0, STRIP);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(bar.shrink2(egui::vec2(10., 0.)))
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.set_clip_rect(bar.intersect(ui.clip_rect()));
                    ui.add_enabled_ui(enabled, |ui| {
                        if header {
                            self.strip(ui)
                        } else {
                            self.footer(ui, pt)
                        }
                    });
                },
            );
        }
        if !self.visible {
            return;
        }
        let focus = enabled && self.focused && ui.ctx().input(|i| i.focused);
        let notice = if !self.error.is_empty() {
            self.error.clone()
        } else if let Some(t) = self.tabs.get(self.active) {
            match t.state {
                Phase::Opening => "正在启动终端…".into(),
                Phase::Closing => "正在关闭…".into(),
                Phase::Replay => "正在恢复输出…".into(),
                _ if !t.note.is_empty() => t.note.clone(),
                _ if t.truncated => "只恢复了最近 8 KiB 输出".into(),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        if !notice.is_empty() {
            p.text(
                body.left_top(),
                Align2::LEFT_TOP,
                notice,
                FontId::proportional(13.),
                Color32::from_rgb(255, 201, 126),
            );
            body.min.y += 23.;
            self.size = grid::metrics(ui, body, &font).0;
        }
        if self.restore || self.prompt.is_some() {
            if focus && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.reset();
                return;
            }
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_clip_rect(body.intersect(ui.clip_rect()));
                    ui.add_enabled_ui(focus, |ui| {
                        if self.restore {
                            self.restore_panel(ui)
                        } else {
                            self.confirmation(ui)
                        }
                    });
                },
            );
        } else if let Some(t) = self.tabs.get_mut(self.active) {
            if let Some(c) = &self.client
                && let Err(e) = t.fit(c, self.size)
            {
                t.lost(&e.to_string());
            }
            let r = ui.interact(body, ui.id().with("terminal-grid"), Sense::click_and_drag());
            let typing = focus && !modal && before.as_ref() == Some(&t.id);
            if typing {
                r.request_focus();
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        r.id,
                        egui::EventFilter {
                            tab: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                        },
                    )
                });
                if r.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                }
                let (ev, m) = ui.input(|i| (i.events.clone(), i.modifiers));
                if r.hovered() || t.mouse.is_some() {
                    t.pointer(&ev, body, step, m);
                }
                self.prompt = t.keyboard(ui.ctx(), &ev, m);
                if let Some(c) = &self.client
                    && let Err(e) = t.flush(c)
                {
                    t.lost(&e.to_string());
                }
            }
            t.draw_grid(ui, body, font, step, typing);
        } else {
            let center = body.center();
            paint_icon_at(
                &p,
                Icon::Terminal,
                center - egui::vec2(0., 47.),
                32.,
                BLUE,
                None,
            );
            let ready = self.client.is_some();
            p.text(
                center - egui::vec2(0., 3.),
                Align2::CENTER_CENTER,
                "远程终端",
                FontId::proportional(21.),
                grid::INK,
            );
            let hint = if ready {
                "新建标签运行命令，或恢复上次的会话"
            } else {
                "请确认双方版本支持，并在对方「设置 → 远程终端」授权后重连"
            };
            p.text(
                center + egui::vec2(0., 32.),
                Align2::CENTER_CENTER,
                hint,
                FontId::proportional(14.),
                SUBTLE,
            );
        }
    }
}
