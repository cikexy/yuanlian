use super::dashboard::{centered, fmt_bytes};
use super::*;

use eframe::egui::{
    Align, CentralPanel, ComboBox, Frame, Grid, Label, Layout, Margin, RichText,
    ScrollArea, Slider, Stroke, TextEdit, Ui,
};

use crate::host_capture::MonitorInfo;
use crate::host_config::Config;
use crate::host_state::Runtime;

pub(super) fn monitor_label(monitor: &MonitorInfo) -> String {
    let name = if monitor.name.trim().is_empty() {
        "显示器".to_string()
    } else {
        monitor.name.trim().to_string()
    };
    let size = if monitor.width > 0 && monitor.height > 0 {
        format!(" · {}×{}", monitor.width, monitor.height)
    } else {
        String::new()
    };
    let primary = if monitor.primary { "（主屏）" } else { "" };
    format!("{}. {name}{size}{primary}", monitor.index + 1)
}

impl App {
    pub(super) fn ui_settings_tab(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        centered(ui, |ui| {
                            ui.add_space(16.0);
                            self.ui_host_alerts(ui, rt, cfg);
                            ui.add_space(2.0);

                            let gap = 18.0;
                            let left = ((ui.available_width() - gap) * 0.58).max(420.0);
                            let right = (ui.available_width() - gap - left).max(280.0);
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(left);
                                    self.ui_settings_card(ui, cfg);
                                });
                                ui.add_space(gap);
                                ui.vertical(|ui| {
                                    ui.set_width(right);
                                    ui_logs_card(ui, rt, cfg, &self.host.config_path);
                                });
                            });
                            ui.add_space(10.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "远联 YuanLian v{} · 设置保存在本机，修改中继地址或名称后本机服务会自动重连",
                                        env!("CARGO_PKG_VERSION")
                                    ))
                                    .size(11.0)
                                    .color(DIM),
                                );
                            });
                            ui.add_space(12.0);
                        });
                    });
            });
    }

    fn ui_settings_card(&mut self, ui: &mut Ui, cfg: &Config) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(18)
            .inner_margin(Margin::symmetric(22, 18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("设置").size(16.0).strong().color(TEXT));
                ui.add(
                    Label::new(
                        RichText::new("修改后点击「保存并应用」；服务器地址或设备名称变化时，本机服务会自动重连中继。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);

                ui.label(RichText::new("设备名称（对方连接后看到）").size(12.5).color(MUTED));
                ui.add(
                    TextEdit::singleline(&mut self.name_input)
                        .desired_width(f32::INFINITY)
                        .char_limit(48)
                        .margin(Margin::symmetric(10, 8)),
                );

                ui.label(RichText::new("中继服务器").size(12.5).color(MUTED));
                ui.add(
                    TextEdit::singleline(&mut self.server_input)
                        .hint_text("wss://remote.example.com")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 8)),
                );
                let server_trimmed = self.server_input.trim().to_ascii_lowercase();
                if server_trimmed.starts_with("ws://") || server_trimmed.starts_with("http://") {
                    ui.add(
                        Label::new(
                            RichText::new("当前使用未加密连接（ws://），仅建议在本机或可信网络中使用。")
                                .size(11.5)
                                .color(WARN),
                        )
                        .wrap(),
                    );
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("共享显示器").size(12.5).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(Button::new(RichText::new("刷新列表").size(11.5).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            self.refresh_monitors();
                        }
                    });
                });
                let selected_text = match self.monitor_input {
                    None => "主显示器（自动）".to_string(),
                    Some(index) => self
                        .monitors
                        .iter()
                        .find(|m| m.index == index)
                        .map(monitor_label)
                        .unwrap_or_else(|| format!("显示器 {}", index + 1)),
                };
                ComboBox::from_id_salt("agent_monitor_select")
                    .selected_text(RichText::new(selected_text).size(13.0).color(TEXT))
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.monitor_input, None, "主显示器（自动）");
                        for monitor in &self.monitors {
                            ui.selectable_value(&mut self.monitor_input, Some(monitor.index), monitor_label(monitor));
                        }
                    });
                match &self.monitors_status {
                    MonitorStatus::Loading => {
                        ui.label(RichText::new("正在检测显示器…").size(11.5).color(DIM));
                    }
                    MonitorStatus::Loaded(0) => {
                        ui.label(RichText::new("未检测到显示器，将使用主显示器（自动）").size(11.5).color(DIM));
                    }
                    MonitorStatus::Loaded(count) => {
                        ui.label(
                            RichText::new(format!("检测到 {count} 台显示器；切换后在新会话开始时生效"))
                                .size(11.5)
                                .color(DIM),
                        );
                    }
                    MonitorStatus::Error(error) => {
                        ui.add(Label::new(RichText::new(error.as_str()).size(11.5).color(WARN)).wrap());
                    }
                }

                ui.add_space(8.0);
                ui.spacing_mut().slider_width = (ui.available_width() * 0.52).max(160.0);
                Grid::new("agent_settings_grid")
                    .num_columns(2)
                    .spacing([14.0, 12.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("画质（JPEG）").size(12.5).color(MUTED));
                        ui.add(Slider::new(&mut self.quality, 30..=95));
                        ui.end_row();

                        ui.label(RichText::new("帧率上限").size(12.5).color(MUTED));
                        ui.add(Slider::new(&mut self.max_fps, 5..=30).suffix(" fps"));
                        ui.end_row();

                        ui.label(RichText::new("画面最大宽度").size(12.5).color(MUTED));
                        ui.add(
                            Slider::new(&mut self.max_width, 640..=3840)
                                .step_by(160.0)
                                .suffix(" px"),
                        );
                        ui.end_row();
                    });

                ui.add_space(10.0);
                ui.checkbox(
                    &mut self.require_approval,
                    RichText::new("新连接需要人工确认").size(13.5).color(TEXT),
                );
                ui.add(
                    Label::new(
                        RichText::new("开启后，对方通过临时密码验证后，还需在本客户端点击「允许」；60 秒内未确认自动拒绝。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.allow_input,
                    RichText::new("允许对方控制鼠标和键盘").size(13.5).color(TEXT),
                );
                ui.add(
                    Label::new(
                        RichText::new("关闭后对方只能观看画面，不能操作键鼠（仅观看模式）。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            Button::new(RichText::new("保存并应用").size(14.0).strong().color(ON_ACCENT))
                                .fill(ACCENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(10)
                                .min_size(Vec2::new(124.0, 40.0)),
                        )
                        .clicked()
                    {
                        self.save_settings();
                    }
                    ui.add_space(4.0);
                    if ui
                        .add(Button::new(RichText::new("还原当前配置").size(12.5).color(MUTED)).frame(false))
                        .clicked()
                    {
                        self.load_settings_form(cfg);
                        self.toast("已还原为当前生效的配置", false);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(Button::new(RichText::new("重新连接中继").size(12.0).color(ACCENT)).frame(false))
                            .clicked()
                        {
                            crate::host_ops::reconnect(&self.host);
                            self.toast("已触发本机重新连接中继服务器", false);
                        }
                    });
                });
            });
    }
}

