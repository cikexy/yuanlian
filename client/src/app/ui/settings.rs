use super::dashboard::{card, card_rule, centered, main_panel};
use super::*;

use eframe::egui::{
    Align, Button, ComboBox, Frame, Grid, Label, Layout, Margin, RichText, ScrollArea, Slider,
    Stroke, TextEdit, TopBottomPanel, Ui,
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

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(MUTED));
    ui.add_space(0.0);
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(12.0).color(DIM)).wrap());
}

fn settings_card(ui: &mut Ui, heading: &str, add: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        ui.label(title(heading, 20.0));
        ui.add_space(8.0);
        card_rule(ui);
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(16.0);
}

fn switch(ui: &mut Ui, on: bool) -> egui::Response {
    let (r, response) = ui.allocate_exact_size(Vec2::new(44.0, 26.0), Sense::click());
    ui.painter().rect_filled(
        r,
        r.height() / 2.0,
        if on {
            ACCENT
        } else {
            Color32::from_rgb(208, 212, 219)
        },
    );
    let knob_x = if on {
        r.right() - 13.0
    } else {
        r.left() + 13.0
    };
    ui.painter()
        .circle_filled(egui::Pos2::new(knob_x, r.center().y), 10.0, CARD);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// OpenRemote settings row: label left, switch right, optional caption below.
fn switch_row(ui: &mut Ui, value: &mut bool, label: &str, caption: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(14.0).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if switch(ui, *value).clicked() {
                *value = !*value;
                changed = true;
            }
        });
    });
    if !caption.is_empty() {
        ui.add_space(2.0);
        hint(ui, caption);
    }
    changed
}

fn preset_button(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    ui.add(
        Button::new(
            RichText::new(label)
                .size(13.0)
                .family(if selected {
                    crate::fonts::semibold_family()
                } else {
                    egui::FontFamily::Proportional
                })
                .color(if selected { ACCENT } else { TEXT }),
        )
        .fill(if selected { ACCENT_SOFT } else { CARD })
        .stroke(Stroke::new(
            0.85_f32,
            if selected { ACCENT } else { BORDER },
        ))
        .corner_radius(255)
        .min_size(Vec2::new(118.0, 34.0)),
    )
}

