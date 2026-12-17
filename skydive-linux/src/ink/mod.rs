//! The model's ink, as macOS Skydive draws it.
//!
//! The offer asks for `drawing: {supported: ["ink", "annotations.clear"]}`.
//! The model then sends `computer.ink {tool, gesture?, color?, size?,
//! speed?, points, text?}` with eleven tools: seven separate pens
//! (`pen` … `pen7`), the background marker `bg`, the `eraser`, the
//! `selection` lasso and `text1` labels. Each tool keeps its colour, size,
//! speed, last point and whether it is down between commands, so a point
//! may be an offset from the tool's last one (`"+12,-5"`).
//!
//! - [`decode`] reads a command with macOS's translator and parser checks;
//! - [`Ink`] keeps the tools and the [`canvas`] and plays the commands:
//!   answered at once, a tool's strokes one after another, the tools side
//!   by side, each stroke drawn at its speed;
//! - previews (`begin`, `delta`) show a command while it streams in; one at
//!   a time, and the final command must be the one previewed.
//!
//! Coordinates come in picture pixels and are kept as shares of the
//! picture while the tools hold them; marks are kept in display points, so
//! they stay where they are when the picture changes. Every refusal is
//! macOS's message, for the log; the model gets `failed/invalid_command`.

pub mod canvas;
pub mod color;
pub mod decode;
pub mod tool;

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::server::wire::Field;
use canvas::{Canvas, Label, Mark, Nib, Placed, Point, Stroke};
pub use canvas::{DRAWING_GAP, Drawing, drawings, prefix};
use decode::{Action, Decoded};
use tool::{Held, SPEED_MULTIPLIER, Tool, ToolState};

/// The picture a command was planned on and the display it is drawn on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Picture pixels.
    pub picture: (u32, u32),
    /// The display's logical size, points.
    pub points: (f64, f64),
}

impl Frame {
    /// Display points per picture pixel.
    fn scale(&self) -> f64 {
        self.points.0 / self.picture.0.max(1) as f64
    }

    /// A share of the picture on the display.
    fn place(&self, (u, v): (f64, f64)) -> Point {
        ((u * self.points.0) as f32, (v * self.points.1) as f32)
    }
}

/// A closed lasso is this close to its start, as a share of the picture.
const CLOSED: f64 = 0.02;
/// The largest share a relative point may reach.
const MOST: f64 = 1.0 - f64::EPSILON;

/// The lasso, open while it is drawn and closed around what it selected.
#[derive(Clone, Debug, PartialEq)]
pub struct Lasso {
    /// Display points.
    pub points: Vec<Point>,
    pub closed: bool,
    pub start: Instant,
    /// Points a second.
    pub speed: f32,
}

/// What the overlay draws: the marks, then the lasso.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub marks: Vec<Placed>,
    pub lasso: Option<Lasso>,
}

impl Scene {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.lasso.is_none()
    }

    /// Something is still being drawn at `now`.
    pub fn drawing(&self, now: Instant) -> bool {
        self.marks.iter().any(|placed| !placed.mark.done(now))
            || self
                .lasso
                .as_ref()
                .is_some_and(|lasso| lasso_drawn(lasso, now) < 1.0)
    }
}

/// How much of the lasso is drawn at `now`, 0 to 1.
pub fn lasso_drawn(lasso: &Lasso, now: Instant) -> f32 {
    let takes = canvas::length(&lasso.points) / lasso.speed.max(1.0);
    if takes <= 0.0 {
        return 1.0;
    }
    (now.saturating_duration_since(lasso.start).as_secs_f32() / takes).min(1.0)
}

/// The text background `bg on` sets for later labels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Background {
    Color(u32),
    System,
}

/// What the lasso holds.
#[derive(Clone, Debug, PartialEq)]
struct Selection {
    ids: Vec<u64>,
    /// The top-left of the lasso's box, display points.
    origin: Point,
}

/// Ink copied or cut, relative to where it was.
#[derive(Clone, Debug, PartialEq)]
struct Clip {
    marks: Vec<Mark>,
    origin: Point,
}

/// A command still streaming in.
#[derive(Clone, Debug, PartialEq)]
struct Preview {
    command_id: String,
    /// The command as far as it has come.
    command: Value,
    started: Instant,
    /// The scene with the preview drawn in.
    scene: Scene,
}

/// The ink engine: the tools, what they left, and the command streaming
/// in. It outlives sessions, as the drawings do.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    canvas: Canvas,
    tools: Vec<ToolState>,
    /// When each tool's last stroke is done: its next one waits for it.
    tails: Vec<Option<Instant>>,
    background: Option<Background>,
    lasso: Option<Lasso>,
    selection: Option<Selection>,
    clip: Option<Clip>,
    preview: Option<Preview>,
}

impl Default for Ink {
    fn default() -> Self {
        Self {
            canvas: Canvas::default(),
            tools: Tool::ALL.iter().map(|tool| ToolState::new(*tool)).collect(),
            tails: vec![None; Tool::ALL.len()],
            background: None,
            lasso: None,
            selection: None,
            clip: None,
            preview: None,
        }
    }
}

