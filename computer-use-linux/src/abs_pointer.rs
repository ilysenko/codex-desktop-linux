//! Direct uinput **absolute** pointer.
//!
//! ydotool's virtual device is relative-only (`EV=7`: SYN|KEY|REL), so its
//! `--absolute` is faked as "pin-to-corner + relative move", which the
//! compositor then distorts with pointer acceleration and fractional display
//! scaling — clicks land in the wrong place on multi-monitor / HiDPI setups.
//!
//! Here we create our own uinput device that exposes a true `ABS_X`/`ABS_Y`
//! axis whose range matches the full screenshot's pixel dimensions. The
//! compositor maps that range across its logical output layout. It also
//! exposes `REL_WHEEL`/`REL_HWHEEL` so scroll events travel with the same
//! pointer state as the motion that positioned the cursor. Callers keep
//! using capture-pixel coordinates, which can differ from logical coordinates
//! on scaled outputs. Returned landings describe the emitted coordinates;
//! they are not a readback of the compositor's actual pointer position.

use std::thread::sleep;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use evdev::{
    uinput::VirtualDevice, AbsInfo, AbsoluteAxisCode, AttributeSet, EventType, InputEvent, KeyCode,
    PropType, RelativeAxisCode, UinputAbsSetup,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "pointer input may be clamped; inspect requested and emitted coordinates"]
pub(crate) struct PointerLanding {
    pub(crate) requested: (i32, i32),
    pub(crate) emitted: (i32, i32),
}

/// Where a drag pressed and where it released, after edge clamping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "drag endpoints may be clamped; inspect requested and emitted coordinates"]
pub(crate) struct DragLanding {
    pub(crate) start: PointerLanding,
    pub(crate) end: PointerLanding,
}

/// Where a capture sits inside the compositor's output layout, in capture
/// pixels. A portal that captures one output of several returns an image
/// smaller than the layout, while the compositor maps an absolute device
/// across the whole layout: the device then needs the layout's size, and
/// every capture coordinate the output's offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CapturePlacement {
    pub(crate) layout_width: i32,
    pub(crate) layout_height: i32,
    pub(crate) offset_x: i32,
    pub(crate) offset_y: i32,
}

/// How a capture relates to the layout the compositor maps an absolute
/// device across.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CaptureFit {
    /// The capture covers the whole layout (the usual case): the device is
    /// sized to the capture.
    WholeLayout,
    /// The capture is one output of several, at a known place.
    Placed(CapturePlacement),
    /// The capture matches neither the layout nor a known output. A device
    /// sized to it would scale every point, so none may be created.
    Unsupported(String),
}

/// How a `width`×`height` capture fits the output layout; an error when the
/// layout could not be read. May run a compositor CLI, so call it off the
/// async runtime.
pub(crate) fn detect_placement(width: i32, height: i32) -> Result<CaptureFit> {
    if cfg!(test) {
        return Ok(CaptureFit::WholeLayout);
    }
    crate::windowing::backends::umbriel::capture_fit(width, height)
}

/// The buttons, wheel axes and properties the device declares next to its
/// absolute X/Y axes.
struct DeviceCapabilities {
    keys: AttributeSet<KeyCode>,
    relative_axes: AttributeSet<RelativeAxisCode>,
    props: AttributeSet<PropType>,
}

