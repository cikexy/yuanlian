use super::*;
use anyhow::{Result, ensure};
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton};
use std::time::Duration;
use tokio::time::sleep;
#[rustfmt::skip]
#[path="../../../windows_gdi/paint.rs"]
mod paint;
fn sample() -> Tab {
    let mut t = Tab::new(
        "test".into(),
        Size::new(24, 80).unwrap(),
        None,
        "PowerShell".into(),
    );
    t.state = Phase::Live;
    t
}
fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        modifiers,
        pressed: true,
        physical_key: None,
        repeat: false,
    }
}
fn drain(t: &mut Tab) -> Vec<u8> {
    t.input.drain(..).collect()
}
#[test]
fn colors_cursor_and_alternate_screen() {
    let mut t = sample();
    for b in "远联e\u{301}\x1b[38;5;202;48;2;1;2;3mA".as_bytes() {
        t.feed(&[*b], false, true)
    }
    let s = t.parser.screen();
    assert!(s.cell(0, 0).unwrap().is_wide() && s.cell(0, 1).unwrap().is_wide_continuation());
    assert_eq!(s.cell(0, 4).unwrap().contents(), "e\u{301}");
    let c = s.cell(0, 5).unwrap();
    assert_eq!(
        grid::color(c.fgcolor(), TEXT),
        Color32::from_rgb(255, 95, 0)
    );
    assert_eq!(grid::color(c.bgcolor(), TEXT), Color32::from_rgb(1, 2, 3));
    t.feed(b"\x1b[?1049h\x1b[2J\x1b[4;7Hvim\x1b[?25l", false, true);
    assert!(t.parser.screen().alternate_screen() && t.parser.screen().hide_cursor());
    t.set_size(Size::new(32, 100).unwrap());
    t.feed(b"\x1b[2J\x1b[10;20Htop\x1b[6n", false, true);
    assert_eq!(t.parser.screen().cell(9, 19).unwrap().contents(), "t");
    assert_eq!(drain(&mut t), b"\x1b[10;23R");
    t.feed(b"\x1b[?1049l\x1b[?25h", false, true);
    assert!(!t.parser.screen().alternate_screen());
    assert!(t.parser.screen().contents().contains("远联"));
}
#[test]
fn scroll_history_and_long_output() {
    let mut t = sample();
    for _ in 0..16384 {
        t.feed(&[b'X'; 64], false, true);
    }
    assert_eq!(t.parser.screen().scrollback_len(), 10_000);
    t.scroll(20_000);
    assert_eq!(t.parser.screen().scrollback(), 10_000);
    t.scroll(-20_000);
    assert_eq!(t.parser.screen().scrollback(), 0);
    t.feed(&[b'\x1b', b']', b'5', b'2', b';', b'c', b';'], false, true);
    t.feed(&[b'A'; 16384], false, true);
    t.feed(b"\x07", false, true);
    assert!(t.parser.callbacks().clip.is_none());
}
#[test]
fn keyboard_commit_control_and_bracketed_paste() {
    let ctx = Context::default();
    let mut t = sample();
    t.keyboard(
        &ctx,
        &[
            key(Key::A, Modifiers::NONE),
            Event::Text("a".into()),
            Event::Ime(ImeEvent::Preedit("yuan".into())),
        ],
        Modifiers::NONE,
    );
    assert_eq!(drain(&mut t), b"a");
    t.keyboard(
        &ctx,
        &[
            Event::Ime(ImeEvent::Commit("远联".into())),
            Event::Text("远联".into()),
        ],
        Modifiers::NONE,
    );
    assert_eq!(drain(&mut t), "远联".as_bytes());
    t.keyboard(&ctx, &[Event::Copy], Modifiers::CTRL);
    t.keyboard(&ctx, &[key(Key::C, Modifiers::CTRL)], Modifiers::CTRL);
    assert_eq!(drain(&mut t), [3, 3]);
    t.ctrl = true;
    t.keyboard(&ctx, &[Event::Text("d".into())], Modifiers::NONE);
    t.ctrl = false;
    t.alt = true;
    t.keyboard(&ctx, &[Event::Text("x".into())], Modifiers::NONE);
    assert_eq!(drain(&mut t), b"\x04\x1bx");
    t.reset();
    t.feed(b"\x1b[?1h\x1b[?2004h", false, true);
    t.keyboard(&ctx, &[key(Key::ArrowUp, Modifiers::NONE)], Modifiers::NONE);
    assert_eq!(drain(&mut t), b"\x1bOA");
    let p = t.keyboard(&ctx, &[Event::Paste("aa\nbb".into())], Modifiers::NONE);
    assert!(matches!(p, Some(Prompt::Paste(_))) && t.input.is_empty());
    t.paste("\x1b[201~");
    assert!(t.input.is_empty());
    t.paste("aa\nbb");
    assert_eq!(drain(&mut t), b"\x1b[200~aa\rbb\x1b[201~");
    t.lost("离线");
    t.paste("ignored");
    assert!(t.input.is_empty());
}
#[test]
fn remote_clipboard_never_automatic() {
    let ctx = Context::default();
    let mut t = sample();
    let data = b"\x1b]52;c;YWJj\x07";
    t.feed(b"\x1b]52;c;YWJj", true, true);
    t.feed(b"\x07", false, true);
    assert!(t.parser.callbacks().clip.is_none());
    t.feed(b"\x1b[6", true, true);
    t.feed(b"n", false, true);
    assert!(t.input.is_empty());
    t.feed(data, true, true);
    t.feed(data, false, false);
    t.feed(b"\x1b]52;c;?\x07\x1b[6n", true, true);
    assert!(t.keyboard(&ctx, &[], Modifiers::NONE).is_none() && t.input.is_empty());
    t.feed(data, false, true);
    assert!(matches!(t.keyboard(&ctx,&[],Modifiers::NONE),Some(Prompt::Copy(v)) if v=="abc"));
    assert!(t.keyboard(&ctx, &[], Modifiers::NONE).is_none());
    t.feed(b"\x1b]52;c;?\x07\x1b]8;;file:///no\x07", false, true);
    assert!(ctx.output(|o| o.commands.is_empty()) && t.input.is_empty());
}
#[test]
fn mouse_sgr_and_shift_select() {
    let ctx = Context::default();
    let mut t = sample();
    t.feed(b"term\x1b[?1000h\x1b[?1006h", false, true);
    let events = [true, false].map(|pressed| Event::PointerButton {
        pos: egui::pos2(12., 4.),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    let r = Rect::from_min_size(Pos2::ZERO, egui::vec2(800., 480.));
    let step = egui::vec2(10., 20.);
    t.pointer(&events, r, step, Modifiers::NONE);
    assert_eq!(drain(&mut t), b"\x1b[<0;2;1M\x1b[<0;2;1m");
    t.pointer(
        &[
            events[0].clone(),
            Event::PointerMoved(egui::pos2(31., 3.)),
            events[1].clone(),
        ],
        r,
        step,
        Modifiers::SHIFT,
    );
    t.keyboard(&ctx, &[Event::Copy], Modifiers::CTRL | Modifiers::SHIFT);
    assert!(t.input.is_empty());
    assert!(ctx.output(
        |o| matches!(o.commands.last(),Some(egui::OutputCommand::CopyText(v)) if v=="erm")
    ));
}

#[test]
fn temporary_notes_release_grid_space_and_keep_exit_reasons() {
    let mut h = Harness::new();
    h.w.tabs.push(sample());
    h.frame(vec![]);
    let rows = h.w.size.rows;
    assert!(!h.w.tabs[0].enqueue(&vec![0; 48 * 1024 + 1]));
    h.frame(vec![]);
    assert!(h.w.size.rows < rows);
    assert!(h.w.tabs[0].enqueue(b"x"));
    h.frame(vec![]);
    assert_eq!(h.w.size.rows, rows);
    let t = &mut h.w.tabs[0];
    t.paste("\x1b");
    assert!(!t.note.is_empty());
    t.paste("ok");
    assert!(t.note.is_empty());
    t.paste("\x1b");
    t.reset();
    assert!(t.note.is_empty());
    t.lost("连接中断");
    t.reset();
    assert_eq!(t.note, "连接中断");
    t.state = Phase::Ended;
    t.note = "进程已退出 · 退出码 17".into();
    t.reset();
    t.paste("\x1b");
    assert_eq!(t.note, "进程已退出 · 退出码 17");
}

struct Harness {
    w: Workspace,
    ctx: Context,
    now: f64,
    size: Vec2,
    focused: bool,
}
impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        configure_style(&ctx);
        Self {
            w: Workspace {
                visible: true,
                ..Default::default()
            },
            ctx,
            now: 0.,
            size: egui::vec2(960., 500.),
            focused: true,
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.now += 0.03;
        let input = egui::RawInput {
            time: Some(self.now),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            focused: self.focused,
            events,
            ..Default::default()
        };
        self.w.tick(self.w.client.clone(), self.focused);
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    if self.w.visible {
                        self.w.show(ui, true, &Config::default());
                    }
                });
        })
    }
    fn preview(&mut self) {
        if std::env::var_os("YUANLIAN_TERMINAL_PREVIEW").is_some() {
            let size = self.size;
            let mut raster = paint::Painter::default();
            let mut o = self.frame(vec![]);
            let image = self.ctx.fonts(|f| f.image());
            o.textures_delta.set = vec![(
                egui::TextureId::default(),
                egui::epaint::ImageDelta::full(image, egui::TextureOptions::LINEAR),
            )];
            raster.paint(
                size.x as usize,
                size.y as usize,
                1.,
                o.textures_delta,
                self.ctx.tessellate(o.shapes, 1.),
            );
            let pixels: Vec<_> = raster
                .pixels
                .iter()
                .flat_map(|px| {
                    let [b, g, r, _] = px.to_le_bytes();
                    [r, g, b]
                })
                .collect();
            let file =
                std::fs::File::create(std::env::temp_dir().join("terminal-loopback.jpg")).unwrap();
            image::codecs::jpeg::JpegEncoder::new_with_quality(file, 97)
                .encode(
                    &pixels,
                    size.x as u32,
                    size.y as u32,
                    image::ExtendedColorType::Rgb8,
                )
                .unwrap();
        }
    }
    fn click(&mut self, id: &str) {
        self.frame(vec![]);
        let pos = self
            .ctx
            .data(|d| {
                d.get_temp::<Rect>(Id::new(("pty-hit", id)))
                    .unwrap_or_else(|| panic!("missing {id}"))
            })
            .center();
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
    fn command(&mut self, s: &str) {
        self.frame(vec![
            Event::Text(s.into()),
            key(Key::Enter, Modifiers::NONE),
        ]);
    }
    async fn until(&mut self, what: &str, check: impl Fn(&Workspace) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.frame(vec![]);
            if check(&self.w) {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(15),
                "timeout {what}, {} {:?}",
                self.w.error,
                self.w
                    .tabs
                    .iter()
                    .map(|t| (&t.state, &t.note, t.offset))
                    .collect::<Vec<_>>()
            );
            sleep(Duration::from_millis(20)).await;
        }
    }
}
#[test]
fn render_and_focus() {
    let mut h = Harness::new();
    let mut t = sample();
    t.feed("Windows PowerShell\r\n\r\n\x1b[38;5;78mPS\x1b[0m C:\\Projects> echo 远联\r\n远联\r\n\x1b[38;5;78mPS\x1b[0m C:\\Projects> ".as_bytes(),false,true);
    h.w.tabs = vec![t, sample()];
    let mut raster = paint::Painter::default();
    for size in [egui::vec2(960., 440.), egui::vec2(540., 320.)] {
        h.size = size;
        for _ in 0..2 {
            let o = h.frame(vec![]);
            raster.paint(
                size.x as usize,
                size.y as usize,
                1.,
                o.textures_delta,
                h.ctx.tessellate(o.shapes, 1.),
            );
        }
        assert!(raster.pixels.iter().any(|p| *p == 0xff0d1119));
    }
    h.click("ctrl");
    assert!(h.w.tabs[0].ctrl);
    h.click("tab1");
    assert_eq!(h.w.active, 1);
    assert!(!h.w.tabs[0].ctrl);
    h.click("alt");
    h.focused = false;
    h.frame(vec![Event::Text("ignored".into())]);
    assert!(!h.w.tabs[1].alt && h.w.tabs[1].input.is_empty());
    h.focused = true;
    h.click("desktop");
    assert!(!h.w.visible && h.w.tabs.len() == 2);
}

