use super::*;
use super::{manager::mark, pane::Place};
use fsx::{Action, OpResult, Operation};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edit {
    Mkdir,
    Rename,
    Delete,
}
pub(super) struct Dialog {
    side: usize,
    kind: Edit,
    parent: Place,
    name: String,
    revision: String,
    input: String,
    preview: Option<OpResult>,
}
impl Manager {
    pub fn edit(&mut self, side: usize, kind: Edit) {
        if self.operation.is_some() {
            return;
        }
        let p = &self.panes[side];
        let (name, revision) = if kind == Edit::Mkdir {
            Default::default()
        } else {
            let Some(e) = p.entries.iter().find(|e| p.picks.contains(&e.name)) else {
                return;
            };
            (e.name.clone(), e.stat.revision.clone())
        };
        self.dialog = Some(Dialog {
            side,
            kind,
            parent: p.at.clone(),
            input: name.clone(),
            name,
            revision,
            preview: None,
        });
        self.error.clear();
        if kind == Edit::Delete {
            self.send_op()
        }
    }
    fn send_op(&mut self) {
        let Some(d) = self.dialog.as_ref() else {
            return;
        };
        let op = Operation {
            op_id: crate::session_ext::id(),
            parent: d.parent.location(),
            action: match d.kind {
                Edit::Mkdir => Action::Mkdir {
                    new_name: d.input.clone(),
                },
                Edit::Rename => Action::Rename {
                    target: d.name.clone(),
                    new_name: d.input.clone(),
                    expected_revision: d.revision.clone(),
                },
                Edit::Delete => Action::Delete {
                    target: d.name.clone(),
                    recursive: true,
                    confirm_token: d.preview.as_ref().and_then(|r| r.confirm_token.clone()),
                },
            },
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.operation = Some(rx);
        if let Place::Local(root) = d.parent.clone() {
            let local = self.local.clone();
            self.rt.spawn_blocking(move || {
                let r = local
                    .lock()
                    .unwrap()
                    .operate(&root, op)
                    .map_err(fsx::local_error);
                let _ = tx.send(r);
            });
        } else {
            let c = self.client.clone();
            self.rt.spawn(async move {
                let _ = tx.send(c.operate(op).await);
            });
        }
    }
    pub fn poll_operation(&mut self) {
        let Some(rx) = self.operation.as_ref() else {
            return;
        };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("操作中断，请刷新")),
        };
        self.operation = None;
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        match r {
            Ok(v) if v.confirm_token.is_some() => {
                d.preview = Some(v);
                self.dialog = Some(d);
            }
            Ok(v) => {
                self.panes[d.side].reload(false);
                if v.partial {
                    self.error = format!("仅完成 {} 项，请刷新后重试", v.affected)
                }
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    pub fn dialogs(&mut self, ctx: &Context) {
        let Some(d) = &mut self.dialog else {
            self.conflicts(ctx);
            return;
        };
        let busy = self.operation.is_some();
        let mut cancel = false;
        let mut submit = false;
        let modal = egui::Modal::new(Id::new(("manage", ctx.viewport_id())))
            .frame(
                Frame::new()
                    .fill(CARD)
                    .inner_margin(20)
                    .corner_radius(13)
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.set_width(390.);
                let title_text = match d.kind {
                    Edit::Delete => "确认删除",
                    Edit::Mkdir => "新建文件夹",
                    Edit::Rename => "重命名",
                };
                ui.label(title(title_text, 17.));
                ui.label(format!(
                    "{}  ·  {} / {}",
                    if d.side == 0 { "本机" } else { &self.peer },
                    d.parent.label(),
                    d.name
                ));
                let valid = if d.kind == Edit::Delete {
                    if let Some(preview) = &d.preview {
                        ui.label(
                            RichText::new(format!(
                                "共 {} 项，{}。此操作无法撤销。",
                                preview.count,
                                fmt_bytes(preview.bytes)
                            ))
                            .color(DANGER),
                        );
                    } else {
                        ui.spinner();
                        ui.label("正在核对所选项目…");
                    }
                    d.preview.is_some()
                } else {
                    let input = ui.text_edit_singleline(&mut d.input);
                    mark(ui, "输入名称", input.rect);
                    fsx::valid_name(&d.input) && d.input != d.name
                };
                ui.horizontal(|ui| {
                    let back = ui.add_enabled(!busy, Button::new("取消"));
                    mark(ui, "取消操作", back.rect);
                    cancel = back.clicked();
                    let button = ui.add_enabled(
                        !busy && valid,
                        Button::new(RichText::new(title_text).color(CARD)).fill(
                            if d.kind == Edit::Delete {
                                DANGER
                            } else {
                                ACCENT
                            },
                        ),
                    );
                    mark(ui, "确定操作", button.rect);
                    submit = button.clicked();
                });
            });
        if !busy && (cancel || modal.should_close()) {
            self.dialog = None
        } else if submit {
            self.send_op()
        }
    }
}
