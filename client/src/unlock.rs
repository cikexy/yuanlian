//! Normal startup is automatic. Only V1 needs a one-time migration.
use crate::{Cli, HostStart, app, start_host, vault};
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
    ready: bool,
    offer_unattended: bool,
    unattended: bool,
    password: Zeroizing<String>,
    error: String,
    focus: bool,
    blocked: bool,
}

impl Form {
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
                        ui.heading(if self.blocked {"无法打开本机凭据"}else{"迁移旧版凭据"});
                        if !self.blocked {
                            ui.label(RichText::new("仅这一次需要旧版远联主密码，用于保留原设备证书和已保存的验证码。之后将用本机账户下的密钥自动打开，不再使用主密码或钥匙串。请保护好 Mac 登录账户。").color(app::MUTED));
                            ui.add_space(6.);
                            submit=Self::field(ui,&mut self.password,"旧版远联主密码",std::mem::take(&mut self.focus));
                            if self.offer_unattended {
                                ui.checkbox(&mut self.unattended, "启用无人值守，连接时无需本机点允许");
                                ui.label(RichText::new("启用后，新设备通过固定密码及已开启的动态码验证也能直接连接。").size(13.).color(app::MUTED));
                            }
                        }
                        if !self.error.is_empty(){ui.colored_label(app::DANGER,&self.error);}
                        ui.add_space(6.);
                        if !self.blocked {
                            let label="保留原证书并启用自动解锁";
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
        match vault::unlock(None) {
            Ok(ready) => {
                form.ready = ready;
                if !ready {
                    let cfg = crate::host_config::load_config(&crate::host_config::config_path());
                    form.offer_unattended = cfg.verifier.is_some() && cfg.needs_approval(false);
                }
            }
            Err(e) => {
                form.error = e.to_string();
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
        if !self.form.ready {
            if !self.form.draw(ctx) {
                return;
            }
            let result = vault::unlock(Some(&self.form.password));
            self.form.password = Default::default();
            ctx.request_repaint();
            match result {
                Ok(true) => {
                    if self.form.offer_unattended
                        && self.form.unattended
                        && let Err(e) = enable_unattended(&crate::host_config::config_path())
                    {
                        self.form.blocked = true;
                        self.form.error =
                            format!("凭据已迁移。无人值守未启用，请重启后在设置中开启。{e}");
                        return;
                    }
                    self.form.ready = true;
                }
                Ok(false) => return,
                Err(error) => {
                    self.form.error = error.to_string();
                    self.form.focus = true;
                    return;
                }
            }
        }
        ctx.request_repaint();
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
                self.form.ready = false;
                self.form.blocked = true;
                self.form.error = error.to_string();
            }
        }
    }
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
}

fn enable_unattended(path: &std::path::Path) -> anyhow::Result<()> {
    let mut cfg = crate::host_config::load_config(path);
    anyhow::ensure!(cfg.verifier.is_some(), "请先设置固定密码");
    cfg.require_approval = false;
    cfg.unattended = true;
    cfg.allow_new_devices = true;
    crate::host_config::save_config(path, &cfg)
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
    fn migration_consent_preserves_totp_and_requires_a_fixed_password() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("yl-consent-{}", rand::random::<u128>()));
        let path = dir.join("config.json");
        assert!(enable_unattended(&path).is_err());
        let mut cfg = crate::host_config::Config::default();
        cfg.verifier = Some(crate::secure::Verifier::new("example-password")?);
        cfg.totp = true;
        cfg.require_approval = true;
        crate::host_config::save_config(&path, &cfg)?;
        enable_unattended(&path)?;
        let loaded = crate::host_config::load_config(&path);
        assert!(loaded.totp && loaded.verifier == cfg.verifier);
        assert!(!loaded.needs_approval(false));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn migration_never_submits_on_its_own() {
        let mut f = Form::default();
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| assert!(!f.draw(ctx)));
    }
}
