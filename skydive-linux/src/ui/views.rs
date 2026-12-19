//! What is drawn inside the surfaces. The views are the same on every
//! desktop; what they are shown in is the shell's.
//!
//! Buttons act on release (a click), never on press. Everything that moves
//! is computed per frame from the time it began: a view remembers when it
//! first saw a change and eases to it over `EASE`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Context, Entity, FocusHandle, FontWeight, KeyDownEvent, PathBuilder, Pixels, Point, Rgba,
    SharedString, Subscription, Task, Window, canvas, div, point, prelude::*, px, relative, rgba,
};

use super::{Act, Shown, UiAction};
use crate::state::{Bar, Button, ComposerKind, Tone, TurnButton};

pub const TOP_OFFSET: f32 = 12.0;
pub const COMPOSER_HEIGHT: f32 = 52.0;
pub const COMPACT_HEIGHT: f32 = 40.0;
pub const BLOSSOM_SIZE: f32 = 84.0;
pub const STATUS_HEIGHT: f32 = 32.0;
/// The status pill's text size, and what it has beside the text.
pub const STATUS_TEXT: f32 = 13.0;
pub const STATUS_PADDING: f32 = 14.0;
pub const STATUS_GAP: f32 = 8.0;
/// The words' slot: always this wide, so that no title, countdown or
/// remark moves the buttons.
pub const STATUS_WORDS: f32 = 300.0;
/// The turn's button: as wide as its widest label (Continue task).
pub const TURN_SLOT: f32 = 104.0;
pub const STOP_DIAMETER: f32 = 20.0;
const BUTTON_PADDING: f32 = 10.0;
pub const BUTTON_TEXT: f32 = 12.0;
/// A card: the status pill with more to say.
pub const CARD_WIDTH: f32 = 420.0;
pub const CARD_PADDING: f32 = 14.0;
pub const CARD_DETAIL_TEXT: f32 = 12.5;
pub const CARD_LINE: f32 = 17.0;

/// How long a view eases into what changed: a window appearing, new words,
/// the halo's look.
pub const EASE: Duration = Duration::from_millis(160);
/// The thinking shimmer's period.
const SHIMMER: f32 = 1.6;
/// A turn button that just changed takes no click for this long: a double
/// click on Pause must not Resume.
const TURN_ARMS: Duration = Duration::from_millis(400);
/// How fast the blossom follows the microphone up and down.
const LEVEL_ATTACK: f32 = 0.05;
const LEVEL_RELEASE: f32 = 0.25;

const RIM: u32 = 0x78aeffd0;
pub(super) const TEXT: u32 = 0xf4f6ffff;
pub(super) const DIM: u32 = 0xf4f6ff80;
const CARET_BLINK: Duration = Duration::from_millis(530);

/// The pills are glass where the compositor blurs behind them.
fn glass(blur: bool) -> Rgba {
    if blur {
        rgba(0x1c2036a0)
    } else {
        rgba(0x1c2036f0)
    }
}

pub(super) fn with_alpha(color: u32, alpha: f32) -> Rgba {
    let a = ((color & 0xff) as f32 * alpha.clamp(0.0, 1.0)) as u32;
    rgba(color & 0xffff_ff00 | a)
}

/// How far an ease that began at `since` has come, from 0 to 1, on a
/// smooth curve.
pub(super) fn eased(since: Instant, now: Instant) -> f32 {
    let p = (now.saturating_duration_since(since).as_secs_f32() / EASE.as_secs_f32()).min(1.0);
    p * p * (3.0 - 2.0 * p)
}

fn fill_path(points: &[Point<Pixels>]) -> Option<gpui::Path> {
    let mut builder = PathBuilder::fill();
    builder.move_to(*points.first()?);
    for p in &points[1..] {
        builder.line_to(*p);
    }
    builder.close();
    builder.build().ok()
}

/// The width of a text button with this label, given the label's width.
pub fn button_width(label: f32) -> f32 {
    label + BUTTON_PADDING * 2.0
}

// ------------------------------------------------------------------ draft

