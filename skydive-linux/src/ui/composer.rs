//! The composer: the field a request is typed into, the resting pill that
//! shows it without the keyboard, and the blossom of voice mode.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Context, Entity, Focusable, KeyBinding, PathBuilder, Pixels, SharedString,
    Size, Subscription, Window, actions, canvas, div, point, prelude::*, px, rgba, size,
};
use gpui_base::input::{
    DeleteToPreviousWordStart, Escape, InputEvent, MoveDown, MoveUp, Textarea, TextareaState,
};

use super::pill::{DIM, Glass, Pill, TEXT, button, stop_button, with_alpha};
use super::{Act, Shown, UiAction};
use crate::state::{self, ComposerKind};

/// A line of the focused composer. It grows by one at a time up to `ROWS`,
/// and scrolls from there.
const LINE: f32 = 24.0;
const ROWS: usize = 8;
const BLOSSOM: f32 = 84.0;
/// How fast the blossom follows the microphone up and down, seconds.
const LEVEL_ATTACK: f32 = 0.05;
const LEVEL_RELEASE: f32 = 0.25;

/// A composer's size, the focused one with a line of text in it.
pub fn at_first(kind: ComposerKind) -> Size<Pixels> {
    match kind {
        ComposerKind::Focused => size(px(560.), px(52.)),
        ComposerKind::Passive => size(px(250.), px(40.)),
        ComposerKind::Blossom => size(px(BLOSSOM), px(BLOSSOM)),
    }
}

actions!(skydive, [ClearDraft, VoiceMode]);

/// The text field's own keys are gpui-base's; these are Skydive's on top.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-u", ClearDraft, Some("Input")),
        KeyBinding::new("ctrl-w", DeleteToPreviousWordStart, Some("Input")),
        KeyBinding::new("ctrl-d", VoiceMode, Some("Input")),
    ]);
}

/// What is being typed. It belongs to the surfaces, not to a composer
/// window: the composer is a new window when it takes or gives back the
/// keyboard, and the words stay.
#[derive(Default)]
pub struct Draft {
    text: String,
    /// What is selected, in bytes; the caret when it is empty.
    selected: Range<usize>,
    /// Which earlier request Up and Down have brought back, and the draft
    /// they took the place of.
    recall: Option<(usize, String)>,
}

impl Draft {
    fn set(&mut self, text: String) {
        self.selected = text.len()..text.len();
        self.text = text;
    }

    /// The text as the field has it now.
    fn typed(&mut self, text: &str, selected: Range<usize>) {
        if text.is_empty() {
            self.recall = None;
        }
        if self.text != text {
            self.text = text.to_string();
        }
        self.selected = selected;
    }

    /// Up (back) or Down (forward) through the earlier requests; past the
    /// newest is the draft that was there. False when there is nowhere to
    /// go.
    fn recall(&mut self, history: &[String], back: bool) -> bool {
        let at = match (&self.recall, back) {
            (None, false) => return false,
            (None, true) if history.is_empty() => return false,
            (None, true) => history.len() - 1,
            (Some((at, _)), true) => at.saturating_sub(1),
            (Some((at, _)), false) if at + 1 < history.len() => at + 1,
            (Some(_), false) => {
                if let Some((_, draft)) = self.recall.take() {
                    self.set(draft);
                }
                return true;
            }
        };
        let draft = match self.recall.take() {
            Some((_, draft)) => draft,
            None => std::mem::take(&mut self.text),
        };
        self.set(history[at].clone());
        self.recall = Some((at, draft));
        true
    }
}

pub struct Composer {
    shown: Entity<Shown>,
    act: Act,
    pill: Pill,
    kind: ComposerKind,
    draft: Rc<RefCell<Draft>>,
    /// The text field, while the composer has the keyboard.
    input: Option<Entity<TextareaState>>,
    /// The blossom's level as drawn, and when it was.
    level: (f32, Instant),
    _watch: Vec<Subscription>,
}

