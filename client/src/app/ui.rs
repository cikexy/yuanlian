use super::*;

use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Id, Label,
    Layout, Margin, Order, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind,
    TextStyle, TopBottomPanel, Ui,
};

mod dashboard;
mod cards;
mod navigation;
mod devices;
mod session;
mod session_bar;
pub(super) mod floating;
mod settings;
mod ssh_tools;
pub(crate) mod files;
pub(crate) mod terminal;

use crate::control::Status as ControlStatus;
use crate::host_config::Config;
use crate::host_state::Runtime;

pub fn configure_style(ctx: &Context) {
    ctx.set_theme(egui::Theme::Light);
    let mut visuals = egui::Visuals::light();
    visuals.override_text_color = Some(TEXT);
    visuals.window_fill = CARD;
    visuals.panel_fill = MAIN_BG;
    visuals.window_stroke = Stroke::new(0.85_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = BG;
    visuals.selection.bg_fill = Color32::from_rgb(204, 224, 255);
    visuals.selection.stroke = Stroke::new(1.25_f32, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.weak_bg_fill = CARD;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(241, 243, 246);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(246, 247, 249);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(239, 241, 244);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(203, 208, 216));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.bg_stroke = Stroke::new(1.25_f32, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.widgets.open = visuals.widgets.hovered;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(10.0, 8.0);
        style.spacing.button_padding = Vec2::new(14.0, 8.0);
        style.spacing.interact_size.y = 38.0;
        style.spacing.text_edit_width = 240.0;
        style.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, crate::fonts::semibold_family())),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::new(12.0, egui::FontFamily::Monospace)),
        ]
        .into();
    });
}

/// Title/heading text rendered in the semibold CJK face (PingFang SC Semibold
/// on macOS, Microsoft YaHei Bold on Windows). egui's `RichText::strong()` only
/// changes colour, so card and page titles use this helper to get a real bold
/// weight like UU Remote.
pub(super) fn title(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).size(size).family(crate::fonts::semibold_family()).color(TEXT)
}

pub fn host_status(rt: &Runtime) -> (&'static str, Color32) {
    match if rt.online {
        "online"
    } else {
        rt.status.as_str()
    } {
        "online" => ("在线", OK),
        "connecting" => ("正在连接中继…", WARN),
        "starting" => ("正在启动…", WARN),
        _ => ("中继未连接", DANGER),
    }
}

pub(super) fn brand_mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, size * 0.25, ACCENT);
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x+y, y-x) * (size / 45.25);
    let ink = Stroke::new(size * 0.076, Color32::WHITE);
    for sign in [-1.0, 1.0] {
        let mut points = vec![at(sign * 2.0,-4.0)];
        for i in 0..=16 {
            let a = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
            points.push(at(sign * (7.0 + 4.0 * a.cos()), 4.0 * a.sin()));
        }
        points.push(at(sign * 2.0,4.0));
        ui.painter().add(Shape::line(points, ink));
    }
    ui.painter().line_segment([at(-5.0,0.0),at(5.0,0.0)], ink);
}

/// Vector icons painted by hand so the navigation never depends on glyphs that
/// the system CJK font may lack (egui would otherwise draw tofu boxes).
#[derive(Clone, Copy)]
pub(super) enum Icon {
    Network,
    Terminal,
    Bell,
    Help,
    Profile,
    Lock,
    Share,
    More,
    Copy,
    Devices,
    Star,
    Settings,
    Monitor,
    ControlCenter,
    SwitchScreen,
    Picture,
    Window,
    Volume,
    Usb,
    Cube,
    Grid,
    Fullscreen,
    Exit,
    ChevronRight,
    SignalBars,
    Check,
    WindowMinimize,
    WindowMaximize,
    WindowRestore,
    WindowClose,
    Shield,
    VolumeOff,
    Eye,
    EyeOff,
    Refresh,
}

pub(super) fn paint_icon(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32, bg: Option<Color32>) {
    paint_icon_at(ui.painter(), icon, center, size, color, bg);
}

