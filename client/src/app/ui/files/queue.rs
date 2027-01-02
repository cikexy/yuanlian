use super::manager::mark;
use super::*;
use fsx::{Batch, Client, Direction, Progress, Ticket};

pub(super) struct Job {
    pub batch: Batch,
    pub label: String,
    pub ticket: Option<Ticket>,
    pub progress: Progress,
    pub waiting: bool,
    pub approved: bool,
    pub direct: bool,
    pub dismissed: Option<String>,
}
impl Job {
    pub fn submit(c: &Client, batch: Batch, label: String, wait: bool) -> anyhow::Result<Self> {
        // Keep the selection locally until a direct path is available. The
        // backend still validates current permissions when it receives it.
        if wait {
            return Ok(Self {
                batch,
                label,
                ticket: None,
                progress: Progress {
                    state: "等待直连".into(),
                    ..Default::default()
                },
                waiting: true,
                approved: false,
                direct: false,
                dismissed: None,
            });
        }
        let t = c.submit(batch)?;
        Ok(Self {
            batch: t.spec.clone(),
            label,
            progress: t.progress(),
            ticket: Some(t),
            waiting: false,
            approved: false,
            direct: c.direct() == Some(true),
            dismissed: None,
        })
    }
    fn retry(&mut self, c: &Client, wait: bool) {
        match Self::submit(c, self.batch.clone(), self.label.clone(), wait) {
            Ok(new) => *self = new,
            Err(e) => {
                self.progress.state = e.to_string();
                self.waiting = false;
            }
        }
    }
    pub fn target(&self) -> usize {
        if self.batch.direction == Direction::Upload {
            1
        } else {
            0
        }
    }
}
impl Manager {
    pub fn poll_jobs(&mut self) {
        let wait = self.wait_for_direct();
        for j in &mut self.jobs {
            let Some(t) = &mut j.ticket else {
                if j.waiting && self.direct == Some(true) {
                    j.retry(&self.client, wait);
                }
                continue;
            };
            let r = t.poll();
            j.progress = t.progress();
            if let Some(r) = r {
                j.ticket = None;
                match r {
                    Ok(()) => self.panes[j.target()].reload(false),
                    Err(e) => {
                        j.progress.state = e.to_string();
                        if j.waiting && self.direct == Some(true) {
                            j.retry(&self.client, wait);
                        }
                    }
                }
            } else if j.waiting && self.direct == Some(true) {
                t.cancel();
            }
        }
    }
    pub fn queue(&mut self, ui: &mut Ui, h: f32) {
        let wait = self.wait_for_direct();
        Frame::new()
            .fill(CARD)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 6))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.;
                ui.spacing_mut().interact_size.y = 24.;
                ui.horizontal(|ui| {
                    ui.label(title("传输队列", 14.));
                    let running = self
                        .jobs
                        .iter()
                        .filter(|j| j.ticket.is_some() || j.waiting)
                        .count();
                    ui.label(
                        RichText::new(if self.jobs.is_empty() {
                            "暂无任务".into()
                        } else {
                            format!("{running} 项进行中 · 共 {} 项", self.jobs.len())
                        })
                        .size(12.)
                        .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clear = ui.add_enabled(
                            running < self.jobs.len(),
                            Button::new("清除已结束").frame(false),
                        );
                        mark(ui, "清除已结束", clear.rect);
                        if clear.clicked() {
                            self.jobs.retain(|j| {
                                j.ticket.is_some() || j.waiting || j.progress.state == "已暂停"
                            })
                        }
                        ui.label(
                            RichText::new("关闭文件窗口后继续传输")
                                .size(12.)
                                .color(MUTED),
                        );
                    });
                });
                if self.jobs.is_empty() {
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("tasks")
                    .max_height(h - 43.)
                    .show(ui, |ui| {
                        for j in self.jobs.iter_mut().rev() {
                            let retry = job_row(ui, j, &self.peer, self.online, &mut self.error);
                            if retry {
                                j.retry(&self.client, wait);
                            }
                        }
                    });
            });
    }
}

