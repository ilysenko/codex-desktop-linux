//! What this desktop offers Skydive, read fresh every time it is asked, and
//! the plan that follows from it.
//!
//! `survey` has no state and no side effects: the Wayland globals and
//! outputs, whether an X server answers, and the properties of the two
//! portals. `Survey::plan` is a pure function of those facts. Nothing here
//! is kept between calls, so nothing can go stale; whether a route really
//! works is found out by opening it.

use std::collections::HashMap;

use ashpd::zbus;
use serde_json::{Value, json};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

use super::outputs::{Output, Rect, Transform, turns};
use super::portal::Bus;

/// The facts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Survey {
    /// None outside a Wayland session.
    pub wayland: Option<Wayland>,
    /// An X server answers on `DISPLAY` (XWayland, on the desktops we
    /// support).
    pub x11: bool,
    /// None where the portal has no ScreenCast interface.
    pub screencast: Option<ScreenCast>,
    /// None where the portal has no RemoteDesktop interface: the frontend
    /// exports it only when a backend implements it.
    pub remote_desktop: Option<RemoteDesktop>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wayland {
    pub layer_shell: bool,
    /// The compositor blurs behind surfaces that ask for it.
    pub blur: bool,
    pub virtual_pointer: bool,
    pub virtual_keyboard: bool,
    pub outputs: Vec<Output>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenCast {
    /// `AvailableSourceTypes` has monitors.
    pub monitors: bool,
    /// `AvailableCursorModes` has the metadata mode: the stream reports the
    /// pointer instead of drawing it.
    pub cursor_metadata: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoteDesktop {
    /// The frontend's version; `ConnectToEIS` came with 2.
    pub version: u32,
    /// `AvailableDeviceTypes`, the backend's own answer. A backend that
    /// cannot inject here (xdg-desktop-portal-gnome outside GNOME) says
    /// neither.
    pub keyboard: bool,
    pub pointer: bool,
}

/// What Skydive's surfaces are made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surfaces {
    LayerShell {
        blur: bool,
    },
    /// X11 windows under XWayland, where the compositor has no layer-shell.
    X11,
}

/// How a session shares the screen and gives input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// One RemoteDesktop portal session with a screen cast; input is libei.
    Portal,
    /// A ScreenCast portal session; input is the compositor's virtual
    /// pointer and keyboard.
    Wlr,
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Route::Portal => "portal",
            Route::Wlr => "wlr",
        }
    }
}

/// What a session will do here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub surfaces: Surfaces,
    /// The routes, in the order they are tried.
    pub routes: Vec<Route>,
}

/// Why Skydive does not work on this desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    pub reason: &'static str,
    /// What the reason can be shown with, if anything.
    pub surfaces: Option<Surfaces>,
}

impl Survey {
    pub fn surfaces(&self) -> Option<Surfaces> {
        let wayland = self.wayland.as_ref()?;
        if wayland.layer_shell {
            Some(Surfaces::LayerShell { blur: wayland.blur })
        } else if self.x11 {
            Some(Surfaces::X11)
        } else {
            None
        }
    }

    /// The portal first: it is the standard way and one session carries
    /// capture and input together. The compositor's virtual devices are for
    /// desktops whose portal gives no input.
    pub fn routes(&self) -> Vec<Route> {
        let mut routes = Vec::new();
        if self
            .remote_desktop
            .is_some_and(|remote| remote.version >= 2 && remote.keyboard && remote.pointer)
        {
            routes.push(Route::Portal);
        }
        if self
            .wayland
            .as_ref()
            .is_some_and(|wayland| wayland.virtual_pointer && wayland.virtual_keyboard)
        {
            routes.push(Route::Wlr);
        }
        routes
    }

    pub fn plan(&self) -> Result<Plan, Unsupported> {
        let surfaces = self.surfaces();
        let unsupported = |reason| Unsupported { reason, surfaces };
        if self.wayland.is_none() {
            return Err(unsupported("Skydive needs a Wayland session"));
        }
        let Some(surfaces) = surfaces else {
            return Err(unsupported(
                "This desktop has neither layer-shell nor XWayland for Skydive's surfaces",
            ));
        };
        if !self
            .screencast
            .is_some_and(|screencast| screencast.monitors)
        {
            return Err(unsupported(
                "This desktop has no screen-sharing portal (xdg-desktop-portal ScreenCast)",
            ));
        }
        let routes = self.routes();
        if routes.is_empty() {
            return Err(unsupported(
                "This desktop gives no way to control the pointer and keyboard",
            ));
        }
        Ok(Plan { surfaces, routes })
    }

