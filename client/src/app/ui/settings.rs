use super::dashboard::{centered, fmt_bytes};
use super::*;

use eframe::egui::{
    Align, CentralPanel, ComboBox, Frame, Grid, Label, Layout, Margin, RichText,
    ScrollArea, Slider, Stroke, TextEdit, TopBottomPanel, Ui,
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
                // Sticky action bar: "保存并应用" and friends stay visible while
                // the long settings form scrolls above.
                TopBottomPanel::bottom("settings_actions")
                    .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(0, 10)))
                    .show_inside(ui, |ui| {
                        centered(ui, |ui| {
                            Frame::NONE
                                .fill(CARD)
                                .stroke(Stroke::new(1.0_f32, BORDER))
                                .corner_radius(14)
                                .inner_margin(Margin::symmetric(16, 9))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    self.ui_settings_actions(ui, cfg);
                                });
                        });
                    });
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
                                ui.add_space(gap - 8.0);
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

    fn ui_settings_card(&mut self, ui: &mut Ui, _cfg: &Config) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(10)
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

                section_header(ui, "常规");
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

                ui.add_space(6.0);
                section_header(ui, "安全与连接密码");
                ui.label(RichText::new("连接密码（可选）").size(12.5).color(MUTED));
                ui.horizontal(|ui| {
                    let field_width = (ui.available_width() - 64.0).max(180.0);
                    ui.add(
                        TextEdit::singleline(&mut self.custom_password_input)
                            .password(!self.show_custom_password)
                            .hint_text("留空 = 随机临时密码，会话结束自动更换")
                            .desired_width(field_width)
                            .char_limit(64)
                            .margin(Margin::symmetric(10, 8)),
                    );
                    let toggle = if self.show_custom_password { "隐藏" } else { "显示" };
                    if ui
                        .add(Button::new(RichText::new(toggle).size(12.0).color(ACCENT)).frame(false))
                        .clicked()
                    {
                        self.show_custom_password = !self.show_custom_password;
                    }
                });
                ui.add(
                    Label::new(
                        RichText::new("填写 4–64 个字符即可使用固定自定义密码：会话结束（含未接通的连接）和连续 5 次密码错误都不会自动更换。清空后恢复随机临时密码。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );

                ui.add_space(6.0);
                section_header(ui, "画面与显示");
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
                ui.horizontal(|ui| {
                    ui.label(RichText::new("画质预设").size(12.0).color(MUTED));
                    if ui
                        .add(Button::new(RichText::new("1080p · 60 fps").size(11.5).color(TEXT)).frame(false))
                        .clicked()
                    {
                        self.max_width = 1920;
                        self.max_fps = 60;
                        self.quality = 70;
                    }
                    if ui
                        .add(Button::new(RichText::new("4K · 120 fps").size(11.5).color(ACCENT)).frame(false))
                        .clicked()
                    {
                        self.max_width = 3840;
                        self.max_fps = 120;
                        self.quality = 82;
                    }
                    if ui
                        .add(Button::new(RichText::new("省流").size(11.5).color(TEXT)).frame(false))
                        .clicked()
                    {
                        self.max_width = 1280;
                        self.max_fps = 24;
                        self.quality = 55;
                    }
                });
                ui.spacing_mut().slider_width = (ui.available_width() * 0.52).max(160.0);
                Grid::new("agent_settings_grid")
                    .num_columns(2)
                    .spacing([14.0, 12.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("画质（JPEG）").size(12.5).color(MUTED));
                        ui.add(Slider::new(&mut self.quality, 30..=95));
                        ui.end_row();

                        ui.label(RichText::new("帧率上限").size(12.5).color(MUTED));
                        ui.add(Slider::new(&mut self.max_fps, 5..=120).suffix(" fps"));
                        ui.end_row();

                        ui.label(RichText::new("画面最大宽度").size(12.5).color(MUTED));
                        ui.add(
                            Slider::new(&mut self.max_width, 640..=3840)
                                .step_by(160.0)
                                .suffix(" px"),
                        );
                        ui.end_row();
                    });
                ui.add(
                    Label::new(
                        RichText::new("帧率上限最高 120 fps、最大宽度 3840 px（4K）；实际帧率还取决于本机 CPU/编码速度、网络带宽和显示器刷新率。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );

                ui.add_space(8.0);
                section_header(ui, "权限与确认");
                ui.checkbox(
                    &mut self.require_approval,
                    RichText::new("新连接需要人工确认").size(13.5).color(TEXT),
                );
                ui.add(
                    Label::new(
                        RichText::new("开启后，对方通过密码验证后，还需在本客户端点击「允许」；60 秒内未确认自动拒绝。")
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

                ui.add_space(8.0);
                section_header(ui, "声音与剪贴板");
                ui.checkbox(
                    &mut self.send_audio,
                    RichText::new("共享本机系统声音给控制端").size(13.5).color(TEXT),
                );
                ui.add(
                    Label::new(
                        RichText::new("把本机正在播放的声音实时转发给对方（非麦克风）。声音走独立的高优先级通道，不受画面卡顿影响；设备不支持系统回环采集时会记录日志并继续共享画面。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.sync_clipboard,
                    RichText::new("双向同步文本剪贴板").size(13.5).color(TEXT),
                );
                ui.add(
                    Label::new(
                        RichText::new("会话期间任意一方复制文本（Ctrl/Cmd+C），另一方可直接粘贴（Ctrl/Cmd+V）；仅同步纯文本，不同步图片或文件，最多 32768 个字符。")
                            .size(11.5)
                            .color(DIM),
                    )
                    .wrap(),
                );

                if crate::autostart::supported() {
                    ui.add_space(8.0);
                    section_header(ui, "系统与启动");
                    let auto_resp = ui.checkbox(
                        &mut self.autostart_enabled,
                        RichText::new("开机自动启动（登录后自动运行远联）").size(13.5).color(TEXT),
                    );
                    if auto_resp.changed() {
                        let want = self.autostart_enabled;
                        match crate::autostart::set_enabled(want) {
                            Ok(()) => {
                                self.autostart_enabled = crate::autostart::is_enabled();
                                if want {
                                    self.toast(format!("已开启开机自动启动：{}", crate::autostart::status_text()), false);
                                } else {
                                    self.toast("已取消开机自动启动并移除启动项", false);
                                }
                            }
                            Err(error) => {
                                self.autostart_enabled = crate::autostart::is_enabled();
                                self.toast(format!("设置开机自动启动失败：{error}"), true);
                            }
                        }
                    }
                    ui.add(
                        Label::new(
                            RichText::new(format!("当前状态：{}。{}", crate::autostart::status_text(), autostart_hint()))
                                .size(11.5)
                                .color(DIM),
                        )
                        .wrap(),
                    );
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(Button::new(RichText::new("填入默认选项").size(12.5).color(TEXT)).frame(false))
                        .clicked()
                    {
                        self.fill_default_options();
                        self.toast("已填入默认选项（尚未保存），点击「保存并应用」后生效", false);
                    }
                    ui.label(
                        RichText::new("恢复默认的画质/帧率/权限/声音/剪贴板设置，保留服务器地址与设备名称")
                            .size(11.0)
                            .color(DIM),
                    );
                });
            });
    }

    fn fill_default_options(&mut self) {
        let defaults = Config::default();
        self.quality = defaults.quality;
        self.max_fps = defaults.max_fps;
        self.max_width = defaults.max_width;
        self.monitor_input = defaults.monitor;
        self.allow_input = defaults.allow_input;
        self.require_approval = defaults.require_approval;
        self.send_audio = defaults.send_audio;
        self.sync_clipboard = defaults.sync_clipboard;
    }

    fn ui_settings_actions(&mut self, ui: &mut Ui, cfg: &Config) {
        ui.horizontal(|ui| {
            if ui
                .add(
                    Button::new(RichText::new("保存并应用").size(14.0).strong().color(ON_ACCENT))
                        .fill(ACCENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(10)
                        .min_size(Vec2::new(124.0, 38.0)),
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
            ui.label(
                RichText::new("修改后记得保存；自定义密码留空即使用随机临时密码")
                    .size(11.0)
                    .color(DIM),
            );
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
    }
}

fn ui_logs_card(ui: &mut Ui, rt: &Runtime, cfg: &Config, config_path: &std::path::Path) {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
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
                        "当前生效：{} · 名称「{}」· 被协助{} · 验证码{} · 声音{} · 剪贴板{} · 人工确认{} · 远程输入{}",
                        cfg.server,
                        cfg.name,
                        if cfg.allow_assistance { "允许" } else { "已关闭" },
                        if cfg.custom_password.is_some() { "自定义固定" } else { "随机临时（会话后更换）" },
                        if cfg.send_audio { "共享" } else { "关闭" },
                        if cfg.sync_clipboard { "同步" } else { "关闭" },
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

fn section_header(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).size(13.0).strong().color(ACCENT));
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(4.0);
}

fn autostart_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "通过 LaunchAgent（~/Library/LaunchAgents/io.yuanlian.desktop.plist）注册，登录后由 launchd 在后台启动，无需手动打开；关闭即注销并删除服务。移动 .app 后再次打开远联会自动更新服务路径。"
    } else if cfg!(target_os = "windows") {
        "写入当前用户的启动项（注册表 HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run，值名 YuanLian）；Windows 安装包勾选「随 Windows 启动」时也会写入同一项。程序更新或移动位置后再次打开远联会自动刷新路径。"
    } else {
        "写入当前用户的 XDG 自启动项（~/.config/autostart/io.yuanlian.desktop）；下次登录桌面时自动启动。关闭开关即删除该文件。"
    }
}