fn contains(w: &Workspace, i: usize, text: &str) -> bool {
    w.tabs
        .get(i)
        .is_some_and(|t| t.parser.screen().contents().contains(text))
}
pub(crate) async fn exercise(c: Client, phase: usize, app: &HostState) -> Result<()> {
    let mut h = Harness::new();
    h.w.client = Some(c);
    h.frame(vec![]);
    if phase == 0 {
        h.click("new");
        h.until("open", |w| w.tabs.first().is_some_and(Tab::writable))
            .await?;
        sleep(Duration::from_millis(1400)).await;
        h.command(if cfg!(windows) {
            "$v='yl-pty-'+'sentinel';[Console]::WriteLine($v)"
        } else {
            "v=yl-pty-'sentinel';echo $v"
        });
        h.until("echo", |w| contains(w, 0, "yl-pty-sentinel"))
            .await?;
        h.click("new");
        h.until("second PTY", |w| w.active == 1 && w.tabs[1].writable())
            .await?;
        sleep(Duration::from_millis(1400)).await;
        ensure!(
            app.terminals
                .activity()
                .values()
                .any(|&(total, bg)| total == 2 && bg == 0)
        );
        h.frame(vec![Event::Paste("echo first\necho second".into())]);
        ensure!(h.w.prompt.is_some());
        h.click("cancel");
        ensure!(h.w.prompt.is_none());
        if cfg!(windows) {
            h.command("cmd.exe /d /c echo native%PATHEXT%");
            h.until("native command", |w| contains(w, 1, "native.COM;.EXE"))
                .await?;
        }
        h.command(if cfg!(windows) {
            "Start-Sleep -Seconds 30"
        } else {
            "sleep 30"
        });
        sleep(Duration::from_millis(250)).await;
        h.frame(vec![key(Key::C, Modifiers::CTRL)]);
        sleep(Duration::from_millis(300)).await;
        h.command(if cfg!(windows) {
            "[Console]::WriteLine('远联'+'回环')"
        } else {
            "echo '远联''回环'"
        });
        h.until("Ctrl+C and UTF-8", |w| contains(w, 1, "远联回环"))
            .await?;
        ensure!(!contains(&h.w, 0, "远联回环") && !contains(&h.w, 1, "yl-pty-sentinel"));
        h.preview();
        h.click("tab0");
        ensure!(h.w.active == 0);
        h.click("desktop");
        ensure!(!h.w.visible && h.w.tabs.len() == 2);
        h.w.visible = true;
        h.click("tab1");
        h.command("exit 17");
        h.until("exit code", |w| {
            w.tabs[1].state == Phase::Ended && w.tabs[1].note.contains("17")
        })
        .await?;
        h.click("close1");
        ensure!(h.w.tabs.len() == 1);
        h.size = egui::vec2(780., 390.);
        h.until("resize", |w| w.tabs[0].size == w.size && w.size.cols < 100)
            .await?;
        sleep(Duration::from_millis(250)).await;
        if let Some(path) = std::env::var_os("YUANLIAN_TEST_VIM") {
            let path = std::path::PathBuf::from(path);
            ensure!(path.is_absolute() && path.is_file());
            let quoted = path.to_string_lossy().replace('\'', "''");
            let invoke = if cfg!(windows) { "& " } else { "" };
            h.command(&format!("{invoke}'{quoted}' -T xterm-256color -Nu NONE -i NONE -n --noplugin -c \"call setline(1, 'yl' . 'vimgrid')\""));
            h.until("Vim open", |w| contains(w, 0, "ylvimgrid")).await?;
            h.size = egui::vec2(870., 430.);
            h.until("Vim resize", |w| w.tabs[0].size == w.size).await?;
            sleep(Duration::from_millis(400)).await;
            h.frame(vec![]);
            ensure!(contains(&h.w, 0, "ylvimgrid"));
        }
        eprintln!("UI two tabs, Ctrl+C, UTF-8, resize and exit 17 OK");
    } else {
        h.click("list");
        h.until("saved session", |w| {
            w.saved.len() == 1 && !w.saved[0].attached
        })
        .await?;
        let id = h.w.saved[0].service_id.clone();
        h.click("resume0");
        let vim = std::env::var_os("YUANLIAN_TEST_VIM").is_some();
        h.until("replay", |w| {
            w.tabs.first().is_some_and(Tab::writable)
                && contains(w, 0, if vim { "ylvimgrid" } else { "yl-pty-sentinel" })
        })
        .await?;
        h.until("two-stage redraw", |w| app.terminals.redrawn(&id, w.size))
            .await?;
        if vim {
            h.frame(vec![key(Key::Escape, Modifiers::NONE)]);
            h.command(":qa!");
            sleep(Duration::from_millis(500)).await;
            eprintln!("Vim resize + reattach grid OK");
        }
        h.command(if cfg!(windows) {
            "[Console]::WriteLine('restore'+$v)"
        } else {
            "echo restore$v"
        });
        h.until("restored variable", |w| {
            contains(w, 0, "restoreyl-pty-sentinel")
        })
        .await?;
        h.click("close0");
        h.until("close", |w| w.tabs.is_empty() && app.terminals.stopped(&id))
            .await?;
        eprintln!("UI list, reattach, replay, redraw, shell state and close OK");
    }
    Ok(())
}