impl DeviceCapabilities {
    fn new() -> Self {
        Self {
            keys: AttributeSet::from_iter([
                KeyCode::BTN_LEFT,
                KeyCode::BTN_RIGHT,
                KeyCode::BTN_MIDDLE,
            ]),
            // Wheel axes keep scroll events on the same device as the motion
            // that positioned the pointer. A wheel sent through ydotool's
            // device right after this one jumped the cursor can be routed
            // with a stale pointer position and dropped. The kernel drops
            // events for codes a device did not declare, so a wheel without
            // these axes would be dropped silently too.
            relative_axes: AttributeSet::from_iter([
                RelativeAxisCode::REL_WHEEL,
                RelativeAxisCode::REL_HWHEEL,
            ]),
            // INPUT_PROP_DIRECT marks the device as a direct (absolute)
            // pointer so libinput maps its axes to screen coordinates rather
            // than treating it as a relative touchpad.
            props: AttributeSet::from_iter([PropType::DIRECT]),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AbsPointerGeometry {
    max_x: i32,
    max_y: i32,
}

impl AbsPointerGeometry {
    fn from_dimensions(width: i32, height: i32) -> Self {
        Self {
            max_x: width.max(1).saturating_sub(1),
            max_y: height.max(1).saturating_sub(1),
        }
    }

    fn axis_maxima(self) -> (i32, i32) {
        (self.max_x, self.max_y)
    }

    fn matches_dimensions(self, width: i32, height: i32) -> bool {
        self == Self::from_dimensions(width, height)
    }

    fn clamp_coordinates(self, x: i32, y: i32) -> (i32, i32) {
        (x.clamp(0, self.max_x), y.clamp(0, self.max_y))
    }

    fn landing_for(self, x: i32, y: i32) -> PointerLanding {
        PointerLanding {
            requested: (x, y),
            emitted: self.clamp_coordinates(x, y),
        }
    }
}

/// Where the pointer's events go: the uinput device, or a recorder in tests.
pub(crate) trait PointerEvents: Send {
    fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()>;
}

impl PointerEvents for VirtualDevice {
    fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()> {
        VirtualDevice::emit(self, events)
    }
}

pub struct AbsPointer {
    device: Box<dyn PointerEvents>,
    geometry: AbsPointerGeometry,
    placement: Option<CapturePlacement>,
    /// The device's last `ABS_X`/`ABS_Y` values, as the kernel holds them,
    /// or `None` after a failed write, when they are unknown. A new device
    /// starts at the axes' initial value, 0.
    last_emitted: Option<(i32, i32)>,
}

impl AbsPointer {
    /// Create the absolute pointer sized to the capture's `width`×`height`.
    /// Waits 500 ms for libinput to enumerate the device before its first event.
    pub fn create(width: i32, height: i32) -> Result<Self> {
        // uinput devices are kernel-wide: a unit test's cleared environment
        // would not keep this one off the developer's desktop.
        if cfg!(test) {
            anyhow::bail!("unit tests do not create real uinput devices");
        }
        let geometry = AbsPointerGeometry::from_dimensions(width, height);
        // An unreadable layout or an unplaceable capture fails the device:
        // sized to one output of several, it would scale every point.
        let placement = match detect_placement(width, height)
            .context("failed to read the output layout for the absolute pointer")?
        {
            CaptureFit::WholeLayout => None,
            CaptureFit::Placed(placement) => Some(placement),
            CaptureFit::Unsupported(reason) => {
                anyhow::bail!("the capture cannot be placed in the output layout: {reason}")
            }
        };
        // The axis range covers what the compositor maps the device across:
        // the capture, or the whole layout when the capture is one output.
        let (max_x, max_y) = match placement {
            Some(placement) => {
                AbsPointerGeometry::from_dimensions(placement.layout_width, placement.layout_height)
                    .axis_maxima()
            }
            None => geometry.axis_maxima(),
        };
        // value, min, max, fuzz, flat, resolution. resolution=1 unit/px.
        let abs_x =
            UinputAbsSetup::new(AbsoluteAxisCode::ABS_X, AbsInfo::new(0, 0, max_x, 0, 0, 1));
        let abs_y =
            UinputAbsSetup::new(AbsoluteAxisCode::ABS_Y, AbsInfo::new(0, 0, max_y, 0, 0, 1));
        let DeviceCapabilities {
            keys,
            relative_axes,
            props,
        } = DeviceCapabilities::new();

        let device = VirtualDevice::builder()
            .context("uinput builder (is /dev/uinput writable?)")?
            .name("codex-computer-use-linux absolute pointer")
            .with_properties(&props)?
            .with_absolute_axis(&abs_x)?
            .with_absolute_axis(&abs_y)?
            .with_relative_axes(&relative_axes)?
            .with_keys(&keys)?
            .build()
            .context("failed to create uinput absolute pointer device")?;

        // Give udev/libinput time to enumerate the new device.
        sleep(Duration::from_millis(500));

        Ok(Self {
            device: Box::new(device),
            geometry,
            placement,
            last_emitted: Some((0, 0)),
        })
    }

    /// A pointer sized to `width`×`height` that sends its events to `device`.
    #[cfg(test)]
    pub(crate) fn with_events(
        device: impl PointerEvents + 'static,
        width: i32,
        height: i32,
    ) -> Self {
        Self {
            device: Box::new(device),
            geometry: AbsPointerGeometry::from_dimensions(width, height),
            placement: None,
            last_emitted: Some((0, 0)),
        }
    }

    /// A pointer for a `width`×`height` capture placed inside a larger layout.
    #[cfg(test)]
    pub(crate) fn with_events_placed(
        device: impl PointerEvents + 'static,
        width: i32,
        height: i32,
        placement: CapturePlacement,
    ) -> Self {
        Self {
            device: Box::new(device),
            geometry: AbsPointerGeometry::from_dimensions(width, height),
            placement: Some(placement),
            last_emitted: Some((0, 0)),
        }
    }

    pub fn matches_dimensions(&self, width: i32, height: i32) -> bool {
        self.geometry.matches_dimensions(width, height)
    }

    /// Where this device places its capture inside the output layout. A
    /// caller compares it with `detect_placement` to replace a device made
    /// before an output was turned on or off.
    pub(crate) fn placement(&self) -> Option<CapturePlacement> {
        self.placement
    }

    /// Move the pointer to capture-pixel coordinates `(x, y)` and report
    /// both the requested point and the values emitted after edge clamping.
    pub(crate) fn move_to(&mut self, x: i32, y: i32) -> Result<PointerLanding> {
        self.move_with(x, y, Repeat::MoveOffFirst)
    }

    fn move_with(&mut self, x: i32, y: i32, repeat: Repeat) -> Result<PointerLanding> {
        let landing = self.geometry.landing_for(x, y);
        // The landing stays in capture pixels; only the device events carry
        // the capture's offset inside the layout.
        let (offset_x, offset_y) = self
            .placement
            .map_or((0, 0), |placement| (placement.offset_x, placement.offset_y));
        let target = (landing.emitted.0 + offset_x, landing.emitted.1 + offset_y);
        // The kernel drops an absolute event that repeats the axis's last
        // value (input_handle_abs_event). When both axes repeat, the frame
        // carries no motion, so the pointer stays wherever another device
        // left it. Move one unit off first, in a frame of its own. A frame
        // with one changed axis does move the pointer, to both axes' values.
        if self.last_emitted.is_none_or(|last| last == target) {
            match repeat {
                Repeat::MoveOffFirst => {
                    let (x, y) = target;
                    self.emit_position((if x > 0 { x - 1 } else { x + 1 }, y))?;
                }
                // A drag step that repeats the last one changes nothing.
                Repeat::Skip if self.last_emitted.is_some() => return Ok(landing),
                Repeat::Skip => {}
            }
        }
        self.emit_position(target)?;
        Ok(landing)
    }

    /// One motion frame at device coordinates `(x, y)`, with its own
    /// `SYN_REPORT`.
    fn emit_position(&mut self, (x, y): (i32, i32)) -> Result<()> {
        let result = self.device.emit(&[
            InputEvent::new_now(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, x),
            InputEvent::new_now(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, y),
        ]);
        // A failed write may have reached the device in part.
        self.last_emitted = result.is_ok().then_some((x, y));
        result.context("failed to emit absolute motion")
    }

    /// Scroll the wheel by `(dx, dy)` notches at the pointer's current
    /// position. `dy` is positive for scroll-up, `dx` positive for
    /// scroll-right, matching the kernel's `REL_WHEEL`/`REL_HWHEEL` convention.
    pub(crate) fn wheel(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.device
            .emit(&[
                InputEvent::new_now(EventType::RELATIVE.0, RelativeAxisCode::REL_HWHEEL.0, dx),
                InputEvent::new_now(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, dy),
            ])
            .context("failed to emit wheel motion")?;
        Ok(())
    }

    /// Move to `(x, y)` then press+release `button` `count` times.
    pub(crate) fn click(
        &mut self,
        x: i32,
        y: i32,
        button: PointerButton,
        count: u32,
    ) -> Result<PointerLanding> {
        let landing = self.move_to(x, y)?;
        sleep(Duration::from_millis(30));
        let code = button.key_code();
        for _ in 0..count.max(1) {
            if let Err(error) = self.press_button(code) {
                return Err(self.release_after_error(code, error));
            }
            sleep(Duration::from_millis(30));
            if let Err(error) = self.release_button(code) {
                return Err(self.release_after_error(code, error));
            }
            sleep(Duration::from_millis(40));
        }
        Ok(landing)
    }

    /// Press at `(start)`, move to `(end)`, release: a drag with `button`.
    /// Reports where the press and the release were emitted after clamping.
    pub(crate) fn drag(
        &mut self,
        start: (i32, i32),
        end: (i32, i32),
        button: PointerButton,
    ) -> Result<DragLanding> {
        let code = button.key_code();
        let start_landing = self.move_to(start.0, start.1)?;
        sleep(Duration::from_millis(30));
        if let Err(error) = self.press_button(code) {
            return Err(self.release_after_error(code, error));
        }
        sleep(Duration::from_millis(40));
        // Steps follow the motion that pressed the button, so a step that
        // repeats the last one has nothing to move.
        for (x, y) in crate::pointer_path::drag_points(start, end) {
            if let Err(error) = self.move_with(x, y, Repeat::Skip) {
                return Err(self.release_after_error(code, error));
            }
            sleep(crate::pointer_path::DRAG_STEP_DELAY);
        }
        if let Err(error) = self.release_button(code) {
            return Err(self.release_after_error(code, error));
        }
        // The path's last motion is `end`, so the release goes there.
        Ok(DragLanding {
            start: start_landing,
            end: self.geometry.landing_for(end.0, end.1),
        })
    }

    fn press_button(&mut self, code: u16) -> Result<()> {
        self.device
            .emit(&[InputEvent::new_now(EventType::KEY.0, code, 1)])
            .context("failed to emit absolute pointer button press")
    }

    fn release_button(&mut self, code: u16) -> Result<()> {
        self.device
            .emit(&[InputEvent::new_now(EventType::KEY.0, code, 0)])
            .context("failed to emit absolute pointer button release")
    }

    /// A failed write may still have reached the device, so a button that
    /// was pressed, or whose press failed, could be held down. Send one more
    /// release and say whether it went through.
    fn release_after_error(&mut self, code: u16, error: anyhow::Error) -> anyhow::Error {
        match self.release_button(code) {
            Ok(()) => anyhow!("{error:#}; sent a best-effort button release"),
            Err(release_error) => {
                anyhow!("{error:#}; best-effort button release also failed: {release_error:#}")
            }
        }
    }
}

/// What a move does when it repeats the device's last position.
#[derive(Clone, Copy)]
enum Repeat {
    /// Go one unit off in a frame of its own, then to the target, so the
    /// pointer comes back from wherever another device left it.
    MoveOffFirst,
    /// Send nothing: the pointer is already there from this device.
    Skip,
}

/// Pointer buttons we can synthesize.
#[derive(Clone, Copy, Debug)]
pub enum PointerButton {
    Left,
    Right,
    Middle,
}

impl PointerButton {
    pub fn from_name(name: Option<&str>) -> Option<Self> {
        match name.unwrap_or("left").to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            _ => None,
        }
    }

    fn key_code(self) -> u16 {
        match self {
            Self::Left => KeyCode::BTN_LEFT.0,
            Self::Right => KeyCode::BTN_RIGHT.0,
            Self::Middle => KeyCode::BTN_MIDDLE.0,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        AbsPointer, AbsPointerGeometry, AbsoluteAxisCode, CapturePlacement, EventType, InputEvent,
        KeyCode, PointerButton, PointerEvents, PointerLanding, RelativeAxisCode,
    };

    #[test]
    fn axis_range_ends_at_last_desktop_pixel() {
        let geometry = AbsPointerGeometry::from_dimensions(1920, 1080);

        assert_eq!(geometry.axis_maxima(), (1919, 1079));
    }

    #[test]
    fn stale_capture_geometry_is_rejected_before_pointer_reuse() {
        let cached = AbsPointerGeometry::from_dimensions(3840, 2160);

        assert!(cached.matches_dimensions(3840, 2160));
        assert!(!cached.matches_dimensions(2560, 1440));
        assert!(!cached.matches_dimensions(3840, 1080));
    }

    #[test]
    fn pointer_landing_preserves_the_request_and_emitted_coordinates() {
        let geometry = AbsPointerGeometry::from_dimensions(1920, 1080);

        for (requested, emitted) in [
            ((640, 480), (640, 480)),
            ((1920, 1080), (1919, 1079)),
            ((-1, -1), (0, 0)),
            ((i32::MAX, i32::MAX), (1919, 1079)),
        ] {
            let landing = geometry.landing_for(requested.0, requested.1);
            assert_eq!(landing.requested, requested);
            assert_eq!(landing.emitted, emitted);
        }
    }

    #[test]
    fn unsupported_buttons_fall_through_to_other_backends() {
        assert!(matches!(
            PointerButton::from_name(None),
            Some(PointerButton::Left)
        ));
        assert!(matches!(
            PointerButton::from_name(Some("right")),
            Some(PointerButton::Right)
        ));
        assert!(matches!(
            PointerButton::from_name(Some("middle")),
            Some(PointerButton::Middle)
        ));

        for button in ["side", "extra", "forward", "back"] {
            assert!(
                PointerButton::from_name(Some(button)).is_none(),
                "{button} must fall through instead of becoming a left click"
            );
        }
    }

    /// The `(type, code, value)` events of one emit call.
    type Frame = Vec<(u16, u16, i32)>;

    /// Records every event and fails the emit calls whose 0-based index is in
    /// `fail_calls`, the way a uinput write can fail midway through a click.
    #[derive(Clone, Default)]
    pub(crate) struct RecordedEvents {
        events: std::sync::Arc<std::sync::Mutex<Vec<(u16, u16, i32)>>>,
        /// One entry per emit call: the events of one `SYN_REPORT` frame.
        frames: std::sync::Arc<std::sync::Mutex<Vec<Frame>>>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        fail_calls: Vec<usize>,
    }

    impl RecordedEvents {
        pub(crate) fn failing_on(fail_calls: &[usize]) -> Self {
            Self {
                fail_calls: fail_calls.to_vec(),
                ..Self::default()
            }
        }

        /// The button events (`EV_KEY`) seen so far, as `(code, value)`.
        fn button_events(&self) -> Vec<(u16, i32)> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|(kind, _, _)| *kind == EventType::KEY.0)
                .map(|(_, code, value)| (*code, *value))
                .collect()
        }

        /// The `(ABS_X, ABS_Y)` of each motion frame seen so far.
        fn motion_frames(&self) -> Vec<(i32, i32)> {
            let (x, y) = (AbsoluteAxisCode::ABS_X.0, AbsoluteAxisCode::ABS_Y.0);
            self.frames
                .lock()
                .unwrap()
                .iter()
                .filter(|frame| {
                    frame
                        .iter()
                        .all(|(kind, ..)| *kind == EventType::ABSOLUTE.0)
                })
                .map(|frame| match frame[..] {
                    [(_, cx, vx), (_, cy, vy)] if cx == x && cy == y => (vx, vy),
                    _ => panic!("a motion frame carries ABS_X then ABS_Y: {frame:?}"),
                })
                .collect()
        }

        /// Every event seen so far, as `(type, code, value)`.
        pub(crate) fn all_events(&self) -> Vec<(u16, u16, i32)> {
            self.events.lock().unwrap().clone()
        }

        /// The wheel events (`EV_REL`) seen so far, as `(code, value)`.
        pub(crate) fn wheel_events(&self) -> Vec<(u16, i32)> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|(kind, _, _)| *kind == EventType::RELATIVE.0)
                .map(|(_, code, value)| (*code, *value))
                .collect()
        }
    }

    impl PointerEvents for RecordedEvents {
        fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let frame: Vec<_> = events
                .iter()
                .map(|event| (event.event_type().0, event.code(), event.value()))
                .collect();
            self.events.lock().unwrap().extend(frame.iter().copied());
            self.frames.lock().unwrap().push(frame);
            if self.fail_calls.contains(&call) {
                return Err(std::io::Error::other("uinput write failed"));
            }
            Ok(())
        }
    }

    #[test]
    fn a_placed_capture_offsets_events_but_not_the_landing() {
        let recorded = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events_placed(
            recorded.clone(),
            2880,
            1800,
            CapturePlacement {
                layout_width: 2880,
                layout_height: 3600,
                offset_x: 0,
                offset_y: 1800,
            },
        );
        let landing = pointer.move_to(100, 322).unwrap();
        assert_eq!(landing.emitted, (100, 322));
        let motion = recorded
            .all_events()
            .into_iter()
            .filter(|(kind, _, _)| *kind == EventType::ABSOLUTE.0)
            .map(|(_, _, value)| value)
            .collect::<Vec<_>>();
        assert_eq!(motion, vec![100, 2122]);
    }

    /// The kernel drops an absolute event that repeats the axis's last
    /// value, so a second click at the same point sent no motion and pressed
    /// wherever the physical mouse had moved the pointer (#569). The repeat
    /// goes one unit off in a frame of its own, then back to the target,
    /// before the press.
    #[test]
    fn a_repeated_click_moves_off_and_back_before_the_press() {
        let events = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let _ = pointer.click(40, 30, PointerButton::Left, 1).unwrap();
        let _ = pointer.click(40, 30, PointerButton::Left, 1).unwrap();

        assert_eq!(events.motion_frames(), [(40, 30), (39, 30), (40, 30)]);
        // The second click's motion frames come before its press.
        let frames = events.frames.lock().unwrap().clone();
        let key = EventType::KEY.0;
        let left = KeyCode::BTN_LEFT.0;
        let abs = EventType::ABSOLUTE.0;
        let (x, y) = (AbsoluteAxisCode::ABS_X.0, AbsoluteAxisCode::ABS_Y.0);
        assert_eq!(
            frames[3..],
            [
                vec![(abs, x, 39), (abs, y, 30)],
                vec![(abs, x, 40), (abs, y, 30)],
                vec![(key, left, 1)],
                vec![(key, left, 0)],
            ]
        );
    }

    /// Only a full repeat needs the extra frame: a changed axis carries the
    /// motion. A new device starts at 0,0, so its first move there is a
    /// repeat too, and the nudge stays on the axis.
    #[test]
    fn only_a_repeated_position_gets_the_extra_frame() {
        let events = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let _ = pointer.move_to(0, 0).unwrap();
        let _ = pointer.move_to(0, 5).unwrap();
        let _ = pointer.move_to(7, 5).unwrap();

        assert_eq!(events.motion_frames(), [(1, 0), (0, 0), (0, 5), (7, 5)]);
    }

    /// A drag gets no extra frame per step. A short drag repeats points
    /// on its path; a repeated step sends nothing, since the pointer is
    /// already there.
    #[test]
    fn a_drag_gets_no_extra_frames() {
        let events = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let _ = pointer
            .drag((10, 10), (13, 10), PointerButton::Left)
            .unwrap();

        assert_eq!(
            events.motion_frames(),
            [(10, 10), (11, 10), (12, 10), (13, 10)]
        );
    }

    /// After a failed write the device's values are unknown, so the next
    /// move takes the extra frame even to a new point.
    #[test]
    fn a_failed_motion_write_makes_the_next_move_nudge() {
        let events = RecordedEvents::failing_on(&[0]);
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        assert!(pointer.move_to(20, 20).is_err());
        let _ = pointer.move_to(30, 30).unwrap();

        assert_eq!(events.motion_frames(), [(20, 20), (29, 30), (30, 30)]);
    }

    #[test]
    fn click_releases_the_button_after_a_failed_press() {
        // Call 0 is the motion, call 1 the press. A failed write may still
        // have reached the device, so the button must not stay down.
        let events = RecordedEvents::failing_on(&[1]);
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let error = pointer.click(10, 10, PointerButton::Left, 1).unwrap_err();
        let error = format!("{error:#}");

        let left = KeyCode::BTN_LEFT.0;
        assert_eq!(events.button_events(), [(left, 1), (left, 0)]);
        assert!(error.contains("uinput write failed"), "{error}");
        assert!(
            error.contains("sent a best-effort button release"),
            "{error}"
        );
    }

    #[test]
    fn click_retries_a_failed_release() {
        // Call 2 is the release. Try it once more and say whether it worked.
        let events = RecordedEvents::failing_on(&[2, 3]);
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let error = pointer.click(10, 10, PointerButton::Left, 2).unwrap_err();
        let error = format!("{error:#}");

        let left = KeyCode::BTN_LEFT.0;
        assert_eq!(events.button_events(), [(left, 1), (left, 0), (left, 0)]);
        assert!(
            error.contains("best-effort button release also failed"),
            "{error}"
        );
    }

    /// A drag reports both endpoints after the clamp, and its last motion,
    /// where the release goes, is the clamped end (#398).
    #[test]
    fn drag_reports_where_both_endpoints_landed() {
        let events = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let landing = pointer
            .drag((-5, 10), (150, 60), PointerButton::Left)
            .unwrap();

        assert_eq!(
            landing.start,
            PointerLanding {
                requested: (-5, 10),
                emitted: (0, 10),
            }
        );
        assert_eq!(
            landing.end,
            PointerLanding {
                requested: (150, 60),
                emitted: (99, 60),
            }
        );
        let motion: Vec<i32> = events
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _, _)| *kind == EventType::ABSOLUTE.0)
            .map(|(_, _, value)| *value)
            .collect();
        assert_eq!(motion[..2], [0, 10]);
        assert_eq!(motion[motion.len() - 2..], [99, 60]);
    }

    /// udev's input_id calls absolute X/Y with mouse buttons an absolute
    /// mouse, before its touchscreen test, so INPUT_PROP_DIRECT does not
    /// make this a touchscreen. A touch or tool button, or BTN_0/BTN_1 with
    /// a wheel (a tablet pad), would change that. The wheel axes must be
    /// declared, or the kernel drops the wheel events.
    #[test]
    fn device_declares_a_wheel_and_stays_an_absolute_mouse() {
        use super::{DeviceCapabilities, PropType};
        let capabilities = DeviceCapabilities::new();
        for axis in [RelativeAxisCode::REL_WHEEL, RelativeAxisCode::REL_HWHEEL] {
            assert!(capabilities.relative_axes.contains(axis), "{axis:?}");
        }
        for axis in [RelativeAxisCode::REL_X, RelativeAxisCode::REL_Y] {
            assert!(!capabilities.relative_axes.contains(axis), "{axis:?}");
        }
        assert!(capabilities.keys.contains(KeyCode::BTN_LEFT));
        for key in [
            KeyCode::BTN_0,
            KeyCode::BTN_1,
            KeyCode::BTN_TOUCH,
            KeyCode::BTN_TOOL_PEN,
            KeyCode::BTN_TOOL_FINGER,
        ] {
            assert!(!capabilities.keys.contains(key), "{key:?}");
        }
        assert!(capabilities.props.contains(PropType::DIRECT));
    }

    /// Wheel deltas go out as `REL_HWHEEL`/`REL_WHEEL` pairs on the same
    /// device that emitted the last motion, so the compositor routes them
    /// with that device's pointer position.
    #[test]
    fn wheel_emits_relative_axis_events_from_the_pointer_device() {
        let events = RecordedEvents::default();
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        pointer.wheel(2, -3).unwrap();

        assert_eq!(
            events.wheel_events(),
            [
                (RelativeAxisCode::REL_HWHEEL.0, 2),
                (RelativeAxisCode::REL_WHEEL.0, -3),
            ]
        );
    }

    /// A failed wheel write surfaces as an error instead of being swallowed,
    /// mirroring how motion failures abort the action.
    #[test]
    fn wheel_reports_a_failed_emit() {
        let events = RecordedEvents::failing_on(&[0]);
        let mut pointer = AbsPointer::with_events(events, 100, 100);

        let error = format!("{:#}", pointer.wheel(0, -1).unwrap_err());

        assert!(error.contains("failed to emit wheel motion"), "{error}");
        assert!(error.contains("uinput write failed"), "{error}");
    }

    #[test]
    fn drag_releases_the_button_after_failed_motion_and_reports_it() {
        // Call 0 moves to the start, call 1 presses, call 2 is the first step.
        let events = RecordedEvents::failing_on(&[2]);
        let mut pointer = AbsPointer::with_events(events.clone(), 100, 100);

        let error = pointer
            .drag((10, 10), (50, 50), PointerButton::Left)
            .unwrap_err();
        let error = format!("{error:#}");

        let left = KeyCode::BTN_LEFT.0;
        assert_eq!(events.button_events(), [(left, 1), (left, 0)]);
        assert!(
            error.contains("sent a best-effort button release"),
            "{error}"
        );
    }
}