impl Ink {
    /// Play a `computer.ink`. When it is the command previewed, it must be
    /// what the preview showed, and it goes on from there.
    pub fn apply(
        &mut self,
        command_id: &str,
        command: &Value,
        frame: Frame,
        now: Instant,
    ) -> Result<(), String> {
        let decoded = decode::decode(command, frame.picture, false)?;
        let mut start = now;
        match self.preview.take() {
            Some(preview) if preview.command_id == command_id => {
                if !continues(&preview.command, command) {
                    return Err(
                        "Ink interrupted. Start a new stroke with absolute coordinates.".into(),
                    );
                }
                start = preview.started;
            }
            other => self.preview = other,
        }
        let mut next = self.without_preview();
        next.play(&decoded, frame, start, false)?;
        // Another command still streaming in is shown over the new ink.
        let open = self.preview.take();
        *self = next;
        if let Some(open) = open
            && self
                .show_preview(&open.command_id, open.command, open.started, frame)
                .is_err()
        {
            self.preview = None;
        }
        Ok(())
    }

    /// A command begins to stream in with this much of it.
    pub fn preview_begin(
        &mut self,
        command_id: &str,
        preview: &Value,
        frame: Frame,
        now: Instant,
    ) -> Result<(), String> {
        if self
            .preview
            .as_ref()
            .is_some_and(|open| open.command_id != command_id)
        {
            return Err("Overlapping ink previews.".into());
        }
        self.show_preview(command_id, preview.clone(), now, frame)
    }

    /// More of the command streaming in: text for a label, points for the
    /// rest.
    pub fn preview_delta(
        &mut self,
        command_id: &str,
        field: Field,
        append: &Value,
        frame: Frame,
        _now: Instant,
    ) -> Result<(), String> {
        let invalid = || "Invalid ink delta.".to_string();
        // Deltas of other commands (the text of `computer.text`, a refused
        // preview's rest) are not the ink's.
        let Some(open) = self
            .preview
            .as_ref()
            .filter(|open| open.command_id == command_id)
        else {
            return Ok(());
        };
        let mut command = open.command.clone();
        let label = command["tool"].as_str() == Some("text1");
        match (field, append) {
            (Field::Text, Value::String(more)) if label => {
                if more.contains(['\n', '\r']) {
                    self.preview = None;
                    return Err("Invalid line break in a Skydive command.".into());
                }
                let text = command["text"].as_str().unwrap_or_default().to_string() + more;
                command["text"] = Value::String(text);
            }
            (Field::Points, Value::Array(more)) if !label => {
                let mut points = command["points"].as_array().cloned().unwrap_or_default();
                points.extend(more.iter().cloned());
                command["points"] = Value::Array(points);
            }
            _ => {
                self.preview = None;
                return Err(invalid());
            }
        }
        let started = open.started;
        self.show_preview(command_id, command, started, frame)
            .inspect_err(|_| self.preview = None)
    }

    /// The server took back the command streaming in.
    pub fn preview_cancel(&mut self, command_id: &str) {
        if self
            .preview
            .as_ref()
            .is_some_and(|open| open.command_id == command_id)
        {
            self.preview = None;
        }
    }

    /// `annotations.clear`, or the user's Clear: every mark goes and the
    /// tools start over.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A new playback (the display changed): the tools start over, the
    /// marks stay.
    pub fn reset(&mut self) {
        *self = Self {
            canvas: std::mem::take(&mut self.canvas),
            ..Self::default()
        };
    }

    /// The user's ×: the marks of one drawing go. False if they were gone
    /// already.
    pub fn remove(&mut self, ids: &[u64]) -> bool {
        if let Some(selection) = &mut self.selection {
            selection.ids.retain(|id| !ids.contains(id));
        }
        let removed = self.canvas.remove(ids);
        if let Some(preview) = &mut self.preview {
            preview
                .scene
                .marks
                .retain(|placed| !ids.contains(&placed.id));
        }
        removed
    }

    /// No ink on the desktop, and none coming in.
    pub fn is_empty(&self) -> bool {
        self.canvas.is_empty() && self.lasso.is_none() && self.preview.is_none()
    }

    /// The marks on the desktop.
    pub fn len(&self) -> usize {
        self.canvas.len()
    }

    /// Something is still being drawn at `now`.
    pub fn drawing(&self, now: Instant) -> bool {
        self.scene().drawing(now)
    }

    /// What the overlay draws: the canvas, with the preview where there
    /// is one.
    pub fn scene(&self) -> Scene {
        match &self.preview {
            Some(preview) => preview.scene.clone(),
            None => Scene {
                marks: self.canvas.marks().to_vec(),
                lasso: self.lasso.clone(),
            },
        }
    }

    fn without_preview(&self) -> Self {
        Self {
            preview: None,
            ..self.clone()
        }
    }

    fn show_preview(
        &mut self,
        command_id: &str,
        command: Value,
        started: Instant,
        frame: Frame,
    ) -> Result<(), String> {
        let decoded = decode::decode(&command, frame.picture, true)?;
        let mut scratch = self.without_preview();
        scratch.play(&decoded, frame, started, true)?;
        self.preview = Some(Preview {
            command_id: command_id.to_string(),
            command,
            started,
            scene: scratch.scene(),
        });
        Ok(())
    }

