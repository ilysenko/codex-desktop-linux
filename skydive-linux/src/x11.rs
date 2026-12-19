//! What GPUI's X11 windows need on top of what GPUI does, for a desktop
//! without layer-shell (GNOME, through XWayland): an overlay that lets
//! clicks through, windows that stay above the applications, and a place
//! on the monitor of our choosing.

use anyhow::{Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask, PropMode,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::desktop::{Rect, SharedOutput};

/// A rectangle of the X screen, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A monitor of the X screen. XWayland names its monitors after the
/// compositor's outputs (since 23.1).
#[derive(Clone, Debug, PartialEq)]
struct Monitor {
    name: Option<String>,
    area: Area,
}

/// An X server answers on `DISPLAY`. On GNOME this starts XWayland.
pub fn answers() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty())
        && x11rb::connect(None).is_ok()
}

pub struct X11 {
    connection: RustConnection,
    root: xproto::Window,
    net_wm_state: xproto::Atom,
    net_wm_state_above: xproto::Atom,
    net_wm_state_skip_taskbar: xproto::Atom,
    net_wm_state_skip_pager: xproto::Atom,
    net_startup_id: xproto::Atom,
    utf8_string: xproto::Atom,
}

impl X11 {
    pub fn connect() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None).context("connecting to the X server")?;
        let root = connection.setup().roots[screen].root;
        let atom = |name: &str| -> Result<xproto::Atom> {
            Ok(connection
                .intern_atom(false, name.as_bytes())?
                .reply()?
                .atom)
        };
        Ok(Self {
            net_wm_state: atom("_NET_WM_STATE")?,
            net_wm_state_above: atom("_NET_WM_STATE_ABOVE")?,
            net_wm_state_skip_taskbar: atom("_NET_WM_STATE_SKIP_TASKBAR")?,
            net_wm_state_skip_pager: atom("_NET_WM_STATE_SKIP_PAGER")?,
            net_startup_id: atom("_NET_STARTUP_ID")?,
            utf8_string: atom("UTF8_STRING")?,
            connection,
            root,
        })
    }

    /// The monitors of the X screen, the primary one first.
    fn monitors(&self) -> Vec<Monitor> {
        let Ok(Ok(reply)) = self
            .connection
            .randr_get_monitors(self.root, true)
            .map(|cookie| cookie.reply())
        else {
            return Vec::new();
        };
        let mut monitors: Vec<_> = reply.monitors.iter().collect();
        monitors.sort_by_key(|monitor| !monitor.primary);
        monitors
            .into_iter()
            .map(|monitor| Monitor {
                name: self
                    .connection
                    .get_atom_name(monitor.name)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .and_then(|reply| String::from_utf8(reply.name).ok()),
                area: Area {
                    x: monitor.x as i32,
                    y: monitor.y as i32,
                    width: monitor.width as u32,
                    height: monitor.height as u32,
                },
            })
            .collect()
    }

    /// The monitor of the X screen that is this output of the compositor,
    /// and how many X pixels make one of its logical pixels.
    pub fn monitor_of(&self, shared: &SharedOutput) -> Option<(Area, f64)> {
        monitor_of(shared, &self.monitors())
    }

    /// The monitor the pointer is on, else the primary one: where the
    /// surfaces go while no screen is shared.
    pub fn pointer_monitor(&self) -> Option<Area> {
        let monitors: Vec<Area> = self
            .monitors()
            .into_iter()
            .map(|monitor| monitor.area)
            .collect();
        let pointer = self
            .connection
            .query_pointer(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (reply.root_x as i32, reply.root_y as i32));
        let under = pointer.and_then(|(x, y)| {
            monitors.iter().copied().find(|area| {
                x >= area.x
                    && x < area.x + area.width as i32
                    && y >= area.y
                    && y < area.y + area.height as i32
            })
        });
        under.or_else(|| monitors.first().copied())
    }

    /// Move and size a window.
    pub fn place(&self, window: xproto::Window, area: Area) {
        let _ = self.connection.configure_window(
            window,
            &ConfigureWindowAux::new()
                .x(area.x)
                .y(area.y)
                .width(area.width)
                .height(area.height),
        );
        let _ = self.connection.flush();
    }

    /// Give the window an empty input shape: every click goes to what is
    /// under it.
    pub fn click_through(&self, window: xproto::Window) {
        let _ = self.connection.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            xproto::ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        );
        let _ = self.connection.flush();
    }

    /// Hand a mapped window the activation token of whoever asked for it,
    /// so that the window manager gives it the keyboard instead of marking
    /// it as wanting attention. (Mutter activates a window whose startup ID
    /// is set to a sequence it knows.)
    pub fn activate(&self, window: xproto::Window, token: &str) {
        let _ = self.connection.change_property8(
            PropMode::REPLACE,
            window,
            self.net_startup_id,
            self.utf8_string,
            token.as_bytes(),
        );
        let _ = self.connection.flush();
    }

    /// Keep a managed window above the applications and out of the task
    /// lists. The window is mapped already, so the window manager is asked,
    /// and the property is set for one that reads it only at map time.
    pub fn keep_above(&self, window: xproto::Window) {
        let states = [
            self.net_wm_state_above,
            self.net_wm_state_skip_taskbar,
            self.net_wm_state_skip_pager,
        ];
        let _ = self.connection.change_property32(
            PropMode::REPLACE,
            window,
            self.net_wm_state,
            AtomEnum::ATOM,
            &states,
        );
        for pair in [&states[..1], &states[1..]] {
            // _NET_WM_STATE_ADD, up to two states, from a normal application.
            let data = [1, pair[0], pair.get(1).copied().unwrap_or(0), 1, 0];
            let _ = self.connection.send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ClientMessageEvent::new(32, window, self.net_wm_state, data),
            );
        }
        let _ = self.connection.flush();
    }
}

