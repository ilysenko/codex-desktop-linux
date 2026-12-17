//! What the ink leaves on the desktop: marks in display points (the
//! shared output's logical pixels, from its top-left), each with the time
//! it begins to appear and how fast. The overlay draws them; the user's ×
//! erases a drawing of them.

use std::time::Instant;

pub type Point = (f32, f32);

/// How fast a label is written, characters a second.
pub const LABEL_RATE: f32 = 60.0;
/// A label's line height and its average character width, by its size.
const LINE_HEIGHT: f32 = 1.25;
const CHARACTER_WIDTH: f32 = 0.56;
/// Points closer than this along a stroke are one for the eraser.
const ERASE_STEP: f32 = 1.5;
/// How close two pieces of ink must be to make one drawing, in points:
/// macOS joins two when one's box, grown by this on every side, touches
/// the other's.
pub const DRAWING_GAP: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nib {
    /// A pen: round, on top.
    Pen,
    /// The background marker: a flat nib under pens and labels.
    Marker,
}

/// A line of ink.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub nib: Nib,
    pub color: u32,
    pub width: f32,
    pub points: Vec<Point>,
    pub start: Instant,
    /// Points a second; 0 is at once.
    pub speed: f32,
}

/// A line of text written on the desktop (`text1`).
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// The top-left corner.
    pub at: Point,
    pub color: u32,
    /// Points.
    pub size: f32,
    pub text: String,
    pub background: Option<u32>,
    pub start: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Stroke(Stroke),
    Label(Label),
}

/// A mark and its number among the marks (the user erases by it).
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub id: u64,
    pub mark: Mark,
}

pub fn dist(a: Point, b: Point) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

pub fn length(points: &[Point]) -> f32 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

impl Stroke {
    /// How long it takes to appear, seconds.
    pub fn duration(&self) -> f32 {
        if self.speed > 0.0 {
            length(&self.points) / self.speed
        } else {
            0.0
        }
    }

    /// How much of its length is drawn at `now`, 0 to 1.
    pub fn drawn(&self, now: Instant) -> f32 {
        let takes = self.duration();
        if takes <= 0.0 {
            return if now >= self.start { 1.0 } else { 0.0 };
        }
        (now.saturating_duration_since(self.start).as_secs_f32() / takes).min(1.0)
    }
}

impl Label {
    /// How many characters are written at `now`.
    pub fn written(&self, now: Instant) -> usize {
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        if now < self.start {
            return 0;
        }
        ((elapsed * LABEL_RATE) as usize + 1).min(self.text.chars().count())
    }

    pub fn duration(&self) -> f32 {
        self.text.chars().count() as f32 / LABEL_RATE
    }

    /// Roughly where the text is; the overlay lays it out for real.
    pub fn bounds(&self) -> (Point, Point) {
        let (x, y) = self.at;
        let chars = self.text.chars().count().max(1) as f32;
        (
            (x, y),
            (
                x + chars * self.size * CHARACTER_WIDTH,
                y + self.size * LINE_HEIGHT,
            ),
        )
    }
}

impl Mark {
    /// The box the mark covers, ink width included.
    pub fn bounds(&self) -> (Point, Point) {
        match self {
            Mark::Label(label) => label.bounds(),
            Mark::Stroke(stroke) => {
                let half = stroke.width / 2.0;
                let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
                for &(x, y) in &stroke.points {
                    low = (low.0.min(x - half), low.1.min(y - half));
                    high = (high.0.max(x + half), high.1.max(y + half));
                }
                (low, high)
            }
        }
    }

    /// Fully drawn at `now`.
    pub fn done(&self, now: Instant) -> bool {
        match self {
            Mark::Stroke(stroke) => stroke.drawn(now) >= 1.0,
            Mark::Label(label) => label.written(now) >= label.text.chars().count(),
        }
    }