/// What is being typed. It belongs to the surfaces, not to a composer
/// window: the composer is a new window when it takes or gives back the
/// keyboard, and the words stay.
#[derive(Default)]
pub struct Draft {
    text: Vec<char>,
    cursor: usize,
    /// Which earlier request Up and Down have brought back, and the draft
    /// they took the place of.
    recall: Option<(usize, Vec<char>)>,
}

impl Draft {
    fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            self.text.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.recall = None;
    }

    fn take(&mut self) -> String {
        self.recall = None;
        self.cursor = 0;
        std::mem::take(&mut self.text).into_iter().collect()
    }

    fn word_start(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && self.text[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.text[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn delete_word(&mut self) {
        let start = self.word_start();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Up (back) or Down (forward) through the earlier requests; past the
    /// newest is the draft that was there.
    fn recall(&mut self, history: &[String], back: bool) {
        let at = match (&self.recall, back) {
            (None, false) => return,
            (None, true) if history.is_empty() => return,
            (None, true) => history.len() - 1,
            (Some((at, _)), true) => at.saturating_sub(1),
            (Some((at, _)), false) if at + 1 < history.len() => at + 1,
            (Some(_), false) => {
                if let Some((_, draft)) = self.recall.take() {
                    self.text = draft;
                    self.cursor = self.text.len();
                }
                return;
            }
        };
        let draft = match self.recall.take() {
            Some((_, draft)) => draft,
            None => std::mem::take(&mut self.text),
        };
        self.text = history[at].chars().collect();
        self.cursor = self.text.len();
        self.recall = Some((at, draft));
    }
}

/// What a key does to the draft, and what it asks of the core.
fn edit(draft: &mut Draft, key: &str, control: bool, history: &[String]) -> Option<UiAction> {
    match key {
        "up" | "down" => draft.recall(history, key == "up"),
        "enter" => {
            let text = draft.take();
            return Some(if text.trim().is_empty() {
                UiAction::Unfocus
            } else {
                UiAction::Submit(text)
            });
        }
        // Esc clears what is typed; with nothing typed it gives the
        // keyboard back. It never stops anything.
        "escape" if !draft.text.is_empty() => draft.clear(),
        "escape" => return Some(UiAction::Escape),
        "backspace" if control => draft.delete_word(),
        "backspace" => {
            if draft.cursor > 0 {
                draft.cursor -= 1;
                draft.text.remove(draft.cursor);
            }
        }
        "delete" => {
            if draft.cursor < draft.text.len() {
                draft.text.remove(draft.cursor);
            }
        }
        "left" if control => draft.cursor = draft.word_start(),
        "left" => draft.cursor = draft.cursor.saturating_sub(1),
        "right" => draft.cursor = (draft.cursor + 1).min(draft.text.len()),
        "home" => draft.cursor = 0,
        "end" => draft.cursor = draft.text.len(),
        "d" if control => return Some(UiAction::ToggleVoice),
        "u" if control => draft.clear(),
        "w" if control => draft.delete_word(),
        _ => {}
    }
    None
}

// --------------------------------------------------------------- composer

pub struct Composer {
    shown: Entity<Shown>,
    act: Act,
    kind: ComposerKind,
    focus: FocusHandle,
    draft: Rc<RefCell<Draft>>,
    caret_lit: bool,
    /// When the window appeared: it fades in.
    born: Instant,
    /// The blossom's level as drawn, and when it was.
    level: (f32, Instant),
    _watch: Subscription,
    _blink: Option<Task<()>>,
}

impl Composer {
    pub fn new(
        shown: Entity<Shown>,
        act: Act,
        kind: ComposerKind,
        draft: Rc<RefCell<Draft>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The caret blinks by itself.
        let blink = (kind == ComposerKind::Focused).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(CARET_BLINK).await;
                    let alive = this.update(cx, |this, cx| {
                        this.caret_lit = !this.caret_lit;
                        cx.notify();
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            })
        });
        Self {
            _watch: cx.observe(&shown, |_, _, cx| cx.notify()),
            shown,
            act,
            kind,
            focus: cx.focus_handle(),
            draft,
            caret_lit: true,
            born: Instant::now(),
            level: (0.0, Instant::now()),
            _blink: blink,
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let mods = &keystroke.modifiers;
        let control = mods.control || mods.platform || mods.alt;
        let history = self
            .shown
            .read(cx)
            .0
            .composer
            .as_ref()
            .map(|composer| composer.history.clone())
            .unwrap_or_default();
        let action = {
            let mut draft = self.draft.borrow_mut();
            match keystroke.key.as_str() {
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        draft.insert(&text.replace('\n', " "));
                    }
                    None
                }
                key @ ("up" | "down" | "enter" | "escape" | "backspace" | "delete" | "left"
                | "right" | "home" | "end") => edit(&mut draft, key, mods.control, &history),
                key if control => edit(&mut draft, key, true, &history),
                _ => {
                    if let Some(text) = keystroke.key_char.clone() {
                        draft.insert(&text);
                    }
                    None
                }
            }
        };
        if let Some(action) = action {
            (self.act)(action);
        }
        self.caret_lit = true;
        cx.notify();
    }

    fn microphone(&self, active: bool) -> impl IntoElement + use<> {
        let color = if active { rgba(0x7fd0ffff) } else { rgba(TEXT) };
        let act = self.act.clone();
        div()
            .id("mic")
            .w(px(30.))
            .h(px(30.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .rounded_full()
            .hover(|style| style.bg(rgba(0xffffff1c)))
            .child(div().w(px(7.)).h(px(11.)).rounded(px(4.)).bg(color))
            .child(div().w(px(2.)).h(px(3.)).bg(color))
            .child(div().w(px(9.)).h(px(2.)).rounded(px(1.)).bg(color))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                act(UiAction::ToggleVoice)
            })
    }

    fn field(&self, size: f32, placeholder: &str) -> impl IntoElement + use<> {
        let focused = self.kind == ComposerKind::Focused;
        let draft = self.draft.borrow();
        let before: String = draft.text[..draft.cursor].iter().collect();
        let after: String = draft.text[draft.cursor..].iter().collect();
        let empty = draft.text.is_empty();
        let caret = if self.caret_lit {
            0x7fb6ffff
        } else {
            0x7fb6ff00
        };
        let act = self.act.clone();
        div()
            .id("field")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(size))
            .text_color(rgba(TEXT))
            .child(SharedString::from(before))
            .when(focused, |field| {
                field.child(div().w(px(2.)).h(px(size * 1.2)).bg(rgba(caret)))
            })
            .child(SharedString::from(after))
            .when(empty, |field| {
                field.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(rgba(DIM))
                        .child(SharedString::from(placeholder.to_string())),
                )
            })
            .when(!focused, |field| {
                field.on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    act(UiAction::Focus)
                })
            })
    }
}

