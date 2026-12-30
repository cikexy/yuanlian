//! Fullscreen controls live above the video and never reserve desktop space.
use super::*;

const SIDE: f32 = 36.;
const HIDE_DELAY: f64 = 0.42;

#[derive(Default)]
pub(in crate::app) struct Floating {
    pub(super) rect: Option<Rect>,
    pub(super) clicked: bool,
    pub(super) docked: bool,
    last_hover: f64,
    dragging: bool,
}

fn clamp_pos(pos: Pos2, screen: Rect) -> Pos2 {
    Pos2::new(
        pos.x
            .clamp(screen.left(), (screen.right() - SIDE).max(screen.left())),
        pos.y
            .clamp(screen.top(), (screen.bottom() - SIDE).max(screen.top())),
    )
}

impl Floating {
    // Called before dispatching mouse events to the remote computer.
    pub(super) fn show(&mut self, ctx: &Context, popup_active: bool) -> bool {
        let screen = ctx.screen_rect();
        let (now, pointer, origin, pressed_here, dt) = ctx.input(|i| {
            (
                i.time,
                i.pointer.hover_pos(),
                i.pointer.press_origin(),
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::PointerButton {pos, ..}
                if self.rect.is_some_and(|r|r.contains(*pos)))
                }),
                i.stable_dt,
            )
        });
        let rect = *self.rect.get_or_insert_with(|| {
            self.last_hover = now;
            Rect::from_min_size(
                clamp_pos(
                    Pos2::new(screen.right() - SIDE - 22., screen.top() + 8.),
                    screen,
                ),
                Vec2::splat(SIDE),
            )
        });
        let over = pointer.is_some_and(|p| rect.contains(p));
        let active = self.dragging || pressed_here || origin.is_some_and(|p| rect.contains(p));
        if over || popup_active || active {
            self.last_hover = now;
        }
        let hide = now - self.last_hover > HIDE_DELAY;
        self.docked = hide;
        let mut pos = clamp_pos(rect.min, screen);
        let top = screen.top();
        // Keep a dragged button under the pointer. Once docked, reveal just
        // below the top edge so the pointer can follow it without jumping.
        let y = rect.top().min(pos.y).max(top - SIDE / 2.);
        let target = if hide {
            top - SIDE / 2.
        } else if y < top {
            top
        } else {
            y
        };
        pos.y = egui::lerp(y..=target, (dt * 20.).clamp(0., 1.));
        if (pos.y - target).abs() < 0.5 {
            pos.y = target;
        } else {
            ctx.request_repaint();
        }
        let response = egui::Area::new(Id::new(("floating-control", ctx.viewport_id())))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .movable(false)
            .constrain(false)
            .default_size(Vec2::splat(SIDE))
            .show(ctx, |ui| {
                let (r, response) =
                    ui.allocate_exact_size(Vec2::splat(SIDE), Sense::click_and_drag());
                let painter = ui.painter();
                let lit = popup_active || response.hovered() || response.dragged();
                painter.rect_filled(
                    r.translate(Vec2::new(0., 1.5)),
                    10.,
                    Color32::from_black_alpha(40),
                );
                painter.rect_filled(
                    r,
                    10.,
                    if lit {
                        ACCENT
                    } else {
                        Color32::from_white_alpha(240)
                    },
                );
                painter.rect_stroke(
                    r,
                    10.,
                    Stroke::new(1.0_f32, Color32::from_black_alpha(32)),
                    StrokeKind::Inside,
                );
                paint_icon_at(
                    painter,
                    Icon::ControlCenter,
                    r.center(),
                    19.,
                    if lit { Color32::WHITE } else { TEXT },
                    None,
                );
                response.on_hover_cursor(egui::CursorIcon::Grab)
            })
            .inner;
        self.clicked = response.clicked();
        self.dragging = response.is_pointer_button_down_on() || response.dragged();
        if response.dragged() {
            pos = clamp_pos(pos + response.drag_delta(), screen);
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        self.rect = Some(Rect::from_min_size(pos, Vec2::splat(SIDE)));
        // Dragging a remote window across the tab should not release its mouse.
        active || self.dragging || self.clicked || (over && origin.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_hides_reveals_clicks_and_drags_without_reserving_space() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(960., 600.));
        let mut tab = Floating::default();
        let mut t = 0.;
        let mut frame = |tab: &mut Floating, events| {
            t += 0.04;
            let mut blocked = false;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(t),
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    blocked = tab.show(ctx, false);
                    assert_eq!(ctx.available_rect(), screen);
                },
            );
            blocked
        };
        for _ in 0..40 {
            frame(&mut tab, vec![]);
        }
        let hidden = tab.rect.unwrap();
        assert_eq!(hidden.top(), -SIDE / 2.);
        let p = Pos2::new(hidden.center().x, 8.);
        assert!(frame(&mut tab, vec![egui::Event::PointerMoved(p)]));
        for _ in 0..12 {
            frame(&mut tab, vec![]);
        }
        assert_eq!(tab.rect.unwrap().top(), 0.);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        assert!(frame(&mut tab, vec![button(p, true)]));
        assert!(frame(&mut tab, vec![button(p, false)]));
        assert!(tab.clicked);
        frame(&mut tab, vec![button(p, true)]);
        let dest = Pos2::new(300., 170.);
        assert!(frame(&mut tab, vec![egui::Event::PointerMoved(dest)]));
        assert!(frame(&mut tab, vec![button(dest, false)]));
        assert!(!tab.clicked);
        assert!(tab.rect.unwrap().contains(dest));
        for _ in 0..45 {
            frame(&mut tab, vec![egui::Event::PointerGone]);
        }
        assert_eq!(tab.rect.unwrap().top(), -SIDE / 2.);
        assert!((tab.rect.unwrap().center().x - dest.x).abs() < 1.);
    }
}
