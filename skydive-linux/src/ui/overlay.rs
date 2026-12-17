//! The click-through overlay over the shared display: the model's ink, its
//! pointer, the ×s that erase a drawing, and the debug panel.
//!
//! Ink comes in display points, which are the overlay's logical pixels;
//! the overlay scales by its own size over the display's in case the two
//! differ.

use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, Div, Entity, LineCap, LineJoin, PathBuilder, PathStyle, Pixels,
    Point, Rgba, SharedString, StrokeOptions, Subscription, Window, canvas, div, ease_in_out, fill,
    point, prelude::*, px, rgba, size,
};

use super::debug::debug_panel;
use super::pill::{EASE, TEXT, button, with_alpha};
use super::{Act, Shown, UiAction};
use crate::ink::canvas::{Label, Mark, Nib, Stroke};
use crate::ink::{self, Scene};
use crate::state::{self, HALO_FADES, HALO_STAYS, Halo};

const RIPPLE: f32 = 0.45;
const HALO_RADIUS: f32 = 15.0;

/// How far an ease that began at `since` has come, from 0 to 1.
fn eased(since: Instant, now: Instant) -> f32 {
    let passed = now.saturating_duration_since(since).as_secs_f32();
    ease_in_out((passed / EASE.as_secs_f32()).min(1.0))
}

/// How the halo looks: its fill and rim (RGBA, 0 to 1) and how much of
/// the pause mark shows. Looks blend, so a change of state eases.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    fill: [f32; 4],
    rim: [f32; 4],
    pause: f32,
}

fn rgba_of(color: u32) -> [f32; 4] {
    [24, 16, 8, 0].map(|shift| (color >> shift & 0xff) as f32 / 255.0)
}

impl Look {
    /// The look of a halo, `refill` being how far a returning ghost is.
    fn of(halo: Halo, refill: f32) -> Look {
        let (fill, rim, pause) = match halo {
            Halo::Acting | Halo::Rest => (0x4f9dff38, 0x8cc0ffd8, 0.0),
            Halo::Paused => (0x9aa0b030, 0xb4b9c8c0, 1.0),
            Halo::Ghost(_) => (0x4f9dff00, 0xb4b9c8d0, 0.0),
        };
        let mut look = Look {
            fill: rgba_of(fill),
            rim: rgba_of(rim),
            pause,
        };
        if let Halo::Ghost(_) = halo {
            // Hollow and grey where the model stopped, turning blue as
            // control returns.
            look = look.blend(&Look::of(Halo::Acting, 0.0), refill * 0.85);
        }
        look
    }

    fn blend(&self, to: &Look, t: f32) -> Look {
        let mix = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        Look {
            fill: mix(self.fill, to.fill),
            rim: mix(self.rim, to.rim),
            pause: self.pause + (to.pause - self.pause) * t,
        }
    }

    fn faded(&self, alpha: f32) -> Look {
        let mut look = *self;
        look.fill[3] *= alpha;
        look.rim[3] *= alpha;
        look.pause *= alpha;
        look
    }
}

fn color(c: [f32; 4]) -> Rgba {
    Rgba {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}

/// A drawing's ×, as macOS has it, in logical pixels: a circle this wide,
/// its centre this far left of and above the ink nearest the drawing's
/// top-left and at least this far inside the screen. It shows while the
/// pointer is within `ERASE_HOVER` of the drawing, and stays while it is
/// within `ERASE_KEEP` of the way from the drawing to the ×.
const ERASE_SIZE: f32 = 20.0;
/// Where it takes a click: a pixel more on every side.
const ERASE_TARGET: f32 = ERASE_SIZE + 2.0;
const ERASE_OFF: f32 = 10.0;
const ERASE_MARGIN: f32 = 22.0;
const ERASE_HOVER: f32 = 18.0;
const ERASE_KEEP: f32 = 14.0;

/// A pen's ends narrow to this share of its width over this many widths
/// of its length, as a felt tip does.
const TAPER_TO: f32 = 0.55;
const TAPER_OVER: f32 = 2.5;
/// A label's line height, and the platter around it when it has a
/// background, by its size.
const LINE_HEIGHT: f32 = 1.25;
const PLATTER_PAD: f32 = 0.3;

type Point2 = (f32, f32);

/// A line: a dot when it has one point.
fn paint_line(
    window: &mut Window,
    points: &[Point<Pixels>],
    width: f32,
    cap: LineCap,
    color: Rgba,
) {
    match points {
        [] => {}
        [dot] => {
            let r = px(width / 2.0);
            let bounds =
                Bounds::from_corners(point(dot.x - r, dot.y - r), point(dot.x + r, dot.y + r));
            window.paint_quad(fill(bounds, color).corner_radii(r));
        }
        [first, rest @ ..] => {
            let mut builder =
                PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: width,
                    line_cap: cap,
                    line_join: LineJoin::Round,
                    ..Default::default()
                }));
            builder.move_to(*first);
            for p in rest {
                builder.line_to(*p);
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
    }
}