/// Paints `icon` centred on `center`; `size` is the width/height of a 20-unit
/// design grid. `bg` fills the overlapping parts of layered icons.
pub(super) fn paint_icon_at(
    painter: &Painter,
    icon: Icon,
    center: Pos2,
    size: f32,
    color: Color32,
    bg: Option<Color32>,
) {
    let s = size / 20.0;
    let pt = |x: f32, y: f32| Pos2::new(center.x + x * s, center.y + y * s);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(pt(x0, y0), pt(x1, y1));
    let stroke = Stroke::new((1.7 * s).max(1.2), color);
    let radius = |r: f32| CornerRadius::same((r * s).round().max(1.0) as u8);
    match icon {
        Icon::Terminal => {
            painter.rect_stroke(rect(-9.0,-7.0,9.0,7.0), radius(2.), stroke, StrokeKind::Inside);
            painter.line_segment([pt(-5.,-2.5),pt(-2.,0.)],stroke);
            painter.line_segment([pt(-2.,0.),pt(-5.,2.5)],stroke);
            painter.line_segment([pt(0.,3.),pt(5.,3.)],stroke);
        }
        Icon::Network => {
            for x in [-6.0,6.0] {
                painter.line_segment([pt(0.0,-4.0),pt(x,5.0)],stroke);
                painter.circle(pt(x,5.0),3.0*s, bg.unwrap_or(SIDEBAR_BG),stroke);
            }
            painter.circle(pt(0.0,-5.5),3.0*s,bg.unwrap_or(SIDEBAR_BG),stroke);
        }
        Icon::Bell => {
            painter.add(Shape::closed_line(vec![pt(-7.0,5.0),pt(-5.0,1.8),pt(-5.0,-2.7),pt(-4.0,-5.0),pt(-2.0,-6.6),pt(0.0,-7.0),pt(2.0,-6.6),pt(4.0,-5.0),pt(5.0,-2.7),pt(5.0,1.8),pt(7.0,5.0)],stroke));
            painter.line_segment([pt(-1.9,7.8),pt(1.9,7.8)],stroke);
        }
        Icon::Help => {
            painter.circle_stroke(center,8.3*s,stroke);
            painter.text(center,Align2::CENTER_CENTER,"?", FontId::proportional(14.0*s),color);
        }
        Icon::Profile => {
            painter.circle_stroke(pt(0.0,-4.7),3.6*s,stroke);
            painter.add(Shape::closed_line(vec![pt(-7.0,7.5),pt(-6.3,4.0),pt(-4.0,2.0),pt(0.0,1.5),pt(4.0,2.0),pt(6.3,4.0),pt(7.0,7.5)],stroke));
        }
        Icon::Lock => {
            painter.rect_stroke(rect(-4.0,-8.0,4.0,3.0),radius(4.0),stroke,StrokeKind::Inside);
            painter.rect(rect(-6.0,-1.5,6.0,8.0),radius(2.0),CARD,stroke,StrokeKind::Inside);
        }
        Icon::Share => {
            painter.add(Shape::line(vec![pt(-4.0,-2.0),pt(-7.0,-2.0),pt(-7.0,8.0),pt(7.0,8.0),pt(7.0,-2.0),pt(4.0,-2.0)],stroke));
            painter.line_segment([pt(0.0,2.5),pt(0.0,-8.0)],stroke);
            painter.add(Shape::line(vec![pt(-3.6,-4.4),pt(0.0,-8.0),pt(3.6,-4.4)],stroke));
        }
        Icon::More => {
            for x in [-6.0,0.0,6.0] {painter.circle_filled(pt(x,0.0),1.65*s,color);}
        }
        Icon::Copy => {
            let size = Vec2::splat(size * 0.58);
            for offset in [-0.12, 0.12] {
                let r = Rect::from_center_size(center + Vec2::splat(offset * size.x), size);
                painter.rect_filled(r, 2.0, bg.unwrap_or(CARD));
                painter.rect_stroke(
                    r,
                    2.0,
                    Stroke::new(1.5_f32, color),
                    egui::StrokeKind::Inside,
                );
            }
        }
        Icon::Devices => {
            // Two overlapping displays, like the UU "我的设备" icon.
            painter.rect_stroke(rect(-8.2, -7.2, 3.8, 2.0), radius(2.2), stroke, StrokeKind::Inside);
            if let Some(bg) = bg {
                painter.rect_filled(rect(-3.8, -2.8, 9.8, 7.4), radius(2.4), bg);
            }
            painter.rect_stroke(rect(-3.8, -2.8, 9.8, 7.4), radius(2.2), stroke, StrokeKind::Inside);
        }
        Icon::Star => {
            let mut points = Vec::with_capacity(10);
            for i in 0..10 {
                let r = if i % 2 == 0 { 8.4 } else { 3.7 };
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                points.push(pt(a.cos() * r, a.sin() * r));
            }
            painter.add(Shape::closed_line(points, stroke));
        }
        Icon::Settings => {
            // Gear: ring plus eight teeth.
            painter.circle_stroke(center, 5.0 * s, Stroke::new((2.1 * s).max(1.4), color));
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = a.sin_cos();
                painter.line_segment(
                    [pt(cos * 5.5, sin * 5.5), pt(cos * 8.5, sin * 8.5)],
                    Stroke::new((2.4 * s).max(1.5), color),
                );
            }
        }
        Icon::Monitor => {
            let screen = rect(-8.6, -7.0, 8.6, 4.6);
            painter.rect_stroke(screen, radius(2.4), stroke, StrokeKind::Inside);
            let stand = Stroke::new((1.8 * s).max(1.2), color);
            painter.line_segment([pt(0.0, 4.6), pt(0.0, 7.6)], stand);
            painter.line_segment([pt(-4.8, 8.0), pt(4.8, 8.0)], stand);
        }
        Icon::ControlCenter => {
            // Two stacked toggle switches, matching UU's control-center glyph.
            let sw = Stroke::new((1.55 * s).max(1.1), color);
            painter.rect_stroke(rect(-8.2, -6.6, 8.2, -1.4), radius(2.6), sw, StrokeKind::Inside);
            painter.rect_stroke(rect(-8.2, 1.4, 8.2, 6.6), radius(2.6), sw, StrokeKind::Inside);
            painter.circle_filled(pt(-3.8, -4.0), 1.8 * s, color);
            painter.circle_filled(pt(3.8, 4.0), 1.8 * s, color);
        }
        Icon::SwitchScreen => {
            let sw = Stroke::new((1.6 * s).max(1.1), color);
            painter.rect_stroke(rect(-8.4, -7.2, 1.2, 1.6), radius(2.0), sw, StrokeKind::Inside);
            painter.line_segment([pt(0.4, 4.2), pt(8.4, 4.2)], sw);
            painter.add(Shape::line(vec![pt(5.2, 1.2), pt(8.4, 4.2), pt(5.2, 7.2)], sw));
            painter.line_segment([pt(-3.6, 1.6), pt(-3.6, 4.2)], sw);
        }
        Icon::Picture => {
            let sw = Stroke::new((1.6 * s).max(1.1), color);
            painter.rect_stroke(rect(-8.4, -6.6, 8.4, 6.6), radius(2.2), sw, StrokeKind::Inside);
            painter.add(Shape::line(
                vec![pt(-5.4, 3.8), pt(-2.0, 0.2), pt(0.2, 2.3), pt(2.4, 0.2), pt(5.6, 3.9)],
                sw,
            ));
            painter.circle_filled(pt(-4.2, -3.0), 1.5 * s, color);
        }
        Icon::Window => {
            let sw = Stroke::new((1.6 * s).max(1.1), color);
            painter.rect_stroke(rect(-8.2, -6.8, 8.2, 6.8), radius(2.2), sw, StrokeKind::Inside);
            painter.line_segment([pt(-8.2, -2.6), pt(8.2, -2.6)], sw);
            painter.line_segment([pt(-5.2, -4.7), pt(-4.0, -4.7)], sw);
            painter.line_segment([pt(-2.2, -4.7), pt(-1.0, -4.7)], sw);
        }
        Icon::Volume => {
            let sw = Stroke::new((1.55 * s).max(1.1), color);
            painter.rect_filled(rect(-8.4, -2.8, -4.4, 2.8), radius(1.0), color);
            painter.add(Shape::convex_polygon(
                vec![pt(-4.6, -2.8), pt(0.2, -6.6), pt(0.2, 6.6), pt(-4.6, 2.8)],
                color,
                Stroke::NONE,
            ));
            for r in [3.8_f32, 6.6_f32] {
                let pts: Vec<Pos2> = (0..=16)
                    .map(|i| {
                        let a = -std::f32::consts::FRAC_PI_3
                            + (i as f32 / 16.0) * std::f32::consts::PI * 2.0 / 3.0;
                        pt(0.4 + a.cos() * r, a.sin() * r)
                    })
                    .collect();
                painter.add(Shape::line(pts, sw));
            }
        }
        Icon::Usb => {
            let sw = Stroke::new((1.5 * s).max(1.1), color);
            painter.line_segment([pt(0.0, -6.8), pt(0.0, 7.0)], sw);
            painter.add(Shape::convex_polygon(
                vec![pt(-2.2, -5.0), pt(2.2, -5.0), pt(0.0, -8.4)],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([pt(0.0, 3.0), pt(-5.0, 0.4)], sw);
            painter.line_segment([pt(-5.0, 0.4), pt(-5.0, -1.6)], sw);
            painter.circle_filled(pt(-5.0, -2.9), 1.5 * s, color);
            painter.line_segment([pt(0.0, 1.2), pt(5.0, -1.4)], sw);
            painter.line_segment([pt(5.0, -1.4), pt(5.0, -3.0)], sw);
            painter.rect_filled(rect(3.7, -4.9, 6.3, -2.6), radius(0.8), color);
            painter.circle_filled(pt(0.0, 7.4), 1.5 * s, color);
        }
        Icon::Cube => {
            let sw = Stroke::new((1.55 * s).max(1.1), color);
            painter.add(Shape::line(
                vec![
                    pt(0.0, -8.4),
                    pt(7.3, -4.2),
                    pt(7.3, 4.2),
                    pt(0.0, 8.4),
                    pt(-7.3, 4.2),
                    pt(-7.3, -4.2),
                    pt(0.0, -8.4),
                ],
                sw,
            ));
            painter.line_segment([pt(0.0, -8.4), pt(0.0, 0.0)], sw);
            painter.line_segment([pt(-7.3, -4.2), pt(0.0, 0.0)], sw);
            painter.line_segment([pt(7.3, -4.2), pt(0.0, 0.0)], sw);
            painter.line_segment([pt(0.0, 0.0), pt(0.0, 8.4)], sw);
        }
        Icon::Grid => {
            let sw = Stroke::new((1.65 * s).max(1.15), color);
            for (x, y) in [(-7.6_f32, -7.6_f32), (1.2, -7.6), (-7.6, 1.2), (1.2, 1.2)] {
                painter.rect_stroke(
                    rect(x, y, x + 6.4, y + 6.4),
                    radius(1.8),
                    sw,
                    StrokeKind::Inside,
                );
            }
        }
        Icon::Fullscreen => {
            let sw = Stroke::new((1.8 * s).max(1.2), color);
            let e = 7.8;
            let l = 4.2;
            painter.add(Shape::line(vec![pt(-e, -e + l), pt(-e, -e), pt(-e + l, -e)], sw));
            painter.add(Shape::line(vec![pt(e - l, -e), pt(e, -e), pt(e, -e + l)], sw));
            painter.add(Shape::line(vec![pt(e, e - l), pt(e, e), pt(e - l, e)], sw));
            painter.add(Shape::line(vec![pt(-e + l, e), pt(-e, e), pt(-e, e - l)], sw));
        }
        Icon::Exit => {
            let sw = Stroke::new((1.7 * s).max(1.2), color);
            painter.add(Shape::line(
                vec![pt(1.0, -7.4), pt(-7.2, -7.4), pt(-7.2, 7.4), pt(1.0, 7.4)],
                sw,
            ));
            painter.line_segment([pt(-2.8, 0.0), pt(8.2, 0.0)], sw);
            painter.add(Shape::line(vec![pt(4.8, -3.0), pt(8.2, 0.0), pt(4.8, 3.0)], sw));
        }
        Icon::ChevronRight => {
            painter.add(Shape::line(
                vec![pt(-2.4, -4.3), pt(2.0, 0.0), pt(-2.4, 4.3)],
                Stroke::new((1.7 * s).max(1.2), color),
            ));
        }
        Icon::SignalBars => {
            for (x, top) in [(-6.0_f32, 2.2_f32), (-2.0, -0.6), (2.0, -3.6), (6.0, -6.8)] {
                painter.rect_filled(
                    rect(x - 1.5, top, x + 1.5, 7.6),
                    radius(1.0),
                    color,
                );
            }
        }
        Icon::Check => {
            painter.add(Shape::line(
                vec![pt(-6.2, 0.2), pt(-2.2, 4.4), pt(6.4, -5.0)],
                Stroke::new((2.0 * s).max(1.4), color),
            ));
        }
        Icon::WindowMinimize => {
            painter.line_segment(
                [pt(-4.6, 0.0), pt(4.6, 0.0)],
                Stroke::new((1.5 * s).max(1.2), color),
            );
        }
        Icon::WindowMaximize => {
            painter.rect_stroke(
                rect(-4.7, -4.7, 4.7, 4.7),
                radius(0.8),
                Stroke::new((1.4 * s).max(1.1), color),
                StrokeKind::Inside,
            );
        }
        Icon::WindowRestore => {
            let sw = Stroke::new((1.4 * s).max(1.1), color);
            painter.rect_stroke(rect(-4.8, -1.6, 1.6, 4.8), radius(0.8), sw, StrokeKind::Inside);
            painter.add(Shape::line(
                vec![pt(-1.6, -4.8), pt(4.8, -4.8), pt(4.8, 1.6)],
                sw,
            ));
        }
        Icon::WindowClose => {
            let sw = Stroke::new((1.45 * s).max(1.15), color);
            painter.line_segment([pt(-4.4, -4.4), pt(4.4, 4.4)], sw);
            painter.line_segment([pt(-4.4, 4.4), pt(4.4, -4.4)], sw);
        }
        Icon::Shield => {
            let sw = Stroke::new((1.55 * s).max(1.15), color);
            painter.add(Shape::line(
                vec![
                    pt(0.0, -8.0),
                    pt(6.4, -5.6),
                    pt(6.4, -0.2),
                    pt(5.0, 4.2),
                    pt(0.0, 8.0),
                    pt(-5.0, 4.2),
                    pt(-6.4, -0.2),
                    pt(-6.4, -5.6),
                    pt(0.0, -8.0),
                ],
                sw,
            ));
        }
        Icon::VolumeOff => {
            let sw = Stroke::new((1.55 * s).max(1.15), color);
            painter.rect_filled(rect(-8.4, -2.8, -4.4, 2.8), radius(1.0), color);
            painter.add(Shape::convex_polygon(
                vec![pt(-4.6, -2.8), pt(0.2, -6.6), pt(0.2, 6.6), pt(-4.6, 2.8)],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([pt(3.0, -3.4), pt(8.2, 3.4)], sw);
            painter.line_segment([pt(3.0, 3.4), pt(8.2, -3.4)], sw);
        }
        Icon::Eye | Icon::EyeOff => {
            let sw = Stroke::new((1.55 * s).max(1.15), color);
            painter.add(Shape::line(
                vec![
                    pt(-8.4, 0.0),
                    pt(-4.8, -4.2),
                    pt(0.0, -5.6),
                    pt(4.8, -4.2),
                    pt(8.4, 0.0),
                ],
                sw,
            ));
            painter.add(Shape::line(
                vec![
                    pt(-8.4, 0.0),
                    pt(-4.8, 4.2),
                    pt(0.0, 5.6),
                    pt(4.8, 4.2),
                    pt(8.4, 0.0),
                ],
                sw,
            ));
            painter.circle_filled(center, 2.4 * s, color);
            if matches!(icon, Icon::EyeOff) {
                painter.line_segment([pt(-6.8, 6.8), pt(6.8, -6.8)], sw);
            }
        }
        Icon::Refresh => {
            let sw = Stroke::new((1.65 * s).max(1.15), color);
            let arc = |start: f32, end: f32| -> Vec<Pos2> {
                (0..=18)
                    .map(|i| {
                        let a = start + (i as f32 / 18.0) * (end - start);
                        pt(a.cos() * 6.4, a.sin() * 6.4)
                    })
                    .collect()
            };
            painter.add(Shape::line(
                arc(-std::f32::consts::FRAC_PI_2 - 1.4, -std::f32::consts::FRAC_PI_2 + 1.8),
                sw,
            ));
            painter.add(Shape::line(
                arc(std::f32::consts::FRAC_PI_2 - 1.4, std::f32::consts::FRAC_PI_2 + 1.8),
                sw,
            ));
            painter.add(Shape::line(
                vec![pt(4.2, -7.8), pt(6.9, -5.0), pt(3.8, -3.4)],
                sw,
            ));
            painter.add(Shape::line(
                vec![pt(-4.2, 7.8), pt(-6.9, 5.0), pt(-3.8, 3.4)],
                sw,
            ));
        }
    }
}

/// Platform tile used in the sidebar and device lists: blue rounded square
/// with a white Windows grid / Apple silhouette / monitor glyph.
pub(super) fn platform_badge(ui: &mut Ui, platform: &str, size: f32, muted: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    platform_badge_at(ui.painter(), platform, rect.center(), size, muted);
}

pub(super) fn platform_badge_at(
    painter: &Painter,
    platform: &str,
    center: Pos2,
    size: f32,
    muted: bool,
) {
    let tile = Rect::from_center_size(center, Vec2::splat(size));
    let fill = if muted {
        Color32::from_rgb(190, 195, 203)
    } else {
        ACCENT
    };
    painter.rect_filled(tile, (size * 0.25).max(3.0), fill);
    platform_symbol(painter,platform,center,size,fill,Color32::WHITE);
}

fn platform_symbol(painter:&Painter,platform:&str,center:Pos2,size:f32,fill:Color32,paper:Color32){
    let s = size / 24.0;
    let pt = |x: f32, y: f32| Pos2::new(center.x + x * s, center.y + y * s);
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::from_min_max(pt(x0, y0), pt(x1, y1))
    };
    match platform {
        "windows" => {
            for (x0, y0, x1, y1) in [
                (-7.2, -7.2, -0.8, -0.8),
                (0.8, -7.2, 7.2, -0.8),
                (-7.2, 0.8, -0.8, 7.2),
                (0.8, 0.8, 7.2, 7.2),
            ] {
                painter.rect_filled(r(x0, y0, x1, y1), 0.5, paper);
            }
        }
        "macos" => {
            // Stylised apple: body from overlapping circles, a leaf and a bite.
            painter.circle_filled(pt(-2.5, 1.6), 4.6 * s, paper);
            painter.circle_filled(pt(2.5, 1.6), 4.6 * s, paper);
            painter.circle_filled(pt(0.0, 4.0), 4.6 * s, paper);
            painter.circle_filled(pt(-2.0, -2.0), 4.4 * s, paper);
            painter.circle_filled(pt(2.0, -2.0), 4.4 * s, paper);
            let leaf = vec![
                pt(0.2, -4.4),
                pt(2.8, -8.0),
                pt(5.2, -7.4),
                pt(3.4, -4.4),
            ];
            painter.add(Shape::convex_polygon(leaf, paper, Stroke::NONE));
            painter.circle_filled(pt(6.6, 0.8), 2.6 * s, fill);
        }
        _ => {
            // Linux / unknown: monitor outline.
            let sw = Stroke::new((1.8 * s).max(1.2), paper);
            painter.rect_stroke(r(-7.4, -6.0, 7.4, 3.4), (1.8 * s).max(1.0) as u8, sw, StrokeKind::Inside);
            painter.line_segment([pt(0.0, 3.4), pt(0.0, 6.4)], sw);
            painter.line_segment([pt(-4.2, 7.0), pt(4.2, 7.0)], sw);
        }
    }
}

/// macOS-style traffic-light window buttons drawn at the top-left of the
/// custom title bar (red = close, yellow = minimize, green = maximize/restore).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TrafficAction {
    Close,
    Minimize,
    Maximize,
}

pub(super) fn traffic_lights(
    ui: &mut Ui,
    height: f32,
    maximize_enabled: bool,
    maximized: bool,
    session: bool,
) -> Option<TrafficAction> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for (index, kind) in [
            TrafficAction::Close,
            TrafficAction::Minimize,
            TrafficAction::Maximize,
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = kind != TrafficAction::Maximize || maximize_enabled;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(15.0, height), Sense::click());
            let center = rect.center();
            let hovered = enabled && response.hovered();
            let base = match kind {
                TrafficAction::Close => Color32::from_rgb(255, 95, 87),
                TrafficAction::Minimize => Color32::from_rgb(254, 188, 46),
                TrafficAction::Maximize => {
                    if maximize_enabled {
                        Color32::from_rgb(40, 200, 64)
                    } else {
                        Color32::from_rgb(205, 209, 216)
                    }
                }
            };
            ui.painter().circle_filled(center, 6.0, base);
            if hovered {
                let ink = Color32::from_rgb(70, 45, 28);
                let (icon, size) = match kind {
                    TrafficAction::Close => (Icon::WindowClose, 8.5),
                    TrafficAction::Minimize => (Icon::WindowMinimize, 8.5),
                    TrafficAction::Maximize => {
                        if session {
                            (Icon::Fullscreen, 8.5)
                        } else if maximized {
                            (Icon::WindowRestore, 8.5)
                        } else {
                            (Icon::WindowMaximize, 8.5)
                        }
                    }
                };
                paint_icon_at(ui.painter(), icon, center, size, ink, None);
            }
            if enabled {
                let tip = match kind {
                    TrafficAction::Close => "关闭",
                    TrafficAction::Minimize => "最小化",
                    TrafficAction::Maximize => {
                        if session {
                            "进入全屏幕"
                        } else if !maximize_enabled {
                            "最大化（连接后可调整窗口）"
                        } else if maximized {
                            "还原"
                        } else {
                            "最大化"
                        }
                    }
                };
                let response = response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tip);
                if response.clicked() {
                    clicked = Some(kind);
                }
            } else if kind == TrafficAction::Maximize {
                let _ = response.on_hover_text("最大化（连接后可调整窗口）");
            }
            let _ = index;
        }
    });
    clicked
}