    /// The same mark moved by `by`, appearing at once from `now`.
    pub fn moved(&self, by: Point, now: Instant) -> Mark {
        match self {
            Mark::Stroke(stroke) => Mark::Stroke(Stroke {
                points: stroke
                    .points
                    .iter()
                    .map(|(x, y)| (x + by.0, y + by.1))
                    .collect(),
                start: now,
                speed: 0.0,
                ..stroke.clone()
            }),
            Mark::Label(label) => Mark::Label(Label {
                at: (label.at.0 + by.0, label.at.1 + by.1),
                start: now,
                text: label.text.clone(),
                ..label.clone()
            }),
        }
    }

    /// Its points, for the lasso and the ×'s anchor: a stroke's points, a
    /// label's corners.
    pub fn outline(&self) -> Vec<Point> {
        match self {
            Mark::Stroke(stroke) => stroke.points.clone(),
            Mark::Label(label) => {
                let ((x0, y0), (x1, y1)) = label.bounds();
                vec![(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
            }
        }
    }
}

/// The marks on the desktop, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Canvas {
    marks: Vec<Placed>,
    next: u64,
}

impl Canvas {
    pub fn marks(&self) -> &[Placed] {
        &self.marks
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    pub fn clear(&mut self) {
        self.marks.clear();
    }

    pub fn add(&mut self, mark: Mark) -> u64 {
        self.next += 1;
        self.marks.push(Placed {
            id: self.next,
            mark,
        });
        self.next
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Mark> {
        self.marks
            .iter_mut()
            .find(|placed| placed.id == id)
            .map(|placed| &mut placed.mark)
    }

    /// The marks of these numbers go. False if they were gone already.
    pub fn remove(&mut self, ids: &[u64]) -> bool {
        let before = self.marks.len();
        self.marks.retain(|placed| !ids.contains(&placed.id));
        self.marks.len() != before
    }

    /// Take away what lies under the eraser's path: strokes lose the part
    /// under it and fall apart into what is left, each piece appearing when
    /// its part of the stroke would have; a label under it goes whole.
    pub fn erase(&mut self, path: &[Point], width: f32) {
        let reach = width / 2.0;
        let hit = |p: Point, slack: f32| distance_to_path(p, path) <= reach + slack;
        for placed in std::mem::take(&mut self.marks) {
            match placed.mark {
                Mark::Label(label) => {
                    let ((x0, y0), (x1, y1)) = label.bounds();
                    let center = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                    let touched = [(x0, y0), (x1, y0), (x0, y1), (x1, y1), center]
                        .into_iter()
                        .any(|corner| hit(corner, 0.0))
                        || path
                            .iter()
                            .any(|&(x, y)| x >= x0 && x <= x1 && y >= y0 && y <= y1);
                    if !touched {
                        self.marks.push(Placed {
                            id: placed.id,
                            mark: Mark::Label(label),
                        });
                    }
                }
                Mark::Stroke(stroke) => {
                    let slack = stroke.width / 4.0;
                    let dense = densify(&stroke.points, ERASE_STEP);
                    if !dense.iter().any(|(p, _)| hit(*p, slack)) {
                        self.marks.push(Placed {
                            id: placed.id,
                            mark: Mark::Stroke(stroke),
                        });
                        continue;
                    }
                    let mut pieces: Vec<(f32, Vec<Point>)> = Vec::new();
                    let mut piece: Option<(f32, Vec<Point>)> = None;
                    for (p, along) in dense {
                        if hit(p, slack) {
                            if let Some(done) = piece.take()
                                && done.1.len() > 1
                            {
                                pieces.push(done);
                            }
                        } else {
                            piece.get_or_insert_with(|| (along, Vec::new())).1.push(p);
                        }
                    }
                    if let Some(done) = piece
                        && done.1.len() > 1
                    {
                        pieces.push(done);
                    }
                    for (offset, points) in pieces {
                        let start = if stroke.speed > 0.0 {
                            stroke.start + std::time::Duration::from_secs_f32(offset / stroke.speed)
                        } else {
                            stroke.start
                        };
                        self.next += 1;
                        self.marks.push(Placed {
                            id: self.next,
                            mark: Mark::Stroke(Stroke {
                                points,
                                start,
                                ..stroke.clone()
                            }),
                        });
                    }
                }
            }
        }
    }

    /// The numbers of the marks inside a closed lasso: every point of a
    /// stroke, every corner of a label.
    pub fn inside(&self, lasso: &[Point]) -> Vec<u64> {
        self.marks
            .iter()
            .filter(|placed| {
                let outline = placed.mark.outline();
                !outline.is_empty() && outline.iter().all(|p| contains(lasso, *p))
            })
            .map(|placed| placed.id)
            .collect()
    }
}

/// Whether a closed polygon holds a point (even-odd).
pub fn contains(polygon: &[Point], (x, y): Point) -> bool {
    let mut inside = false;
    let n = polygon.len();
    for i in 0..n {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[(i + n - 1) % n];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
    }
    inside
}

/// The polyline with points at most `step` apart, each with its distance
/// along the line.
fn densify(points: &[Point], step: f32) -> Vec<(Point, f32)> {
    let mut out = Vec::with_capacity(points.len());
    if let Some(first) = points.first() {
        out.push((*first, 0.0));
    }
    let mut along = 0.0;
    for w in points.windows(2) {
        let d = dist(w[0], w[1]);
        let n = (d / step).ceil().max(1.0) as usize;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            out.push((
                (
                    w[0].0 + (w[1].0 - w[0].0) * t,
                    w[0].1 + (w[1].1 - w[0].1) * t,
                ),
                along + d * t,
            ));
        }
        along += d;
    }
    out
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return dist(p, a);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
    dist(p, (a.0 + dx * t, a.1 + dy * t))
}

fn distance_to_path(p: Point, path: &[Point]) -> f32 {
    match path {
        [] => f32::INFINITY,
        [only] => dist(p, *only),
        _ => path
            .windows(2)
            .map(|w| distance_to_segment(p, w[0], w[1]))
            .fold(f32::INFINITY, f32::min),
    }
}

/// The first `fraction` of a polyline's length.
pub fn prefix(points: &[Point], fraction: f32) -> Vec<Point> {
    if fraction >= 1.0 {
        return points.to_vec();
    }
    let mut left = length(points) * fraction.max(0.0);
    let mut out = Vec::with_capacity(points.len());
    let Some(first) = points.first() else {
        return out;
    };
    out.push(*first);
    for w in points.windows(2) {
        let step = dist(w[0], w[1]);
        if step >= left {
            let t = if step > 0.0 { left / step } else { 0.0 };
            out.push((
                w[0].0 + (w[1].0 - w[0].0) * t,
                w[0].1 + (w[1].1 - w[0].1) * t,
            ));
            break;
        }
        left -= step;
        out.push(w[1]);
    }
    out
}

/// The part of a polyline between two distances along it.
pub fn span(points: &[Point], from: f32, to: f32) -> Vec<Point> {
    let at = |w: &[Point], t: f32| {
        (
            w[0].0 + (w[1].0 - w[0].0) * t,
            w[0].1 + (w[1].1 - w[0].1) * t,
        )
    };
    let (from, to) = (from.max(0.0), to.max(from.max(0.0)));
    let mut out = Vec::new();
    let mut along = 0.0;
    for w in points.windows(2) {
        let step = dist(w[0], w[1]);
        let end = along + step;
        if end >= from && along <= to && step > 0.0 {
            if out.is_empty() {
                out.push(at(w, ((from - along) / step).clamp(0.0, 1.0)));
            }
            if end <= to {
                out.push(w[1]);
            } else {
                out.push(at(w, ((to - along) / step).clamp(0.0, 1.0)));
                break;
            }
        }
        along = end;
    }
    out
}

/// Marks that sit together on the desktop: what the user sees as one
/// drawing and erases with one ×, as macOS groups its ink.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    /// Its marks, oldest first.
    pub ids: Vec<u64>,
    /// The corners of the box around all of them.
    pub bounds: (Point, Point),
    /// The ink nearest the box's top-left corner: the × sits off it.
    pub anchor: Point,
    /// The newest mark's number: the newest drawing is the one hovered.
    pub newest: u64,
}

/// Group the marks into drawings. Two marks are in one drawing when the
/// box of one, grown by `gap`, touches the other's, or when a chain of
/// such marks joins them.
pub fn drawings(marks: &[Placed], gap: f32) -> Vec<Drawing> {
    let boxes: Vec<(Point, Point)> = marks.iter().map(|placed| placed.mark.bounds()).collect();
    let touch = |a: &(Point, Point), b: &(Point, Point)| {
        a.0.0 - gap <= b.1.0 && b.0.0 <= a.1.0 + gap && a.0.1 - gap <= b.1.1 && b.0.1 <= a.1.1 + gap
    };
    let mut group: Vec<usize> = (0..marks.len()).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for i in 0..boxes.len() {
        for j in 0..i {
            if touch(&boxes[i], &boxes[j]) {
                let (a, b) = (root(&mut group, i), root(&mut group, j));
                group[a.max(b)] = a.min(b);
            }
        }
    }
    let mut out: Vec<(usize, Drawing)> = Vec::new();
    for i in 0..marks.len() {
        let r = root(&mut group, i);
        let (low, high) = boxes[i];
        let id = marks[i].id;
        match out.iter_mut().find(|(at, _)| *at == r) {
            Some((_, drawing)) => {
                drawing.ids.push(id);
                let ((x0, y0), (x1, y1)) = drawing.bounds;
                drawing.bounds = (
                    (x0.min(low.0), y0.min(low.1)),
                    (x1.max(high.0), y1.max(high.1)),
                );
                drawing.newest = drawing.newest.max(id);
            }
            None => out.push((
                r,
                Drawing {
                    ids: vec![id],
                    bounds: (low, high),
                    anchor: low,
                    newest: id,
                },
            )),
        }
    }
    out.into_iter()
        .map(|(_, mut drawing)| {
            drawing.anchor = anchor(marks, &drawing);
            drawing
        })
        .collect()
}

/// The ink point nearest the top-left corner of the drawing's box, by
/// distances measured across the box (so a long flat drawing is not all
/// "near").
fn anchor(marks: &[Placed], drawing: &Drawing) -> Point {
    let ((x0, y0), (x1, y1)) = drawing.bounds;
    let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let far = |&(x, y): &Point| ((x - x0) / w).powi(2) + ((y - y0) / h).powi(2);
    marks
        .iter()
        .filter(|placed| drawing.ids.contains(&placed.id))
        .flat_map(|placed| placed.mark.outline())
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or((x0, y0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pen(points: &[Point], start: Instant, speed: f32) -> Mark {
        Mark::Stroke(Stroke {
            nib: Nib::Pen,
            color: 0xff0000ff,
            width: 3.0,
            points: points.to_vec(),
            start,
            speed,
        })
    }

    fn label(at: Point, text: &str, start: Instant) -> Mark {
        Mark::Label(Label {
            at,
            color: 0xffffffff,
            size: 14.0,
            text: text.into(),
            background: None,
            start,
        })
    }

    #[test]
    fn the_eraser_cuts_strokes_and_takes_labels() {
        let now = Instant::now();
        let mut canvas = Canvas::default();
        canvas.add(pen(&[(0.0, 100.0), (200.0, 100.0)], now, 100.0));
        canvas.add(label((300.0, 300.0), "note", now));
        canvas.add(pen(&[(0.0, 500.0), (50.0, 500.0)], now, 0.0));
        canvas.erase(&[(100.0, 0.0), (100.0, 200.0)], 24.0);
        canvas.erase(&[(290.0, 307.0), (340.0, 307.0)], 24.0);
        let strokes: Vec<&Stroke> = canvas
            .marks()
            .iter()
            .filter_map(|placed| match &placed.mark {
                Mark::Stroke(stroke) => Some(stroke),
                Mark::Label(_) => None,
            })
            .collect();
        assert_eq!(strokes.len(), 3, "two halves and the untouched line");
        let right = &strokes[1];
        assert!(right.points[0].0 > 100.0 + 11.0 && right.points[0].0 < 120.0);
        // The right half appears when the pen would have reached it.
        let late = right.start.duration_since(now).as_secs_f32();
        assert!((late - right.points[0].0 / 100.0).abs() < 0.05, "{late}");
        assert!(
            !canvas
                .marks()
                .iter()
                .any(|p| matches!(p.mark, Mark::Label(_)))
        );
        let ids: Vec<u64> = canvas.marks().iter().map(|placed| placed.id).collect();
        assert!(ids.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(canvas.remove(&ids[..1]));
        assert!(!canvas.remove(&ids[..1]));
        assert_eq!(canvas.len(), 2);
    }

    #[test]
    fn strokes_and_labels_appear_over_time() {
        let now = Instant::now();
        let Mark::Stroke(stroke) = pen(&[(0.0, 0.0), (100.0, 0.0)], now, 100.0) else {
            unreachable!()
        };
        assert!((stroke.drawn(now + Duration::from_millis(500)) - 0.5).abs() < 0.01);
        assert_eq!(stroke.drawn(now + Duration::from_secs(2)), 1.0);
        let Mark::Label(text) = label((0.0, 0.0), "hello world", now) else {
            unreachable!()
        };
        assert_eq!(text.written(now), 1);
        assert_eq!(text.written(now + Duration::from_secs(1)), 11);
        assert_eq!(
            prefix(&[(0.0, 0.0), (100.0, 0.0)], 0.25),
            vec![(0.0, 0.0), (25.0, 0.0)]
        );
        assert_eq!(
            span(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], 50.0, 120.0),
            vec![(50.0, 0.0), (100.0, 0.0), (100.0, 20.0)]
        );
    }

    #[test]
    fn a_lasso_takes_what_lies_wholly_inside() {
        let now = Instant::now();
        let mut canvas = Canvas::default();
        let inner = canvas.add(pen(&[(10.0, 10.0), (20.0, 20.0)], now, 0.0));
        canvas.add(pen(&[(10.0, 10.0), (200.0, 20.0)], now, 0.0));
        let lasso = [(0.0, 0.0), (50.0, 0.0), (50.0, 50.0), (0.0, 50.0)];
        assert_eq!(canvas.inside(&lasso), vec![inner]);
        assert!(contains(&lasso, (25.0, 25.0)));
        assert!(!contains(&lasso, (60.0, 25.0)));
    }

    fn ids(drawings: &[Drawing]) -> Vec<Vec<u64>> {
        drawings.iter().map(|drawing| drawing.ids.clone()).collect()
    }

    #[test]
    fn a_cross_is_one_drawing_and_marks_join_by_chains() {
        let now = Instant::now();
        let mut canvas = Canvas::default();
        canvas.add(pen(&[(100.0, 150.0), (200.0, 150.0)], now, 0.0));
        canvas.add(pen(&[(150.0, 100.0), (150.0, 200.0)], now, 0.0));
        let found = drawings(canvas.marks(), DRAWING_GAP);
        assert_eq!(ids(&found), vec![vec![1, 2]]);
        assert_eq!(found[0].newest, 2);

        let line = |x: f32| pen(&[(x, 0.0), (x, 100.0)], now, 0.0);
        let mut canvas = Canvas::default();
        for x in [0.0, 30.0, 200.0, 220.0, 240.0] {
            canvas.add(line(x));
        }
        assert_eq!(
            ids(&drawings(canvas.marks(), DRAWING_GAP)),
            vec![vec![1], vec![2], vec![3, 4, 5]]
        );
    }

    #[test]
    fn the_anchor_is_the_ink_nearest_the_top_left() {
        let now = Instant::now();
        let mut canvas = Canvas::default();
        canvas.add(pen(
            &[(100.0, 0.0), (100.0, 100.0), (40.0, 100.0)],
            now,
            0.0,
        ));
        assert_eq!(
            drawings(canvas.marks(), DRAWING_GAP)[0].anchor,
            (100.0, 0.0)
        );
    }
}