/// A pen line, its ends a little narrower as a felt tip leaves them: the
/// body at full width, each end in narrowing steps to a round tip.
fn paint_pen(window: &mut Window, points: &[Point<Pixels>], width: f32, color: Rgba) {
    let flat: Vec<Point2> = points
        .iter()
        .map(|p| (f32::from(p.x), f32::from(p.y)))
        .collect();
    let length = ink::canvas::length(&flat);
    let taper = (width * TAPER_OVER).min(length / 3.0);
    if points.len() < 2 || taper < 1.0 {
        paint_line(window, points, width, LineCap::Round, color);
        return;
    }
    let to_px = |line: Vec<Point2>| -> Vec<Point<Pixels>> {
        line.into_iter().map(|(x, y)| point(px(x), px(y))).collect()
    };
    let body = ink::canvas::span(&flat, taper, length - taper);
    paint_line(window, &to_px(body), width, LineCap::Butt, color);
    const STEPS: usize = 4;
    const SEAM: f32 = 0.5;
    for step in 0..STEPS {
        let (near, far) = (
            taper * step as f32 / STEPS as f32,
            taper * (step + 1) as f32 / STEPS as f32 + SEAM,
        );
        let w = width * (TAPER_TO + (1.0 - TAPER_TO) * (step as f32 + 0.5) / STEPS as f32);
        let cap = if step == 0 {
            LineCap::Round
        } else {
            LineCap::Butt
        };
        let head = ink::canvas::span(&flat, near, far);
        let tail = ink::canvas::span(&flat, length - far, length - near);
        paint_line(window, &to_px(head), w, cap, color);
        paint_line(window, &to_px(tail), w, cap, color);
    }
}

pub struct Overlay {
    shown: Entity<Shown>,
    act: Act,
    /// Where the overlay takes clicks: on its ×s and nowhere else.
    region: Vec<Bounds<Pixels>>,
    /// The drawing whose × shows under the pointer, by its marks.
    hovered: Option<Vec<u64>>,
    /// The halo's state, the look it eases from into that state's, since
    /// when; and the look last drawn.
    look: (std::mem::Discriminant<Halo>, Look, Instant),
    drawn: Look,
    /// When the halo was first seen at rest, here.
    rest: Option<Instant>,
    _watch: Subscription,
}

impl Overlay {
    pub fn new(shown: Entity<Shown>, act: Act, window: &Window, cx: &mut Context<Self>) -> Self {
        // Clicks go to what is underneath.
        window.set_input_region(Some(&[]));
        Self {
            _watch: cx.observe(&shown, |_, _, cx| cx.notify()),
            shown,
            act,
            region: Vec::new(),
            hovered: None,
            look: (
                std::mem::discriminant(&Halo::Acting),
                Look::of(Halo::Acting, 0.0),
                Instant::now(),
            ),
            drawn: Look::of(Halo::Acting, 0.0),
            rest: None,
        }
    }
}

/// Where and when a frame of the overlay is drawn.
#[derive(Clone, Copy)]
struct Frame {
    now: Instant,
    /// The overlay's pixels in a display point, across and down.
    scale: (f32, f32),
}

impl Frame {
    fn at(&self, (x, y): Point2) -> Point<Pixels> {
        point(px(x * self.scale.0), px(y * self.scale.1))
    }

    fn line(&self, points: &[Point2], drawn: f32) -> Vec<Point<Pixels>> {
        ink::prefix(points, drawn)
            .into_iter()
            .map(|point| self.at(point))
            .collect()
    }