    /// The survey and its plan, for `status`.
    pub fn report(&self) -> Value {
        let plan = match self.plan() {
            Ok(plan) => json!({
                "surfaces": match plan.surfaces {
                    Surfaces::LayerShell { .. } => "layer-shell",
                    Surfaces::X11 => "x11",
                },
                "routes": plan.routes.iter().map(|route| route.name()).collect::<Vec<_>>(),
            }),
            Err(unsupported) => json!({ "unsupported": unsupported.reason }),
        };
        json!({
            "survey": {
                "wayland": self.wayland.as_ref().map(|wayland| json!({
                    "layer_shell": wayland.layer_shell,
                    "blur": wayland.blur,
                    "virtual_pointer": wayland.virtual_pointer,
                    "virtual_keyboard": wayland.virtual_keyboard,
                    "outputs": wayland.outputs.iter().map(|output| json!({
                        "name": output.name,
                        "logical": [output.logical.x, output.logical.y, output.logical.width, output.logical.height],
                        "transform": format!("{:?}", output.transform),
                    })).collect::<Vec<_>>(),
                })),
                "x11": self.x11,
                "screencast": self.screencast.map(|screencast| json!({
                    "monitors": screencast.monitors,
                    "cursor_metadata": screencast.cursor_metadata,
                })),
                "remote_desktop": self.remote_desktop.map(|remote| json!({
                    "version": remote.version,
                    "keyboard": remote.keyboard,
                    "pointer": remote.pointer,
                })),
            },
            "plan": plan,
        })
    }
}

/// Look at the desktop. `bus` is the session bus, when there is one.
pub async fn survey(bus: Option<&Bus>) -> Survey {
    let (screencast, remote_desktop) = match bus {
        Some(bus) => (screencast(bus).await, remote_desktop(bus).await),
        None => (None, None),
    };
    Survey {
        wayland: wayland(),
        x11: crate::x11::answers(),
        screencast,
        remote_desktop,
    }
}

type Properties = HashMap<String, zbus::zvariant::OwnedVariant>;

const PORTAL_ANSWERS_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);
const SOURCE_MONITOR: u32 = 1;
const CURSOR_METADATA: u32 = 4;
const DEVICE_KEYBOARD: u32 = 1;
const DEVICE_POINTER: u32 = 2;

/// The properties of one portal interface; None when the portal does not
/// have it, which is a fact and not an error.
async fn portal(bus: &Bus, interface: &'static str) -> Option<Properties> {
    let properties = zbus::fdo::PropertiesProxy::builder(bus.connection())
        .destination("org.freedesktop.portal.Desktop")
        .path("/org/freedesktop/portal/desktop")
        .build()
        .await
        .ok()?;
    let interface = zbus::names::InterfaceName::from_static_str(interface).ok()?;
    // A portal that is still starting gets its time; one that hangs is no
    // portal.
    let values = tokio::time::timeout(PORTAL_ANSWERS_WITHIN, properties.get_all(interface))
        .await
        .ok()?
        .ok()?;
    // A portal without the interface answers with nothing instead of an
    // error on some bus implementations.
    (!values.is_empty()).then_some(values)
}

