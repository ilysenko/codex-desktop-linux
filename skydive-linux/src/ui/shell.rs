//! What the surfaces are shown in, and where: layer-shell surfaces where
//! the compositor has them, X11 windows under XWayland where it does not
//! (GNOME). This is the only place that knows the difference.
//!
//! `Windows::sync` makes the open windows match a snapshot. While a session
//! shares an output, everything goes onto that output, and the session is
//! told where the pills are on it: they are in the model's picture.
//!
//! A pill is as big as its content: its view lays it out and says so
//! (`Fit`), and the window takes that size where it is. A window that
//! cannot be changed in place (the composer taking or giving back the
//! keyboard; on layer-shell also a pill moving down) is replaced by a new
//! one, which is on the screen before the old one goes. The draft is in
//! `Draft`, which the composer's windows share.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, DisplayId, Pixels, Size, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions,
    layer_shell::*, point, px, size,
};
use tokio::sync::{Notify, oneshot};
use uuid::Uuid;

use super::composer::{self, Composer, Draft};
use super::overlay::Overlay;
use super::pill::{Fit, Pill};
use super::status::{self, Status};
use super::{Act, Parts, UiAction};
use crate::desktop::{Rect, SharedOutput};
use crate::state::{ComposerKind, Snapshot};
use crate::x11::{Area, X11};

/// The first pill's distance from the top of the monitor.
const TOP: f32 = 12.0;
/// How long a new window may take to be on the screen before the one it
/// replaces goes all the same (a screen that is off shows nothing).
const SHOWN_WITHIN: Duration = Duration::from_millis(100);

pub enum Shell {
    Layer,
    X11(Rc<X11>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Overlay,
    Composer(ComposerKind),
    Status,
}

/// A pill's place: centred at the top of its monitor, in logical pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spot {
    size: Size<Pixels>,
    top: f32,
}

impl Spot {
    /// The pill's rectangle on a monitor that wide, from its corner.
    fn on(&self, monitor_width: f64) -> Rect {
        let width = f32::from(self.size.width) as f64;
        Rect {
            x: (monitor_width - width) / 2.0,
            y: self.top as f64,
            width,
            height: f32::from(self.size.height) as f64,
        }
    }

    /// The pill's part of an X monitor, for a window GPUI draws at `scale`.
    fn area(&self, monitor: Area, scale: f32) -> Area {
        let width = (f32::from(self.size.width) * scale).round() as u32;
        Area {
            x: monitor.x + (monitor.width as i32 - width as i32) / 2,
            y: monitor.y + (self.top * scale).round() as i32,
            width,
            height: (f32::from(self.size.height) * scale).round() as u32,
        }
    }
}

/// Where the status pill, or card, goes: under whatever the composer is.
fn under(composer: Option<(ComposerKind, Size<Pixels>)>) -> f32 {
    TOP + composer.map_or(0.0, |(kind, size)| {
        let gap = match kind {
            ComposerKind::Focused | ComposerKind::Passive => 8.0,
            // The flower does not reach its window's edge.
            ComposerKind::Blossom => -6.0,
        };
        f32::from(size.height) + gap
    })
}

/// Where the surfaces go.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    /// A Wayland output; None leaves the choice to the compositor.
    Output(Option<DisplayId>),
    /// A monitor of the X screen, in its pixels, and how many of them make
    /// a logical pixel of the shared output there (None: nothing shared).
    Area(Area, Option<f64>),
    /// Nowhere: the X screen has no monitor to speak of.
    Nowhere,
}

struct Surface {
    role: Role,
    handle: AnyWindowHandle,
    /// The size of what is in it. The overlay has its monitor's.
    fit: Rc<Fit>,
    /// What it was opened on.
    target: Target,
    /// Where it is there: the overlay everywhere.
    spot: Option<Spot>,
    /// What it covers of the X screen, on that shell.
    area: Option<Area>,
}

pub struct Windows {
    shell: Shell,
    parts: Parts,
    act: Act,
    draft: Rc<RefCell<Draft>>,
    /// A pill was laid out at another size.
    laid_out: Rc<Notify>,
    /// The shared output the target was chosen for.
    shared: Option<SharedOutput>,
    target: Target,
    /// The surfaces are on the output a session shares.
    on_shared: bool,
    overlay: Option<Surface>,
    composer: Option<Surface>,
    status: Option<Surface>,
    /// The activation token the composer was last raised with.
    activated: Option<Arc<str>>,
    /// What the session was last told about the pills.
    told: Option<Option<Vec<Rect>>>,
}