    fn state(&mut self, tool: Tool) -> &mut ToolState {
        &mut self.tools[tool.index()]
    }

    /// When a mark of this tool that takes `takes` seconds starts, after
    /// the tool's earlier ones.
    fn schedule(&mut self, tool: Tool, now: Instant, takes: f32) -> Instant {
        let start = self.tails[tool.index()].map_or(now, |tail| tail.max(now));
        self.tails[tool.index()] = Some(start + Duration::from_secs_f32(takes.max(0.0)));
        start
    }

    /// The points of a command as shares of the picture, each relative
    /// axis from the tool's last point; the tool's position follows.
    fn resolve(
        &mut self,
        tool: Tool,
        points: &[decode::Point],
        frame: Frame,
    ) -> Result<Vec<(f64, f64)>, String> {
        let (w, h) = (frame.picture.0.max(1) as f64, frame.picture.1.max(1) as f64);
        let state = self.state(tool);
        let mut out = Vec::with_capacity(points.len());
        for point in points {
            let last = state.position;
            let axis = |value: f64, relative: bool, size: f64, from: Option<f64>| {
                if relative {
                    from.map(|from| (from + value / size).clamp(0.0, MOST))
                } else {
                    Some(value / size)
                }
            };
            let x = axis(point.x, point.relative_x, w, last.map(|p| p.0));
            let y = axis(point.y, point.relative_y, h, last.map(|p| p.1));
            let (Some(x), Some(y)) = (x, y) else {
                return Err("Start with an absolute point.".into());
            };
            state.position = Some((x, y));
            out.push((x, y));
        }
        Ok(out)
    }

    /// The tools that are down, other than `but`.
    fn others_down(&self, but: Tool) -> bool {
        Tool::ALL
            .iter()
            .any(|tool| *tool != but && self.tools[tool.index()].down())
    }

    /// Refuse a style change on a tool that is down.
    fn check_style(&self, decoded: &Decoded) -> Result<(), String> {
        let state = &self.tools[decoded.tool.index()];
        let changes = decoded
            .color
            .is_some_and(|color| state.color != Some(color))
            || decoded.size.is_some_and(|size| size != state.size);
        if state.held.is_some() && changes {
            return Err(format!(
                "Lift {} before changing its style or label position.",
                decoded.tool.word()
            ));
        }
        Ok(())
    }

    fn take_style(&mut self, decoded: &Decoded) {
        let state = self.state(decoded.tool);
        if let Some(color) = decoded.color {
            state.color = Some(color);
        }
        if let Some(size) = decoded.size {
            state.size = size;
        }
        if let Some(speed) = decoded.speed {
            state.speed = speed;
        }
    }

    /// Play one decoded command from `now`. A preview keeps its strokes
    /// down.
    fn play(
        &mut self,
        decoded: &Decoded,
        frame: Frame,
        now: Instant,
        preview: bool,
    ) -> Result<(), String> {
        let tool = decoded.tool;
        let lasso_open = self.tools[Tool::Selection.index()].held == Some(Held::Lasso);
        if tool != Tool::Selection && lasso_open {
            return Err("Finish the selection first.".into());
        }
        match decoded.action {
            Action::BackgroundOn => {
                self.background = Some(decoded.color.map_or(Background::System, Background::Color));
                Ok(())
            }
            Action::BackgroundOff => {
                self.background = None;
                Ok(())
            }
            Action::Copy | Action::Cut | Action::Paste => self.clipboard(decoded, frame, now),
            _ => match tool {
                Tool::Selection => self.select(decoded, frame, now, preview),
                Tool::Text1 => self.write(decoded, frame, now),
                Tool::Bg => self.mark(decoded, frame, now),
                Tool::Pen(_) | Tool::Eraser => self.draw(decoded, frame, now, preview),
            },
        }
    }

    /// Pens and the eraser.
    fn draw(
        &mut self,
        decoded: &Decoded,
        frame: Frame,
        now: Instant,
        preview: bool,
    ) -> Result<(), String> {
        let tool = decoded.tool;
        self.check_style(decoded)?;
        self.take_style(decoded);
        let held = self.tools[tool.index()].held == Some(Held::Pen);
        let from = self.tools[tool.index()].position;
        let shares = self.resolve(tool, &decoded.points, frame)?;
        // A held pen goes on from where it is; a lift with a point draws
        // there only while it is down.
        let draws = match decoded.action {
            Action::Lift => held,
            _ => true,
        };
        let mut path: Vec<Point> = Vec::new();
        if held && let Some(from) = from {
            path.push(frame.place(from));
        }
        path.extend(shares.iter().map(|share| frame.place(*share)));
        let state = self.tools[tool.index()].clone();
        self.state(tool).held = match decoded.action {
            Action::Hold => Some(Held::Pen),
            Action::Single if preview => Some(Held::Pen),
            _ => None,
        };
        if !draws || path.is_empty() {
            return Ok(());
        }
        let width = (state.size * frame.scale()) as f32;
        if tool == Tool::Eraser {
            // An eraser takes nothing away before its command is whole.
            if !preview {
                self.canvas.erase(&path, width);
            }
            return Ok(());
        }
        let speed = (state.speed * SPEED_MULTIPLIER * frame.scale()) as f32;
        let takes = canvas::length(&path) / speed.max(1.0);
        let start = self.schedule(tool, now, takes);
        self.canvas.add(Mark::Stroke(Stroke {
            nib: Nib::Pen,
            color: state.color.unwrap_or(color::ACCENT),
            width,
            points: path,
            start,
            speed,
        }));
        Ok(())
    }

