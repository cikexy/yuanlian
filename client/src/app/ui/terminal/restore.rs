use super::*;
use crate::terminal::wire::Message::*;
use std::sync::Arc;

impl Workspace {
    pub fn hide(&mut self) {
        self.visible = false;
        self.reset();
    }
    pub(super) fn reset(&mut self) {
        self.prompt = None;
        self.restore = false;
        for tab in &mut self.tabs {
            tab.reset()
        }
    }
    pub(super) fn select(&mut self, index: usize) {
        self.reset();
        self.active = index;
        self.error.clear();
        if let Some(t) = self.tabs.get_mut(index) {
            t.unread = false;
        }
        self.reveal = true;
    }
    pub(super) fn remove(&mut self, i: usize) {
        self.tabs.remove(i);
        if self.active == i {
            self.select(i.min(self.tabs.len().saturating_sub(1)));
        } else if i < self.active {
            self.active -= 1;
        }
    }
    pub(super) fn close_tab(&mut self, i: usize) {
        let tab = &mut self.tabs[i];
        match tab.state {
            Phase::Ended | Phase::Lost => self.remove(i),
            Phase::Live | Phase::Replay => {
                if let Some(c) = &self.client {
                    match c.close(&tab.id, false) {
                        Ok(()) => {
                            tab.reset();
                            tab.state = Phase::Closing;
                            self.prompt = None;
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
            }
            _ => {}
        }
    }
    pub(super) fn open_tab(&mut self, service: Option<String>) {
        let Some(c) = &self.client else { return };
        let previous = service.as_ref().and_then(|s| {
            self.tabs
                .iter()
                .position(|t| t.service.as_ref() == Some(s) && t.state == Phase::Lost)
        });
        if self.tabs.len() >= 8 && previous.is_none() {
            self.error = "最多可打开 8 个标签".into();
            return;
        }
        let offset = previous.map(|i| self.tabs[i].offset);
        match c.open(self.size, service.clone(), offset) {
            Ok(id) => {
                let i = if let Some(i) = previous {
                    let tab = &mut self.tabs[i];
                    tab.id = id;
                    tab.note.clear();
                    tab.state = Phase::Opening;
                    i
                } else {
                    self.tabs
                        .push(Tab::new(id, self.size, service, "终端".into()));
                    self.tabs.len() - 1
                };
                self.select(i);
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    pub(super) fn list(&mut self) {
        if self.restore {
            self.restore = false;
            return;
        }
        self.reset();
        self.saved.clear();
        self.error.clear();
        if let Some(c) = &self.client {
            match c.list() {
                Ok(()) => {
                    self.loading = true;
                    self.restore = true;
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
    pub fn tick(&mut self, client: Option<Client>, focused: bool) {
        let token = client.as_ref().and_then(Client::route_token);
        let changed = match (&self.route, &token) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.reset();
            self.saved.clear();
            self.error.clear();
            for t in &mut self.tabs {
                t.lost("连接已切换，请从「恢复会话」重新接入");
            }
        }
        self.route = token;
        self.client = client.filter(|_| self.route.is_some());
        if !focused && self.focused {
            self.reset();
        }
        self.focused = focused;
        let Some(c) = self.client.clone() else { return };
        while let Ok(Some(e)) = c.next("") {
            self.loading = false;
            match e.message {
                TerminalListResp {
                    persistent_sessions,
                } => {
                    self.saved = persistent_sessions.into_iter().take(8).collect();
                    self.saved
                        .sort_by_key(|s| std::cmp::Reverse(s.last_activity));
                }
                TerminalError { message, .. } => {
                    self.restore = false;
                    self.error = message;
                }
                _ => {}
            }
        }
        for i in (0..self.tabs.len()).rev() {
            let active = self.visible
                && focused
                && self.active == i
                && !self.restore
                && self.prompt.is_none();
            match self.tabs[i].pump(&c, active) {
                Ok(true) => self.remove(i),
                Ok(false) => {}
                Err(e) => self.tabs[i].lost(&e.to_string()),
            }
        }
        if self.tabs.get(self.active).is_none_or(|t| !t.writable()) {
            self.prompt = None;
        }
    }
    pub(super) fn restore_panel(&mut self, ui: &mut Ui) {
        let mut attach = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("恢复会话")
                    .strong()
                    .size(16.)
                    .color(grid::INK),
            );
            ui.label(RichText::new("断开后保留 1 小时").color(SUBTLE));
            if action(ui, "收起", "cancel", true).clicked() {
                self.restore = false;
            }
        });
        ui.add_space(10.);
        if self.loading || self.saved.is_empty() {
            ui.label(
                RichText::new(if self.loading {
                    "正在读取会话…"
                } else {
                    "没有可恢复的终端"
                })
                .color(SUBTLE),
            );
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, item) in self.saved.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    let shell: String = item
                        .shell
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(18)
                        .collect();
                    ui.label(
                        RichText::new(format!(
                            "{}   {}  ·  {} × {}",
                            shell,
                            item.service_id.chars().take(6).collect::<String>(),
                            item.cols,
                            item.rows
                        ))
                        .monospace()
                        .color(grid::INK),
                    );
                    let left = item.remaining.min(3600).div_ceil(60);
                    let status = if item.attached {
                        "使用中".into()
                    } else {
                        format!("剩余 {left} 分钟")
                    };
                    ui.label(RichText::new(status).color(SUBTLE));
                    if action(ui, "恢复", &format!("resume{i}"), !item.attached).clicked() {
                        attach = Some(item.service_id.clone());
                    }
                });
                ui.add_space(5.);
            }
        });
        if let Some(s) = attach {
            self.open_tab(Some(s));
        }
    }
}
