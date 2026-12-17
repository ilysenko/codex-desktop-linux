//! The status pill: what Skydive is doing, and the buttons that go with it.
//! With more to say it is a card.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, Context, ElementId, Entity, FontWeight, Pixels, SharedString,
    Size, Subscription, Window, div, prelude::*, px, relative, rgba, size,
};

use super::pill::{DIM, Glass, Pill, TEXT, button, ease, stop_button};
use super::{Act, Shown, UiAction};
use crate::state::{Button, StatusLine, Tone, TurnButton};

const HEIGHT: f32 = 32.0;
/// The words' slot: always this wide, so that no title, countdown or
/// remark moves the buttons.
const WORDS: f32 = 300.0;
const CARD_WIDTH: f32 = 420.0;
const PADDING: f32 = 15.0;
const GAP: f32 = 8.0;
const SMALL: f32 = 12.0;
/// The pill's size with no controls.
pub fn at_first() -> Size<Pixels> {
    size(px(WORDS + PADDING * 2.0), px(HEIGHT))
}

/// The thinking shimmer.
const SHIMMER: Duration = Duration::from_millis(1600);
const SHIMMER_FPS: f32 = 30.0;
/// A turn button that just changed takes no click for this long: a double
/// click on Pause must not Resume.
const TURN_ARMS: Duration = Duration::from_millis(400);

pub struct Status {
    shown: Entity<Shown>,
    act: Act,
    pill: Pill,
    /// The turn's button last drawn, and when it changed.
    turn: (Option<TurnButton>, Instant),
    _watch: Subscription,
}

impl Status {
    pub fn new(shown: Entity<Shown>, act: Act, pill: Pill, cx: &mut Context<Self>) -> Self {
        Self {
            _watch: cx.observe(&shown, |_, _, cx| cx.notify()),
            shown,
            act,
            pill,
            turn: (None, Instant::now()),
        }
    }

    /// The turn's button: as wide as its widest label, whatever it says.
    fn turn_button(&mut self, turn: TurnButton) -> gpui_base::Button {
        if self.turn.0 != Some(turn) {
            self.turn = (Some(turn), Instant::now());
        }
        let armed = self.turn.1 + TURN_ARMS;
        let act = self.act.clone();
        let act: Act = Rc::new(move |action| {
            if Instant::now() >= armed {
                act(action)
            }
        });
        let (action, inert) = match turn {
            TurnButton::Pause => (UiAction::Pause, false),
            TurnButton::Held => (UiAction::Pause, true),
            TurnButton::Resume | TurnButton::ContinueTask => (UiAction::Go, false),
        };
        text_button("turn", turn.label(), &act, action)
            .flex_col()
            .children(TurnButton::LABELS.map(|label| div().h_0().invisible().child(label)))
            .disabled(inert)
            .when(inert, |button| {
                button.bg(rgba(0xffffff10)).text_color(rgba(DIM))
            })
    }
}