    /// The background marker: moved up, put down, painting while down.
    fn mark(&mut self, decoded: &Decoded, frame: Frame, now: Instant) -> Result<(), String> {
        let tool = Tool::Bg;
        match decoded.action {
            Action::BgDown => {
                if self.tools[tool.index()].position.is_none() {
                    return Err("Position bg with move before down.".into());
                }
                self.take_style(decoded);
                self.state(tool).lowered = true;
                Ok(())
            }
            Action::Lift => {
                self.state(tool).lowered = false;
                Ok(())
            }
            _ => {
                if let Some(speed) = decoded.speed {
                    self.state(tool).speed = speed;
                }
                let from = self.tools[tool.index()].position;
                let shares = self.resolve(tool, &decoded.points, frame)?;
                let state = self.tools[tool.index()].clone();
                if !state.lowered {
                    return Ok(());
                }
                let path: Vec<Point> = from
                    .into_iter()
                    .chain(shares)
                    .map(|share| frame.place(share))
                    .collect();
                let speed = (state.speed * SPEED_MULTIPLIER * frame.scale()) as f32;
                let takes = canvas::length(&path) / speed.max(1.0);
                let start = self.schedule(tool, now, takes);
                self.canvas.add(Mark::Stroke(Stroke {
                    nib: Nib::Marker,
                    color: state.color.unwrap_or(color::MARKER),
                    width: (state.size * frame.scale()) as f32,
                    points: path,
                    start,
                    speed,
                }));
                Ok(())
            }
        }
    }

    /// `text1`: a label at a point, or more text for the held one.
    fn write(&mut self, decoded: &Decoded, frame: Frame, now: Instant) -> Result<(), String> {
        let tool = Tool::Text1;
        let held = match self.tools[tool.index()].held {
            Some(Held::Label(id)) => Some(id),
            _ => None,
        };
        if held.is_some() && !decoded.points.is_empty() {
            return Err("Lift text1 before changing its style or label position.".into());
        }
        self.check_style(decoded)?;
        self.take_style(decoded);
        let shares = self.resolve(tool, &decoded.points, frame)?;
        if decoded.action == Action::Lift {
            self.state(tool).held = None;
            return Ok(());
        }
        let text = decoded.text.clone().unwrap_or_default();
        let id = match held {
            Some(id) => {
                let Some(Mark::Label(label)) = self.canvas.get_mut(id) else {
                    return Err("Start a label with X,Y:TEXT.".into());
                };
                if label.text.chars().count() + text.chars().count() > 4096 {
                    return Err("Use at most 4096 characters per label.".into());
                }
                label.text.push_str(&text);
                id
            }
            None => {
                let Some(at) = shares.first() else {
                    return Err("Start a label with X,Y:TEXT.".into());
                };
                if text.chars().count() > 4096 {
                    return Err("Use at most 4096 characters per label.".into());
                }
                let state = self.tools[tool.index()].clone();
                let takes = text.chars().count() as f32 / canvas::LABEL_RATE;
                let start = self.schedule(tool, now, takes);
                self.canvas.add(Mark::Label(Label {
                    at: frame.place(*at),
                    color: state.color.unwrap_or(color::FOREGROUND),
                    size: (state.size * frame.scale()) as f32,
                    text,
                    background: self.background.map(|background| match background {
                        Background::Color(color) => color,
                        Background::System => color::SYSTEM_BACKGROUND,
                    }),
                    start,
                }))
            }
        };
        self.state(tool).held = (decoded.action == Action::Hold).then_some(Held::Label(id));
        Ok(())
    }