/// Square ghost icon button used in headers, cards and toolbars.
pub(super) fn icon_button(ui: &mut Ui, icon: Icon, size: f32, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 8.0, TOOLBAR_HOVER);
    }
    paint_icon_at(
        ui.painter(),
        icon,
        rect.center(),
        (size * 0.52).clamp(14.0, 19.0),
        if hovered { TEXT } else { MUTED },
        None,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

pub(super) fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

pub(super) fn primary_button(ui: &mut Ui, label: &str, height: f32) -> egui::Response {
    let width = ui.available_width();
    ui.add(
        Button::new(
            RichText::new(label)
                .size(14.5)
                .family(crate::fonts::semibold_family())
                .color(ON_ACCENT),
        )
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(255)
        .min_size(Vec2::new(width, height)),
    )
}

pub(super) fn secondary_button(ui: &mut Ui, label: &str, height: f32) -> egui::Response {
    let width = ui.available_width();
    ui.add(
        Button::new(RichText::new(label).size(14.0).color(TEXT))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(255)
            .min_size(Vec2::new(width, height)),
    )
}

pub(super) fn error_banner(ui: &mut Ui, text: &str) {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(229, 72, 77, 20))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(229, 72, 77, 70)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(12.5).color(DANGER)).wrap());
        });
}


