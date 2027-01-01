use super::*;
use vt100::{Color, CursorStyle::*};
pub(super) const INK: Color32 = Color32::from_rgb(213, 224, 241);
const ANSI: [u32; 16] = [
    0x171e2d, 0xf37683, 0x62d5a4, 0xecc274, 0x629eff, 0xbb95ee, 0x49cbd5, 0xc1cee1, 0x68778e,
    0xff93a2, 0x87ecbe, 0xffdc90, 0x99bfff, 0xd9b8ff, 0x85e7ed, 0xf7fbff,
];
pub(super) fn color(c: Color, default: Color32) -> Color32 {
    match c {
        Color::Default => default,
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        Color::Idx(i @ 0..=15) => {
            let [_, r, g, b] = ANSI[i as usize].to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
        Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let ch = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            Color32::from_rgb(ch(n / 36), ch(n / 6 % 6), ch(n % 6))
        }
        Color::Idx(i) => Color32::from_gray(8 + 10 * (i - 232)),
    }
}
pub(super) fn metrics(ui: &Ui, rect: Rect, font: &FontId) -> (Size, Vec2) {
    let step = ui.fonts(|f| {
        egui::vec2(
            f.glyph_width(font, 'M').max(4.),
            (f.row_height(font) + 3.).ceil(),
        )
    });
    let cols = ((rect.width() / step.x) as u16).clamp(2, 500);
    let rows =
        ((rect.height() / step.y) as u16).clamp(2, 300.min((120000u32 / cols as u32) as u16));
    (Size { rows, cols }, step)
}
impl Tab {
    pub fn draw_grid(&self, ui: &Ui, rect: Rect, font: FontId, step: Vec2, focused: bool) {
        let p = ui.painter_at(rect);
        let s = self.parser.screen();
        let (cy, cx) = s.cursor_position();
        let xy = |y: u16, x: u16| rect.min + egui::vec2(x as f32 * step.x, y as f32 * step.y);
        let selection = self.selection.map(|(a, b)| (a.min(b), a.max(b)));
        for row in 0..self.size.rows {
            for col in 0..self.size.cols {
                let Some(c) = s.cell(row, col) else { continue };
                if c.is_wide_continuation() {
                    continue;
                }
                let r = Rect::from_min_size(
                    xy(row, col),
                    egui::vec2(step.x * if c.is_wide() { 2. } else { 1. }, step.y),
                );
                let mut fg = color(c.fgcolor(), INK);
                let mut bg = color(c.bgcolor(), STAGE_BG);
                if c.inverse() {
                    std::mem::swap(&mut fg, &mut bg)
                }
                if c.dim() {
                    fg = fg.gamma_multiply(0.7)
                }
                if let Some((a, b)) = selection
                    && a <= (row, col + c.is_wide() as u16)
                    && (row, col) <= b
                {
                    bg = Color32::from_rgb(38, 81, 147);
                    fg = Color32::WHITE;
                }
                if bg != STAGE_BG {
                    p.rect_filled(r, 0, bg);
                }
                if c.underline() {
                    p.hline(r.x_range(), r.bottom() - 1., Stroke::new(1_f32, fg));
                }
                if !c.has_contents() || c.contents() == " " {
                    continue;
                }
                let mut text = RichText::new(c.contents()).font(font.clone()).color(fg);
                if c.italic() {
                    text = text.italics()
                }
                let g = egui::WidgetText::from(text).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    r.width(),
                    font.clone(),
                );
                let pos = r.center() - g.size() * 0.5;
                if c.bold() {
                    p.galley(pos + egui::vec2(0.7, 0.), g.clone(), fg);
                }
                p.galley(pos, g, fg);
            }
        }
        let r = Rect::from_min_size(xy(cy, cx.min(self.size.cols - 1)), step);
        if focused && self.writable() {
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect,
                    cursor_rect: r,
                })
            });
            if s.scrollback() == 0 && !s.hide_cursor() {
                let tint = Color32::from_rgb(122, 187, 255);
                match s.cursor_style() {
                    BlinkUnderline | SteadyUnderline => {
                        p.hline(r.x_range(), r.bottom() - 1., Stroke::new(2_f32, tint))
                    }
                    BlinkBlock | SteadyBlock => p.rect_filled(r, 0, tint.gamma_multiply(0.55)),
                    _ => p.vline(r.left(), r.y_range(), Stroke::new(2_f32, tint)),
                };
                if let Some(text) = &self.ime {
                    let g = p.layout_no_wrap(text.clone(), font, tint);
                    let pos = egui::pos2(r.left().min(rect.right() - g.size().x), r.top());
                    p.rect_filled(Rect::from_min_size(pos, g.size()), 2, STAGE_BG);
                    p.galley(pos, g, tint);
                }
            }
        }
        if s.scrollback_len() > 0 {
            let n = s.scrollback_len() as f32;
            let h = (rect.height() * self.size.rows as f32 / (self.size.rows as f32 + n)).max(18.);
            let y = rect.top() + (rect.height() - h) * (1. - s.scrollback() as f32 / n);
            p.rect_filled(
                Rect::from_min_size(egui::pos2(rect.right() - 3., y), egui::vec2(3., h)),
                2,
                Color32::from_gray(93),
            );
        }
    }
}