    /// The lasso: drawn, held open, closed around what it takes.
    fn select(
        &mut self,
        decoded: &Decoded,
        frame: Frame,
        now: Instant,
        preview: bool,
    ) -> Result<(), String> {
        let tool = Tool::Selection;
        if self.others_down(tool) {
            return Err("Lift other tools before selecting.".into());
        }
        let open = self.tools[tool.index()].held == Some(Held::Lasso);
        let shares = self.resolve(tool, &decoded.points, frame)?;
        let speed = (self.tools[tool.index()].speed * SPEED_MULTIPLIER * frame.scale()) as f32;
        let mut lasso = match (open, self.lasso.take()) {
            (true, Some(lasso)) => lasso,
            _ => {
                self.selection = None;
                Lasso {
                    points: Vec::new(),
                    closed: false,
                    start: now,
                    speed,
                }
            }
        };
        lasso
            .points
            .extend(shares.iter().map(|share| frame.place(*share)));
        let keep_open = decoded.action == Action::Hold || preview;
        if keep_open {
            self.state(tool).held = Some(Held::Lasso);
            self.lasso = Some(lasso);
            return Ok(());
        }
        self.state(tool).held = None;
        // Closed when it ends where it began.
        let start = lasso.points.first().copied();
        let end = lasso.points.last().copied();
        let near = match (start, end) {
            (Some(a), Some(b)) => {
                let (dx, dy) = (
                    (a.0 - b.0) as f64 / frame.points.0.max(1.0),
                    (a.1 - b.1) as f64 / frame.points.1.max(1.0),
                );
                dx.abs().max(dy.abs()) <= CLOSED
            }
            _ => false,
        };
        if lasso.points.len() < 3 || !near {
            return Err("Close the selection at its starting point.".into());
        }
        lasso.closed = true;
        let ids = self.canvas.inside(&lasso.points);
        let origin = lasso.points.iter().fold((f32::MAX, f32::MAX), |low, p| {
            (low.0.min(p.0), low.1.min(p.1))
        });
        self.selection = Some(Selection { ids, origin });
        self.lasso = Some(lasso);
        Ok(())
    }

    /// Copy, cut and paste of what the lasso holds.
    fn clipboard(&mut self, decoded: &Decoded, frame: Frame, now: Instant) -> Result<(), String> {
        let tool = Tool::Selection;
        if self.tools[tool.index()].held == Some(Held::Lasso) {
            return Err("Lift selection before cutting, copying or pasting.".into());
        }
        match decoded.action {
            Action::Copy | Action::Cut => {
                let Some(selection) = self.selection.clone() else {
                    return Err("Close the selection at its starting point.".into());
                };
                let marks: Vec<Mark> = self
                    .canvas
                    .marks()
                    .iter()
                    .filter(|placed| selection.ids.contains(&placed.id))
                    .map(|placed| placed.mark.clone())
                    .collect();
                self.clip = Some(Clip {
                    marks,
                    origin: selection.origin,
                });
                if decoded.action == Action::Cut {
                    self.canvas.remove(&selection.ids);
                    self.selection = None;
                    self.lasso = None;
                }
                Ok(())
            }
            _ => {
                let Some(clip) = self.clip.clone() else {
                    return Err("Copy or cut ink on this display before pasting.".into());
                };
                let shares = self.resolve(tool, &decoded.points, frame)?;
                let at = match shares.first() {
                    Some(share) => frame.place(*share),
                    None => self.tools[tool.index()]
                        .position
                        .map_or(clip.origin, |share| frame.place(share)),
                };
                let by = (at.0 - clip.origin.0, at.1 - clip.origin.1);
                for mark in &clip.marks {
                    self.canvas.add(mark.moved(by, now));
                }
                Ok(())
            }
        }
    }
}