    /// How wide something of that many points is, a pen or a letter.
    fn wide(&self, points: f32) -> f32 {
        points * self.scale.0.max(0.01)
    }
}

/// A stroke as far as it is drawn, in overlay pixels, with its width.
struct Line {
    points: Vec<Point<Pixels>>,
    width: f32,
    color: u32,
    /// Its head while the pen is still moving.
    head: Option<Point<Pixels>>,
}

/// The strokes of a nib that have begun.
fn strokes(scene: &Scene, nib: Nib, frame: Frame) -> Vec<Line> {
    scene
        .marks
        .iter()
        .filter_map(|placed| match &placed.mark {
            Mark::Stroke(stroke) if stroke.nib == nib && stroke.start <= frame.now => Some(stroke),
            _ => None,
        })
        .map(|stroke: &Stroke| {
            let drawn = stroke.drawn(frame.now);
            let points = frame.line(&stroke.points, drawn);
            Line {
                head: points
                    .last()
                    .copied()
                    .filter(|_| drawn > 0.0 && drawn < 1.0),
                points,
                width: frame.wide(stroke.width),
                color: stroke.color,
            }
        })
        .collect()
}

/// A label as far as it is written.
fn label_box(label: &Label, frame: Frame) -> Div {
    let font = frame.wide(label.size).max(6.0);
    let origin = frame.at(label.at);
    let written: String = label.text.chars().take(label.written(frame.now)).collect();
    div()
        .absolute()
        .left(origin.x)
        .top(origin.y)
        .text_size(px(font))
        .line_height(px(font * LINE_HEIGHT))
        .whitespace_nowrap()
        .child(SharedString::from(written))
}

fn painted(paint: impl FnOnce(&mut Window) + 'static) -> AnyElement {
    canvas(|_, _, _| {}, move |_, _, window, _| paint(window))
        .absolute()
        .size_full()
        .into_any_element()
}

/// The ink: the marker under everything, then label platters, pens and the
/// lasso, then labels; a stroke grows at its speed, a label is written a
/// few characters at a time.
fn ink(scene: &Scene, frame: Frame) -> Vec<AnyElement> {
    let labels: Vec<&Label> = scene
        .marks
        .iter()
        .filter_map(|placed| match &placed.mark {
            Mark::Label(label) if label.written(frame.now) > 0 => Some(label),
            _ => None,
        })
        .collect();
    let markers = strokes(scene, Nib::Marker, frame);
    let mut layers = vec![painted(move |window| {
        for line in &markers {
            // The colour's own alpha: `#161923ee` is a dark board, `yellow`
            // an opaque swatch.
            paint_line(
                window,
                &line.points,
                line.width,
                LineCap::Butt,
                rgba(line.color),
            );
        }
    })];
    layers.extend(labels.iter().filter_map(|label| {
        let pad = frame.wide(label.size) * PLATTER_PAD;
        let platter = label_box(label, frame)
            .ml(px(-pad))
            .mt(px(-pad / 2.0))
            .px(px(pad))
            .py(px(pad / 2.0))
            .rounded(px(pad))
            .text_color(rgba(0))
            .bg(rgba(label.background?));
        Some(platter.into_any_element())
    }));
    let pens = strokes(scene, Nib::Pen, frame);
    let lasso = scene.lasso.as_ref().map(|lasso| {
        let drawn = ink::lasso_drawn(lasso, frame.now);
        let mut ring = frame.line(&lasso.points, drawn);
        if lasso.closed && drawn >= 1.0 {
            ring.extend(ring.first().copied());
        }
        ring
    });
    layers.push(painted(move |window| {
        for line in &pens {
            paint_pen(window, &line.points, line.width, rgba(line.color));
        }
        if let Some(ring) = &lasso {
            paint_line(window, ring, 3.0, LineCap::Round, rgba(0x00000080));
            paint_line(window, ring, 1.5, LineCap::Round, rgba(0xffffffe0));
        }
        // The ink cursor: a dot at each moving pen's head.
        for line in &pens {
            if let Some(head) = line.head {
                let r = px((line.width / 2.0 + 3.0).max(4.0));
                let dot = Bounds::centered_at(head, size(r * 2.0, r * 2.0));
                window.paint_quad(fill(dot, with_alpha(line.color, 0.35)).corner_radii(r));
            }
        }
    }));
    layers.extend(labels.iter().map(|label| {
        label_box(label, frame)
            .text_color(rgba(label.color))
            .into_any_element()
    }));
    layers
}