fn job_row(ui: &mut Ui, j: &mut Job, peer: &str, online: bool, error: &mut String) -> bool {
    let mut retry = false;
    let mut cancel_waiting = false;
    ui.push_id(j.batch.key.clone(), |ui| {
        ui.separator();
        let up = j.target() == 1;
        let p = &j.progress;
        let name = if p.current.is_empty() {
            &j.batch.selection[0]
        } else {
            &p.current
        };
        let done = p.bytes + p.resumed;
        let ratio = if p.state == "完成" {
            1.
        } else {
            done as f32 / p.total.max(1) as f32
        };
        let partial = p.state == "完成" && p.failed > 0;
        let status = if partial && p.completed == 0 {
            "未传输 · 名称错误"
        } else if partial {
            "部分完成 · 名称错误"
        } else if p.conflict.is_some() {
            "存在同名项"
        } else if p.relay {
            if j.waiting {
                "等待直连"
            } else {
                "请选择传输路径"
            }
        } else {
            &p.state
        };
        ui.horizontal(|ui| {
            let w = ui.available_width();
            let name_width = (w * 0.30).min(330.);
            let dir = if up { "发送 →" } else { "获取 ←" };
            ui.allocate_ui_with_layout(
                egui::vec2(name_width, 22.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(name_width);
                    ui.label(RichText::new(dir).color(ACCENT).size(12.));
                    ui.add(Label::new(format!("{}  /  {name}", peer)).truncate())
                        .on_hover_text(format!(
                            "{}  ↔  {} / {}",
                            j.batch.local.display(),
                            j.label,
                            name
                        ));
                },
            );
            let (r, _) = ui.allocate_exact_size(egui::vec2(w * 0.20, 20.), Sense::hover());
            let bar = Rect::from_min_size(
                r.left_center() - egui::vec2(0., 3.),
                egui::vec2(r.width() - 45., 6.),
            );
            ui.painter().rect_filled(bar, 3., BORDER);
            if ratio > 0. {
                ui.painter().rect_filled(
                    Rect::from_min_size(bar.min, egui::vec2(bar.width() * ratio.min(1.), 6.)),
                    3.,
                    ACCENT,
                );
            }
            ui.painter().text(
                r.right_center(),
                Align2::RIGHT_CENTER,
                format!("{:.0}%", 100. * ratio),
                FontId::proportional(12.),
                MUTED,
            );
            ui.add_sized(
                [w * 0.16, 22.],
                Label::new(RichText::new(status).color(
                    if j.waiting || p.relay || p.conflict.is_some() {
                        WARN
                    } else if j.ticket.is_none() && status != "完成" {
                        DANGER
                    } else {
                        MUTED
                    },
                ))
                .truncate(),
            )
            .on_hover_text(if partial { &p.name_error } else { status });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = |ui: &mut Ui, label: &str| {
                    let r = ui.small_button(label);
                    mark(ui, label, r.rect);
                    r.clicked()
                };
                if let Some(t) = &j.ticket {
                    if button(ui, "取消任务") {
                        j.waiting = false;
                        t.cancel();
                    }
                    if p.relay {
                        if button(ui, "限速中继") {
                            match t.allow_relay() {
                                Ok(()) => {
                                    j.approved = true;
                                    j.waiting = false
                                }
                                Err(e) => *error = e.to_string(),
                            }
                        }
                        if !j.waiting && button(ui, "等待直连") {
                            j.waiting = true;
                        }
                    } else if p.conflict.is_some() {
                        if button(ui, "处理冲突") {
                            j.dismissed = None;
                        }
                    } else if p.state == "传输中" && button(ui, "暂停") {
                        t.pause();
                    }
                } else if j.waiting {
                    cancel_waiting = button(ui, "取消任务");
                } else if online
                    && p.state != "完成"
                    && button(
                        ui,
                        if p.state == "已暂停" {
                            "继续"
                        } else {
                            "重试"
                        },
                    )
                {
                    retry = true
                }
            });
        });
        let route = if j.direct {
            "P2P 直连"
        } else if j.approved {
            "加密中继 · 限速 512 KiB/s"
        } else if p.relay {
            "未授权中继 · 需同意限速 512 KiB/s"
        } else {
            "未使用中继传块"
        };
        let remaining = if p.state == "完成" {
            0
        } else {
            p.total.saturating_sub(done)
        };
        let speed = if j.ticket.is_some() && p.state == "传输中" {
            p.speed as u64
        } else {
            0
        };
        let mut stats = format!(
            "已完成 {} 项 · 跳过 {} 项     {} / {}    剩余 {}    {}/s     {}",
            p.completed,
            p.skipped,
            fmt_bytes(done),
            fmt_bytes(p.total),
            fmt_bytes(remaining),
            fmt_bytes(speed),
            route
        );
        if p.failed > 0 {
            stats = format!("失败 {} 项 · {}     {stats}", p.failed, p.name_error);
        }
        ui.add(Label::new(RichText::new(&stats).color(MUTED).size(12.)).truncate())
            .on_hover_text(stats);
    });
    if cancel_waiting {
        j.waiting = false;
        j.progress.state = "已取消".into();
    }
    retry
}