/// A `computer.ink` in words, for the debug log: the tool, what it does,
/// and where (`pen 1, 2 → 5, 6 (3 points)`, `write “total” at 10, 20`).
pub fn words(command: &Value) -> Option<String> {
    let tool = Tool::named(command["tool"].as_str()?)?;
    let points: Vec<String> = command["points"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(|point| point.replace(',', ", "))
        .collect();
    let gesture = command["gesture"].as_str().filter(|g| *g != "stroke");
    if tool == Tool::Text1
        && let Some(text) = command["text"].as_str().filter(|text| !text.is_empty())
    {
        let short: String = text.chars().take(40).collect();
        let more = if text.chars().count() > 40 { "…" } else { "" };
        let at = points
            .first()
            .map_or_else(|| " (more)".to_string(), |at| format!(" at {at}"));
        return Some(format!("write “{short}{more}”{at}"));
    }
    let mut out = tool.word();
    if let Some(gesture) = gesture {
        out = format!("{out} {gesture}");
    }
    match &points[..] {
        [] => {}
        [only] => out = format!("{out} at {only}"),
        [first, .., last] => {
            out = format!("{out} {first} → {last} ({} points)", points.len());
        }
    }
    Some(out)
}

/// Whether the final command is the one its preview showed: the same tool
/// and gesture, the preview's points and text at its start.
fn continues(preview: &Value, command: &Value) -> bool {
    let same = |key: &str| preview[key] == command[key] || preview[key].is_null();
    let points = |value: &Value| value["points"].as_array().cloned().unwrap_or_default();
    let (shown, all) = (points(preview), points(command));
    let text = |value: &Value| value["text"].as_str().unwrap_or_default().to_string();
    preview["tool"] == command["tool"]
        && same("gesture")
        && all.starts_with(&shown)
        && text(command).starts_with(&text(preview))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FRAME: Frame = Frame {
        picture: (1000, 500),
        points: (2000.0, 1000.0),
    };

    fn play(ink: &mut Ink, command: Value) -> Result<(), String> {
        ink.apply("c", &command, FRAME, Instant::now())
    }

    fn strokes(ink: &Ink) -> Vec<Stroke> {
        ink.scene()
            .marks
            .into_iter()
            .filter_map(|placed| match placed.mark {
                Mark::Stroke(stroke) => Some(stroke),
                Mark::Label(_) => None,
            })
            .collect()
    }

    fn labels(ink: &Ink) -> Vec<Label> {
        ink.scene()
            .marks
            .into_iter()
            .filter_map(|placed| match placed.mark {
                Mark::Label(label) => Some(label),
                Mark::Stroke(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_pen_draws_in_display_points_with_its_defaults() {
        let mut ink = Ink::default();
        play(
            &mut ink,
            json!({"tool":"pen","points":["100,100","200,100"]}),
        )
        .unwrap();
        let [stroke] = &strokes(&ink)[..] else {
            panic!()
        };
        assert_eq!(stroke.points, vec![(200.0, 200.0), (400.0, 200.0)]);
        assert_eq!(stroke.color, color::ACCENT);
        assert!((stroke.width - 16.72).abs() < 1e-3);
        // 480 picture px a second, times 4, in points.
        assert_eq!(stroke.speed, 3840.0);
    }

    #[test]
    fn tools_keep_their_style_and_place_between_commands() {
        let mut ink = Ink::default();
        play(
            &mut ink,
            json!({"tool":"pen2","points":["100,100"],"color":"red","size":5}),
        )
        .unwrap();
        play(
            &mut ink,
            json!({"tool":"pen2","points":["+10,-20","+10,+0"]}),
        )
        .unwrap();
        // Another pen has its own place and style.
        assert_eq!(
            play(&mut ink, json!({"tool":"pen3","points":["+1,1"]})),
            Err("Start with an absolute point.".into())
        );
        let all = strokes(&ink);
        assert_eq!(all[1].points, vec![(220.0, 160.0), (240.0, 160.0)]);
        assert_eq!((all[1].color, all[1].width), (0xff453aff, 10.0));
        // Relative points stop at the picture's edge.
        play(&mut ink, json!({"tool":"pen2","points":["+5000,+0"]})).unwrap();
        let last = strokes(&ink).pop().unwrap();
        assert!(last.points[0].0 <= 2000.0 && last.points[0].0 > 1999.0);
    }

    #[test]
    fn one_tool_plays_in_order_and_tools_side_by_side() {
        let now = Instant::now();
        let mut ink = Ink::default();
        let line = json!({"tool":"pen","points":["0,0","480,0"]});
        ink.apply("a", &line, FRAME, now).unwrap();
        ink.apply("b", &line, FRAME, now).unwrap();
        ink.apply(
            "c",
            &json!({"tool":"pen2","points":["0,10","480,10"]}),
            FRAME,
            now,
        )
        .unwrap();
        let all = strokes(&ink);
        // 960 points at 3840 a second: a quarter of a second each.
        assert_eq!(all[0].start, now);
        assert!((all[1].start.duration_since(now).as_secs_f32() - 0.25).abs() < 1e-3);
        assert_eq!(all[2].start, now);
        assert!(ink.drawing(now));
        assert!(!ink.drawing(now + Duration::from_secs(1)));
    }

    #[test]
    fn hold_keeps_the_pen_down_and_its_style() {
        let mut ink = Ink::default();
        play(
            &mut ink,
            json!({"tool":"pen","points":["100,100"],"gesture":"hold"}),
        )
        .unwrap();
        assert_eq!(
            play(
                &mut ink,
                json!({"tool":"pen","points":["120,100"],"color":"red"})
            ),
            Err("Lift pen before changing its style or label position.".into())
        );
        play(&mut ink, json!({"tool":"pen","points":["+20,+0"]})).unwrap();
        // The second stroke goes on from the held point.
        assert_eq!(
            strokes(&ink)[1].points,
            vec![(200.0, 200.0), (240.0, 200.0)]
        );
        // Lifted, a lift with a point only moves.
        play(
            &mut ink,
            json!({"tool":"pen","points":["300,300"],"gesture":"lift"}),
        )
        .unwrap();
        assert_eq!(strokes(&ink).len(), 2);
        play(&mut ink, json!({"tool":"pen","points":["+10,+0"]})).unwrap();
        assert_eq!(strokes(&ink)[2].points, vec![(620.0, 600.0)]);
        // Held, a lift with a point draws there first.
        play(
            &mut ink,
            json!({"tool":"pen","points":["0,0"],"gesture":"hold"}),
        )
        .unwrap();
        play(
            &mut ink,
            json!({"tool":"pen","points":["10,0"],"gesture":"lift"}),
        )
        .unwrap();
        assert_eq!(strokes(&ink)[4].points, vec![(0.0, 0.0), (20.0, 0.0)]);
    }

    #[test]
    fn the_background_marker_paints_only_while_down() {
        let mut ink = Ink::default();
        assert_eq!(
            play(&mut ink, json!({"tool":"bg","points":[],"gesture":"down"})),
            Err("Position bg with move before down.".into())
        );
        play(
            &mut ink,
            json!({"tool":"bg","points":["485,326"],"gesture":"move"}),
        )
        .unwrap();
        assert!(strokes(&ink).is_empty());
        play(
            &mut ink,
            json!({"tool":"bg","points":[],"gesture":"down","color":"#161923ee",
            "size":430.0}),
        )
        .unwrap();
        play(
            &mut ink,
            json!({"tool":"bg","points":["645,326"],"gesture":"move"}),
        )
        .unwrap();
        play(&mut ink, json!({"tool":"bg","points":[],"gesture":"lift"})).unwrap();
        play(
            &mut ink,
            json!({"tool":"bg","points":["700,326"],"gesture":"move"}),
        )
        .unwrap();
        let [marker] = &strokes(&ink)[..] else {
            panic!()
        };
        assert_eq!(
            (marker.nib, marker.color, marker.width),
            (Nib::Marker, 0x161923ee, 860.0)
        );
        assert_eq!(marker.points, vec![(970.0, 652.0), (1290.0, 652.0)]);
    }

    #[test]
    fn labels_are_written_held_and_backed() {
        let mut ink = Ink::default();
        play(
            &mut ink,
            json!({"tool":"bg","points":[],"gesture":"on","color":"black"}),
        )
        .unwrap();
        play(
            &mut ink,
            json!({"tool":"text1","points":["10,20"],"text":"Total:",
            "gesture":"hold"}),
        )
        .unwrap();
        assert_eq!(
            play(
                &mut ink,
                json!({"tool":"text1","points":["30,20"],"text":"x"})
            ),
            Err("Lift text1 before changing its style or label position.".into())
        );
        play(&mut ink, json!({"tool":"text1","points":[],"text":" 42"})).unwrap();
        let [label] = &labels(&ink)[..] else { panic!() };
        assert_eq!(label.text, "Total: 42");
        assert_eq!(label.at, (20.0, 40.0));
        assert_eq!(label.size, 36.0);
        assert_eq!(label.background, Some(0x000000ff));
        assert_eq!(label.color, color::FOREGROUND);
        // Lifted: a new label needs a place.
        assert_eq!(
            play(&mut ink, json!({"tool":"text1","points":[],"text":"more"})),
            Err("Start a label with X,Y:TEXT.".into())
        );
        play(&mut ink, json!({"tool":"bg","points":[],"gesture":"off"})).unwrap();
        play(
            &mut ink,
            json!({"tool":"text1","points":["10,100"],"text":"y","gesture":"hold"}),
        )
        .unwrap();
        let long = "a".repeat(4096);
        assert_eq!(
            play(&mut ink, json!({"tool":"text1","points":[],"text":long})),
            Err("Use at most 4096 characters per label.".into())
        );
        assert_eq!(labels(&ink)[1].background, None);
    }

    #[test]
    fn the_eraser_takes_ink_and_refuses_colour() {
        let mut ink = Ink::default();
        play(&mut ink, json!({"tool":"pen","points":["0,100","200,100"]})).unwrap();
        play(
            &mut ink,
            json!({"tool":"eraser","points":["100,0","100,200"],"size":20}),
        )
        .unwrap();
        assert_eq!(strokes(&ink).len(), 2);
        assert!(
            play(
                &mut ink,
                json!({"tool":"eraser","points":["1,1"],"color":"red"})
            )
            .is_err()
        );
    }

    #[test]
    fn the_lasso_copies_cuts_and_pastes() {
        let mut ink = Ink::default();
        play(&mut ink, json!({"tool":"pen","points":["10,10","20,20"]})).unwrap();
        play(
            &mut ink,
            json!({"tool":"pen","points":["400,400","410,410"]}),
        )
        .unwrap();
        assert_eq!(
            play(
                &mut ink,
                json!({"tool":"selection","points":[],"gesture":"paste"})
            ),
            Err("Copy or cut ink on this display before pasting.".into())
        );
        assert_eq!(
            play(
                &mut ink,
                json!({"tool":"selection","points":["0,0","50,0","50,50"]})
            ),
            Err("Close the selection at its starting point.".into())
        );
        play(
            &mut ink,
            json!({"tool":"selection","points":["0,0","50,0"],"gesture":"hold"}),
        )
        .unwrap();
        assert_eq!(
            play(&mut ink, json!({"tool":"pen","points":["1,1"]})),
            Err("Finish the selection first.".into())
        );
        assert_eq!(
            play(
                &mut ink,
                json!({"tool":"selection","points":[],"gesture":"copy"})
            ),
            Err("Lift selection before cutting, copying or pasting.".into())
        );
        play(
            &mut ink,
            json!({"tool":"selection","points":["50,50","0,50","0,0"]}),
        )
        .unwrap();
        assert!(ink.scene().lasso.unwrap().closed);
        play(
            &mut ink,
            json!({"tool":"selection","points":[],"gesture":"cut"}),
        )
        .unwrap();
        assert_eq!(strokes(&ink).len(), 1);
        play(
            &mut ink,
            json!({"tool":"selection","points":["300,100"],"gesture":"paste"}),
        )
        .unwrap();
        let pasted = strokes(&ink).pop().unwrap();
        // The cut ink's box began at the lasso's corner, (0, 0).
        assert_eq!(pasted.points, vec![(620.0, 220.0), (640.0, 240.0)]);
        // Something else down blocks a new lasso.
        play(
            &mut ink,
            json!({"tool":"pen","points":["1,1"],"gesture":"hold"}),
        )
        .unwrap();
        assert_eq!(
            play(&mut ink, json!({"tool":"selection","points":["0,0"]})),
            Err("Lift other tools before selecting.".into())
        );
    }

    #[test]
    fn previews_stream_in_one_at_a_time_and_the_final_must_match() {
        let now = Instant::now();
        let mut ink = Ink::default();
        let begun = json!({"type":"computer.ink","tool":"pen","points":["100,100"],"color":"red"});
        ink.preview_begin("a", &begun, FRAME, now).unwrap();
        assert_eq!(
            ink.preview_begin("b", &begun, FRAME, now),
            Err("Overlapping ink previews.".into())
        );
        ink.preview_delta("a", Field::Points, &json!(["200,100"]), FRAME, now)
            .unwrap();
        assert_eq!(
            ink.preview_delta("a", Field::Text, &json!("x"), FRAME, now),
            Err("Invalid ink delta.".into())
        );
        // That refusal ended the preview; the rest of its deltas are
        // dropped, and so are another command's.
        ink.preview_delta("a", Field::Points, &json!(["300,100"]), FRAME, now)
            .unwrap();
        ink.preview_delta("t", Field::Text, &json!("typed"), FRAME, now)
            .unwrap();
        assert!(ink.scene().is_empty());
        ink.preview_begin("a", &begun, FRAME, now).unwrap();
        ink.preview_delta("a", Field::Points, &json!(["200,100"]), FRAME, now)
            .unwrap();
        assert_eq!(strokes(&ink)[0].points.len(), 2);
        assert_eq!(ink.len(), 0);
        assert!(!ink.is_empty());
        let later = now + Duration::from_millis(300);
        ink.apply(
            "a",
            &json!({"type":"computer.ink","tool":"pen","points":["100,100","200,100","300,100"],
                "color":"red"}),
            FRAME,
            later,
        )
        .unwrap();
        // It goes on from the preview's start.
        assert_eq!(strokes(&ink)[0].start, now);
        assert_eq!(ink.len(), 1);
        // A final that is not what was previewed.
        ink.preview_begin("b", &begun, FRAME, now).unwrap();
        assert_eq!(
            ink.apply("b", &json!({"tool":"pen2","points":["1,1"]}), FRAME, now),
            Err("Ink interrupted. Start a new stroke with absolute coordinates.".into())
        );
        ink.preview_begin("c", &begun, FRAME, now).unwrap();
        ink.preview_cancel("c");
        assert_eq!(ink.scene().marks.len(), 1);
    }

    #[test]
    fn other_ink_lands_under_an_open_preview_and_an_eraser_waits() {
        let now = Instant::now();
        let mut ink = Ink::default();
        ink.apply(
            "a",
            &json!({"tool":"pen","points":["0,100","200,100"]}),
            FRAME,
            now,
        )
        .unwrap();
        let erase = json!({"tool":"eraser","points":["100,0","100,200"]});
        ink.preview_begin("e", &erase, FRAME, now).unwrap();
        assert_eq!(strokes(&ink).len(), 1, "a previewed eraser takes nothing");
        ink.apply(
            "b",
            &json!({"tool":"pen2","points":["0,300","10,300"]}),
            FRAME,
            now,
        )
        .unwrap();
        assert_eq!(
            strokes(&ink).len(),
            2,
            "the new ink shows under the preview"
        );
        ink.apply("e", &erase, FRAME, now).unwrap();
        assert_eq!(strokes(&ink).len(), 3, "whole, the eraser cuts the line");
    }

    #[test]
    fn a_label_preview_grows_by_text() {
        let now = Instant::now();
        let mut ink = Ink::default();
        let begun = json!({"type":"computer.ink","tool":"text1","points":["50,50"],
            "color":"red","size":15.0,"text":""});
        ink.preview_begin("a", &begun, FRAME, now).unwrap();
        ink.preview_delta("a", Field::Text, &json!("equ"), FRAME, now)
            .unwrap();
        ink.preview_delta("a", Field::Text, &json!("als"), FRAME, now)
            .unwrap();
        assert_eq!(labels(&ink)[0].text, "equals");
        assert_eq!(
            ink.preview_delta("a", Field::Text, &json!("a\nb"), FRAME, now),
            Err("Invalid line break in a Skydive command.".into())
        );
    }

    #[test]
    fn refusals_change_nothing_and_clear_and_reset_start_over() {
        let mut ink = Ink::default();
        play(&mut ink, json!({"tool":"pen","points":["100,100"]})).unwrap();
        let before = ink.clone();
        assert!(play(&mut ink, json!({"tool":"pen","points":["+1,1","2000,1"]})).is_err());
        assert_eq!(ink, before);
        ink.reset();
        assert_eq!(ink.len(), 1);
        assert_eq!(
            play(&mut ink, json!({"tool":"pen","points":["+1,1"]})),
            Err("Start with an absolute point.".into())
        );
        ink.clear();
        assert!(ink.is_empty());
        let ids: Vec<u64> = vec![1];
        assert!(!ink.remove(&ids));
    }
}