fn number(values: &Properties, name: &str) -> u32 {
    values
        .get(name)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

async fn screencast(bus: &Bus) -> Option<ScreenCast> {
    let values = portal(bus, "org.freedesktop.portal.ScreenCast").await?;
    Some(ScreenCast {
        monitors: number(&values, "AvailableSourceTypes") & SOURCE_MONITOR != 0,
        cursor_metadata: number(&values, "AvailableCursorModes") & CURSOR_METADATA != 0,
    })
}

async fn remote_desktop(bus: &Bus) -> Option<RemoteDesktop> {
    let values = portal(bus, "org.freedesktop.portal.RemoteDesktop").await?;
    let devices = number(&values, "AvailableDeviceTypes");
    Some(RemoteDesktop {
        version: number(&values, "version"),
        keyboard: devices & DEVICE_KEYBOARD != 0,
        pointer: devices & DEVICE_POINTER != 0,
    })
}

#[derive(Default)]
struct Described {
    name: Option<String>,
    /// From `wl_output.geometry`.
    position: (i32, i32),
    /// From `xdg_output`, which is the authority where it exists.
    logical_position: Option<(i32, i32)>,
    logical_size: Option<(i32, i32)>,
    mode: (i32, i32),
    scale: i32,
    transform: Option<Transform>,
}

impl Described {
    fn output(self) -> Output {
        // Without xdg-output the logical size follows from the mode.
        let (width, height) = self.logical_size.unwrap_or_else(|| {
            let scale = self.scale.max(1);
            let size = (self.mode.0 / scale, self.mode.1 / scale);
            if self.transform.is_some_and(turns) {
                (size.1, size.0)
            } else {
                size
            }
        });
        let position = self.logical_position.unwrap_or(self.position);
        Output {
            name: self.name,
            logical: Rect {
                x: position.0 as f64,
                y: position.1 as f64,
                width: width as f64,
                height: height as f64,
            },
            transform: self.transform.unwrap_or(Transform::Normal),
        }
    }
}

#[derive(Default)]
struct Reading {
    outputs: Vec<Described>,
}

/// The compositor's globals and outputs: one connection, two round trips,
/// closed again.
fn wayland() -> Option<Wayland> {
    std::env::var_os("WAYLAND_DISPLAY").filter(|display| !display.is_empty())?;
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Reading>(&connection).ok()?;
    let handle = queue.handle();
    let list = globals.contents().clone_list();
    let has = |interface: &str| list.iter().any(|global| global.interface == interface);

    let mut reading = Reading::default();
    let xdg_outputs: Option<ZxdgOutputManagerV1> = globals.bind(&handle, 1..=3, ()).ok();
    for global in list.iter().filter(|global| global.interface == "wl_output") {
        let index = reading.outputs.len();
        reading.outputs.push(Described::default());
        let output: wl_output::WlOutput =
            globals
                .registry()
                .bind(global.name, global.version.min(4), &handle, index);
        if let Some(manager) = &xdg_outputs {
            manager.get_xdg_output(&output, &handle, index);
        }
    }
    queue.roundtrip(&mut reading).ok()?;

    Some(Wayland {
        layer_shell: has("zwlr_layer_shell_v1"),
        blur: has("ext_background_effect_manager_v1") || has("org_kde_kwin_blur_manager"),
        virtual_pointer: has("zwlr_virtual_pointer_manager_v1"),
        virtual_keyboard: has("zwp_virtual_keyboard_manager_v1"),
        outputs: reading.outputs.into_iter().map(Described::output).collect(),
    })
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Reading {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, usize> for Reading {
    fn event(
        reading: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut reading.outputs[*index];
        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                output.position = (x, y);
                output.transform = transform.into_result().ok();
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => output.mode = (width, height),
            wl_output::Event::Scale { factor } => output.scale = factor,
            wl_output::Event::Name { name } => output.name = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for Reading {
    fn event(
        reading: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut reading.outputs[*index];
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                output.logical_position = Some((x, y))
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                output.logical_size = Some((width, height))
            }
            _ => {}
        }
    }
}

delegate_noop!(Reading: ZxdgOutputManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    const PORTAL_INPUT: RemoteDesktop = RemoteDesktop {
        version: 2,
        keyboard: true,
        pointer: true,
    };
    const CAST: ScreenCast = ScreenCast {
        monitors: true,
        cursor_metadata: true,
    };

    fn wayland(layer_shell: bool, virtual_pointer: bool, virtual_keyboard: bool) -> Wayland {
        Wayland {
            layer_shell,
            blur: false,
            virtual_pointer,
            virtual_keyboard,
            outputs: Vec::new(),
        }
    }

    fn survey(
        wayland: Option<Wayland>,
        x11: bool,
        screencast: Option<ScreenCast>,
        remote_desktop: Option<RemoteDesktop>,
    ) -> Survey {
        Survey {
            wayland,
            x11,
            screencast,
            remote_desktop,
        }
    }

    #[test]
    fn the_plan_is_a_table() {
        use Route::*;
        let layer = Surfaces::LayerShell { blur: false };
        let no_input = RemoteDesktop {
            version: 2,
            keyboard: false,
            pointer: false,
        };
        let old_frontend = RemoteDesktop {
            version: 1,
            ..PORTAL_INPUT
        };
        let keyboard_only = RemoteDesktop {
            pointer: false,
            ..PORTAL_INPUT
        };
        type Planned = Result<(Surfaces, Vec<Route>), &'static str>;
        let rows: Vec<(&str, Survey, Planned)> = vec![
            (
                "sway: no RemoteDesktop interface, both virtual devices",
                survey(Some(wayland(true, true, true)), true, Some(CAST), None),
                Ok((layer, vec![Wlr])),
            ),
            (
                "niri with xdg-desktop-portal-gnome: the interface is there, with no devices",
                survey(
                    Some(wayland(true, true, true)),
                    true,
                    Some(CAST),
                    Some(no_input),
                ),
                Ok((layer, vec![Wlr])),
            ),
            (
                "KDE Plasma: layer-shell and the portal",
                survey(
                    Some(wayland(true, false, false)),
                    true,
                    Some(CAST),
                    Some(PORTAL_INPUT),
                ),
                Ok((layer, vec![Portal])),
            ),
            (
                "GNOME: no layer-shell, XWayland, the portal",
                survey(
                    Some(wayland(false, false, false)),
                    true,
                    Some(CAST),
                    Some(PORTAL_INPUT),
                ),
                Ok((Surfaces::X11, vec![Portal])),
            ),
            (
                "a wlroots desktop with a bridge backend: the portal first, wlr behind it",
                survey(
                    Some(wayland(true, true, true)),
                    false,
                    Some(CAST),
                    Some(PORTAL_INPUT),
                ),
                Ok((layer, vec![Portal, Wlr])),
            ),
            (
                "COSMIC: a virtual keyboard without a virtual pointer is no wlr route",
                survey(
                    Some(wayland(true, false, true)),
                    true,
                    Some(CAST),
                    Some(PORTAL_INPUT),
                ),
                Ok((layer, vec![Portal])),
            ),
            (
                "a frontend older than ConnectToEIS",
                survey(
                    Some(wayland(true, true, true)),
                    true,
                    Some(CAST),
                    Some(old_frontend),
                ),
                Ok((layer, vec![Wlr])),
            ),
            (
                "a portal with a keyboard and no pointer",
                survey(
                    Some(wayland(true, false, false)),
                    true,
                    Some(CAST),
                    Some(keyboard_only),
                ),
                Err("This desktop gives no way to control the pointer and keyboard"),
            ),
            (
                "an X11 session",
                survey(None, true, Some(CAST), Some(PORTAL_INPUT)),
                Err("Skydive needs a Wayland session"),
            ),
            (
                "neither layer-shell nor XWayland",
                survey(
                    Some(wayland(false, false, false)),
                    false,
                    Some(CAST),
                    Some(PORTAL_INPUT),
                ),
                Err("This desktop has neither layer-shell nor XWayland for Skydive's surfaces"),
            ),
            (
                "no ScreenCast portal",
                survey(Some(wayland(true, true, true)), true, None, None),
                Err("This desktop has no screen-sharing portal (xdg-desktop-portal ScreenCast)"),
            ),
            (
                "a ScreenCast portal that shares windows only",
                survey(
                    Some(wayland(true, true, true)),
                    true,
                    Some(ScreenCast {
                        monitors: false,
                        cursor_metadata: false,
                    }),
                    None,
                ),
                Err("This desktop has no screen-sharing portal (xdg-desktop-portal ScreenCast)"),
            ),
        ];
        for (name, survey, expected) in rows {
            let plan = survey
                .plan()
                .map(|plan| (plan.surfaces, plan.routes))
                .map_err(|unsupported| unsupported.reason);
            assert_eq!(plan, expected, "{name}");
        }
    }

    #[test]
    fn an_unsupported_desktop_still_says_what_its_reason_can_be_shown_with() {
        let no_cast = survey(Some(wayland(true, true, true)), true, None, None);
        assert_eq!(
            no_cast.plan().unwrap_err().surfaces,
            Some(Surfaces::LayerShell { blur: false })
        );
        assert_eq!(
            survey(None, false, None, None).plan().unwrap_err().surfaces,
            None
        );
    }

    #[test]
    fn a_described_output_has_a_logical_rectangle() {
        let turned = Described {
            mode: (2560, 1440),
            scale: 1,
            transform: Some(Transform::_90),
            ..Default::default()
        };
        assert_eq!(turned.output().logical.width, 1440.0);
        let scaled = Described {
            position: (3840, 0),
            logical_position: Some((1920, 0)),
            logical_size: Some((1280, 720)),
            mode: (2560, 1440),
            scale: 2,
            ..Default::default()
        };
        let output = scaled.output();
        assert_eq!(output.logical.x, 1920.0);
        assert_eq!(output.logical.height, 720.0);
    }
}
