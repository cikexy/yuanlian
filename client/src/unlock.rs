//! Gate both inbound and outbound work on a local, per-process unlock.
//! The window is created first, but no host, discovery or history runs yet.
use crate::{Cli, HostStart, app, host_config, start_host, vault};
use egui::{Button, Context, Key, RichText, TextEdit, Vec2};
use zeroize::Zeroizing;

pub struct Startup {
    rt: tokio::runtime::Handle,
    cli: Option<Cli>,
    host: Option<HostStart>,
    app: Option<Box<app::App>>,
    form: Form,
}

#[derive(Default)]
struct Form {
    create: bool,
    password: Zeroizing<String>,
    repeat: Zeroizing<String>,
    error: String,
    focus: bool,
    blocked: bool,
}

impl Form {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.password.trim().is_empty(), "请输入远联主密码");
        if self.create {
            anyhow::ensure!(
                self.password.trim().chars().count() >= 12,
                "请使用至少 12 个字符，建议使用长口令"
            );
            anyhow::ensure!(self.password == self.repeat, "两次输入的主密码不一致");
        }
        Ok(())
    }

    fn field(ui: &mut egui::Ui, value: &mut String, hint: &str, focus: bool) -> bool {
        let response = ui.add(
            TextEdit::singleline(value)
                .password(true)
                .char_limit(256)
                .hint_text(hint)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(12, 10)),
        );
        if focus {
            response.request_focus();
        }
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
            state.clear_undoer();
            state.store(ui.ctx(), response.id);
        }
        response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
    }

    fn draw(&mut self, ctx: &Context) -> bool {
        let mut submit = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(app::BG)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(((ui.available_height()-445.)/2.).max(12.));
                egui::Frame::new().fill(app::CARD).stroke(egui::Stroke::new(1.0_f32,app::BORDER))
                    .corner_radius(16).inner_margin(30).show(ui,|ui|{
                    ui.set_width(406.);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min),|ui|{
                        ui.label(RichText::new("远联").color(app::ACCENT).strong().size(16.));
                        ui.heading(if self.create {"设置远联主密码"}else{"解锁远联"});
                        ui.label(RichText::new(if self.create {
                            "主密码只在本机使用，保护设备证书和保存的验证码。请妥善保管，忘记后无法找回。"
                        }else{
                            "本次启动只需解锁一次。关闭窗口后远联仍在菜单栏运行，退出应用后将重新锁定。"
                        }).color(app::MUTED));
                        ui.add_space(6.);
                        if !self.blocked {
                            let next=Self::field(ui,&mut self.password,if self.create {"主密码（至少 12 个字符）"}else{"远联主密码"},std::mem::take(&mut self.focus));
                            submit=if self.create {
                                let done=Self::field(ui,&mut self.repeat,"再次输入主密码",next);
                                ui.label(RichText::new("升级会保留设备 ID，生成新证书。请在其他设备上核对新指纹后重新信任。旧钥匙串不会被读取，已保存的验证码需重新输入。").color(app::MUTED).size(13.));
                                done
                            }else{next};
                        }
                        if !self.error.is_empty(){ui.colored_label(app::DANGER,&self.error);}
                        ui.add_space(6.);
                        if !self.blocked {
                            let label=if self.create {"创建并解锁"}else{"解锁"};
                            submit |= ui.add_sized(Vec2::new(ui.available_width(),42.),
                                Button::new(RichText::new(label).color(app::ON_ACCENT)).fill(app::ACCENT).corner_radius(8)).clicked();
                        }
                        if ui.button("退出远联").clicked(){
                            submit=false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });
        });
        submit && !self.blocked
    }
}

impl Startup {
    pub fn new(ctx: &Context, cli: Cli, rt: tokio::runtime::Handle) -> Self {
        app::ui::configure_style(ctx);
        crate::fonts::install(ctx);
        let mut form = Form {
            focus: true,
            ..Default::default()
        };
        match host_config::config_dir().join("vault.bin").try_exists() {
            Ok(found) => form.create = !found,
            Err(_) => {
                form.error = "无法检查本机凭据文件，请检查配置目录权限后重新启动。".into();
                form.blocked = true;
            }
        }
        Self {
            rt,
            cli: Some(cli),
            host: None,
            app: None,
            form,
        }
    }
}

impl eframe::App for Startup {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if let Some(app) = self.app.as_mut() {
            app.update(ctx, frame);
            return;
        }
        if !self.form.draw(ctx) {
            return;
        }
        let result = self
            .form
            .validate()
            .and_then(|_| vault::unlock(&self.form.password, self.form.create));
        self.form.password = Default::default();
        self.form.repeat = Default::default();
        ctx.request_repaint();
        if let Err(error) = result {
            self.form.error = error.to_string();
            self.form.focus = true;
            return;
        }
        let Some(cli) = self.cli.take() else {
            return;
        };
        match start_host(&cli, &self.rt) {
            Ok(host) => {
                let options = app::Options {
                    id: cli.id,
                    password: cli.password,
                    fullscreen: cli.fullscreen,
                    tray: cli.tray,
                };
                self.app = Some(Box::new(app::App::with_window(
                    ctx,
                    frame,
                    self.rt.clone(),
                    host.state.clone(),
                    options,
                )));
                self.host = Some(host);
            }
            Err(error) => {
                self.form.blocked = true;
                self.form.error = error.to_string();
            }
        }
    }
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            let _ = host.shutdown_tx.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_matching_master_password_only_on_create() {
        let mut f = Form {
            create: true,
            ..Default::default()
        };
        assert!(f.validate().is_err());
        f.password.push_str("too-short");
        f.repeat = f.password.clone();
        assert!(f.validate().is_err());
        f.password.push_str("-until-now");
        assert!(f.validate().is_err());
        f.repeat = f.password.clone();
        assert!(f.validate().is_ok());
        f.create = false;
        f.repeat.clear();
        assert!(f.validate().is_ok());
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| assert!(!f.draw(ctx)));
    }
}