fn xid(window: &Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => Some(handle.window as u32),
        _ => None,
    }
}

/// How the focused composer takes the keyboard. On demand where the
/// compositor hands an on-demand surface the keyboard when it appears
/// (niri, niri#641): it keeps it until the user clicks elsewhere, as on
/// macOS, and the compositor's own focus actions can take it away.
/// Elsewhere (wlroots gives on-demand surfaces the keyboard only on a
/// click) exclusive, or the user could not type into it at all.
fn composer_keyboard() -> KeyboardInteractivity {
    if std::env::var_os("NIRI_SOCKET").is_some() {
        KeyboardInteractivity::OnDemand
    } else {
        KeyboardInteractivity::Exclusive
    }
}

/// GPUI's display for an output of the compositor. The two are the same
/// `wl_output` seen on two connections, and its name is what both have of
/// it: GPUI keeps the name as the display's UUID (version 5, of the name in
/// the DNS namespace). The display's bounds are no way to tell: GPUI makes
/// them of the mode in device pixels, which is not the logical rectangle
/// of a monitor that is turned or has a fractional scale. An output without
/// a name (a compositor older than `wl_output` 4) is the display when there
/// is no other.
fn display_of(shared: &SharedOutput, displays: &[(DisplayId, Option<Uuid>)]) -> Option<DisplayId> {
    match (&shared.name, displays) {
        (Some(name), _) => {
            let wanted = Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes());
            displays
                .iter()
                .find(|(_, uuid)| *uuid == Some(wanted))
                .map(|(id, _)| *id)
        }
        (None, [(only, _)]) => Some(*only),
        (None, _) => None,
    }
}

impl Shell {
    /// Where the surfaces go for this snapshot, and whether that is the
    /// shared output.
    fn target(&self, shared: Option<&SharedOutput>, cx: &App) -> (Target, bool) {
        match (self, shared) {
            (Shell::Layer, None) => (Target::Output(None), false),
            (Shell::Layer, Some(shared)) => {
                let displays: Vec<_> = cx
                    .displays()
                    .iter()
                    .map(|display| (display.id(), display.uuid().ok()))
                    .collect();
                let output = display_of(shared, &displays);
                if output.is_none() {
                    eprintln!(
                        "skydive: the shared output {:?} is none of the {} displays the surfaces have",
                        shared.name,
                        displays.len()
                    );
                }
                (Target::Output(output), output.is_some())
            }
            (Shell::X11(x11), shared) => {
                let found = shared.and_then(|shared| x11.monitor_of(shared));
                match (found, x11.pointer_monitor()) {
                    (Some((area, factor)), _) => (Target::Area(area, Some(factor)), true),
                    (None, Some(area)) => (Target::Area(area, None), false),
                    (None, None) => (Target::Nowhere, false),
                }
            }
        }
    }

    fn options(&self, role: Role, spot: Option<Spot>, target: Target) -> WindowOptions {
        let common = WindowOptions {
            titlebar: None,
            app_id: Some(crate::config::APP_ID.to_string()),
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        match target {
            Target::Area(monitor, _) => {
                // The focused composer is a window like any other, so that
                // it gets the keyboard. Everything else is override-redirect:
                // above every window, and never given the keyboard, which
                // stays with the application the model types into.
                let managed = role == Role::Composer(ComposerKind::Focused);
                // GPUI takes bounds in its own logical pixels, whose scale it
                // knows only once the window exists; the place in X pixels
                // is set then.
                let area = spot.map_or(monitor, |spot| spot.area(monitor, 1.0));
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(area.x as f32), px(area.y as f32)),
                        size: size(px(area.width as f32), px(area.height as f32)),
                    })),
                    kind: if managed {
                        WindowKind::Normal
                    } else {
                        WindowKind::PopUp
                    },
                    focus: managed,
                    is_movable: false,
                    is_resizable: false,
                    is_minimizable: false,
                    window_decorations: Some(WindowDecorations::Client),
                    ..common
                }
            }
            Target::Output(_) | Target::Nowhere => {
                let (namespace, keyboard) = match role {
                    Role::Overlay => ("skydive-overlay", KeyboardInteractivity::None),
                    Role::Composer(ComposerKind::Focused) => {
                        ("skydive-composer", composer_keyboard())
                    }
                    Role::Composer(_) => ("skydive-composer", KeyboardInteractivity::None),
                    Role::Status => ("skydive-status", KeyboardInteractivity::None),
                };
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(0.), px(0.)),
                        size: spot.map_or(size(px(0.), px(0.)), |spot| spot.size),
                    })),
                    display_id: match target {
                        Target::Output(output) => output,
                        _ => None,
                    },
                    kind: WindowKind::LayerShell(LayerShellOptions {
                        namespace: namespace.to_string(),
                        layer: Layer::Overlay,
                        anchor: if spot.is_some() {
                            Anchor::TOP
                        } else {
                            Anchor::all()
                        },
                        margin: spot.map(|spot| (px(spot.top), px(0.), px(0.), px(0.))),
                        // Panels do not push the pills down: their place on
                        // the monitor is the one the click guard knows.
                        exclusive_zone: Some(px(-1.)),
                        keyboard_interactivity: keyboard,
                        ..Default::default()
                    }),
                    ..common
                }
            }
        }
    }
}