/// A ring around `center`.
fn ring(center: Point<Pixels>, radius: f32) -> Div {
    div()
        .absolute()
        .left(center.x - px(radius))
        .top(center.y - px(radius))
        .size(px(radius * 2.0))
        .rounded_full()
        .border_2()
}

/// A drawing's box in overlay pixels, and where its × is centred: off the
/// ink nearest the drawing's top-left, kept inside the screen.
fn erase_at(
    drawing: &ink::Drawing,
    frame: Frame,
    window: &Window,
) -> (Bounds<Pixels>, Point<Pixels>) {
    let (low, high) = drawing.bounds;
    let anchor = frame.at(drawing.anchor);
    let inside = |at: Pixels, room: Pixels| {
        let margin = px(ERASE_MARGIN);
        (at - px(ERASE_OFF)).clamp(margin, (room - margin).max(margin))
    };
    let screen = window.viewport_size();
    (
        Bounds::from_corners(frame.at(low), frame.at(high)),
        point(
            inside(anchor.x, screen.width),
            inside(anchor.y, screen.height),
        ),
    )
}

impl Overlay {
    /// The model's pointer: a halo on the pointer's own clock (the hands'
    /// glide), so the two never part; a ripple on clicks. Its look eases
    /// from one state to the next; at rest it stays a moment and fades.
    /// Also whether any of it still moves.
    fn pointer(&mut self, overlay: &state::Overlay, frame: Frame) -> (Vec<Div>, bool) {
        let now = frame.now;
        let Some(glide) = overlay.pointer else {
            return (Vec::new(), false);
        };
        let (x, y) = glide.at(now);
        let center = frame.at((x as f32, y as f32));
        let mut moving = glide.moving(now);
        let refill = match overlay.halo {
            Halo::Ghost(Some(bar)) => {
                let left = bar.left(now);
                moving |= left > 0.0;
                1.0 - left
            }
            _ => 0.0,
        };
        let kind = std::mem::discriminant(&overlay.halo);
        if kind != self.look.0 {
            self.look = (kind, self.drawn, now);
        }
        let (_, from, since) = self.look;
        let progress = eased(since, now);
        moving |= progress < 1.0;
        let mut look = from.blend(&Look::of(overlay.halo, refill), progress);
        self.drawn = look;
        if overlay.halo == Halo::Rest {
            let rested = *self.rest.get_or_insert(overlay.rested.unwrap_or(now));
            let gone = now
                .saturating_duration_since(rested)
                .saturating_sub(HALO_STAYS);
            let alpha = 1.0 - (gone.as_secs_f32() / HALO_FADES.as_secs_f32()).min(1.0);
            moving |= alpha > 0.0;
            look = look.faded(alpha);
        } else {
            self.rest = None;
        }
        let mut rings = Vec::new();
        if look.rim[3] > 0.0 {
            let bar = || {
                div()
                    .w(px(3.))
                    .h(px(10.))
                    .rounded(px(1.))
                    .bg(with_alpha(0xd8dce6ff, look.pause * 0.82))
            };
            rings.push(
                ring(center, HALO_RADIUS)
                    .bg(color(look.fill))
                    .border_color(color(look.rim))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(look.pause > 0.01, |ring| ring.child(bar()).child(bar())),
            );
        }
        if let Some(t) = overlay
            .clicked
            .map(|at| now.saturating_duration_since(at).as_secs_f32() / RIPPLE)
            .filter(|t| *t < 1.0)
        {
            moving = true;
            rings.push(
                ring(center, HALO_RADIUS + t * 26.0).border_color(with_alpha(0xffffffe0, 1.0 - t)),
            );
        }
        (rings, moving)
    }

