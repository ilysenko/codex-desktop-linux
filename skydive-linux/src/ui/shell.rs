//! What the surfaces are shown in, and where: layer-shell surfaces where
//! the compositor has them, X11 windows under XWayland where it does not
//! (GNOME). This is the only place that knows the difference.
//!
//! `Windows::sync` makes the open windows match a snapshot. While a session
//! shares an output, everything goes onto that output, and the session is
//! told where the pills are on it: they are in the model's picture.
//!
//! Windows stay as long as they can: a surface already on the output a
//! session comes to share stays where it is, the status pill changes its
//! size only when its controls change (its words have a slot of their own),
//! and the composer, which must be a new window to take or give back the
//! keyboard, keeps its draft in `Draft`, which the windows share.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Corners, DisplayId, TextRun, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions,
    WindowTextSystem, layer_shell::*, point, px, size,
};
use uuid::Uuid;

use super::overlay::Overlay;
use super::views::{
    BLOSSOM_SIZE, BUTTON_TEXT, CARD_DETAIL_TEXT, CARD_LINE, CARD_PADDING, CARD_WIDTH,
    COMPACT_HEIGHT, COMPOSER_HEIGHT, Composer, Draft, STATUS_GAP, STATUS_HEIGHT, STATUS_PADDING,
    STATUS_WORDS, STOP_DIAMETER, Status, TOP_OFFSET, TURN_SLOT, button_width,
};
use super::{Act, Parts, UiAction};
use crate::desktop::{Rect, SharedOutput};
use crate::state::{ComposerKind, Snapshot, StatusLine};
use crate::x11::{Area, X11};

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
    width: f32,
    height: f32,
    top: f32,
}

impl Spot {
    fn composer(kind: ComposerKind) -> Self {
        let (width, height) = match kind {
            ComposerKind::Focused => (560.0, COMPOSER_HEIGHT),
            ComposerKind::Passive => (250.0, COMPACT_HEIGHT),
            ComposerKind::Blossom => (BLOSSOM_SIZE, BLOSSOM_SIZE),
        };
        Spot {
            width,
            height,
            top: TOP_OFFSET,
        }
    }

    /// The status pill, or card, sits under whatever the composer is.
    fn status((width, height): (f32, f32), composer: Option<ComposerKind>) -> Self {
        Spot {
            width,
            height,
            top: TOP_OFFSET
                + match composer {
                    Some(ComposerKind::Focused) => COMPOSER_HEIGHT + 8.0,
                    Some(ComposerKind::Passive) => COMPACT_HEIGHT + 8.0,
                    Some(ComposerKind::Blossom) => BLOSSOM_SIZE - 6.0,
                    None => 0.0,
                },
        }
    }

    /// The pill's rectangle on a monitor that wide, from its corner.
    fn on(&self, monitor_width: f32) -> Rect {
        Rect {
            x: ((monitor_width - self.width) / 2.0) as f64,
            y: self.top as f64,
            width: self.width as f64,
            height: self.height as f64,
        }
    }

    /// The pill's part of an X monitor, for a window GPUI draws at `scale`.
    fn area(&self, monitor: Area, scale: f32) -> Area {
        let width = (self.width * scale).round() as u32;
        Area {
            x: monitor.x + (monitor.width as i32 - width as i32) / 2,
            y: monitor.y + (self.top * scale).round() as i32,
            width,
            height: (self.height * scale).round() as u32,
        }
    }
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
    handle: AnyWindowHandle,
    /// The X11 window, on that shell.
    xid: Option<u32>,
    spot: Option<Spot>,
    /// What the window covers on the X screen.
    area: Option<Area>,
}

