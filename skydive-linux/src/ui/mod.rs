//! Skydive's surfaces: a click-through overlay for the model's drawings
//! and pointer, the composer pill at the top centre (the blossom in voice
//! mode) and the status pill under it.
//!
//! The surfaces own nothing but their windows, the text being typed (which
//! outlives the composer's windows) and the moment each change was seen,
//! which their animations run from. They draw the last `Snapshot` the core
//! published and send back what the user did as `UiAction`s. A view redraws
//! when its own part of the snapshot changes, and asks for frames only
//! while something in it moves: a glide, a countdown, a fade, the
//! thinking shimmer, the microphone level settling.

mod composer;
mod debug;
mod overlay;
mod pill;
mod shell;
mod status;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext as _, Entity};
use tokio::sync::watch;

use crate::desktop::{Rect, Surfaces};
use crate::state::{Dismiss, Snapshot};

/// What the user did on a surface, and what the surfaces found out.
#[derive(Clone, Debug)]
pub enum UiAction {
    /// A typed request.
    Submit(String),
    /// A click on the resting composer: take the keyboard.
    Focus,
    /// Enter on an empty composer: give the keyboard back.
    Unfocus,
    /// Esc with nothing typed: give the keyboard back.
    Escape,
    ToggleVoice,
    /// A click on the blossom.
    VoiceOff,
    Stop,
    Hide,
    /// The status pill's "Erase drawings" (GNOME, where the overlay takes
    /// no clicks).
    ClearDrawings,
    /// A button of the composer's issue.
    Issue(crate::issue::Action),
    /// The microphone off and on again, voice going on.
    ToggleMute,
    Dismiss(Dismiss),
    /// The × of a drawing: its marks, by number.
    Erase(Vec<u64>),
    /// Where the pills are on the shared output, in its logical pixels;
    /// None when they could not be put on that output.
    Placed(Option<Vec<Rect>>),
    /// Resume, Continue task, or Continue now: the user's control or the
    /// pause ends, the review goes on.
    Go,
    Pause,
    /// The review card's Cancel.
    CancelReview,
}

/// The snapshot the views draw, as an entity they observe: one per
/// surface, told only when that surface's part changed.
pub(crate) struct Shown(pub Arc<Snapshot>);

/// Each surface's entity.
#[derive(Clone)]
pub(crate) struct Parts {
    pub composer: Entity<Shown>,
    pub status: Entity<Shown>,
    pub overlay: Entity<Shown>,
}

pub(crate) type Act = Rc<dyn Fn(UiAction)>;

/// Run the surfaces on this thread until the core is gone (its end of
/// `snapshots` dropped) or the display is. An error is a desktop the
/// surfaces cannot be drawn on.
pub fn run(
    surfaces: Surfaces,
    mut snapshots: watch::Receiver<Arc<Snapshot>>,
    act: impl Fn(UiAction) + 'static,
) -> anyhow::Result<()> {
    let (shell, application) = match surfaces {
        Surfaces::LayerShell { .. } => (
            shell::Shell::Layer,
            gpui_platform::linux(gpui::WindowingModes::WAYLAND),
        ),
        Surfaces::X11 => (
            shell::Shell::X11(Rc::new(crate::x11::X11::connect()?)),
            gpui_platform::linux(gpui::WindowingModes::X11),
        ),
    };
    let act: Act = Rc::new(act);
    let failure = Rc::new(RefCell::new(None));
    let failed = failure.clone();
    application.run(move |cx: &mut App| {
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        pill::init(cx);
        composer::init(cx);
        let first = snapshots.borrow().clone();
        let parts = Parts {
            composer: cx.new(|_| Shown(first.clone())),
            status: cx.new(|_| Shown(first.clone())),
            overlay: cx.new(|_| Shown(first.clone())),
        };
        cx.spawn(async move |cx| {
            let mut windows = shell::Windows::new(shell, parts.clone(), act);
            let laid_out = windows.laid_out();
            loop {
                let snapshot = snapshots.borrow_and_update().clone();
                let tell = |entity: &Entity<Shown>,
                            changed: &dyn Fn(&Snapshot) -> bool,
                            cx: &mut gpui::AsyncApp| {
                    entity.update(cx, |shown, cx| {
                        let changed = changed(&shown.0);
                        shown.0 = snapshot.clone();
                        if changed {
                            cx.notify();
                        }
                    })
                };
                let blur = snapshot.blur;
                tell(
                    &parts.composer,
                    &|old| old.composer != snapshot.composer || old.blur != blur,
                    cx,
                );
                tell(
                    &parts.status,
                    &|old| old.status != snapshot.status || old.blur != blur,
                    cx,
                );
                tell(&parts.overlay, &|old| old.overlay != snapshot.overlay, cx);
                if let Err(err) = windows.sync(&snapshot, cx).await {
                    *failed.borrow_mut() = Some(err);
                    break;
                }
                // A pill laid out at another size moves the windows too.
                tokio::select! {
                    changed = snapshots.changed() => if changed.is_err() {
                        break;
                    },
                    () = laid_out.notified() => {}
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    match failure.take() {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