fn close(surface: Surface, cx: &mut AsyncApp) {
    let _ = surface
        .handle
        .update(cx, |_, window, _| window.remove_window());
}

/// Wait until a new window is on the screen: its second frame is asked for
/// once the first was shown.
async fn shown(surface: &Surface, cx: &mut AsyncApp) {
    let (tell, told) = oneshot::channel::<()>();
    let _ = surface.handle.update(cx, |_, window, _| {
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| drop(tell));
        });
    });
    tokio::select! {
        _ = told => {}
        () = cx.background_executor().timer(SHOWN_WITHIN) => {}
    }
}

impl Windows {
    pub fn new(shell: Shell, parts: Parts, act: Act) -> Self {
        Self {
            shell,
            parts,
            act,
            draft: Rc::default(),
            laid_out: Rc::default(),
            shared: None,
            target: Target::Output(None),
            on_shared: false,
            overlay: None,
            composer: None,
            status: None,
            activated: None,
            told: None,
        }
    }

    /// Told when a pill was laid out at another size: `sync` is due.
    pub fn laid_out(&self) -> Rc<Notify> {
        self.laid_out.clone()
    }

    /// Open a window at `spot`; it `fades_in` unless it takes another's
    /// place. None when there is no monitor.
    async fn open(
        &self,
        role: Role,
        spot: Option<Spot>,
        fades_in: bool,
        cx: &mut AsyncApp,
    ) -> Result<Option<Surface>> {
        let target = self.target;
        if target == Target::Nowhere {
            return Ok(None);
        }
        let options = self.shell.options(role, spot, target);
        // What an X11 window needs beyond its options, before its first frame.
        let x11 = match (&self.shell, target) {
            (Shell::X11(x11), Target::Area(monitor, _)) => Some((x11.clone(), monitor)),
            _ => None,
        };
        let prepare = move |window: &Window| {
            let (Some((x11, monitor)), Some(xid)) = (x11, xid(window)) else {
                return;
            };
            let area = spot.map_or(monitor, |spot| spot.area(monitor, window.scale_factor()));
            match role {
                Role::Overlay => x11.click_through(xid),
                Role::Composer(ComposerKind::Focused) => x11.keep_above(xid),
                _ => {}
            }
            x11.place(xid, area);
            if role == Role::Composer(ComposerKind::Focused) {
                window.activate_window();
            }
        };
        let fit = Rc::new(Fit::new(self.laid_out.clone()));
        let pill = Pill {
            fit: fit.clone(),
            fades_in,
        };
        let (parts, act, draft) = (self.parts.clone(), self.act.clone(), self.draft.clone());
        let opened: Result<AnyWindowHandle> = match role {
            Role::Overlay => cx
                .open_window(options, move |window, cx| {
                    prepare(window);
                    cx.new(|cx| Overlay::new(parts.overlay, act, window, cx))
                })
                .await
                .map(Into::into),
            Role::Composer(kind) => cx
                .open_window(options, move |window, cx| {
                    prepare(window);
                    cx.new(|cx| Composer::new(parts.composer, act, pill, kind, draft, window, cx))
                })
                .await
                .map(Into::into),
            Role::Status => cx
                .open_window(options, move |window, cx| {
                    prepare(window);
                    cx.new(|cx| Status::new(parts.status, act, pill, cx))
                })
                .await
                .map(Into::into),
        };
        Ok(Some(Surface {
            role,
            handle: opened.context("Skydive cannot draw on this desktop")?,
            fit,
            target,
            spot,
            area: None,
        }))
    }