fn ui_logs_card(ui: &mut Ui, rt: &Runtime, cfg: &Config, config_path: &std::path::Path) {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(18)
        .inner_margin(Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("运行日志").size(16.0).strong().color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} 条", rt.logs.len())).size(11.5).color(DIM));
                });
            });
            ui.add_space(8.0);
            if rt.logs.is_empty() {
                ui.label(RichText::new("暂无日志").size(12.5).color(DIM));
            }
            ScrollArea::vertical()
                .id_salt("host_logs")
                .max_height(340.0)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let base = rt.logs.front().map(|entry| entry.ts_ms).unwrap_or(0);
                    for entry in &rt.logs {
                        let color = match entry.level.as_str() {
                            "error" => DANGER,
                            "warn" => WARN,
                            _ => TEXT,
                        };
                        let secs = entry.ts_ms.saturating_sub(base) / 1000;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new(format!("+{:02}:{:02}", secs / 60, secs % 60))
                                    .size(11.0)
                                    .color(DIM),
                            );
                            ui.add(Label::new(RichText::new(&entry.message).size(12.5).color(color)).wrap());
                        });
                    }
                });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "当前生效：{} · 名称「{}」· 人工确认{} · 远程输入{}",
                        cfg.server,
                        cfg.name,
                        if cfg.require_approval { "开启" } else { "关闭" },
                        if cfg.allow_input { "允许" } else { "禁止" }
                    ))
                    .size(11.0)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(2.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "会话：{} 次 · 已发送 {} 帧 / {}",
                        rt.session_count,
                        rt.frames_sent,
                        fmt_bytes(rt.bytes_sent)
                    ))
                    .size(11.0)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(2.0);
            ui.add(
                Label::new(RichText::new(format!("配置文件：{}", config_path.display())).size(11.0).color(DIM))
                    .wrap(),
            );
        });
}