fn stop_button(act: Act, diameter: f32) -> impl IntoElement {
    div()
        .id("stop")
        .size(px(diameter))
        .flex_none()
        .rounded_full()
        .bg(rgba(0xffffffe8))
        .hover(|style| style.bg(rgba(0xffffffff)))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(diameter * 0.38))
                .rounded(px(diameter * 0.1))
                .bg(rgba(0x232848ff)),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            act(UiAction::Stop)
        })
}

fn text_button(
    id: &'static str,
    label: &'static str,
    width: Option<f32>,
    on_press: Option<impl Fn() + 'static>,
) -> impl IntoElement {
    let live = on_press.is_some();
    div()
        .id(id)
        .flex_none()
        .when_some(width, |button, width| button.w(px(width)))
        .px(px(BUTTON_PADDING))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgba(if live { 0xffffff26 } else { 0xffffff10 }))
        .text_size(px(BUTTON_TEXT))
        .text_color(if live { rgba(TEXT) } else { rgba(DIM) })
        .child(label)
        .when_some(on_press, |button, on_press| {
            button
                .hover(|style| style.bg(rgba(0xffffff40)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    on_press()
                })
        })
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shown.read(cx).0.clone();
        let Some(composer) = &snapshot.composer else {
            return div().into_any_element();
        };
        let now = Instant::now();
        let appear = eased(self.born, now);
        if appear < 1.0 {
            window.request_animation_frame();
        }
        if self.kind == ComposerKind::Focused {
            window.focus(&self.focus, cx);
        }
        if self.kind == ComposerKind::Blossom {
            let target = if composer.muted {
                0.0
            } else {
                composer.mic_level.clamp(0.0, 1.0)
            };
            let (drawn, at) = self.level;
            let dt = now.saturating_duration_since(at).as_secs_f32();
            let tau = if target > drawn {
                LEVEL_ATTACK
            } else {
                LEVEL_RELEASE
            };
            let level = target + (drawn - target) * (-dt / tau).exp();
            self.level = (level, now);
            if (level - target).abs() > 0.005 {
                window.request_animation_frame();
            }
            return div()
                .size_full()
                .opacity(appear)
                .child(blossom(self.act.clone(), level, composer.muted))
                .into_any_element();
        }

        let compact = self.kind == ComposerKind::Passive;
        let height = if compact {
            COMPACT_HEIGHT
        } else {
            COMPOSER_HEIGHT
        };
        let act = self.act.clone();
        let pill = div()
            .w_full()
            .h(px(height))
            .flex_none()
            .rounded(px(height / 2.0))
            .bg(glass(snapshot.blur))
            .border_2()
            .border_color(rgba(RIM))
            .pl(px(if compact { 16. } else { 22. }))
            .pr(px(if compact { 6. } else { 10. }))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.field(if compact { 14. } else { 18. }, &composer.placeholder))
            .child(self.microphone(composer.voice))
            .when(composer.busy, |pill| {
                pill.child(stop_button(act.clone(), height - 16.0))
            })
            // Nothing to stop: the composer can be put away.
            .when(!composer.busy, |pill| {
                let act = act.clone();
                pill.child(
                    div()
                        .id("close")
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(px(17.))
                        .text_color(rgba(DIM))
                        .hover(|style| style.bg(rgba(0xffffff1c)))
                        .child("×")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            act(UiAction::Hide)
                        }),
                )
            });

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .size_full()
            .opacity(appear)
            .child(pill)
            .into_any_element()
    }
}

