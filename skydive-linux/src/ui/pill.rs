//! What the two pills have in common: their glass, how they appear, their
//! buttons, and how the shell learns their size.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ElementId, Pixels, Rgba, SharedString, Size,
    Window, WindowBackgroundAppearance, div, ease_in_out, prelude::*, px, rgba, size,
};
use gpui_base::{Button, ColorTokens, ElementExt as _, Theme, ThemeAppearance};
use tokio::sync::Notify;

use super::{Act, UiAction};

/// How long a view eases into what changed: a pill appearing, new words,
/// the halo's look.
pub const EASE: Duration = Duration::from_millis(160);

pub const TEXT: u32 = 0xf4f6ffff;
pub const DIM: u32 = 0xf4f6ff80;

/// gpui-base's keys and colours: dark on every desktop, as the pills are.
pub fn init(cx: &mut App) {
    gpui_base::init(cx);
    let theme = Theme::global_mut(cx);
    theme.appearance = ThemeAppearance::Dark;
    let colors = &mut theme.tokens.colors;
    *colors = ColorTokens::dark();
    colors.foreground = rgba(TEXT).into();
    colors.muted_foreground = rgba(DIM).into();
    colors.selection = rgba(0x4f9dff70).into();
}

pub fn with_alpha(color: u32, alpha: f32) -> Rgba {
    let a = ((color & 0xff) as f32 * alpha.clamp(0.0, 1.0)) as u32;
    rgba(color & 0xffff_ff00 | a)
}

/// Something that comes in over `EASE`, once.
pub fn ease() -> Animation {
    Animation::new(EASE).with_easing(ease_in_out)
}

/// The size a pill's content was last laid out at, in whole logical pixels.
/// The view says it, and the shell makes the window that big.
pub struct Fit {
    size: Cell<Size<Pixels>>,
    changed: Rc<Notify>,
}

impl Fit {
    pub fn new(changed: Rc<Notify>) -> Self {
        Self {
            size: Cell::default(),
            changed,
        }
    }

    pub fn size(&self) -> Size<Pixels> {
        self.size.get()
    }

    fn set(&self, laid_out: Size<Pixels>) {
        let laid_out = size(laid_out.width.ceil(), laid_out.height.ceil());
        if self.size.replace(laid_out) != laid_out {
            self.changed.notify_one();
        }
    }
}

/// A pill's own glass: round ends of `radius` and a rim.
pub struct Glass {
    pub radius: Pixels,
    pub rim: Pixels,
    pub rim_color: u32,
}

/// The window of a pill: its glass fills it, and its size is its content's.
pub struct Pill {
    pub fit: Rc<Fit>,
    /// It was not there before, and fades in. One that takes another's
    /// place is there at once.
    pub fades_in: bool,
}

impl Pill {
    pub fn show(
        &self,
        glass: Option<Glass>,
        blur: bool,
        content: impl IntoElement,
        window: &mut Window,
    ) -> AnyElement {
        let fit = self.fit.clone();
        let glass = glass.map(|glass| {
            window.set_client_corner_radii(glass.radius.into());
            window.set_background_appearance(if blur {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Transparent
            });
            div()
                .absolute()
                .size_full()
                .rounded(glass.radius)
                .bg(rgba(if blur { 0x1c2036a0 } else { 0x1c2036f0 }))
                .border(glass.rim)
                .border_color(rgba(glass.rim_color))
        });
        let pill = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .children(glass)
            .child(
                div()
                    .flex_none()
                    .child(content)
                    .on_prepaint(move |bounds, _, _| fit.set(bounds.size)),
            );
        if self.fades_in {
            pill.with_animation("appear", ease(), |pill, t| pill.opacity(t))
                .into_any_element()
        } else {
            pill.into_any_element()
        }
    }
}

/// A round-ended button that does `action` on release. Its label is what
/// assistive technology calls it. It never takes the focus: what is typed
/// stays in the composer's field, whose keys do what the buttons do.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    act: &Act,
    action: UiAction,
) -> Button {
    let act = act.clone();
    Button::new(id)
        .accessibility_label(label)
        .focusable(false)
        .flex_none()
        .rounded_full()
        .on_click(move |_, _, _| act(action.clone()))
}

pub fn stop_button(act: &Act, diameter: f32) -> Button {
    button("stop", "Stop", act, UiAction::Stop)
        .size(px(diameter))
        .bg(rgba(0xffffffe8))
        .hover(|style| style.bg(rgba(0xffffffff)))
        .child(
            div()
                .size(px(diameter * 0.38))
                .rounded(px(diameter * 0.1))
                .bg(rgba(0x232848ff)),
        )
}
