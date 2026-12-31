use super::manager::{date, mark};
use super::*;
use fsx::Decision;
pub(super) struct Choice {
    job: String,
    id: String,
    all: bool,
    rename: String,
}
impl Manager {
    pub fn conflicts(&mut self, ctx: &Context) {
        let Some(j) = self.jobs.iter_mut().find(|j| {
            j.ticket.is_some()
                && j.progress
                    .conflict
                    .as_ref()
                    .is_some_and(|c| j.dismissed.as_ref() != Some(&c.conflict_id))
        }) else {
            self.decision = None;
            return;
        };
        let c = j.progress.conflict.as_ref().unwrap();
        if self
            .decision
            .as_ref()
            .is_none_or(|d| d.job != j.batch.key || d.id != c.conflict_id)
        {
            self.decision = Some(Choice {
                job: j.batch.key.clone(),
                id: c.conflict_id.clone(),
                all: false,
                rename: String::new(),
            })
        }
        let d = self.decision.as_mut().unwrap();
        let up = j.target() == 1;
        let mut decision = None;
        let mut later = false;
        let modal = egui::Modal::new(Id::new(("conflict", ctx.viewport_id())))
            .frame(
                Frame::new()
                    .fill(CARD)
                    .inner_margin(20)
                    .corner_radius(13)
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.set_width(440.);
                ui.horizontal(|ui| {
                    ui.label(title("目标位置已有同名项", 17.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        later = icon_button(ui, Icon::WindowClose, 24., "稍后处理").clicked();
                    });
                });
                let path = c.components.join("/");
                let remote = format!("{} · {}/{}", self.peer, j.label, path);
                let local = format!(
                    "本机 · {} / {}",
                    super::pane::Place::Local(j.batch.local.clone()).label(),
                    path
                );
                for (role, name, stat) in [
                    ("传入", if up { &local } else { &remote }, &c.src_stat),
                    ("已有", if up { &remote } else { &local }, &c.dst_stat),
                ] {
                    ui.separator();
                    ui.label(format!("{role}    {name}"));
                    ui.label(
                        RichText::new(format!(
                            "{}    修改于 {}",
                            if stat.dir {
                                "文件夹".into()
                            } else {
                                fmt_bytes(stat.size)
                            },
                            date(stat.mtime)
                        ))
                        .color(MUTED),
                    );
                }
                ui.separator();
                let same =
                    c.src_stat.size == c.dst_stat.size && c.src_stat.mtime == c.dst_stat.mtime;
                ui.label(if same {
                    "大小和时间相同，建议跳过，内容可能不同。"
                } else if c.src_stat.dir && c.dst_stat.dir {
                    "合并文件夹后，子项冲突仍需分别处理。"
                } else {
                    "想保留两份文件，请输入新名称。"
                });
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut d.rename)
                            .hint_text("新名称")
                            .desired_width(285.),
                    );
                    mark(ui, "新名称", r.rect);
                    let b = ui.add_enabled(
                        fsx::valid_name(&d.rename) && c.components.last() != Some(&d.rename),
                        Button::new("重命名"),
                    );
                    mark(ui, "冲突重命名", b.rect);
                    if b.clicked() {
                        decision = Some(Decision::Rename(d.rename.clone()));
                        d.all = false;
                    }
                });
                let a = ui.checkbox(&mut d.all, "应用到本任务全部同类冲突");
                mark(ui, "全部", a.rect);
                ui.horizontal(|ui| {
                    let skip = small_secondary(ui, "跳过");
                    mark(ui, "跳过", skip.rect);
                    if skip.clicked() {
                        decision = Some(Decision::Skip);
                    }
                    if c.src_stat.dir == c.dst_stat.dir {
                        let dir = c.src_stat.dir;
                        let b = ui.add_enabled(
                            dir || !up || self.access.is_none_or(|a| a.overwrite),
                            Button::new(if dir { "合并文件夹" } else { "覆盖" }),
                        );
                        mark(ui, "覆盖或合并", b.rect);
                        if b.clicked() {
                            decision = Some(if dir {
                                Decision::Merge
                            } else {
                                Decision::Overwrite
                            });
                        }
                    }
                    if ui.button("稍后处理").clicked() {
                        later = true;
                    }
                });
            });
        if later || modal.should_close() {
            j.dismissed = Some(d.id.clone());
            self.decision = None;
        } else if let Some(choice) = decision
            && let Some(t) = &j.ticket
        {
            if let Err(e) = t.decide(&d.id, choice, d.all) {
                self.error = e.to_string();
            }
            j.dismissed = Some(d.id.clone());
            self.decision = None;
        }
    }
}
