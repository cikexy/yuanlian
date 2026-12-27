use super::dashboard::{card, card_rule, main_panel, page_body, small_primary, small_secondary};
use super::*;
use egui::TextEdit;

fn field(ui: &mut Ui, label: &str, value: &mut String, placeholder: &str, width: f32) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.label(RichText::new(label).size(14.).color(MUTED));
        ui.add(
            TextEdit::singleline(value)
                .hint_text(placeholder)
                .char_limit(253)
                .desired_width(width - 20.)
                .margin(egui::Margin::symmetric(9, 8)),
        );
    });
}
impl App {
    pub(super) fn ui_ssh(&mut self, ctx: &Context, rt: &Runtime, cfg: &Config) {
        main_panel(ctx, |ui| {
            page_body(ui, "SSH 工具", |ui| {
                self.ui_host_alerts(ui, rt, cfg);
                let ssh = &mut self.ssh;
                card(ui, |ui| {
                    ui.label(title("远程终端", 19.));
                    ui.label(
                        RichText::new(
                            "使用系统 SSH 登录已有服务。密码在终端内输入，远联不会保存。",
                        )
                        .color(MUTED),
                    );
                    ui.add_space(8.);
                    let width = (ui.available_width() - 24.) / 5.;
                    ui.horizontal(|ui| {
                        field(ui, "主机地址", &mut ssh.host, "IP 或主机名", width * 2.);
                        field(ui, "用户名", &mut ssh.user, "SSH 用户", width * 2.);
                        field(ui, "SSH 端口", &mut ssh.port, "22", width);
                    });
                    ui.add_space(10.);
                    if small_primary(ui, "打开系统终端").clicked() {
                        ssh.error = ssh.terminal().err().map(|e| format!("{e:#}"));
                    }
                });
                ui.add_space(16.);
                card(ui, |ui| {
                    ui.label(title("本地端口映射", 19.));
                    ui.label(RichText::new("使用上方 SSH 主机。首次请在终端核对主机指纹，映射需要密钥或 SSH 代理认证。").color(MUTED));
                    ui.add_space(6.);
                    let w = (ui.available_width() - 170.) / 2.;
                    ui.horizontal(|ui| {
                        field(ui, "本机端口", &mut ssh.local, "例如 18080", w);
                        ui.label("→");
                        field(ui, "远端本机端口", &mut ssh.remote, "例如 8080", w);
                        ui.vertical(|ui| {
                            ui.add_space(24.);
                            if small_primary(ui, "开始映射").clicked() {
                                ssh.error = ssh.start().err().map(|e| format!("{e:#}"));
                            }
                        });
                    });
                    ui.add_space(6.);
                    ui.label(
                        RichText::new("仅本机可访问。收起到托盘后保持运行，完全退出远联时停止。")
                            .color(MUTED)
                            .size(13.),
                    );
                    let mut stop = None;
                    for (i, m) in ssh.mappings.iter().enumerate() {
                        card_rule(ui);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&m.label).color(TEXT));
                            ui.label(format!("{} 秒", m.elapsed().as_secs()));
                            if small_secondary(ui, "停止").clicked() {
                                stop = Some(i);
                            }
                        });
                    }
                    if let Some(i) = stop {
                        ssh.mappings.remove(i);
                    }
                });
                if let Some(err) = &ssh.error {
                    ui.colored_label(DANGER, err);
                }
            })
        });
    }
}