/// The X monitor that is the shared output: the one of its name, and for an
/// output without a name the only one there is. Its numbers tell how the X
/// screen is scaled and nothing else: a monitor twice the size at twice the
/// place is this output on a screen scaled by two, and just as well another,
/// bigger monitor further along a screen that is not scaled.
fn monitor_of(shared: &SharedOutput, monitors: &[Monitor]) -> Option<(Area, f64)> {
    let monitor = match (&shared.name, monitors) {
        (Some(name), _) => monitors
            .iter()
            .find(|monitor| monitor.name.as_ref() == Some(name))?,
        (None, [only]) => only,
        (None, _) => return None,
    };
    Some((monitor.area, factor(&monitor.area, &shared.logical)?))
}

/// How many X pixels make a logical pixel of the output this monitor is.
/// XWayland shows the compositor's outputs either in their logical pixels
/// or scaled up by a whole factor, the same for every output: all four of
/// the monitor's numbers are the output's times that factor. A monitor
/// whose numbers are not is the output in another layout than the one the
/// session shares.
fn factor(area: &Area, logical: &Rect) -> Option<f64> {
    let factor = (area.width as f64 / logical.width).round();
    let same = |x: i32, logical: f64| x as f64 == (logical * factor).round();
    (factor >= 1.0
        && same(area.x, logical.x)
        && same(area.y, logical.y)
        && same(area.width as i32, logical.width)
        && same(area.height as i32, logical.height))
    .then_some(factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: Some(name.into()),
            area: Area {
                x,
                y,
                width,
                height,
            },
        }
    }

    fn shared(name: Option<&str>, x: f64, y: f64, width: f64, height: f64) -> SharedOutput {
        SharedOutput {
            name: name.map(str::to_string),
            logical: Rect {
                x,
                y,
                width,
                height,
            },
            transform: crate::desktop::Transform::Normal,
            mapping_id: None,
        }
    }

    #[test]
    fn the_shared_output_is_the_x_monitor_of_its_name() {
        // Mutter with a turned monitor and one at scale 1.5: XWayland shows
        // both scaled by two.
        let monitors = [
            monitor("DP-3", 2160, 700, 5120, 2880),
            monitor("DP-2", 0, 0, 2160, 3840),
        ];
        assert_eq!(
            monitor_of(
                &shared(Some("DP-3"), 1080.0, 350.0, 2560.0, 1440.0),
                &monitors
            ),
            Some((monitors[0].area, 2.0))
        );
        assert_eq!(
            monitor_of(&shared(Some("DP-2"), 0.0, 0.0, 1080.0, 1920.0), &monitors),
            Some((monitors[1].area, 2.0))
        );
        // A 4K monitor beside two smaller ones has the numbers of the
        // middle one on a screen scaled by two. It is not the middle one.
        let monitors = [
            monitor("DP-3", 3840, 0, 3840, 2160),
            monitor("DP-1", 0, 0, 1920, 1080),
            monitor("DP-2", 1920, 0, 1920, 1080),
        ];
        assert_eq!(
            monitor_of(
                &shared(Some("DP-2"), 1920.0, 0.0, 1920.0, 1080.0),
                &monitors
            ),
            Some((monitors[2].area, 1.0))
        );
        // Unplugged, or laid out anew since the session began.
        assert_eq!(
            monitor_of(
                &shared(Some("HDMI-A-1"), 0.0, 0.0, 1920.0, 1080.0),
                &monitors
            ),
            None
        );
        assert_eq!(
            monitor_of(&shared(Some("DP-2"), 0.0, 0.0, 1920.0, 1080.0), &monitors),
            None
        );
    }

    #[test]
    fn an_output_without_a_name_is_the_only_x_monitor_or_none() {
        let nameless = shared(None, 0.0, 0.0, 1920.0, 1080.0);
        let monitors = [
            monitor("XWAYLAND0", 0, 0, 3840, 2160),
            monitor("XWAYLAND1", 3840, 0, 3840, 2160),
        ];
        assert_eq!(
            monitor_of(&nameless, &monitors[..1]),
            Some((monitors[0].area, 2.0))
        );
        assert_eq!(monitor_of(&nameless, &monitors), None);
        assert_eq!(monitor_of(&nameless, &[]), None);
    }

    #[test]
    fn a_monitors_numbers_are_its_outputs_times_the_x_screens_scale() {
        let shared = Rect {
            x: 1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let area = |x, y, width, height| Area {
            x,
            y,
            width,
            height,
        };
        assert_eq!(factor(&area(1920, 0, 1920, 1080), &shared), Some(1.0));
        // XWayland at scale 2.
        assert_eq!(factor(&area(3840, 0, 3840, 2160), &shared), Some(2.0));
        // Moved, or in another mode, since the session began.
        assert_eq!(factor(&area(0, 0, 1920, 1080), &shared), None);
        assert_eq!(factor(&area(1920, 0, 1920, 1200), &shared), None);
        assert_eq!(factor(&area(3840, 0, 2880, 1620), &shared), None);
    }
}