/// The voice indicator: six petals that swell with the microphone level,
/// the model's arrow in the middle.
fn blossom(act: Act, level: f32, muted: bool) -> impl IntoElement {
    let petals = if muted { 0x8a93a8c0 } else { 0x62a8ffd0 };
    let center = BLOSSOM_SIZE / 2.0;
    let petal = 15.0 + level * 5.0;
    let reach = 13.0 + level * 4.0;
    let mut flower = div()
        .id("blossom")
        .size_full()
        .relative()
        .on_click(move |_, _, _| act(UiAction::VoiceOff));
    for i in 0..6 {
        let angle = i as f32 / 6.0 * std::f32::consts::TAU + 0.5;
        flower = flower.child(
            div()
                .absolute()
                .left(px(center + angle.cos() * reach - petal))
                .top(px(center + angle.sin() * reach - petal))
                .size(px(petal * 2.0))
                .rounded_full()
                .bg(with_alpha(petals, 0.75 + level * 0.25)),
        );
    }
    flower
        .child(
            div()
                .absolute()
                .left(px(center - 15.0))
                .top(px(center - 15.0))
                .size(px(30.0))
                .rounded_full()
                .bg(rgba(0x8fc6fff0)),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let o = bounds.origin + point(px(center), px(center));
                    let tip = |x: f32, y: f32| o + point(px(x), px(y));
                    if let Some(path) =
                        fill_path(&[tip(-7., -8.), tip(9., -1.), tip(1., 2.), tip(-2., 10.)])
                    {
                        window.paint_path(path, rgba(0x1b2a55ff));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
}

// ----------------------------------------------------------------- status

pub struct Status {
    shown: Entity<Shown>,
    act: Act,
    born: Instant,
    /// The words last drawn, and when they changed: new words fade in.
    words: (String, Instant),
    /// The turn's button last drawn, and when it changed.
    turn: (Option<TurnButton>, Instant),
    _watch: Subscription,
}

impl Status {
    pub fn new(shown: Entity<Shown>, act: Act, cx: &mut Context<Self>) -> Self {
        Self {
            _watch: cx.observe(&shown, |_, _, cx| cx.notify()),
            shown,
            act,
            born: Instant::now(),
            words: (String::new(), Instant::now()),
            turn: (None, Instant::now()),
        }
    }
}

/// What a button on the status pill does.
fn pressed(button: Button) -> UiAction {
    match button {
        Button::Issue(action) => UiAction::Issue(action),
        Button::EraseDrawings => UiAction::ClearDrawings,
        Button::Mute | Button::Unmute => UiAction::ToggleMute,
        Button::Dismiss(what) => UiAction::Dismiss(what),
        Button::ContinueReview => UiAction::Go,
        Button::CancelReview => UiAction::CancelReview,
    }
}

/// Whether the turn's button pauses (or goes on); none when it is inert.
fn turn_pressed(turn: TurnButton) -> Option<bool> {
    match turn {
        TurnButton::Pause => Some(true),
        TurnButton::Resume | TurnButton::ContinueTask => Some(false),
        TurnButton::Held => None,
    }
}

/// The mark before the words, by their tone; `beat` runs 0 to 1 over the
/// shimmer's period.
fn mark(tone: Tone, beat: f32) -> impl IntoElement {
    let dot = |color: u32| div().size(px(7.)).rounded_full().bg(rgba(color));
    let mark = div()
        .flex_none()
        .w(px(12.))
        .flex()
        .items_center()
        .justify_center();
    match tone {
        Tone::Plain => mark.child(dot(0x8cc0ffd0)),
        Tone::Thinking => {
            let pulse = 0.45 + 0.55 * (0.5 - 0.5 * (beat * std::f32::consts::TAU).cos());
            mark.child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .bg(with_alpha(0x8cc0ffff, pulse)),
            )
        }
        Tone::Waiting => mark.child(
            div()
                .size(px(8.))
                .rounded_full()
                .border_1()
                .border_color(rgba(0xc8cee0e0)),
        ),
        Tone::Paused => mark.child(
            div()
                .flex()
                .gap(px(2.))
                .child(div().w(px(2.)).h(px(8.)).bg(rgba(0xc8cee0e0)))
                .child(div().w(px(2.)).h(px(8.)).bg(rgba(0xc8cee0e0))),
        ),
        Tone::Done => mark.child(
            div()
                .text_size(px(12.))
                .text_color(rgba(0x7be0a0ff))
                .child("✓"),
        ),
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shown.read(cx).0.clone();
        let Some(line) = &snapshot.status else {
            return div();
        };
        let now = Instant::now();
        if self.words.0 != line.text {
            self.words = (line.text.clone(), now);
        }
        if self.turn.0 != line.turn {
            self.turn = (line.turn, now);
        }
        let armed = self.turn.1 + TURN_ARMS;
        let appear = eased(self.born, now);
        let words = eased(self.words.1, now);
        let beat = (now.saturating_duration_since(self.born).as_secs_f32() / SHIMMER).fract();
        let left = line.bar.as_ref().map(|bar: &Bar| bar.left(now));
        let moving = appear < 1.0
            || words < 1.0
            || line.tone == Tone::Thinking
            || left.is_some_and(|left| left > 0.0);
        if moving {
            window.request_animation_frame();
        }
        let buttons = line.buttons.iter().map(|&button| {
            let act = self.act.clone();
            text_button(
                button.label(),
                button.label(),
                None,
                Some(move || act(pressed(button))),
            )
        });
        let turn = line.turn.map(|turn| {
            let act = self.act.clone();
            text_button(
                "turn",
                turn.label(),
                Some(TURN_SLOT),
                turn_pressed(turn).map(|pause| {
                    move || {
                        if Instant::now() >= armed {
                            act(if pause { UiAction::Pause } else { UiAction::Go })
                        }
                    }
                }),
            )
        });
        let stop = line
            .stop
            .then(|| stop_button(self.act.clone(), STOP_DIAMETER));
        let text_color = if line.tone == Tone::Thinking {
            let shimmer = 0.72 + 0.28 * (beat * std::f32::consts::TAU).cos();
            with_alpha(0xe6ebffff, shimmer * words)
        } else {
            with_alpha(0xe6ebffff, words)
        };
        let title = div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(STATUS_TEXT))
            .text_color(text_color);
        let note = line.note.as_ref().map(|note| {
            div()
                .flex_none()
                .max_w(px(STATUS_WORDS * 0.55))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(BUTTON_TEXT))
                .text_color(rgba(DIM))
                .child(SharedString::from(note.clone()))
        });
        match &line.detail {
            // A card: the title and its buttons, the words under them.
            Some(detail) => div()
                .size_full()
                .opacity(appear)
                .rounded(px(14.))
                .bg(glass(snapshot.blur))
                .border_1()
                .border_color(rgba(0xffffff30))
                .p(px(CARD_PADDING))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(STATUS_GAP))
                        .child(
                            title
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(SharedString::from(line.text.clone())),
                        )
                        .children(buttons)
                        .children(stop),
                )
                .child(
                    div()
                        .text_size(px(CARD_DETAIL_TEXT))
                        .line_height(px(CARD_LINE))
                        .text_color(rgba(0xc9d0e6ff))
                        .child(SharedString::from(detail.clone())),
                ),
            None => div()
                .relative()
                .size_full()
                .opacity(appear)
                .rounded(px(STATUS_HEIGHT / 2.0))
                .bg(glass(snapshot.blur))
                .border_1()
                .border_color(rgba(0xffffff30))
                .px(px(STATUS_PADDING))
                .flex()
                .items_center()
                .gap(px(STATUS_GAP))
                // The words' slot: fixed, whatever they say.
                .child(
                    div()
                        .flex_none()
                        .w(px(STATUS_WORDS))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(mark(line.tone, beat))
                        .child(title.flex_1().child(SharedString::from(line.text.clone())))
                        .children(note),
                )
                .children(turn)
                .children(buttons)
                .children(stop)
                // What is left of a wait, along the pill's foot, clear of
                // its round ends, emptying frame by frame.
                .children(left.map(|left| {
                    div()
                        .absolute()
                        .bottom(px(3.))
                        .left(px(STATUS_HEIGHT / 2.0))
                        .right(px(STATUS_HEIGHT / 2.0))
                        .h(px(2.))
                        .child(
                            div()
                                .h_full()
                                .w(relative(left))
                                .rounded(px(1.))
                                .bg(rgba(0x8cc0ffc0)),
                        )
                })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(draft: &mut Draft, text: &str) {
        draft.insert(text);
    }

    #[test]
    fn esc_clears_what_is_typed_then_gives_the_keyboard_back_and_never_stops() {
        let mut draft = Draft::default();
        typed(&mut draft, "open the mail");
        assert!(edit(&mut draft, "escape", false, &[]).is_none());
        assert!(draft.text.is_empty());
        assert!(matches!(
            edit(&mut draft, "escape", false, &[]),
            Some(UiAction::Escape)
        ));
        // However many times.
        assert!(matches!(
            edit(&mut draft, "escape", false, &[]),
            Some(UiAction::Escape)
        ));
    }

    #[test]
    fn the_draft_and_its_recall_survive_the_window() {
        let draft = Rc::new(RefCell::new(Draft::default()));
        typed(&mut draft.borrow_mut(), "half a req");
        // The window goes; the next one is given the same draft.
        let again = draft.clone();
        let history = vec!["earlier".to_string()];
        edit(&mut again.borrow_mut(), "up", false, &history);
        assert_eq!(again.borrow().text.iter().collect::<String>(), "earlier");
        edit(&mut again.borrow_mut(), "down", false, &history);
        assert_eq!(again.borrow().text.iter().collect::<String>(), "half a req");
        assert!(matches!(
            edit(&mut draft.borrow_mut(), "enter", false, &history),
            Some(UiAction::Submit(text)) if text == "half a req"
        ));
        assert!(matches!(
            edit(&mut draft.borrow_mut(), "enter", false, &history),
            Some(UiAction::Unfocus)
        ));
    }

    #[test]
    fn eases_are_smooth_and_end() {
        let start = Instant::now();
        assert_eq!(eased(start, start), 0.0);
        assert_eq!(eased(start, start + EASE), 1.0);
        let half = eased(start, start + EASE / 2);
        assert!((half - 0.5).abs() < 1e-3);
    }
}