pub(super) fn screenshot_job_from_env() -> Option<ScreenshotJob> {
    let path = std::env::var_os("YUANLIAN_SCREENSHOT")?;
    let delay_ms = std::env::var("YUANLIAN_SCREENSHOT_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1500);
    let exit_after = std::env::var("YUANLIAN_SCREENSHOT_EXIT").is_ok_and(|value| value == "1");
    Some(ScreenshotJob {
        path: std::path::PathBuf::from(path),
        due: Instant::now() + Duration::from_millis(delay_ms),
        requested: false,
        saved: false,
        exit_after,
    })
}

fn run_screenshot_job(ctx: &Context, job: &mut ScreenshotJob) -> bool {
    if job.saved {
        return false;
    }
    let image = ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(image) = image {
        let [width, height] = image.size;
        let rgba = image.as_raw();
        let saved = image::save_buffer_with_format(
            &job.path,
            rgba,
            width as u32,
            height as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        );
        match saved {
            Ok(()) => eprintln!("[debug] screenshot saved: {} ({width}x{height})", job.path.display()),
            Err(error) => eprintln!("[debug] failed to save screenshot: {error}"),
        }
        job.saved = true;
        return job.exit_after;
    }
    if !job.requested && Instant::now() >= job.due {
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        job.requested = true;
    }
    if job.requested {
        ctx.request_repaint_after(Duration::from_millis(30));
    } else {
        ctx.request_repaint_after(job.due.saturating_duration_since(Instant::now()));
    }
    false
}

impl SessionWindow {
    /// Local-only keyboard shortcuts for the connected window (not forwarded to the peer).
    fn handle_local_shortcuts(&mut self, ctx: &Context) {
        let (toggle_fullscreen, next_monitor) = ctx.input(|i| {
            let m = i.modifiers;
            let combo = (m.ctrl || m.command) && m.alt;
            (
                combo && i.key_pressed(egui::Key::F),
                combo && i.key_pressed(egui::Key::ArrowRight),
            )
        });
        if next_monitor {
            self.send_host_control("next_monitor", None);
        }
        if toggle_fullscreen {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
        }
        // Swallow the combos so the remote computer does not also receive them.
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Key { key, modifiers, .. } => {
                    let combo = modifiers.alt && (modifiers.ctrl || modifiers.command);
                    !(combo && matches!(key, egui::Key::F | egui::Key::ArrowRight))
                }
                _ => true,
            });
        });
    }

    pub(super) fn handle_session_input(&mut self, ctx: &Context, blocked: bool, platform: &str, keys: input::MacKeys) {
        if blocked {
            if !self.input.is_empty() {
                let mut out = Vec::new();
                self.input.release_all(&mut out);
                self.send_msgs(&out);
            }
            return;
        }
        let local_mac = cfg!(target_os = "macos");
        let mapped = |m: &egui::Modifiers| keys.map(Mods::from_egui(m), local_mac, platform);
        let primary = keys.map(Mods { meta: local_mac, ctrl: !local_mac, ..Mods::default() }, local_mac, platform);
        let (events, current_mods, current_focus, hover_pos) = ctx.input(|i| {
            (
                i.events.clone(),
                mapped(&i.modifiers),
                i.focused,
                i.pointer.hover_pos(),
            )
        });

        let mut out: Vec<String> = Vec::new();
        if !current_focus {
            self.remote_copy = None;
            if !self.input.is_empty() {
                self.input.release_all(&mut out);
                self.send_msgs(&out);
            }
            return;
        }

        // Clicking the remote screen takes keyboard focus away from the "send text" box.
        let stage = self.stage_rect;
        if self.text_focus {
            let clicked_stage = events.iter().any(|event| match event {
                egui::Event::PointerButton { pos, pressed: true, .. } => {
                    stage.is_some_and(|rect| rect.contains(*pos))
                }
                _ => false,
            });
            if clicked_stage {
                self.text_focus = false;
                ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
            }
        }

        for event in &events {
            match event {
                egui::Event::PointerMoved(pos) => {
                    if let Some(rect) = stage {
                        if rect.contains(*pos) {
                            let (x, y) = normalize_in(rect, *pos);
                            self.input.mouse_move(x, y, &mut out);
                        }
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let Some(name) = button_name(*button) else { continue; };
                    let inside = stage.is_some_and(|rect| rect.contains(*pos));
                    if *pressed {
                        if let Some(rect) = stage {
                            if inside {
                                let (x, y) = normalize_in(rect, *pos);
                                self.input.mouse_move(x, y, &mut out);
                                self.input.mouse_down(name, &mut out);
                                continue;
                            }
                        }
                        // Clicking the toolbar (or letterbox) must not leave remote keys held.
                        self.input.release_all(&mut out);
                    } else if self.input.has_button(name) {
                        if let Some(rect) = stage {
                            let (x, y) = normalize_in(rect, *pos);
                            self.input.mouse_move(x, y, &mut out);
                        }
                        self.input.mouse_up(name, &mut out);
                    }
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    if let (Some(rect), Some(pos)) = (stage, hover_pos) {
                        if rect.contains(pos) {
                            let (dx, dy) = input::wheel_delta(*unit, *delta);
                            self.input.wheel(dx, dy, &mut out);
                        }
                    }
                }
                egui::Event::Key { key, physical_key, pressed, repeat, modifiers } => {
                    if self.text_focus {
                        continue;
                    }
                    // Modifier changes arrive as their own events; mirror them before the key itself.
                    self.input.sync_modifiers(mapped(modifiers), &mut out);
                    if *repeat {
                        continue;
                    }
                    let code = (*physical_key)
                        .and_then(code_for_key)
                        .or_else(|| code_for_key(*key));
                    if let Some(code) = code {
                        // An image on the clipboard produces no egui Event::Paste
                        // (only text does). Send the local screenshot right before
                        // the paste keystroke so the remote paste uses fresh data.
                        let primary = modifiers.command || modifiers.mac_cmd || modifiers.ctrl;
                        if *pressed && !*repeat && code == "KeyV" && primary {
                            let sync_image = self.shared.lock().unwrap_or_else(|e| e.into_inner()).clipboard_enabled;
                            if sync_image {
                                if let Some(frame) = crate::clipboard::local_image_frame() {
                                    self.send_binary(frame);
                                }
                            }
                        }
                        if *pressed {
                            self.input.key_down(code, &mut out);
                        } else {
                            self.input.key_up(code, &mut out);
                        }
                    }
                }
                egui::Event::Copy | egui::Event::Cut if !self.text_focus => {
                    let code = if matches!(event, egui::Event::Cut) { "KeyX" } else { "KeyC" };
                    self.input.clipboard_shortcut(code, primary, &mut out);
                    self.remote_copy = Some(Instant::now());
                }
                egui::Event::Paste(text) if !self.text_focus => {
                    // A rapid copy/paste within the remote desktop can beat the return trip.
                    let just_copied = self.remote_copy.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
                    if !just_copied && self.shared.lock().unwrap_or_else(|e| e.into_inner()).clipboard_enabled {
                        if crate::clipboard::sanitize_clipboard_text(text).is_none() {
                            self.ui.toast("仅支持粘贴最多 32768 个字符的纯文本", true);
                            continue;
                        }
                        out.push(crate::clipboard::clipboard_message(text));
                    }
                    self.input.clipboard_shortcut("KeyV", primary, &mut out);
                }
                _ => {}
            }
        }

        if !self.text_focus {
            self.input.sync_modifiers(current_mods, &mut out);
        }
        if !out.is_empty() {
            self.send_msgs(&out);
        }
    }
}