    /// One × per drawing, as macOS has it ("Erase this drawing"): marks that
    /// sit within 24 points of each other are one drawing. It shows on the
    /// drawing the pointer hovers; where the pointer is unknown (no
    /// session), on every drawing. The overlay takes clicks on the ×s only.
    fn erasers(
        &mut self,
        overlay: &state::Overlay,
        frame: Frame,
        window: &Window,
    ) -> Vec<gpui_base::Button> {
        let marks = &overlay.ink.marks;
        let done = |drawing: &ink::Drawing| {
            marks
                .iter()
                .filter(|placed| drawing.ids.contains(&placed.id))
                .all(|placed| placed.mark.done(frame.now))
        };
        let mut shown: Vec<ink::Drawing> = if overlay.erasable {
            ink::drawings(marks, ink::DRAWING_GAP)
                .into_iter()
                .filter(done)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(pointer) = overlay.user_pointer.map(|at| frame.at(at)) {
            // The one shown stays while the pointer is on the way from the
            // drawing to its ×; otherwise the newest under the pointer.
            let over = |drawing: &ink::Drawing| {
                let (ink, _) = erase_at(drawing, frame, window);
                ink.dilate(px(ERASE_HOVER)).contains(&pointer)
            };
            let kept = |drawing: &ink::Drawing| {
                let (ink, cross) = erase_at(drawing, frame, window);
                let nearest = cross.clamp(&ink.origin, &ink.bottom_right());
                let way = Bounds::centered_at(cross, size(px(ERASE_TARGET), px(ERASE_TARGET)))
                    .union(&Bounds::new(nearest, size(px(0.), px(0.))));
                over(drawing) || way.dilate(px(ERASE_KEEP)).contains(&pointer)
            };
            let chosen = shown
                .iter()
                .position(|drawing| self.hovered.as_ref() == Some(&drawing.ids) && kept(drawing))
                .or_else(|| {
                    (0..shown.len())
                        .filter(|&at| over(&shown[at]))
                        .max_by_key(|&at| shown[at].newest)
                });
            shown = chosen.map(|at| shown.swap_remove(at)).into_iter().collect();
            self.hovered = shown.first().map(|drawing| drawing.ids.clone());
        } else {
            self.hovered = None;
        }

        let places: Vec<Point<Pixels>> = shown
            .iter()
            .map(|drawing| erase_at(drawing, frame, window).1)
            .collect();
        let region: Vec<Bounds<Pixels>> = places
            .iter()
            .map(|&cross| Bounds::centered_at(cross, size(px(ERASE_TARGET), px(ERASE_TARGET))))
            .collect();
        if region != self.region {
            window.set_input_region(Some(&region));
            self.region = region;
        }
        shown
            .into_iter()
            .zip(places)
            .map(|(drawing, cross)| {
                button(
                    ("erase", drawing.newest as usize),
                    "Erase this drawing",
                    &self.act,
                    UiAction::Erase(drawing.ids),
                )
                .absolute()
                .left(cross.x - px(ERASE_SIZE / 2.0))
                .top(cross.y - px(ERASE_SIZE / 2.0))
                .size(px(ERASE_SIZE))
                .bg(rgba(0x232848e0))
                .border_1()
                .border_color(rgba(0xffffff60))
                .text_size(px(13.))
                .text_color(rgba(TEXT))
                .hover(|style| style.bg(rgba(0x3a4370f0)))
                .child("×")
            })
            .collect()
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shown.read(cx).0.clone();
        let Some(overlay) = &snapshot.overlay else {
            return div();
        };
        let viewport = window.viewport_size();
        let frame = Frame {
            now: Instant::now(),
            scale: (
                f32::from(viewport.width) / overlay.display.0.max(1.0) as f32,
                f32::from(viewport.height) / overlay.display.1.max(1.0) as f32,
            ),
        };
        let (pointer, moving) = self.pointer(overlay, frame);
        if moving || overlay.ink.drawing(frame.now) {
            window.request_animation_frame();
        }
        div()
            .size_full()
            .children(ink(&overlay.ink, frame))
            .children(pointer)
            .children(overlay.debug.as_ref().map(debug_panel))
            .children(self.erasers(overlay, frame, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases_are_smooth_and_end() {
        let start = Instant::now();
        assert_eq!(eased(start, start), 0.0);
        assert_eq!(eased(start, start + EASE), 1.0);
        let half = eased(start, start + EASE / 2);
        assert!((half - 0.5).abs() < 1e-3);
    }
}