    /// Put an open window where it belongs now, as big as what is in it.
    /// False when that takes a new window.
    fn place(&self, surface: &mut Surface, top: f32, cx: &mut AsyncApp) -> bool {
        let spot = surface.spot.map(|_| Spot {
            size: surface.fit.size(),
            top,
        });
        match (&self.shell, self.target) {
            (Shell::X11(x11), Target::Area(monitor, _)) => {
                let old = surface.area;
                let placed = surface.handle.update(cx, |_, window, _| {
                    let area =
                        spot.map_or(monitor, |spot| spot.area(monitor, window.scale_factor()));
                    if let Some(xid) = xid(window)
                        && old != Some(area)
                    {
                        x11.place(xid, area);
                    }
                    area
                });
                surface.area = placed.as_ref().ok().copied();
                surface.spot = spot;
                placed.is_ok()
            }
            (Shell::Layer, Target::Output(output)) => {
                let there = surface.target == self.target
                    || output.is_none()
                    || surface
                        .handle
                        .update(cx, |_, window, cx| {
                            window.display(cx).map(|display| display.id()) == output
                        })
                        .unwrap_or(false);
                // A layer surface stays centred when it changes its size; its
                // margin is set once.
                if !there || surface.spot.map(|old| old.top) != spot.map(|new| new.top) {
                    return false;
                }
                surface.target = self.target;
                if let Some(new) = spot.filter(|_| surface.spot != spot) {
                    surface.spot = spot;
                    return surface
                        .handle
                        .update(cx, |_, window, _| window.resize(new.size))
                        .is_ok();
                }
                true
            }
            _ => false,
        }
    }

    /// Make one window what the snapshot asks for: nothing, the one there
    /// is, or a new one.
    async fn show(
        &self,
        open: Option<Surface>,
        role: Option<Role>,
        top: f32,
        cx: &mut AsyncApp,
    ) -> Result<Option<Surface>> {
        let mut old = open;
        let Some(role) = role else {
            if let Some(old) = old {
                close(old, cx);
            }
            return Ok(None);
        };
        if let Some(surface) = &mut old
            && surface.role == role
            && self.place(surface, top, cx)
        {
            return Ok(old);
        }
        let fades_in = old.is_none();
        let size = match (role, &old) {
            (Role::Overlay, _) => None,
            (Role::Composer(kind), _) => Some(composer::at_first(kind)),
            (Role::Status, Some(old)) => Some(old.fit.size()),
            (Role::Status, None) => Some(status::at_first()),
        };
        // The keyboard goes back before anything else: the model may type.
        let focused = Role::Composer(ComposerKind::Focused);
        if let Some(old) = old.take_if(|old| old.role == focused) {
            close(old, cx);
        }
        let spot = size.map(|size| Spot { size, top });
        let mut new = self.open(role, spot, fades_in, cx).await?;
        if let Some(new) = &mut new {
            // Laid out by now.
            self.place(new, top, cx);
            if old.is_some() {
                shown(new, cx).await;
            }
        }
        if let Some(old) = old {
            close(old, cx);
        }
        Ok(new)
    }

    /// A pill's rectangle on the shared output, in its logical pixels.
    fn pill(&self, surface: &Surface, shared: &SharedOutput) -> Option<Rect> {
        match (self.target, surface.area) {
            (Target::Area(monitor, Some(factor)), Some(area)) => Some(Rect {
                x: (area.x - monitor.x) as f64 / factor,
                y: (area.y - monitor.y) as f64 / factor,
                width: area.width as f64 / factor,
                height: area.height as f64 / factor,
            }),
            (Target::Output(Some(_)), _) => Some(surface.spot?.on(shared.logical.width)),
            _ => None,
        }
    }

    /// Make the windows match the snapshot. An error is a window that could
    /// not be made: without its surfaces the helper is of no use.
    pub async fn sync(&mut self, snapshot: &Snapshot, cx: &mut AsyncApp) -> Result<()> {
        // Everything moves to the output a session shares. Without one the
        // surfaces stay where they are for as long as any is open.
        let empty = self.overlay.is_none() && self.composer.is_none() && self.status.is_none();
        if empty || snapshot.shared != self.shared {
            self.shared = snapshot.shared.clone();
            (self.target, self.on_shared) =
                cx.update(|cx| self.shell.target(snapshot.shared.as_ref(), cx));
        }

        let kind = snapshot.composer.as_ref().map(|composer| composer.kind);
        let open = self.composer.take();
        self.composer = self.show(open, kind.map(Role::Composer), TOP, cx).await?;
        self.raise(snapshot, cx);

        let role = snapshot.overlay.as_ref().map(|_| Role::Overlay);
        let open = self.overlay.take();
        self.overlay = self.show(open, role, 0.0, cx).await?;

        let role = snapshot.status.as_ref().map(|_| Role::Status);
        let composer = self.composer.as_ref().map(|surface| surface.fit.size());
        let open = self.status.take();
        self.status = self.show(open, role, under(kind.zip(composer)), cx).await?;

        // The pills are in the model's picture: tell the session where.
        let placed = snapshot.shared.as_ref().map(|shared| {
            self.on_shared.then(|| {
                [&self.composer, &self.status]
                    .into_iter()
                    .flatten()
                    .filter_map(|surface| self.pill(surface, shared))
                    .collect::<Vec<Rect>>()
            })
        });
        if placed != self.told {
            self.told = placed.clone();
            if let Some(placed) = placed {
                (self.act)(UiAction::Placed(placed));
            }
        }
        Ok(())
    }