/// Keep the render scale and hit testing in the same coordinate space. Only
/// the home viewport uses the compact layout, even when sessions are open.
#[cfg(windows)]
pub(crate) fn scale_home_input(input: &mut egui::RawInput) {
    if input.viewport_id != egui::ViewportId::ROOT {
        return;
    }
    let Some(view) = input.viewports.get_mut(&input.viewport_id) else {
        return;
    };
    view.native_pixels_per_point = Some(view.native_pixels_per_point.unwrap_or(1.0) * HOME_SCALE);
    view.monitor_size = view.monitor_size.map(|s| s / HOME_SCALE);
    view.inner_rect = view.inner_rect.map(|r| r / HOME_SCALE);
    view.outer_rect = view.outer_rect.map(|r| r / HOME_SCALE);
    input.screen_rect = input.screen_rect.map(|r| r / HOME_SCALE);
    for event in &mut input.events {
        match event {
            egui::Event::PointerMoved(pos)
            | egui::Event::PointerButton { pos, .. }
            | egui::Event::Touch { pos, .. } => *pos = *pos / HOME_SCALE,
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => {
                *delta /= HOME_SCALE;
            }
            _ => {}
        }
    }
}

impl eframe::App for App {
    #[cfg(windows)]
    fn raw_input_hook(&mut self, _: &Context, input: &mut egui::RawInput) {
        scale_home_input(input);
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { [0.0; 4] }
}

impl App {
    pub(crate) fn draw(&mut self, ctx: &Context) {
        let rt = self.ui.host.runtime.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let cfg = self.ui.host.config_snapshot();
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(tray) = &mut self.tray {
            if tray.poll() {
                self.tab = HomeTab::Settings;
            }
            // Both the custom X and native close requests arrive here. Session
            // viewports retain their own close/disconnect handling.
            if ctx.input(|i| i.viewport().close_requested())
                && !self.updater.installing()
                && tray.hide()
            {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
        self.poll_monitors();
        #[cfg(target_os = "linux")]
        self.poll_identity();
        self.ui_top_bar(ctx, &rt, &cfg);
        if self.tab != HomeTab::Lan { self.discovery = None; }
        self.ssh.poll();
        match self.tab {
            HomeTab::Ssh => self.ui_ssh(ctx, &rt, &cfg),
            HomeTab::Lan => self.ui_lan(ctx, &rt, &cfg),
            HomeTab::Remote => self.ui_dashboard(ctx, &rt, &cfg),
            HomeTab::Devices => self.ui_devices_tab(ctx, &rt, &cfg),
            HomeTab::Settings => self.ui_settings_tab(ctx, &rt, &cfg),
        }
        self.ui.ui_files(ctx, rt.files.as_ref(), None, false, rt.connected.as_ref().and_then(|c|c.viewer.as_ref()).map(|v|v.name.as_str()).unwrap_or("远端设备"));
        self.ui.ui_about_window(ctx);
        self.ui.ui_toast_overlay(ctx);
        // winit positions the native IME popup in unscaled window coordinates.
        #[cfg(windows)]
        ctx.output_mut(|output| {
            if let Some(ime) = &mut output.ime {
                ime.rect = ime.rect * HOME_SCALE;
                ime.cursor_rect = ime.cursor_rect * HOME_SCALE;
            }
        });
        self.windows.retain(|window| !window.session.lock().unwrap_or_else(|e| e.into_inner()).closed);
        for window in &self.windows {
            let session = window.session.clone();
            let rt = self.rt.clone();
            ctx.show_viewport_deferred(window.viewport, window.builder.clone(), move |ctx, _| {
                let mut s = session.lock().unwrap_or_else(|e| e.into_inner());
                s.update_window(ctx);
                // Consume the menu click in this pass, even if the home window is hidden.
                if !s.closed {
                    let (endpoint, backend, peer) = {
                        let guard = s.shared.lock().unwrap_or_else(|e| e.into_inner());
                        match &guard.status {
                            ControlStatus::Connected { peer_name, .. } if !s.view_only =>
                                (guard.files.clone(), guard.file_backend.clone(), peer_name.clone()),
                            _ => (None, None, String::new()),
                        }
                    };
                    s.ui.ui_files(ctx, endpoint.as_ref(), backend.map(|c| (c, rt.clone())), true, &peer);
                }
            });
        }
        if let Some(job) = &mut self.screenshot {
            if run_screenshot_job(ctx, job) { ctx.send_viewport_cmd(ViewportCommand::Close); }
        }
        ctx.request_repaint_after(Duration::from_millis(120));
    }
}

impl SessionWindow {
    fn update_window(&mut self, ctx: &Context) {
        let closing = self.closed || ctx.input(|i| i.viewport().close_requested());
        if closing { self.close(ctx); }
        let focused = ctx.input(|i| i.focused);
        if let Some(conn) = &self.conn {
            conn.set_workspace_focus(focused, self.terminal.visible);
        }
        let (status, frame_gen, next_frame, rtt, audio_active, files) = {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if !closing && guard.repaint.is_none() {guard.repaint=Some((ctx.clone(),ctx.viewport_id()));}
            (guard.status.clone(), guard.frame_gen, guard.frame.clone(), guard.rtt_ms, guard.audio_active, guard.files.clone())
        };
        let connected = status.is_connected();

        let host_rt = self.ui.host.runtime.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let host_cfg = self.ui.host.config_snapshot();
        let host_pending = host_rt.pending_approval.is_some();

        if let Some(fullscreen) = ctx.input(|i| i.viewport().fullscreen) {
            self.fullscreen = fullscreen;
        }

        // Leaving the connected state (disconnect, error, peer gone): release everything remote.
        if self.was_connected && !connected {
            self.texture=None;
            self.renderer.picture=None;
            self.stage_rect=None;
            let mut out = Vec::new();
            self.input.release_all(&mut out);
            self.send_msgs(&out);
            self.input.reset();
            self.text_focus = false;
            self.text_input.clear();
            self.reset_metrics();
            ctx.memory_mut(|m| m.surrender_focus(send_text_id()));
            if self.fullscreen {
                self.fullscreen = false;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
        }
        self.was_connected = connected;

        if connected {
            if self.session_started.is_none() {
                self.session_started = Some(Instant::now());
            }
            if self.screenshot.is_some() && !self.screenshot_connected_applied {
                self.screenshot_connected_applied = true;
                if let Some(size) = self.screenshot_size {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                }
                match self.screenshot_open.as_deref() {
                    Some("control") => self.show_control_center = true,
                    Some("stats") => self.show_net_stats = true,
                    Some(value) if value.starts_with("control:") => {
                        self.show_control_center = true;
                        self.control_submenu = match &value["control:".len()..] {
                            "display" => Some(ControlSubmenu::Display),
                            "quality" => Some(ControlSubmenu::Quality),
                            "window" => Some(ControlSubmenu::Window),
                            "sound" => Some(ControlSubmenu::Sound),
                            "peripherals" => Some(ControlSubmenu::Peripherals),
                            "tools" => Some(ControlSubmenu::Tools),
                            "more" => Some(ControlSubmenu::More),
                            _ => None,
                        };
                    }
                    _ => {}
                }
            }
            if self.screenshot.is_some() && !self.screenshot_control_applied {
                if self
                    .session_started
                    .is_some_and(|start| start.elapsed() >= Duration::from_millis(1500))
                {
                    self.screenshot_control_applied = true;
                    match self.screenshot_control.as_deref() {
                        Some("next_monitor") => self.send_host_control("next_monitor", None),
                        Some(value) if value.starts_with("quality:") => {
                            self.send_host_control("quality", Some(&value["quality:".len()..]));
                        }
                        _ => {}
                    }
                }
            }
        } else {
            self.session_started = None;
        }

        if matches!(status, ControlStatus::Idle) {
            self.conn = None;
            self.texture = None;
            self.stage_rect = None;
            self.frame_gen_seen = frame_gen;
        }

        let terminal_client = if connected && !closing && !self.view_only {
            self.shared.lock().unwrap().terminal.clone()
        } else { None };
        if !connected || closing || self.view_only { self.terminal.hide(); }
        self.terminal.tick(terminal_client, focused && !host_pending && !self.show_control_center && !self.show_net_stats);
        if connected {
            if frame_gen != self.frame_gen_seen {
                if let Some(frame) = next_frame {
                    self.apply_frame(ctx, frame);
                }
                self.frame_gen_seen = frame_gen;
            }
            self.update_fps();
            self.update_bandwidth();
            if let ControlStatus::Connected { platform, .. } = &status {
                let using_tab = if self.fullscreen {
                    let popup_hovered = ctx.input(|i| i.pointer.hover_pos().is_some_and(|p|
                        [self.control_menu_rect, self.control_submenu_rect, self.stats_popup_rect]
                            .into_iter().flatten().any(|r|r.expand(6.).contains(p))));
                    let using = self.floating.show(ctx, popup_hovered || self.text_focus);
                    if self.floating.docked && (self.show_control_center || self.show_net_stats) {
                        self.close_session_popups(ctx);
                    }
                    using
                } else {
                    self.floating = Default::default();
                    false
                };
                let input_blocked = self.terminal.visible || closing || !focused || host_pending || self.shared.lock().unwrap_or_else(|e|e.into_inner()).desktop_paused
                    || files.as_ref().is_some_and(|f| f.status().pending.is_some())
                    || self.view_only
                    || self.show_control_center
                    || self.show_net_stats;
                if !self.terminal.visible && !closing && focused && !host_pending && !self.show_control_center && !self.show_net_stats {
                    self.handle_local_shortcuts(ctx);
                }
                self.handle_session_input(ctx, input_blocked || using_tab, platform, host_cfg.mac_keys);
                let (clipboard_error, audio_error, audio_remote_error, session_notice) = {
                    let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        std::mem::take(&mut guard.clipboard_error),
                        guard.audio_error.clone(),
                        guard.audio_remote_error.clone(),
                        guard.session_notice.take(),
                    )
                };
                if clipboard_error { self.ui.toast("剪贴板写入失败，请关闭占用剪贴板的程序后重试", true); }
                if let Some((ok, message)) = session_notice {
                    self.ui.toast(message, !ok);
                }
                let audio_issue = if let Some(error) = audio_error {
                    Some(format!("无法播放远程声音：{error}"))
                } else {
                    audio_remote_error.map(|reason| {
                        if reason.is_empty() {
                            "对方未能共享系统声音，本次会话仅共享画面".to_string()
                        } else {
                            format!("对方未能共享系统声音：{reason}")
                        }
                    })
                };
                if let Some(issue) = audio_issue {
                    if self.audio_error_shown.as_deref() != Some(issue.as_str()) {
                        self.ui.toast(issue.clone(), true);
                        self.audio_error_shown = Some(issue);
                    }
                } else if audio_active {
                    self.audio_silent_warned = false;
                } else if focused && !self.audio_silent_warned
                    && self
                        .session_started
                        .is_some_and(|start| start.elapsed() >= Duration::from_secs(6))
                {
                    self.audio_silent_warned = true;
                    self.ui.toast(
                        "未收到对方系统声音：请确认被控端开启了「共享本机系统声音」且正在播放声音",
                        true,
                    );
                }
            }
        }

        self.ui_session(ctx, &status, rtt, audio_active, &host_rt, &host_cfg);
        let (count,screens,live)={
            let s=self.shared.lock().unwrap();
            (s.monitor_count,s.screens.clone(),!s.desktop_paused && s.link.as_ref().is_some_and(|l|l.live()))
        };
        if !connected || closing || !live{self.overview.active=false;}
        if let Some(active)=self.overview.draw(ctx,count,screens){
            self.send_host_control("overview",Some(if active{"on"}else{"off"}));
        }
        self.ui.ui_about_window(ctx);
        self.ui.ui_toast_overlay(ctx);

        if self.closed {return;}
        if matches!(status, ControlStatus::Idle) {
            // Poll the host runtime (online state, approvals, logs) a few times per second.
            ctx.request_repaint_after(Duration::from_millis(120));
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        if let Some(job) = &mut self.screenshot {
            if run_screenshot_job(ctx, job) {
                self.close(ctx);
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
            }
        }
    }
}

impl WindowUi {
    pub(super) fn ui_toast_overlay(&mut self, ctx: &Context) {
        let Some((text, is_error, at)) = &self.toast else { return; };
        if at.elapsed() > Duration::from_secs(4) {
            self.toast = None;
            return;
        }
        let (fg, fill, border) = if *is_error {
            (
                Color32::from_rgb(252, 165, 165),
                Color32::from_rgba_unmultiplied(58, 24, 32, 245),
                Color32::from_rgba_unmultiplied(248, 113, 113, 140),
            )
        } else {
            (
                Color32::from_rgb(153, 246, 228),
                Color32::from_rgba_unmultiplied(10, 34, 38, 245),
                Color32::from_rgba_unmultiplied(45, 212, 191, 130),
            )
        };
        egui::Area::new(Id::new("app_toast"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -68.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(RichText::new(text.as_str()).size(12.5).color(fg)).wrap(),
                        );
                    });
            });
    }
}

impl WindowUi {
    fn ui_about_window(&mut self, ctx: &Context) {
        if !self.show_about {
            return;
        }
        let cfg = self.host.config_snapshot();
        let mut open = true;
        egui::Window::new("关于远联")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.horizontal(|ui| {
                    brand_mark(ui, 38.0);
                    ui.vertical(|ui| {
                        ui.label(title("远联", 18.0));
                        ui.label(
                            RichText::new(format!("版本 v{} · {}", env!("CARGO_PKG_VERSION"), crate::host_config::platform_name()))
                                .size(11.5)
                                .color(DIM),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.add(
                    Label::new(
                        RichText::new("跨平台原生远程桌面：同一个客户端既能接受别人的远程协助，也能远程控制另一台电脑。无需注册登录，通过你自己的服务器中继连接。")
                            .size(12.5)
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(RichText::new(format!("本机设备：{}（{}）", cfg.id.as_deref().map(protocol::format_device_id).unwrap_or_else(|| "等待分配".to_string()), cfg.name)).size(12.0).color(TEXT));
                ui.label(RichText::new(format!("中继服务器：{}", cfg.server)).size(12.0).color(MUTED));
                ui.label(RichText::new(format!("配置目录：{}", self.host.config_path.parent().map(|p| p.display().to_string()).unwrap_or_default())).size(11.5).color(DIM));
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new("功能：远程桌面控制 · 系统声音 · 双向文本与截图剪贴板 · 自定义密码 · 记住验证码 · 4K/120 fps · 设备列表 · 开机自启 · 人工确认 · 仅观看模式").size(11.5).color(MUTED)).wrap());
                ui.add_space(10.0);
                if primary_button(ui, "关闭", 36.0).clicked() {
                    self.show_about = false;
                }
            });
        if !open {
            self.show_about = false;
        }
    }
}

/// Fits `image` inside `stage` preserving aspect ratio (CSS `object-fit: contain`).
pub fn fit_contain(stage: Rect, image: Vec2) -> Rect {
    if image.x <= 0.0 || image.y <= 0.0 || stage.width() <= 0.0 || stage.height() <= 0.0 {
        return stage;
    }
    let scale = (stage.width() / image.x).min(stage.height() / image.y);
    let size = image * scale;
    Rect::from_center_size(stage.center(), size)
}

/// Maps a pointer position inside the drawn image to normalized [0, 1] remote coordinates.
pub fn normalize_in(rect: Rect, pos: Pos2) -> (f32, f32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return (0.0, 0.0);
    }
    let x = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
    let y = ((pos.y - rect.min.y) / rect.height()).clamp(0.0, 1.0);
    (x, y)
}

pub fn button_name(button: egui::PointerButton) -> Option<&'static str> {
    Some(match button {
        egui::PointerButton::Primary => "left",
        egui::PointerButton::Secondary => "right",
        egui::PointerButton::Middle => "middle",
        egui::PointerButton::Extra1 => "back",
        egui::PointerButton::Extra2 => "forward",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[cfg(windows)]
    #[test]
    fn compact_home_keeps_clicks_aligned_and_sessions_unscaled() {
        let mut input = egui::RawInput::default();
        let size = Vec2::new(1080.0, 690.0);
        let click = Pos2::new(958.0, 614.0);
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size * HOME_SCALE));
        input.events.push(egui::Event::PointerButton {
            pos: click * HOME_SCALE,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        input.viewports.get_mut(&input.viewport_id).unwrap().native_pixels_per_point = Some(2.0);
        let mut remote = input.clone();
        remote.viewport_id = egui::ViewportId::from_hash_of("session");
        remote.viewports.insert(remote.viewport_id, input.viewport().clone());
        scale_home_input(&mut input);
        assert!(approx(input.screen_rect.unwrap().width(), size.x));
        assert!(matches!(input.events[0], egui::Event::PointerButton { pos, .. }
            if pos.distance(click) < 0.001));
        assert!(approx(input.viewport().native_pixels_per_point.unwrap(), 2.0 * HOME_SCALE));
        scale_home_input(&mut remote);
        assert_eq!(remote.screen_rect.unwrap().size(), size * HOME_SCALE);
        assert_eq!(remote.viewport().native_pixels_per_point, Some(2.0));
        assert!(matches!(remote.events[0], egui::Event::PointerButton { pos, .. }
            if pos == click * HOME_SCALE));
    }

    #[test]
    fn fits_wide_image_with_letterbox_top_and_bottom() {
        let stage = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(1000.0, 600.0));
        let rect = fit_contain(stage, Vec2::new(1600.0, 900.0));
        assert!(approx(rect.width(), 1000.0));
        assert!(approx(rect.height(), 562.5));
        assert!(approx(rect.center().x, 500.0));
        assert!(approx(rect.center().y, 300.0));
        assert!(approx(rect.min.y, 18.75));
    }

    #[test]
    fn fits_tall_image_with_pillarbox() {
        let stage = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(800.0, 800.0));
        let rect = fit_contain(stage, Vec2::new(400.0, 800.0));
        assert!(approx(rect.width(), 400.0));
        assert!(approx(rect.height(), 800.0));
        assert!(approx(rect.center().x, 410.0));
        assert!(approx(rect.center().y, 420.0));
    }

    #[test]
    fn normalizes_pointer_into_drawn_image() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(800.0, 450.0));
        assert_eq!(normalize_in(rect, Pos2::new(100.0, 50.0)), (0.0, 0.0));
        assert_eq!(normalize_in(rect, Pos2::new(500.0, 275.0)), (0.5, 0.5));
        assert_eq!(normalize_in(rect, Pos2::new(900.0, 500.0)), (1.0, 1.0));
        assert_eq!(normalize_in(rect, Pos2::new(1200.0, 0.0)), (1.0, 0.0));
    }

    #[test]
    fn maps_mouse_buttons() {
        assert_eq!(button_name(egui::PointerButton::Primary), Some("left"));
        assert_eq!(button_name(egui::PointerButton::Secondary), Some("right"));
        assert_eq!(button_name(egui::PointerButton::Middle), Some("middle"));
        assert_eq!(button_name(egui::PointerButton::Extra1), Some("back"));
        assert_eq!(button_name(egui::PointerButton::Extra2), Some("forward"));
    }
}