impl App {
    pub(super) fn ui_settings_tab(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        main_panel(ctx, |ui| {
            // Sticky footer: "保存并应用" stays visible while the settings scroll.
            TopBottomPanel::bottom("settings_actions")
                .frame(Frame::NONE.fill(MAIN_BG).inner_margin(Margin {
                    left: 32,
                    right: 32,
                    top: 12,
                    bottom: 12,
                }))
                .show_inside(ui, |ui| {
                    let line = egui::Rect::from_min_size(
                        ui.max_rect().min,
                        Vec2::new(ui.max_rect().width(), 1.0),
                    );
                    ui.painter().rect_filled(line, 0.0, BORDER_SOFT);
                    ui.add_space(12.0);
                    centered(ui, |ui| self.ui_settings_actions(ui, cfg));
                });

            ScrollArea::vertical()
                .id_salt("settings_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    centered(ui, |ui| {
                        ui.add_space(28.0);
                        self.ui_host_alerts(ui, rt, cfg);
                        self.ui_settings_cards(ui);
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "远联 v{} · 设置保存在本机，修改中继地址或名称后本机服务会自动重连",
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .size(12.0)
                                .color(DIM),
                            );
                        });
                        ui.add_space(24.0);
                    });
                });
        });
    }

    fn route_settings(&mut self, ui: &mut Ui) {
        let cfg = self.ui.host.config_snapshot();
        let online = self.ui.host.runtime.lock().unwrap().online_nodes.clone();
        let mut changed = false;
        field_label(ui, "主中继 · 分配设备 ID");
        changed |= ui
            .add(
                TextEdit::singleline(&mut self.server_input)
                    .hint_text("wss://remote.example.com")
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(12, 9)),
            )
            .changed();
        if crate::host_config::normalize_server(&self.server_input)
            .ok()
            .as_ref()
            != Some(&cfg.server)
        {
            hint(ui, "更换主中继后将重新分配设备 ID。");
        }
        let mut remove = None;
        for (i, base) in self.routes.backups.iter_mut().enumerate() {
            ui.add_space(6.);
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("备用 {}", i + 1));
                    changed |= ui
                        .add(
                            TextEdit::singleline(base)
                                .hint_text("wss://backup.example.com")
                                .desired_width((ui.available_width() - 90.).max(100.))
                                .margin(Margin::symmetric(10, 8)),
                        )
                        .changed();
                    if ui.button("移除").clicked() {
                        remove = Some(i);
                    }
                })
            });
        }
        if let Some(i) = remove {
            self.routes.backups.remove(i);
            self.routes.fixed = match self.routes.fixed {
                Some(n) if n == i + 1 => None,
                Some(n) if n > i + 1 => Some(n - 1),
                other => other,
            };
            changed = true;
        }
        ui.add_space(8.);
        let label = |node| match node {
            None => "自动选路".to_owned(),
            Some(0) => "固定主中继".into(),
            Some(i) => format!("固定备用 {i}"),
        };
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("relay-mode")
                .selected_text(label(self.routes.fixed))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.routes.fixed, None, "自动选路");
                    for i in 0..=self.routes.backups.len() {
                        ui.selectable_value(&mut self.routes.fixed, Some(i), label(Some(i)));
                    }
                });
            if ui
                .add_enabled(
                    self.routes.backups.len() < crate::routing::MAX_BACKUPS,
                    Button::new("＋ 添加备用"),
                )
                .clicked()
            {
                self.routes.backups.push(String::new());
                changed = true;
            }
            if changed {
                self.probe_samples = None;
                self.probe_rx = None;
            }
            if let Some(rx) = &self.probe_rx {
                match rx.try_recv() {
                    Ok(samples) => {
                        self.probe_samples = Some(samples);
                        self.probe_rx = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => self.probe_rx = None,
                    _ => {}
                }
            }
            let busy = self.probe_rx.is_some();
            if ui
                .add_enabled(
                    !busy,
                    Button::new(if busy { "检测中…" } else { "并发测速" }),
                )
                .clicked()
            {
                let mut routes = self.routes.clone();
                match routes.normalize(&self.server_input) {
                    Err(e) => self.ui.toast(e.to_string(), true),
                    Ok(()) => {
                        let nodes = routes.nodes(
                            &crate::host_config::normalize_server(&self.server_input).unwrap(),
                        );
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.probe_rx = Some(rx);
                        self.probe_samples = None;
                        self.rt.spawn(async move {
                            let _ = tx.send(crate::routing::race(&nodes, None, false).await);
                        });
                    }
                }
            }
        });
        if !self.routes.backups.is_empty() || self.probe_samples.is_some() {
            ui.add_space(6.);
            for i in 0..=self.routes.backups.len() {
                ui.horizontal(|ui| {
                    let name = if i == 0 {
                        "主中继".into()
                    } else {
                        format!("备用 {i}")
                    };
                    ui.label(name);
                    if cfg.allow_assistance
                        && self.server_input == cfg.server
                        && cfg.routes.backups == self.routes.backups
                    {
                        let active = online.contains(&i);
                        ui.label(
                            RichText::new(if active { "已注册" } else { "未注册" })
                                .color(if active { OK } else { DIM }),
                        );
                    }
                    if let Some(samples) = &self.probe_samples {
                        hint(
                            ui,
                            &samples
                                .iter()
                                .find(|s| s.node == i)
                                .map(|s| s.label())
                                .unwrap_or_else(|| "未响应或中继版本过旧".into()),
                        );
                    }
                });
            }
            hint(
                ui,
                "测速只检测本机到中继。连接时会检测到对方的完整线路，固定线路不自动切换。",
            );
        }
        if !self.routes.backups.is_empty() {
            hint(
                ui,
                "两端请使用同一组中继。主、备服务器需启用 v0.18 集群配置。",
            );
        }
        if self.routes.nodes(&self.server_input).iter().any(|s| {
            crate::host_config::normalize_server(s).is_ok_and(|url| url.starts_with("ws://"))
        }) {
            ui.add_space(6.0);
            hint(
                ui,
                "会话内容已强制端到端加密。ws:// 不保护注册信息和信令，建议使用 wss://。",
            );
        }
    }

    fn ui_settings_cards(&mut self, ui: &mut Ui) {
        // ------------------------------------------------------------ 常规
        settings_card(ui, "常规", |ui| {
            field_label(ui, "设备名称（对方连接后看到）");
            ui.add(
                TextEdit::singleline(&mut self.name_input)
                    .desired_width(f32::INFINITY)
                    .char_limit(48)
                    .margin(Margin::symmetric(12, 10)),
            );
            ui.add_space(12.0);
        });
        settings_card(ui, "中继与线路", |ui| {
            self.route_settings(ui);
            ui.add_space(10.);
            ui.horizontal(|ui|{
                ui.label("跨网直连 UDP 端口");
                ui.add(egui::DragValue::new(&mut self.direct.port));
                if ui.button("自动").clicked(){self.direct.port=0;}
            });
            hint(ui,"0 自动分配，指定 1024–65535 时优先使用该端口，已被占用时自动另选。");
            ui.checkbox(&mut self.direct.map,"允许通过 UPnP / NAT-PMP / PCP 申请临时 UDP 端口映射");
            hint(ui,"仅在信任的网络开启。建立跨网连接时可能将本次会话的 UDP 端口暴露到公网，退出时请求释放。");
        });

        // ------------------------------------------------- 安全与连接密码
        settings_card(ui, "安全与连接密码", |ui| {
            let fixed = self.ui.host.config_snapshot().verifier.is_some();
            field_label(ui, if fixed { "更换固定密码" } else { "连接密码（可选）" });
            ui.horizontal(|ui| {
                let field_width = (ui.available_width() - 56.0).max(180.0);
                ui.add(
                    TextEdit::singleline(&mut self.custom_password_input)
                        .password(!self.show_custom_password)
                        .hint_text(if fixed { "留空保留原密码" } else { "留空使用随机临时密码" })
                        .desired_width(field_width)
                        .char_limit(64)
                        .margin(Margin::symmetric(12, 10)),
                );
                let toggle = if self.show_custom_password { "隐藏" } else { "显示" };
                if ui
                    .add(Button::new(RichText::new(toggle).size(12.5).color(ACCENT)).frame(false))
                    .clicked()
                {
                    self.show_custom_password = !self.show_custom_password;
                }
            });
            ui.add_space(8.0);
            if fixed && self.custom_password_input.is_empty() {
                ui.checkbox(&mut self.clear_password, "保存时清除固定密码，恢复随机临时密码");
            }
            hint(ui,"固定密码为 4–64 个字符，仅保存验证信息，不能找回原文。");
            #[cfg(target_os="macos")]
            hint(ui,"使用当前 Mac 账户的本地密钥自动打开凭据，不使用钥匙串。请保护好本机登录账户。");
        });

        settings_card(ui,"连接确认与二次验证",|ui|{
            let cfg=self.ui.host.config_snapshot();
            let busy={let rt=self.ui.host.runtime.lock().unwrap();rt.connected.is_some()||rt.pending_approval.is_some()};
            if busy{
                self.access.seed=Default::default();
                self.access.verify=Default::default();
                hint(ui,"请在本机结束协助后调整授权。");
                return;
            }
            let fixed=(cfg.verifier.is_some() && !self.clear_password) || !self.custom_password_input.is_empty();
            if fixed {
                let mut choice=if self.require_approval {0}
                    else if self.unattended && self.allow_new_devices {2} else {1};
                let previous=choice;
                ui.radio_value(&mut choice,1,"已信任设备直接连接，新设备首次确认");
                ui.radio_value(&mut choice,2,"无人值守 · 验证通过直接连接（含新设备）");
                ui.radio_value(&mut choice,0,"每次都在本机确认");
                if choice!=previous {
                    self.require_approval=choice==0;
                    self.unattended=choice!=0;
                    self.allow_new_devices=choice==2;
                }
                if choice==2 {
                    hint(ui,"知道固定密码的新设备也能连接，请使用强密码。已开启的动态码仍需验证，证书变化会阻止连接。");
                }
            } else {
                ui.checkbox(&mut self.require_approval,"使用临时验证码后仍需本机确认");
                hint(ui,"如需无人值守，请先在上方设置固定密码，再选择免确认方式。");
            }
            hint(ui,"无人值守时无需在本机点击允许，麦克风和隐私遮罩保持关闭。保存设置后生效。");
            ui.add_space(8.);
            ui.collapsing(if cfg.totp{"动态码已开启 · 管理"}else{"设置动态码（TOTP）"},|ui|{
                hint(ui,"开启后，每次新连接都要输入验证器的 6 位动态码。请妥善备份绑定密钥，关闭时也需要动态码。");
                if !cfg.totp && self.access.seed.is_empty() && ui.button("生成绑定密钥").clicked(){
                    self.access.seed=zeroize::Zeroizing::new(data_encoding::BASE32_NOPAD.encode(&rand::random::<[u8;20]>()));
                }
                if cfg.totp || !self.access.seed.is_empty(){
                    if !cfg.totp{
                        ui.label("在验证器中手动添加，选择基于时间、SHA-1、30 秒。");
                        ui.monospace(self.access.seed.as_str());
                    }
                    ui.horizontal(|ui|{
                        ui.add(TextEdit::singleline(&mut *self.access.verify).password(true).char_limit(6).desired_width(100.).hint_text("动态码"));
                        if ui.button(if cfg.totp{"验证并关闭"}else{"验证并开启"}).clicked(){
                            match crate::access::enroll(&self.ui.host,&self.access.seed,&self.access.verify){
                                Ok(())=>{self.access.seed=Default::default();self.ui.toast("设置已生效，下次连接请使用新动态码",false);}
                                Err(e)=>self.ui.toast(e.to_string(),true)
                            }
                            self.access.verify=Default::default();
                        }
                        if !cfg.totp && ui.button("取消").clicked(){self.access.seed=Default::default();self.access.verify=Default::default();}
                    });
                }
            });
        });

        settings_card(ui,"设备身份",|ui|{
            ui.collapsing("本机证书与已验证设备",|ui|{
                #[cfg(target_os = "linux")]
                let identity = self.identity_display.clone();
                #[cfg(not(target_os = "linux"))]
                let identity = Some(crate::secure::local_fingerprint());
                match identity {
                    Some(Ok(fp))=>{
                        ui.label(format!("本机证书 SHA-256\n{fp}"));
                        if ui.small_button("复制本机指纹").clicked(){ui.ctx().copy_text(fp);}
                    },
                    Some(Err(e))=>{ui.label(e.to_string());}
                    None => {ui.label("正在读取设备身份…");}
                }
                #[cfg(target_os = "linux")]
                if self.identity_rx.is_none() && ui.small_button("重新检查凭据库").clicked() {
                    self.refresh_identity(ui.ctx());
                }
                hint(ui,"首次通过密码验证后记录设备证书。重装后若证书变化，请先与对方核对，再移除旧记录。");
                for (key,fp) in self.ui.host.history.pins() {
                    ui.horizontal(|ui|{
                        ui.label(&key);
                        if ui.button("移除信任").clicked(){self.ui.host.history.unpin(&key);}
                    });
                    ui.label(fp);
                }
            });
        });

        settings_card(ui, "远程终端", |ui| {
            let host = self.ui.host.clone();
            let cfg = host.config_snapshot();
            let busy = {
                let rt = host.runtime.lock().unwrap();
                rt.connected.is_some() || rt.pending_approval.is_some()
            };
            let mut enabled = cfg.terminal_enabled;
            let pins = host.history.pins();
            let mut grants = cfg.terminal_peers.clone();
            grants.retain(|key, fp| pins.get(key) == Some(fp));
            let mut changed = ui.add_enabled_ui(!busy || enabled, |ui| {
                switch_row(ui, &mut enabled, "允许指定设备打开终端", "")
            }).inner;
            hint(ui, "对方可以用你的登录身份执行命令，访问范围不受文件共享目录限制。关闭权限会结束相关终端，包括后台进程。");
            if busy { hint(ui, "协助期间只能撤销权限。请先断开，再在本机授权。"); }
            if enabled {
                if pins.is_empty() { hint(ui, "请先连接设备并核对证书，再回到此处授权。"); }
                for (key,fp) in pins {
                    let mut allowed = grants.contains_key(&key);
                    let text = format!("{}   ·   {}…",key,fp.chars().take(12).collect::<String>());
                    if ui.add_enabled(!busy || allowed, egui::Checkbox::new(&mut allowed,text))
                        .on_hover_text(&fp).changed() {
                        if allowed { grants.insert(key, fp); } else { grants.remove(&key); }
                        changed = true;
                    }
                }
            }
            if changed && let Err(err) = host_ops::terminal_policy(&host, enabled, grants) {
                self.ui.toast(err.message(),true);
            }
            for (owner,(total,detached)) in host.terminals.activity() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{owner} · {total} 个终端，后台 {detached} 个"));
                    if ui.button("全部停止").clicked() { host.terminals.revoke(Some(&owner)); }
                });
            }
            card_rule(ui);
            let mut system = cfg.terminal_system_font;
            let mut size = cfg.terminal_font_size.clamp(11,26);
            ui.horizontal_wrapped(|ui| {
                ui.label("本机终端字体");
                let available = terminal::system_font(ui).is_some();
                let a = ui.selectable_value(&mut system,false,"内置等宽").changed();
                let b = ui.add_enabled_ui(available, |ui| ui.selectable_value(&mut system,true,"系统等宽")).inner.changed();
                let r = ui.add(egui::DragValue::new(&mut size).range(11..=26).suffix(" pt"));
                if (a || b || r.changed()) && let Err(err) = host_ops::terminal_style(&host,system,size) {
                    self.ui.toast(err.message(),true);
                }
            });
        });

        settings_card(ui,"文件直通",|ui|{
            let host=self.ui.host.clone();
            let busy={let rt=host.runtime.lock().unwrap();rt.connected.is_some()||rt.pending_approval.is_some()};
            hint(ui,"仅向已验证设备开放下方指定的目录。新版文件管理器优先直连，使用中继传文件需由发送或获取文件的一方另行选择。");
            if busy {
                hint(ui,"请结束协助后在本机调整授权。");
                return;
            }
            let saved=host.config_snapshot().file_access;
            let mut access=saved;
            ui.horizontal_wrapped(|ui|{
             ui.checkbox(&mut access.send,"允许对方浏览和下载");
             ui.checkbox(&mut access.receive,"允许对方上传");
             ui.checkbox(&mut access.relay,"允许加密中继传文件");
            });
            ui.horizontal_wrapped(|ui|{
             ui.checkbox(&mut access.hidden,"允许访问隐藏项");
             ui.add_enabled_ui(access.receive&&access.send,|ui|{
              ui.checkbox(&mut access.overwrite,"允许覆盖");
              ui.checkbox(&mut access.manage,"允许新建、改名和删除");
             });
            });
            if access!=saved{
             if !access.receive||!access.send{access.manage=false;access.overwrite=false;}
             let app=host.clone();
             self.rt.spawn_blocking(move||if let Err(e)=host_ops::set_file_access(&app,access){app.log("warn",e.message());});
            }
            let pins=host.history.pins();
            if pins.is_empty(){hint(ui,"首次连接完成后，请在这里选择设备和目录。");}
            for (key,fp) in pins {
                let mut paths=host.history.folders(&key,&fp);
                egui::CollapsingHeader::new(format!("{key}  ·  已授权 {} 个目录",paths.len())).id_salt(("file-grants",&key)).show(ui,|ui|{
                    ui.label(format!("证书指纹  {fp}"));
                    let mut remove=None;
                    for (index,path) in paths.iter().enumerate(){
                        ui.horizontal(|ui|{
                            if ui.small_button("撤销").clicked(){remove=Some(index);}
                            ui.add(egui::Label::new(path.display().to_string()).truncate()).on_hover_text(path.display().to_string());
                        });
                    }
                    let input=self.access.folder_inputs.entry(key.clone()).or_default();
                    if let Some(user)=directories::UserDirs::new(){
                        ui.horizontal(|ui|{
                            for (label,path) in [("桌面",user.desktop_dir()),("下载",user.download_dir()),("文档",user.document_dir())] {
                                if let Some(p)=path && ui.small_button(label).clicked(){*input=p.display().to_string();}
                            }
                        });
                    }
                    let mut add=false;
                    ui.horizontal(|ui|{
                        ui.add(TextEdit::singleline(input).desired_width((ui.available_width()-130.).max(120.)).hint_text("输入本机文件夹的完整路径"));
                        add=ui.button("授权目录").clicked();
                    });
                    if add || remove.is_some(){
                        let save=(||->anyhow::Result<()>{
                            if let Some(i)=remove {paths.remove(i);}
                            else {
                                let new=crate::transfer::approved_root(std::path::Path::new(input.trim()))?;
                                anyhow::ensure!(!paths.iter().any(|p|p.file_name()==new.file_name()),"此设备已授权同名目录");
                                paths.push(new);
                            }
                            host.history.set_folders(&key,&fp,paths)
                        })();
                        match save {
                            Ok(())=>{input.clear();self.ui.toast("文件夹权限已保存",false);}
                            Err(e)=>self.ui.toast(e.to_string(),true),
                        }
                    }
                });
            }
        });

        // ------------------------------------------------------ 画面与显示
        settings_card(ui, "画面与显示", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("共享显示器").size(12.5).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(Button::new(RichText::new("刷新列表").size(12.5).color(ACCENT)).frame(false))
                        .clicked()
                    {
                        self.refresh_monitors();
                    }
                });
            });
            ui.add_space(2.0);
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
                .selected_text(RichText::new(selected_text).size(13.5).color(TEXT))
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
            field_label(ui, "画质预设");
            let hd = self.max_width == 1920 && self.max_fps == 60 && self.quality == 70;
            let uhd = self.max_width == 3840 && self.max_fps == 120 && self.quality == 82;
            let lite = self.max_width == 1280 && self.max_fps == 24 && self.quality == 55;
            ui.horizontal(|ui| {
                if preset_button(ui, "1080p · 60 fps", hd).clicked() {
                    self.max_width = 1920;
                    self.max_fps = 60;
                    self.quality = 70;
                }
                if preset_button(ui, "4K · 120 fps", uhd).clicked() {
                    self.max_width = 3840;
                    self.max_fps = 120;
                    self.quality = 82;
                }
                if preset_button(ui, "省流", lite).clicked() {
                    self.max_width = 1280;
                    self.max_fps = 24;
                    self.quality = 55;
                }
            });
            ui.add_space(10.0);
            ui.spacing_mut().slider_width = 250.0;
            Grid::new("agent_settings_grid")
                .num_columns(2)
                .spacing([16.0, 12.0])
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
            ui.add_space(8.0);
            hint(
                ui,
                "帧率上限最高 120 fps、最大宽度 3840 px（4K）；实际帧率还取决于本机 CPU/编码速度、网络带宽和显示器刷新率。",
            );
        });

        // --------------------------------------------------------- 权限与确认
        settings_card(ui, "权限与确认", |ui| {
            switch_row(
                ui,
                &mut self.lock_on_disconnect,
                "远程协助结束后锁定本机",
                "下次连接生效。连接中断也会触发锁屏，重新登录需使用系统凭据。Mac 需允许辅助功能和自动化。",
            );
            ui.add_space(14.);
            switch_row(
                ui,
                &mut self.allow_input,
                "允许对方控制鼠标和键盘",
                "关闭后对方只能观看画面，不能操作键鼠（仅观看模式）。",
            );
        });

        // ------------------------------------------------------ 声音与剪贴板
        settings_card(ui, "声音与剪贴板", |ui| {
            switch_row(
                ui,
                &mut self.send_audio,
                "共享本机系统声音给控制端",
                "把本机正在播放的系统声音实时转发给对方（非麦克风）。声音走独立通道，不受画面卡顿影响；采集或播放设备不可用时会在界面上给出提示，并继续共享画面。",
            );
            ui.add_space(14.0);
            switch_row(
                ui,
                &mut self.sync_clipboard,
                "双向同步文本与图片剪贴板",
                "会话期间任意一方复制文字或截图（Ctrl/Cmd+C、截图工具），另一方直接粘贴（Ctrl/Cmd+V）即可使用；文字最多 32768 个字符，图片最长边 8192 像素、最大 1677 万像素且 PNG 不超过 24 MB。",
            );
        });

        settings_card(ui, "Mac 键盘映射", |ui| {
            hint(ui, "本机或对方为 Mac 时生效。自动模式下，跨系统连接会交换 Control 和 Command。");
            hint(ui, "被本机系统截获的快捷键无法转发。修改后请点击「保存并应用」。");
            ui.add_space(8.0);
            Grid::new("mac_keys").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                for (name, key) in [
                    ("本机 Control", &mut self.mac_keys.ctrl),
                    ("本机 Command / Win", &mut self.mac_keys.meta),
                    ("本机 Option / Alt", &mut self.mac_keys.alt),
                    ("本机 Shift", &mut self.mac_keys.shift),
                ] {
                    ui.label(name);
                    ComboBox::from_id_salt(name).width(172.0).selected_text(key.label())
                        .show_ui(ui, |ui| {
                            for target in input::ModifierKey::OPTIONS {
                                ui.selectable_value(key, target, target.label());
                            }
                        });
                    ui.end_row();
                }
            });
            if ui.button("恢复自动映射").clicked() { self.mac_keys = Default::default(); }
        });

        // --------------------------------------------------------- 系统与启动
        if crate::autostart::supported() {
            settings_card(ui, "系统与启动", |ui| {
                let auto_changed = switch_row(
                    ui,
                    &mut self.autostart_enabled,
                    "开机自动启动（登录后自动运行远联）",
                    "",
                );
                if auto_changed {
                    let want = self.autostart_enabled;
                    match crate::autostart::set_enabled(want) {
                        Ok(()) => {
                            self.autostart_enabled = crate::autostart::is_enabled();
                            if want {
                                self.ui.toast(format!("已开启开机自动启动：{}", crate::autostart::status_text()), false);
                            } else {
                                self.ui.toast("已取消开机自动启动并移除启动项", false);
                            }
                        }
                        Err(error) => {
                            self.autostart_enabled = crate::autostart::is_enabled();
                            self.ui.toast(format!("设置开机自动启动失败：{error}"), true);
                        }
                    }
                }
                ui.add_space(4.0);
                hint(ui, autostart_hint());
                #[cfg(target_os = "macos")]
                hint(ui, if self.tray.is_some() {
                    "关闭主窗口会收起到菜单栏。点击菜单栏中的远联图标可重新打开或退出远联。"
                } else {
                    "菜单栏暂不可用，关闭窗口将退出远联。"
                });
                #[cfg(windows)]
                {
                    hint(ui, if self.tray.is_some() {
                        "关闭主窗口会收起到托盘。点击图标恢复，右键选择「退出远联」才会退出。"
                    } else {
                        "托盘暂不可用，关闭窗口将退出远联。"
                    });
                    ui.add_space(10.0);
                    ui.label(title("Windows 系统助手", 15.0));
                    hint(ui, match crate::windows_desktop::helper_online() {
                        Some(true) => "服务运行中 · 网络可用",
                        Some(false) => "服务运行中 · 等待网络恢复",
                        None => "可选服务尚未运行。打开安装目录中的「远联系统助手安装.exe」安装，可在系统的已安装应用中单独卸载。",
                    });
                    if let Ok(path) = std::env::current_exe() {
                        let setup=path.with_file_name("远联系统助手安装.exe");
                        if setup.is_file() && ui.button("在文件夹中查看助手安装包").clicked() {
                            let _=std::process::Command::new("explorer.exe").arg("/select,").arg(setup).spawn();
                        }
                    }
                }
            });
        }

        #[cfg(any(windows, target_os="macos"))]
        settings_card(ui, "应用更新", |ui| {
            let rt=self.ui.host.runtime.lock().unwrap_or_else(|e|e.into_inner());
            let busy=rt.connected.is_some() || rt.pending_approval.is_some() || !self.windows.is_empty();
            drop(rt);
            self.updater.ui(ui,busy);
        });

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui
                .add(Button::new(RichText::new("填入默认选项").size(12.5).color(TEXT)).frame(false))
                .clicked()
            {
                self.fill_default_options();
                self.ui.toast("已填入默认选项（尚未保存），点击「保存并应用」后生效", false);
            }
            ui.label(
                RichText::new("恢复默认的画质、帧率、权限、声音和剪贴板设置，保留服务器地址、设备名称和连接密码")
                    .size(11.0)
                    .color(DIM),
            );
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
        self.lock_on_disconnect=defaults.lock_on_disconnect;
        self.direct=defaults.direct;
        self.unattended=defaults.unattended;
        self.allow_new_devices=defaults.allow_new_devices;
        self.send_audio = defaults.send_audio;
        self.sync_clipboard = defaults.sync_clipboard;
        self.mac_keys = defaults.mac_keys;
    }

    fn ui_settings_actions(&mut self, ui: &mut Ui, cfg: &Config) {
        ui.horizontal(|ui| {
            if ui
                .add(
                    Button::new(RichText::new("还原当前配置").size(13.0).color(MUTED))
                        .frame(false),
                )
                .clicked()
            {
                self.load_settings_form(cfg);
                self.ui.toast("已还原为当前生效的配置", false);
            }
            ui.add_space(8.0);
            if ui
                .add(
                    Button::new(
                        RichText::new("重新连接中继")
                            .size(13.0)
                            .family(crate::fonts::semibold_family())
                            .color(ACCENT),
                    )
                    .frame(false),
                )
                .clicked()
            {
                crate::host_ops::reconnect(&self.ui.host);
                self.ui.toast("已触发本机重新连接中继服务器", false);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        Button::new(
                            RichText::new("保存并应用")
                                .size(14.0)
                                .family(crate::fonts::semibold_family())
                                .color(ON_ACCENT),
                        )
                        .fill(ACCENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(255)
                        .min_size(Vec2::new(132.0, 38.0)),
                    )
                    .clicked()
                {
                    self.save_settings();
                }
            });
        });
    }
}

fn autostart_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "通过 LaunchAgent（~/Library/LaunchAgents/io.yuanlian.desktop.plist）注册，登录后由 launchd 在后台启动，无需手动打开；关闭即注销并删除服务。移动 .app 后再次打开远联会自动更新服务路径。"
    } else if cfg!(target_os = "windows") {
        "登录 Windows 后自动启动到托盘。关闭此开关即可移除当前用户的启动项。"
    } else {
        "写入当前用户的 XDG 自启动项（~/.config/autostart/io.yuanlian.desktop）；下次登录桌面时自动启动。关闭开关即删除该文件。"
    }
}