    /// Under X the window manager decides who gets the keyboard, and gives
    /// it to a window that comes with the token of the key press that asked
    /// for it.
    fn raise(&mut self, snapshot: &Snapshot, cx: &mut AsyncApp) {
        let focused = self
            .composer
            .as_ref()
            .filter(|surface| surface.role == Role::Composer(ComposerKind::Focused));
        let (Shell::X11(x11), Some(surface)) = (&self.shell, focused) else {
            self.activated = None;
            return;
        };
        if let Some(token) = &snapshot.activation
            && self.activated.as_ref() != Some(token)
            && let Ok(Some(xid)) = surface.handle.update(cx, |_, window, _| xid(window))
        {
            x11.activate(xid, token);
            self.activated = Some(token.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Transform;

    fn shared(name: Option<&str>) -> SharedOutput {
        SharedOutput {
            name: name.map(str::to_string),
            // 3840x2160 at scale 1.5, beside a turned monitor: nothing of
            // this is in what GPUI says of the display.
            logical: Rect {
                x: 1080.0,
                y: 350.0,
                width: 2560.0,
                height: 1440.0,
            },
            transform: Transform::Normal,
            mapping_id: None,
        }
    }

    /// What GPUI makes of an output's name (`WaylandDisplay::uuid`).
    fn named(name: &str) -> Option<Uuid> {
        Some(Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes()))
    }

    #[test]
    fn the_shared_output_is_the_display_of_its_name() {
        let (left, right) = (DisplayId::new(41), DisplayId::new(57));
        let displays = [(left, named("DP-2")), (right, named("DP-3"))];
        assert_eq!(display_of(&shared(Some("DP-3")), &displays), Some(right));
        assert_eq!(display_of(&shared(Some("DP-2")), &displays), Some(left));
        // Unplugged since the session began.
        assert_eq!(display_of(&shared(Some("HDMI-A-1")), &displays), None);
        // The name is the whole of it: "DP-3" is not "DP-30".
        assert_eq!(display_of(&shared(Some("DP-30")), &displays), None);
    }

    #[test]
    fn an_output_without_a_name_is_the_only_display_or_none() {
        let display = DisplayId::new(3);
        assert_eq!(display_of(&shared(None), &[(display, None)]), Some(display));
        assert_eq!(
            display_of(&shared(None), &[(display, None), (DisplayId::new(4), None)]),
            None
        );
        assert_eq!(display_of(&shared(None), &[]), None);
        // A named output is not found among displays GPUI has no name for.
        assert_eq!(display_of(&shared(Some("DP-3")), &[(display, None)]), None);
    }

    #[test]
    fn pills_are_centred_at_the_top_of_the_monitor() {
        let composer = Spot {
            size: composer::at_first(ComposerKind::Focused),
            top: TOP,
        };
        assert_eq!(
            composer.on(1920.0),
            Rect {
                x: 680.0,
                y: 12.0,
                width: 560.0,
                height: 52.0
            }
        );
        let monitor = Area {
            x: 1920,
            y: 0,
            width: 3840,
            height: 2160,
        };
        // The same pill on an X screen scaled by two.
        assert_eq!(
            composer.area(monitor, 2.0),
            Area {
                x: 1920 + 1360,
                y: 24,
                width: 1120,
                height: 104
            }
        );
    }

    #[test]
    fn the_status_pill_is_under_the_composer_it_has() {
        assert_eq!(under(None), TOP);
        let focused = |lines: f32| {
            let size = size(px(560.), px(28. + 24. * lines));
            under(Some((ComposerKind::Focused, size)))
        };
        assert_eq!(focused(1.0), TOP + 52.0 + 8.0);
        assert_eq!(focused(3.0), TOP + 100.0 + 8.0);
        let blossom = composer::at_first(ComposerKind::Blossom);
        assert_eq!(
            under(Some((ComposerKind::Blossom, blossom))),
            TOP + 84.0 - 6.0
        );
    }
}