pub struct Windows {
    shell: Shell,
    parts: Parts,
    act: Act,
    draft: Rc<RefCell<Draft>>,
    /// The shared output the target was chosen for.
    shared: Option<SharedOutput>,
    target: Target,
    /// The surfaces are on the output a session shares.
    on_shared: bool,
    overlay: Option<Surface>,
    composer: Option<(ComposerKind, Surface)>,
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

/// The width of a line of the interface's text.
fn text_width(text: &str, text_size: f32, cx: &App) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: gpui::font(".SystemUIFont"),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = WindowTextSystem::new(cx.text_system().clone()).shape_line(
        text.to_string().into(),
        px(text_size),
        &[run],
        None,
    );
    f32::from(line.width)
}

/// How big the status pill has to be for its line: its words' fixed slot
/// and its controls; a card is of a fixed width, as tall as its words
/// wrap. The words never change the size.
fn status_size(line: &StatusLine, cx: &App) -> (f32, f32) {
    let mut beside = 0.0;
    if line.turn.is_some() {
        beside += STATUS_GAP + TURN_SLOT;
    }
    for button in &line.buttons {
        beside += STATUS_GAP + button_width(text_width(button.label(), BUTTON_TEXT, cx).ceil());
    }
    if line.stop {
        beside += STATUS_GAP + STOP_DIAMETER;
    }
    if let Some(detail) = &line.detail {
        let room = CARD_WIDTH - CARD_PADDING * 2.0 - 2.0;
        // Wrapped word by word, as the card will.
        let mut lines = 1;
        let mut taken = 0.0;
        let space = text_width(" ", CARD_DETAIL_TEXT, cx);
        for word in detail.split_whitespace() {
            let width = text_width(word, CARD_DETAIL_TEXT, cx);
            if taken > 0.0 && taken + space + width > room {
                lines += 1;
                taken = width;
            } else {
                taken += if taken > 0.0 { space + width } else { width };
            }
        }
        let height = CARD_PADDING * 2.0 + 22.0 + 6.0 + lines as f32 * CARD_LINE + 2.0;
        return (CARD_WIDTH, height.ceil());
    }
    // The border is inside the pill.
    (
        (STATUS_WORDS + beside + STATUS_PADDING * 2.0 + 2.0).ceil(),
        STATUS_HEIGHT,
    )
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

    fn options(&self, role: Role, spot: Option<Spot>, target: Target, blur: bool) -> WindowOptions {
        let glass = blur
            && matches!(
                role,
                Role::Status | Role::Composer(ComposerKind::Focused | ComposerKind::Passive)
            );
        let common = WindowOptions {
            titlebar: None,
            app_id: Some(crate::config::APP_ID.to_string()),
            window_background: if glass {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Transparent
            },
            ..Default::default()
        };
        match (self, target) {
            (Shell::X11(_), Target::Area(monitor, _)) => {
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
            (_, target) => {
                let (namespace, anchor, keyboard) = match role {
                    Role::Overlay => (
                        "skydive-overlay",
                        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                        KeyboardInteractivity::None,
                    ),
                    Role::Composer(ComposerKind::Focused) => {
                        ("skydive-composer", Anchor::TOP, composer_keyboard())
                    }
                    Role::Composer(_) => {
                        ("skydive-composer", Anchor::TOP, KeyboardInteractivity::None)
                    }
                    Role::Status => ("skydive-status", Anchor::TOP, KeyboardInteractivity::None),
                };
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(0.), px(0.)),
                        size: spot.map_or(size(px(0.), px(0.)), |spot| {
                            size(px(spot.width), px(spot.height))
                        }),
                    })),
                    display_id: match target {
                        Target::Output(output) => output,
                        _ => None,
                    },
                    kind: WindowKind::LayerShell(LayerShellOptions {
                        namespace: namespace.to_string(),
                        layer: Layer::Overlay,
                        anchor,
                        margin: Some((
                            px(spot.map_or(0.0, |spot| spot.top)),
                            px(0.),
                            px(0.),
                            px(0.),
                        )),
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

impl Windows {
    pub fn new(shell: Shell, parts: Parts, act: Act) -> Self {
        Self {
            shell,
            parts,
            act,
            draft: Rc::new(RefCell::new(Draft::default())),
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

    async fn open(
        &self,
        role: Role,
        spot: Option<Spot>,
        blur: bool,
        cx: &mut AsyncApp,
    ) -> Result<Option<Surface>> {
        if self.target == Target::Nowhere {
            return Ok(None);
        }
        let options = self.shell.options(role, spot, self.target, blur);
        let x11 = match (&self.shell, self.target) {
            (Shell::X11(x11), Target::Area(monitor, _)) => Some((x11.clone(), monitor)),
            _ => None,
        };
        // What the window needs beyond its options, before its first frame.
        let prepare = move |window: &mut Window| -> (Option<u32>, Option<Area>) {
            let Some((x11, monitor)) = x11 else {
                match (role, spot) {
                    // Empty input region: clicks go to what is underneath.
                    (Role::Overlay, _) => window.set_input_region(Some(&[])),
                    (Role::Composer(ComposerKind::Blossom), _) | (_, None) => {}
                    (_, Some(spot)) => {
                        window.set_client_corner_radii(Corners::all(px(spot.height / 2.0)))
                    }
                }
                return (None, None);
            };
            let Some(xid) = xid(window) else {
                return (None, None);
            };
            match role {
                Role::Overlay => x11.click_through(xid),
                Role::Composer(ComposerKind::Focused) => x11.keep_above(xid),
                _ => {}
            }
            let area = spot.map_or(monitor, |spot| spot.area(monitor, window.scale_factor()));
            x11.place(xid, area);
            if role == Role::Composer(ComposerKind::Focused) {
                window.activate_window();
            }
            (Some(xid), Some(area))
        };
        let (parts, act, draft) = (self.parts.clone(), self.act.clone(), self.draft.clone());
        let found = Rc::new(Cell::new((None, None)));
        let tell = found.clone();
        let opened: anyhow::Result<AnyWindowHandle> = match role {
            Role::Overlay => cx
                .open_window(options, move |window, cx| {
                    tell.set(prepare(window));
                    cx.new(|cx| Overlay::new(parts.overlay, act, cx))
                })
                .await
                .map(Into::into),
            Role::Composer(kind) => cx
                .open_window(options, move |window, cx| {
                    tell.set(prepare(window));
                    cx.new(|cx| Composer::new(parts.composer, act, kind, draft, cx))
                })
                .await
                .map(Into::into),
            Role::Status => cx
                .open_window(options, move |window, cx| {
                    tell.set(prepare(window));
                    cx.new(|cx| Status::new(parts.status, act, cx))
                })
                .await
                .map(Into::into),
        };
        let handle = opened.context("Skydive cannot draw on this desktop")?;
        let (xid, area) = found.get();
        Ok(Some(Surface {
            handle,
            xid,
            spot,
            area,
        }))
    }

    /// Give an open pill a new width in place. False when it has to be
    /// opened anew.
    fn refit(&self, surface: &mut Surface, spot: Spot, cx: &mut AsyncApp) -> bool {
        let same_top = surface.spot.is_some_and(|old| old.top == spot.top);
        match (&self.shell, self.target, surface.xid) {
            (Shell::X11(x11), Target::Area(monitor, _), Some(xid)) => {
                let x11 = x11.clone();
                let placed = surface.handle.update(cx, |_, window, _| {
                    let area = spot.area(monitor, window.scale_factor());
                    x11.place(xid, area);
                    area
                });
                surface.spot = Some(spot);
                surface.area = placed.as_ref().ok().copied();
                placed.is_ok()
            }
            // A layer surface stays centred when it changes its size; its
            // margin is set once.
            (Shell::Layer, ..) if same_top => {
                surface.spot = Some(spot);
                surface
                    .handle
                    .update(cx, |_, window, _| {
                        window.resize(size(px(spot.width), px(spot.height)))
                    })
                    .is_ok()
            }
            _ => false,
        }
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
            (Target::Output(Some(_)), _) => Some(surface.spot?.on(shared.logical.width as f32)),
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
            let (target, on_shared) =
                cx.update(|cx| self.shell.target(snapshot.shared.as_ref(), cx));
            self.on_shared = on_shared;
            if target != self.target {
                self.target = target;
                // A surface already where the target is stays; the
                // compositor's choice takes any.
                let stays = |surface: &Surface, cx: &mut AsyncApp| match target {
                    Target::Output(None) => true,
                    Target::Output(Some(id)) => surface
                        .handle
                        .update(cx, |_, window, cx| {
                            window.display(cx).map(|display| display.id()) == Some(id)
                        })
                        .unwrap_or(false),
                    Target::Area(..) | Target::Nowhere => false,
                };
                if let Some(surface) = self.overlay.take() {
                    if stays(&surface, cx) {
                        self.overlay = Some(surface);
                    } else {
                        close(surface, cx);
                    }
                }
                if let Some((kind, surface)) = self.composer.take() {
                    if stays(&surface, cx) {
                        self.composer = Some((kind, surface));
                    } else {
                        close(surface, cx);
                    }
                }
                if let Some(surface) = self.status.take() {
                    if stays(&surface, cx) {
                        self.status = Some(surface);
                    } else {
                        close(surface, cx);
                    }
                }
            }
        }

        // Composer.
        let wanted = snapshot.composer.as_ref().map(|composer| composer.kind);
        if self.composer.as_ref().map(|(kind, _)| *kind) != wanted {
            if let Some((_, surface)) = self.composer.take() {
                close(surface, cx);
            }
            if let Some(kind) = wanted {
                self.composer = self
                    .open(
                        Role::Composer(kind),
                        Some(Spot::composer(kind)),
                        snapshot.blur,
                        cx,
                    )
                    .await?
                    .map(|surface| (kind, surface));
                self.activated = None;
            }
        }
        // Under X the window manager decides who gets the keyboard, and
        // gives it to a window that comes with the token of the key press
        // that asked for it.
        if let (Shell::X11(x11), Some((ComposerKind::Focused, surface)), Some(token)) =
            (&self.shell, &self.composer, &snapshot.activation)
            && self.activated.as_ref() != Some(token)
            && let Some(xid) = surface.xid
        {
            x11.activate(xid, token);
            self.activated = Some(token.clone());
        }

        // Overlay.
        match (snapshot.overlay.is_some(), self.overlay.take()) {
            (true, None) => self.overlay = self.open(Role::Overlay, None, false, cx).await?,
            (true, open) => self.overlay = open,
            (false, Some(surface)) => close(surface, cx),
            (false, None) => {}
        }

        // Status pill.
        let wanted = snapshot.status.as_ref().map(|line| {
            let size = cx.update(|cx| status_size(line, cx));
            Spot::status(size, self.composer.as_ref().map(|(kind, _)| *kind))
        });
        match (wanted, self.status.take()) {
            (None, None) => {}
            (None, Some(surface)) => close(surface, cx),
            (Some(spot), Some(mut surface)) => {
                if surface.spot == Some(spot) || self.refit(&mut surface, spot, cx) {
                    self.status = Some(surface);
                } else {
                    close(surface, cx);
                    self.status = self
                        .open(Role::Status, Some(spot), snapshot.blur, cx)
                        .await?;
                }
            }
            (Some(spot), None) => {
                self.status = self
                    .open(Role::Status, Some(spot), snapshot.blur, cx)
                    .await?;
            }
        }

        // The pills are in the model's picture: tell the session where.
        let placed = snapshot.shared.as_ref().map(|shared| {
            self.on_shared.then(|| {
                [
                    self.composer.as_ref().map(|(_, surface)| surface),
                    self.status.as_ref(),
                ]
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
        let composer = Spot::composer(ComposerKind::Focused);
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
        assert_eq!(
            Spot::status((200.0, STATUS_HEIGHT), Some(ComposerKind::Blossom)).top,
            TOP_OFFSET + BLOSSOM_SIZE - 6.0
        );
    }
}