impl Composer {
    pub fn new(
        shown: Entity<Shown>,
        act: Act,
        pill: Pill,
        kind: ComposerKind,
        draft: Rc<RefCell<Draft>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut watch = vec![cx.observe(&shown, |_, _, cx| cx.notify())];
        let input = (kind == ComposerKind::Focused).then(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, ROWS)
                    .submit_on_enter(true)
                    .clean_on_escape()
                    .context_menu(false)
            });
            watch.push(cx.observe(&input, |this, input, cx| {
                let input = input.read(cx);
                this.draft
                    .borrow_mut()
                    .typed(&input.value(), input.selected_range());
                cx.notify();
            }));
            watch.push(
                cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    // Shift+Enter is a new line, which the field has made.
                    if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                        this.submit(window, cx);
                    }
                }),
            );
            window.focus(&input.focus_handle(cx), cx);
            input
        });
        let this = Self {
            _watch: watch,
            shown,
            act,
            pill,
            kind,
            draft,
            input,
            level: (0.0, Instant::now()),
        };
        this.fill(window, cx);
        this
    }

    /// Put the draft into the field.
    fn fill(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.input else { return };
        let (text, selected) = {
            let draft = self.draft.borrow();
            (draft.text.clone(), draft.selected.clone())
        };
        input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(selected, cx);
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = {
            let mut draft = self.draft.borrow_mut();
            draft.recall = None;
            draft.selected = 0..0;
            std::mem::take(&mut draft.text)
        };
        self.fill(window, cx);
        (self.act)(if text.trim().is_empty() {
            UiAction::Unfocus
        } else {
            UiAction::Submit(text)
        });
    }

    /// Up on the first line and Down on the last go through the earlier
    /// requests; elsewhere they are the field's.
    fn vertical(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.input else { return };
        let at_edge = {
            let input = input.read(cx);
            let map = input.display_map();
            let row = map.offset_to_display_row(input.cursor(), false);
            input.selected_range().is_empty()
                && if back {
                    row == 0
                } else {
                    row + 1 >= map.display_row_count()
                }
        };
        if !at_edge {
            return;
        }
        let shown = self.shown.read(cx).0.clone();
        let history = shown
            .composer
            .as_ref()
            .map(|composer| composer.history.as_slice())
            .unwrap_or_default();
        if self.draft.borrow_mut().recall(history, back) {
            self.fill(window, cx);
            cx.stop_propagation();
        }
    }

    fn microphone(&self, active: bool) -> impl IntoElement + use<> {
        let color = rgba(if active { 0x7fd0ffff } else { TEXT });
        let label = if active { "Stop voice" } else { "Speak" };
        button("mic", label, &self.act, UiAction::ToggleVoice)
            .size(px(30.))
            .flex_col()
            .gap(px(1.))
            .hover(|style| style.bg(rgba(0xffffff1c)))
            .child(div().w(px(7.)).h(px(11.)).rounded(px(4.)).bg(color))
            .child(div().w(px(2.)).h(px(3.)).bg(color))
            .child(div().w(px(9.)).h(px(2.)).rounded(px(1.)).bg(color))
    }

    /// The focused composer's text, or the resting one's words, which take
    /// the keyboard when clicked.
    fn field(&self, placeholder: &str) -> AnyElement {
        if let Some(input) = &self.input {
            let one_line = at_first(self.kind).height;
            return div()
                .flex_1()
                .min_w_0()
                .py((one_line - px(LINE)) / 2.0)
                .text_size(px(18.))
                .line_height(px(LINE))
                .text_color(rgba(TEXT))
                .child(Textarea::new(input))
                .into_any_element();
        }
        let draft = self.draft.borrow();
        let (words, color) = if draft.text.is_empty() {
            (placeholder.to_string(), DIM)
        } else {
            (draft.text.replace('\n', " "), TEXT)
        };
        button("field", words.clone(), &self.act, UiAction::Focus)
            .flex_1()
            .min_w_0()
            .h(at_first(self.kind).height)
            .justify_start()
            .line_height(px(LINE))
            .text_size(px(14.))
            .text_color(rgba(color))
            .child(div().min_w_0().truncate().child(SharedString::from(words)))
            .into_any_element()
    }

    /// The microphone's level as the blossom shows it now: quick to rise,
    /// slow to fall.
    fn level(&mut self, composer: &state::Composer, window: &Window) -> f32 {
        let now = Instant::now();
        let target = if composer.muted {
            0.0
        } else {
            composer.mic_level.clamp(0.0, 1.0)
        };
        let (drawn, at) = self.level;
        let tau = if target > drawn {
            LEVEL_ATTACK
        } else {
            LEVEL_RELEASE
        };
        let passed = now.saturating_duration_since(at).as_secs_f32();
        let level = target + (drawn - target) * (-passed / tau).exp();
        self.level = (level, now);
        if (level - target).abs() > 0.005 {
            window.request_animation_frame();
        }
        level
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.shown.read(cx).0.clone();
        let Some(composer) = &snapshot.composer else {
            return div().into_any_element();
        };
        if self.kind == ComposerKind::Blossom {
            let level = self.level(composer, window);
            let flower = blossom(&self.act, level, composer.muted);
            return self.pill.show(None, snapshot.blur, flower, window);
        }
        if let Some(input) = &self.input
            && input.read(cx).presentation().placeholder().as_ref() != composer.placeholder
        {
            let placeholder = composer.placeholder.clone();
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }

        let one_line = at_first(self.kind);
        let (left, right) = if self.input.is_some() {
            (24., 12.)
        } else {
            (18., 8.)
        };
        // At the foot of however many lines there are.
        let buttons = div()
            .flex_none()
            .h(one_line.height)
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.microphone(composer.voice))
            .child(if composer.busy {
                stop_button(&self.act, f32::from(one_line.height) - 16.0)
            } else {
                // Nothing to stop: the composer can be put away.
                button("close", "Close", &self.act, UiAction::Hide)
                    .size(px(26.))
                    .text_size(px(17.))
                    .text_color(rgba(DIM))
                    .hover(|style| style.bg(rgba(0xffffff1c)))
                    .child("×")
            });
        let content = div()
            .capture_action(
                cx.listener(|this, _: &MoveUp, window, cx| this.vertical(true, window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveDown, window, cx| this.vertical(false, window, cx)),
            )
            // The field clears itself on Esc; an empty one leaves it to us,
            // and the keyboard is given back. Esc never stops anything.
            .on_action(cx.listener(|this, _: &Escape, _, _| (this.act)(UiAction::Escape)))
            .on_action(cx.listener(|this, _: &VoiceMode, _, _| (this.act)(UiAction::ToggleVoice)))
            .on_action(cx.listener(|this, _: &ClearDraft, window, cx| {
                if let Some(input) = &this.input {
                    input.update(cx, |input, cx| input.clean(window, cx));
                }
            }))
            .w(one_line.width)
            .min_h(one_line.height)
            .pl(px(left))
            .pr(px(right))
            .flex()
            .items_end()
            .gap(px(6.))
            .child(self.field(&composer.placeholder))
            .child(buttons);
        let glass = Glass {
            // As round with more lines as with one.
            radius: one_line.height / 2.0,
            rim: px(2.),
            rim_color: 0x78aeffd0,
        };
        self.pill.show(Some(glass), snapshot.blur, content, window)
    }
}