fn text_button(
    id: &'static str,
    label: &'static str,
    act: &Act,
    action: UiAction,
) -> gpui_base::Button {
    button(id, label, act, action)
        .h(px(22.))
        .px(px(10.))
        .bg(rgba(0xffffff26))
        .hover(|style| style.bg(rgba(0xffffff40)))
        .text_size(px(SMALL))
        .text_color(rgba(TEXT))
        .child(label)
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

/// `element`, its opacity going from full to `low` and back while the model
/// thinks.
fn shimmer(
    id: &'static str,
    low: f32,
    element: impl Styled + IntoElement + 'static,
) -> impl IntoElement {
    element.with_animation(
        id,
        Animation::new(SHIMMER).repeat().with_max_fps(SHIMMER_FPS),
        move |element, t| {
            let full = 0.5 + 0.5 * (t * std::f32::consts::TAU).cos();
            element.opacity(low + (1.0 - low) * full)
        },
    )
}

/// The mark before the words, by their tone.
fn mark(tone: Tone) -> impl IntoElement {
    let dot = div().size(px(7.)).rounded_full();
    let bar = || div().w(px(2.)).h(px(8.)).bg(rgba(0xc8cee0e0));
    let mark = div()
        .flex_none()
        .w(px(12.))
        .flex()
        .items_center()
        .justify_center();
    match tone {
        Tone::Plain => mark.child(dot.bg(rgba(0x8cc0ffd0))),
        Tone::Thinking => mark.child(shimmer("mark", 0.45, dot.bg(rgba(0x8cc0ffff)))),
        Tone::Waiting => mark.child(dot.size(px(8.)).border_1().border_color(rgba(0xc8cee0e0))),
        Tone::Paused => mark.gap(px(2.)).child(bar()).child(bar()),
        Tone::Done => mark
            .text_size(px(SMALL))
            .text_color(rgba(0x7be0a0ff))
            .child("✓"),
    }
}

/// The words, on one line as far as they fit. New ones fade in.
fn title(line: &StatusLine) -> impl IntoElement {
    let words = div()
        .truncate()
        .text_size(px(13.))
        .text_color(rgba(0xe6ebffff))
        .child(SharedString::from(line.text.clone()));
    let words = if line.tone == Tone::Thinking {
        shimmer("thinking", 0.44, words).into_any_element()
    } else {
        words.into_any_element()
    };
    div().flex_1().min_w_0().child(words).with_animation(
        ElementId::Name(line.text.clone().into()),
        ease(),
        |words, t| words.opacity(t),
    )
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shown.read(cx).0.clone();
        let Some(line) = &snapshot.status else {
            return div().into_any_element();
        };
        let turn = line.turn.map(|turn| self.turn_button(turn));
        let controls = turn
            .into_iter()
            .chain(line.buttons.iter().map(|&button| {
                text_button(button.label(), button.label(), &self.act, pressed(button))
            }))
            .chain(line.stop.then(|| stop_button(&self.act, 20.0)));
        let row = div().flex().items_center().gap(px(GAP));
        let (radius, content) = match &line.detail {
            // A card: the title and its buttons, the words under them.
            Some(detail) => (
                14.0,
                div()
                    .w(px(CARD_WIDTH))
                    .p(px(PADDING))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        row.font_weight(FontWeight::SEMIBOLD)
                            .child(title(line))
                            .children(controls.map(|b| b.font_weight(FontWeight::NORMAL))),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(17.))
                            .text_color(rgba(0xc9d0e6ff))
                            .child(SharedString::from(detail.clone())),
                    ),
            ),
            None => {
                let note = line.note.as_ref().map(|note| {
                    div()
                        .flex_none()
                        .max_w(px(WORDS * 0.55))
                        .truncate()
                        .text_size(px(SMALL))
                        .text_color(rgba(DIM))
                        .child(SharedString::from(note.clone()))
                });
                // What is left of a wait, along the pill's foot, clear of
                // its round ends, emptying frame by frame.
                let left = line.bar.map(|bar| bar.left(Instant::now()));
                if left.is_some_and(|left| left > 0.0) {
                    window.request_animation_frame();
                }
                let bar = left.map(|left| {
                    div()
                        .absolute()
                        .bottom(px(4.))
                        .left(px(HEIGHT / 2.0))
                        .right(px(HEIGHT / 2.0))
                        .child(
                            div()
                                .h(px(2.))
                                .w(relative(left))
                                .rounded(px(1.))
                                .bg(rgba(0x8cc0ffc0)),
                        )
                });
                (
                    HEIGHT / 2.0,
                    row.h(px(HEIGHT))
                        .px(px(PADDING))
                        .child(
                            div()
                                .flex_none()
                                .w(px(WORDS))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(mark(line.tone))
                                .child(title(line))
                                .children(note),
                        )
                        .children(controls)
                        .children(bar),
                )
            }
        };
        let glass = Glass {
            radius: px(radius),
            rim: px(1.),
            rim_color: 0xffffff30,
        };
        self.pill.show(Some(glass), snapshot.blur, content, window)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    use super::super::pill::{self, Fit};
    use super::*;
    use crate::state::{Phase, Snapshot, State};

    struct Bench<'a> {
        shown: Entity<Shown>,
        fit: Rc<Fit>,
        asked: Rc<RefCell<Vec<UiAction>>>,
        cx: &'a mut VisualTestContext,
    }

    impl Bench<'_> {
        fn new(line: StatusLine, cx: &mut TestAppContext) -> Bench<'_> {
            cx.update(pill::init);
            let shown = cx.new(|_| Shown(Arc::new(with(line))));
            let fit = Rc::new(Fit::new(Rc::default()));
            let asked = Rc::new(RefCell::new(Vec::new()));
            let (tell, view, its) = (asked.clone(), shown.clone(), fit.clone());
            let act: Act = Rc::new(move |action| tell.borrow_mut().push(action));
            let (_, cx) = cx.add_window_view(move |_, cx| {
                let pill = Pill {
                    fit: its,
                    fades_in: false,
                };
                Status::new(view, act, pill, cx)
            });
            cx.run_until_parked();
            Bench {
                shown,
                fit,
                asked,
                cx,
            }
        }

        fn say(&mut self, line: StatusLine) -> Size<Pixels> {
            self.shown.update(self.cx, |shown, cx| {
                shown.0 = Arc::new(with(line));
                cx.notify();
            });
            self.cx.run_until_parked();
            self.fit.size()
        }

        /// Click `right` pixels from the pill's right end.
        fn click(&mut self, right: f32) {
            let width = self.cx.update(|window, _| window.viewport_size().width);
            let x = (width + self.fit.size().width) / 2.0 - px(right);
            self.cx
                .simulate_click(point(x, px(HEIGHT / 2.0)), Modifiers::default());
        }
    }

    fn with(line: StatusLine) -> Snapshot {
        let mut snapshot = State::default().snapshot(Instant::now());
        snapshot.status = Some(line);
        snapshot
    }

    fn turn() -> StatusLine {
        let state = State {
            phase: Phase::Working,
            ..Default::default()
        };
        state.snapshot(Instant::now()).status.unwrap()
    }

    #[gpui::test]
    fn only_the_controls_change_the_pills_size(cx: &mut TestAppContext) {
        let mut bench = Bench::new(turn(), cx);
        let size = bench.fit.size();
        assert_eq!(size.height, px(HEIGHT));
        for button in [
            TurnButton::Held,
            TurnButton::Resume,
            TurnButton::ContinueTask,
        ] {
            let line = StatusLine {
                turn: Some(button),
                text: "A title much longer than the slot the words of the pill have".into(),
                note: Some("Slow connection".into()),
                tone: Tone::Thinking,
                ..turn()
            };
            assert_eq!(bench.say(line), size);
        }
        let line = StatusLine {
            turn: None,
            ..turn()
        };
        assert!(bench.say(line).width < size.width);
    }

    #[gpui::test]
    fn a_card_is_as_tall_as_its_words_wrap(cx: &mut TestAppContext) {
        let card = |words: &str| StatusLine {
            detail: Some(words.into()),
            ..turn()
        };
        let mut bench = Bench::new(card("Short."), cx);
        let short = bench.fit.size();
        let long = bench.say(card(&"many words that wrap ".repeat(12)));
        assert_eq!((short.width, long.width), (px(CARD_WIDTH), px(CARD_WIDTH)));
        assert!(long.height >= short.height + px(17. * 2.));
    }

    #[gpui::test]
    fn a_turn_button_that_just_changed_takes_no_click(cx: &mut TestAppContext) {
        let mut bench = Bench::new(turn(), cx);
        // Stop is live at once; Pause, left of it, is not yet.
        bench.click(PADDING + 10.0);
        bench.click(PADDING + 20.0 + GAP + 20.0);
        assert!(matches!(bench.asked.borrow()[..], [UiAction::Stop]));
        std::thread::sleep(TURN_ARMS);
        bench.click(PADDING + 20.0 + GAP + 20.0);
        assert!(matches!(
            bench.asked.borrow()[..],
            [UiAction::Stop, UiAction::Pause]
        ));
        // Inert while Resume cannot end the pause.
        bench.say(StatusLine {
            turn: Some(TurnButton::Held),
            ..turn()
        });
        std::thread::sleep(TURN_ARMS);
        bench.click(PADDING + 20.0 + GAP + 20.0);
        assert_eq!(bench.asked.borrow().len(), 2);
    }
}