/// The voice indicator: six petals that swell with the microphone level,
/// the model's arrow in the middle.
fn blossom(act: &Act, level: f32, muted: bool) -> impl IntoElement {
    let petals = if muted { 0x8a93a8c0 } else { 0x62a8ffd0 };
    let center = BLOSSOM / 2.0;
    let petal = 15.0 + level * 5.0;
    let reach = 13.0 + level * 4.0;
    let mut flower = button("blossom", "Stop voice", act, UiAction::VoiceOff).size(px(BLOSSOM));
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
                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(tip(-7., -8.));
                    arrow.line_to(tip(9., -1.));
                    arrow.line_to(tip(1., 2.));
                    arrow.line_to(tip(-2., 10.));
                    arrow.close();
                    if let Ok(path) = arrow.build() {
                        window.paint_path(path, rgba(0x1b2a55ff));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{TestAppContext, VisualTestContext};

    use super::super::pill::{self, Fit};
    use super::*;
    use crate::state::State;

    /// What a composer asks of the core, and the size it takes.
    struct Bench {
        asked: Rc<RefCell<Vec<UiAction>>>,
        fit: Rc<Fit>,
    }

    /// A focused composer over `draft`.
    fn composer<'a>(
        draft: &Rc<RefCell<Draft>>,
        history: &[&str],
        cx: &'a mut TestAppContext,
    ) -> (Bench, &'a mut VisualTestContext) {
        cx.update(|cx| {
            pill::init(cx);
            init(cx);
        });
        let state = State {
            open: true,
            focused: true,
            history: history.iter().map(|text| text.to_string()).collect(),
            ..Default::default()
        };
        let shown = cx.new(|_| Shown(Arc::new(state.snapshot(Instant::now()))));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let fit = Rc::new(Fit::new(Rc::default()));
        let pill = Pill {
            fit: fit.clone(),
            fades_in: false,
        };
        let (tell, draft) = (asked.clone(), draft.clone());
        let act: Act = Rc::new(move |action| tell.borrow_mut().push(action));
        let (_, cx) = cx.add_window_view(move |window, cx| {
            Composer::new(shown, act, pill, ComposerKind::Focused, draft, window, cx)
        });
        cx.run_until_parked();
        (Bench { asked, fit }, cx)
    }

    #[gpui::test]
    fn esc_clears_what_is_typed_then_gives_the_keyboard_back(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (Bench { asked, .. }, cx) = composer(&draft, &[], cx);
        cx.simulate_input("open the mail");
        cx.simulate_keystrokes("escape");
        assert_eq!(draft.borrow().text, "");
        assert!(asked.borrow().is_empty());
        cx.simulate_keystrokes("escape escape");
        assert!(matches!(
            asked.borrow()[..],
            [UiAction::Escape, UiAction::Escape]
        ));
    }

    #[gpui::test]
    fn shift_enter_is_a_line_and_enter_submits(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (Bench { asked, fit }, cx) = composer(&draft, &[], cx);
        cx.simulate_input("one");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        cx.run_until_parked();
        assert_eq!(draft.borrow().text, "one\ntwo");
        assert_eq!(fit.size().height, px(76.));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(matches!(&asked.borrow()[..], [UiAction::Submit(text)] if text == "one\ntwo"));
        assert_eq!(draft.borrow().text, "");
        assert_eq!(fit.size(), at_first(ComposerKind::Focused));
        cx.simulate_keystrokes("enter");
        assert!(matches!(asked.borrow().last(), Some(UiAction::Unfocus)));
    }

    #[gpui::test]
    fn it_grows_to_its_last_row_and_scrolls_from_there(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (Bench { fit, .. }, cx) = composer(&draft, &[], cx);
        for _ in 0..ROWS + 3 {
            cx.simulate_keystrokes("shift-enter");
        }
        cx.run_until_parked();
        let one = at_first(ComposerKind::Focused).height;
        assert_eq!(fit.size().height, one + px(LINE * (ROWS - 1) as f32));
    }

    #[gpui::test]
    fn the_usual_editing_keys_work(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (Bench { asked, .. }, cx) = composer(&draft, &[], cx);
        cx.simulate_input("alpha beta");
        cx.simulate_keystrokes("ctrl-left");
        cx.simulate_input("x");
        assert_eq!(draft.borrow().text, "alpha xbeta");
        cx.simulate_keystrokes("ctrl-a");
        assert_eq!(draft.borrow().selected, 0..11);
        cx.simulate_keystrokes("ctrl-x");
        assert_eq!(draft.borrow().text, "");
        cx.simulate_keystrokes("ctrl-v ctrl-v");
        assert_eq!(draft.borrow().text, "alpha xbetaalpha xbeta");
        cx.simulate_keystrokes("ctrl-w");
        assert_eq!(draft.borrow().text, "alpha xbetaalpha ");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(draft.borrow().text, "alpha xbetaalpha xbeta");
        cx.simulate_keystrokes("ctrl-u");
        assert_eq!(draft.borrow().text, "");
        assert!(asked.borrow().is_empty());
        cx.simulate_keystrokes("ctrl-d");
        assert!(matches!(asked.borrow()[..], [UiAction::ToggleVoice]));
    }

    #[gpui::test]
    fn up_and_down_move_between_lines_and_recall_at_the_edges(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (_, cx) = composer(&draft, &["older", "newer"], cx);
        cx.simulate_input("a");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("b");
        cx.simulate_keystrokes("up");
        assert_eq!(draft.borrow().text, "a\nb");
        cx.simulate_keystrokes("up");
        assert_eq!(draft.borrow().text, "newer");
        cx.simulate_keystrokes("up");
        assert_eq!(draft.borrow().text, "older");
        cx.simulate_keystrokes("down down");
        assert_eq!(draft.borrow().text, "a\nb");
    }

    #[gpui::test]
    fn the_draft_survives_the_window(cx: &mut TestAppContext) {
        let draft = Rc::default();
        let (_, first) = composer(&draft, &[], cx);
        first.simulate_input("half a req");
        first.simulate_keystrokes("left");
        let (_, again) = composer(&draft, &[], cx);
        again.simulate_input("_");
        assert_eq!(draft.borrow().text, "half a re_q");
    }
}
