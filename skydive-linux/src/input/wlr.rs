//! Input through the compositor's virtual pointer and virtual keyboard
//! (`zwlr_virtual_pointer_v1`, `zwp_virtual_keyboard_v1`), on the hands'
//! Wayland connection; text through an input method
//! (`zwp_input_method_v2`) where the focused field takes one.
//!
//! An input method hands the field finished text, whatever the layouts:
//! GTK, Qt, Firefox, Chromium and Electron (with Wayland IME, as ChatGPT
//! runs) and the usual terminals take it. It is the seat's one input
//! method for as long as the devices are held: sway activates an input
//! method only for a field that takes text while the method is there, so
//! one made at the moment of typing never gets the field the model has
//! just clicked. Where the user runs their own (fcitx, IBus) the seat has
//! one already, and the keyboard types; one the user starts during a task
//! finds the seat taken until the devices are let go.
//! Line breaks and tabs are keys either way: in a chat field Return sends.
//!
//! The pointer is bound to the shared output, so absolute motion is in that
//! monitor's own coordinates.
//!
//! The keyboard must never reach the user's own. It carries the user's
//! keymap with one key that keymap leaves empty set to nothing
//! (`Keymap::marked`), so its keymap is never the seat's: compositors
//! that keep one xkb state for the seat (smithay, so niri) switch to it for
//! the keyboard's keys and give the user's keymap and state back with the
//! user's next key, and those that keep one per device (wlroots, KWin's
//! virtual keyboards) never mix them. Its modifiers and layout go out only
//! with its own keys: just before each (a compositor that swapped keymaps
//! may have forgotten them) and after one that changed them. When the
//! user's keymap changes, the keyboard follows it before its next key.
//! Whatever is still down when the keyboard goes is let go first.

use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_v2::{
    self, ZwpInputMethodV2,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;
use xkbcommon::xkb;

use super::keymap::Keymap;
use super::typing::{self, Board, Means, Step};
use super::{Button, Down, Input, KEY_EVENT_GAP, KeyboardState, Keysym};
use crate::desktop::describe::{Keyboard, Typing};
use crate::desktop::outputs::{SharedOutput, to_panel, turns};

#[derive(Default)]
struct Seen {
    name: Option<String>,
    position: Option<(i32, i32)>,
}

/// What the input method was told, as of its last `done`.
#[derive(Default)]
struct Method {
    /// A text field has it.
    active: bool,
    pending: bool,
    /// The `done` events so far: the serial of a commit.
    done: u32,
    /// The seat has an input method already.
    unavailable: bool,
}

#[derive(Default)]
struct State {
    has_keyboard: bool,
    /// The latest keymap the seat handed out, not read yet.
    keymap: Option<(OwnedFd, u32)>,
    outputs: Vec<Seen>,
    method: Method,
}

/// How long after a click a text waits for the focused field to take the
/// input method before the keyboard types: a field clicked a moment ago
/// may not have said yet that it takes text. Later text does not wait.
const FIELD_WAIT: Duration = Duration::from_millis(150);

/// Under the 4000 bytes a Wayland message carries.
const COMMIT_BYTES: usize = 2000;

pub struct Wlr {
    queue: EventQueue<State>,
    state: State,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    /// The input method, held with the devices; None when the compositor
    /// has no input methods, or the seat has one of its own.
    method: Option<ZwpInputMethodV2>,
    /// The user's keymap, or the system's default where the compositor gave
    /// none to read.
    base: Keymap,
    /// The compositor did hand out the keymap in `base`.
    read_keymap: bool,
    /// `base` changed since the keyboard last got it.
    stale: bool,
    /// The keymap the keyboard has, as xkbcommon writes it: seen coming
    /// back from the seat, it is not the user's.
    uploaded: String,
    /// The virtual keyboard's own state, in `base`.
    xkb: xkb::State,
    /// The modifiers and layout last sent, as depressed, latched, locked,
    /// group; None after a new keymap.
    told: Option<[u32; 4]>,
    /// The seat's keyboard, for the keymaps it hands out later.
    _seat_keyboard: Option<wl_keyboard::WlKeyboard>,
    /// The codes of the keys that are down, in the order they went down.
    codes: Vec<u32>,
    down: Down,
    shared: SharedOutput,
    start: Instant,
    /// When a button last went down: a field may take the input method
    /// up to `FIELD_WAIT` after it.
    clicked: Option<Instant>,
}

impl Wlr {
    /// Take the devices. Blocks for a few round trips.
    pub fn open(connection: &Connection, shared: &SharedOutput) -> Result<Self> {
        let (globals, mut queue) = registry_queue_init::<State>(connection)?;
        let handle = queue.handle();
        let mut state = State::default();

        let seat: wl_seat::WlSeat = globals
            .bind(&handle, 1..=8, ())
            .context("the compositor has no seat")?;
        let pointers: ZwlrVirtualPointerManagerV1 = globals
            .bind(&handle, 1..=2, ())
            .context("no zwlr_virtual_pointer_manager_v1")?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals
            .bind(&handle, 1..=1, ())
            .context("no zwp_virtual_keyboard_manager_v1")?;
        let xdg_outputs: Option<ZxdgOutputManagerV1> = globals.bind(&handle, 1..=3, ()).ok();
        let methods: Option<ZwpInputMethodManagerV2> = globals.bind(&handle, 1..=1, ()).ok();
        let mut outputs = Vec::new();
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                let index = outputs.len();
                state.outputs.push(Seen::default());
                let output: wl_output::WlOutput =
                    globals
                        .registry()
                        .bind(global.name, global.version.min(4), &handle, index);
                if let Some(manager) = &xdg_outputs {
                    manager.get_xdg_output(&output, &handle, index);
                }
                outputs.push(output);
            }
        }
        // Seat capabilities and output descriptions, then the keymap of
        // the keyboard the seat turned out to have.
        queue.roundtrip(&mut state)?;
        let seat_keyboard = state.has_keyboard.then(|| seat.get_keyboard(&handle, ()));
        queue.roundtrip(&mut state)?;
        // The first keymap is the user's; a helper without keyboard focus
        // may get none, and then it brings its own.
        let (base, read_keymap) = match state.keymap.take() {
            Some((fd, size)) => (Keymap::from_fd(fd, size as usize)?, true),
            None => (Keymap::system_default()?, false),
        };

        // The shared output was resolved by the session; here it is only
        // looked up, by its name or else by its place.
        let found = state.outputs.iter().position(|seen| match &shared.name {
            Some(name) => seen.name.as_ref() == Some(name),
            None => seen.position == Some((shared.logical.x as i32, shared.logical.y as i32)),
        });
        let pointer = match found {
            Some(index) if pointers.version() >= 2 => pointers.create_virtual_pointer_with_output(
                Some(&seat),
                Some(&outputs[index]),
                &handle,
                (),
            ),
            // Without an output the compositor maps absolute motion onto
            // its whole layout, which is the shared monitor only when
            // there is no other.
            Some(_) if outputs.len() == 1 => {
                pointers.create_virtual_pointer(Some(&seat), &handle, ())
            }
            Some(_) => {
                bail!("this compositor cannot bind a virtual pointer to one of several outputs")
            }
            None => bail!("the shared output is not among the compositor's outputs"),
        };
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        let method = methods.map(|methods| methods.get_input_method(&seat, &handle, ()));

        let xkb = xkb::State::new(base.xkb());
        let mut input = Self {
            queue,
            state,
            pointer,
            keyboard,
            method,
            base,
            read_keymap,
            stale: false,
            uploaded: String::new(),
            xkb,
            told: None,
            _seat_keyboard: seat_keyboard,
            codes: Vec::new(),
            down: Down::default(),
            shared: shared.clone(),
            start: Instant::now(),
            clicked: None,
        };
        input.upload()?;
        // A compositor that refuses these protocols to this client answers
        // with a protocol error.
        input
            .queue
            .roundtrip(&mut input.state)
            .context("the compositor refused the virtual pointer and keyboard")?;
        if input.state.method.unavailable
            && let Some(method) = input.method.take()
        {
            eprintln!("skydive: the seat has an input method of its own: text goes by keys");
            method.destroy();
        }
        Ok(input)
    }

    fn time(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn flush(&mut self) -> Result<()> {
        self.queue.flush().context("the Wayland connection broke")
    }

    fn layout(&self) -> u32 {
        self.xkb.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE)
    }

    /// Give the virtual keyboard the user's keymap, marked. The new state gets the layout and the locks of the old one, and
    /// the keys that are down are pressed into it again: a modifier put
    /// there as a mask would not be tied to its key, and its release would
    /// not clear it.
    fn upload(&mut self) -> Result<()> {
        let text = self.base.marked().unwrap_or_else(|| {
            eprintln!("skydive: the keymap has no empty key: the keyboard shares the user's state");
            self.base.text()
        });
        self.uploaded = Keymap::from_text(text.clone())?.text();
        let mut xkb = xkb::State::new(self.base.xkb());
        xkb.update_mask(
            0,
            0,
            self.xkb.serialize_mods(xkb::STATE_MODS_LOCKED),
            0,
            0,
            self.layout(),
        );
        for code in &self.codes {
            xkb.update_key(xkb::Keycode::new(code + 8), xkb::KeyDirection::Down);
        }
        let fd = rustix::fs::memfd_create("skydive-keymap", rustix::fs::MemfdFlags::CLOEXEC)?;
        let mut file = std::fs::File::from(fd);
        file.write_all(text.as_bytes())?;
        file.write_all(&[0])?;
        self.keyboard.keymap(
            wl_keyboard::KeymapFormat::XkbV1 as u32,
            file.as_fd(),
            text.len() as u32 + 1,
        );
        self.xkb = xkb;
        self.told = None;
        self.stale = false;
        self.flush()
    }

    /// The keyboard's modifiers and layout as the protocol sends them.
    fn mods(&self) -> [u32; 4] {
        [
            self.xkb.serialize_mods(xkb::STATE_MODS_DEPRESSED),
            self.xkb.serialize_mods(xkb::STATE_MODS_LATCHED),
            self.xkb.serialize_mods(xkb::STATE_MODS_LOCKED),
            self.layout(),
        ]
    }

    /// Tell the compositor the keyboard's modifiers and layout. Only ever
    /// next to a key of this keyboard's.
    fn modifiers(&mut self) {
        let [depressed, latched, locked, group] = self.mods();
        self.keyboard.modifiers(depressed, latched, locked, group);
        self.told = Some([depressed, latched, locked, group]);
    }

    /// Switch the layout the next keys are read in; it goes out with them.
    fn set_layout(&mut self, layout: u32) {
        let [depressed, latched, locked, _] = self.mods();
        self.xkb
            .update_mask(depressed, latched, locked, 0, 0, layout);
    }

    /// One key. The modifiers go out before it every time: a compositor
    /// that swaps keymaps on its seat (niri) has forgotten them after any
    /// key of the user's, and the key must be read in this layout. After
    /// it they go out again only if the key changed them: a smithay
    /// compositor passes a virtual key straight to the client and does not
    /// work out modifiers from it.
    fn raw_key(&mut self, code: u32, pressed: bool) {
        self.modifiers();
        self.keyboard.key(self.time(), code, pressed as u32);
        self.xkb.update_key(
            xkb::Keycode::new(code + 8),
            if pressed {
                xkb::KeyDirection::Down
            } else {
                xkb::KeyDirection::Up
            },
        );
        if pressed {
            self.codes.push(code);
        } else if let Some(index) = self.codes.iter().rposition(|held| *held == code) {
            self.codes.remove(index);
        }
        if self.told != Some(self.mods()) {
            self.modifiers();
        }
    }

    /// Take up a keymap the seat handed out since the last look: the user
    /// changed layouts or options. The keyboard's own keymap coming back
    /// (niri puts it on the seat while it types) is not the user's.
    fn follow(&mut self) -> Result<()> {
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|err| anyhow!("the compositor ended the virtual input: {err}"))?;
        let Some((fd, size)) = self.state.keymap.take() else {
            return Ok(());
        };
        let keymap = Keymap::from_fd(fd, size as usize)?;
        let text = keymap.text();
        if text == self.uploaded || text == self.base.text() {
            return Ok(());
        }
        eprintln!(
            "skydive: the keymap changed to {}: the keyboard follows",
            keymap.layout_names().join(", ")
        );
        self.base = keymap;
        self.read_keymap = true;
        self.stale = true;
        Ok(())
    }

    /// Before keys: the user's keymap as of now.
    fn current(&mut self) -> Result<()> {
        self.follow()?;
        if self.stale && self.codes.is_empty() {
            self.upload()?;
        }
        Ok(())
    }

    /// Text by keys.
    fn keys(&mut self, text: &str, gap: Duration) -> Result<()> {
        self.current()?;
        let board = Board {
            keymap: &self.base,
            group: self.layout(),
            shift: self.down.shift(),
            caps: self
                .xkb
                .mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_LOCKED),
            chord: false,
        };
        let mut means = Means {
            groups: true,
            keysyms: false,
            paste: false,
        };
        let steps = typing::text(&board, &mut means, text)?;
        self.run(steps, gap)
    }

    /// Whether the focused field has the input method, waiting until
    /// `FIELD_WAIT` after the last click for one clicked a moment ago.
    fn field_takes_text(&mut self) -> Result<bool> {
        if self.method.is_none() {
            return Ok(false);
        }
        let until = self.clicked.map(|at| at + FIELD_WAIT);
        loop {
            self.queue
                .roundtrip(&mut self.state)
                .context("the compositor refused the input method")?;
            if self.state.method.active {
                return Ok(true);
            }
            if until.is_none_or(|until| Instant::now() >= until) {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Text into the field that has `method`: runs of characters as
    /// commits, line breaks and tabs as keys. Should the field let go of
    /// it (Return sent the message), the rest goes by keys.
    fn commit(&mut self, method: &ZwpInputMethodV2, text: &str, gap: Duration) -> Result<()> {
        let mut rest = text;
        while !rest.is_empty() {
            if !self.state.method.active {
                return self.keys(rest, gap);
            }
            let key = rest
                .find(['\n', '\r', '\t', '\u{2028}', '\u{2029}'])
                .unwrap_or(rest.len());
            if key == 0 {
                let width = rest.chars().next().map_or(1, char::len_utf8);
                self.keys(&rest[..width], gap)?;
                rest = &rest[width..];
                self.queue.roundtrip(&mut self.state)?;
                continue;
            }
            let mut end = key.min(COMMIT_BYTES);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            method.commit_string(rest[..end].to_string());
            method.commit(self.state.method.done);
            rest = &rest[end..];
        }
        self.queue
            .roundtrip(&mut self.state)
            .context("the compositor refused the text")?;
        Ok(())
    }

    fn run(&mut self, steps: Vec<Step>, gap: Duration) -> Result<()> {
        let mut keys = 0;
        for step in steps {
            match step {
                Step::Key(code, pressed) => {
                    if keys > 0 && !gap.is_zero() {
                        self.flush()?;
                        std::thread::sleep(gap);
                    }
                    keys += 1;
                    self.raw_key(code, pressed)
                }
                Step::Group(layout) => self.set_layout(layout),
                Step::Keysym(_) | Step::Paste(_) => {
                    bail!("the virtual keyboard was planned a step it cannot do")
                }
            }
        }
        self.flush()
    }
}

/// A point of the shared output (its points from the top-left) as the
/// absolute motion of a virtual pointer bound to that output: a place and
/// the extent it is a fraction of, in the output's own untransformed space.
fn motion(shared: &SharedOutput, (x, y): (f64, f64)) -> (u32, u32, u32, u32) {
    let (u, v) = to_panel(
        shared.transform,
        (
            x / shared.logical.width.max(1.0),
            y / shared.logical.height.max(1.0),
        ),
    );
    // The extent is the unit of the fractions; the logical size is as
    // fine as the picture gets.
    let logical = (shared.logical.width as u32, shared.logical.height as u32);
    let (width, height) = if turns(shared.transform) {
        (logical.1, logical.0)
    } else {
        logical
    };
    let scale = |at: f64, extent: u32| {
        (at * extent as f64)
            .round()
            .clamp(0.0, extent.saturating_sub(1) as f64) as u32
    };
    (scale(u, width), scale(v, height), width, height)
}

impl Input for Wlr {
    fn ready(&self) -> bool {
        true
    }

    fn keyboard(&self) -> Keyboard {
        Keyboard {
            layouts: self.read_keymap.then(|| self.base.layout_names()),
            typing: Typing::Fields,
        }
    }

    fn pointer_to(&mut self, x: f64, y: f64) -> Result<()> {
        let (x, y, width, height) = motion(&self.shared, (x, y));
        self.pointer
            .motion_absolute(self.time(), x, y, width, height);
        self.pointer.frame();
        self.flush()
    }

    fn button(&mut self, button: Button, pressed: bool) -> Result<()> {
        let state = if pressed {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        if pressed {
            self.clicked = Some(Instant::now());
        }
        self.pointer.button(self.time(), button.code(), state);
        self.pointer.frame();
        self.flush()
    }

    fn scroll(&mut self, dx: f64, dy: f64) -> Result<()> {
        // Axis values are logical pixels, positive down and right. A
        // continuous source is taken as that many pixels; a wheel would be
        // counted in notches.
        self.pointer.axis_source(wl_pointer::AxisSource::Continuous);
        for (axis, value) in [
            (wl_pointer::Axis::HorizontalScroll, dx),
            (wl_pointer::Axis::VerticalScroll, dy),
        ] {
            if value != 0.0 {
                self.pointer.axis(self.time(), axis, value);
            }
        }
        self.pointer.frame();
        self.flush()
    }

    fn scroll_stop(&mut self) -> Result<()> {
        self.pointer.axis_source(wl_pointer::AxisSource::Continuous);
        let time = self.time();
        self.pointer
            .axis_stop(time, wl_pointer::Axis::HorizontalScroll);
        self.pointer
            .axis_stop(time, wl_pointer::Axis::VerticalScroll);
        self.pointer.frame();
        self.flush()
    }

    fn key(&mut self, keysym: Keysym, pressed: bool) -> Result<()> {
        let steps = if pressed {
            if self.down.holds(keysym) {
                return Ok(());
            }
            self.current()?;
            let board = Board {
                keymap: &self.base,
                group: self.layout(),
                shift: self.down.shift(),
                caps: self
                    .xkb
                    .mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_LOCKED),
                chord: self.down.chord(),
            };
            let mut means = Means {
                groups: true,
                keysyms: false,
                paste: false,
            };
            let (down, up) = typing::press(&board, &mut means, keysym)?;
            self.down.press(keysym, up);
            down
        } else {
            match self.down.release(keysym) {
                Some(steps) => steps,
                None => return Ok(()),
            }
        };
        self.run(steps, Duration::ZERO)
    }

    fn text(&mut self, text: &str) -> Result<()> {
        if self.field_takes_text()?
            && let Some(method) = self.method.clone()
        {
            self.commit(&method, text, KEY_EVENT_GAP)
        } else {
            self.keys(text, KEY_EVENT_GAP)
        }
    }

    fn source(&self) -> Option<BorrowedFd<'_>> {
        None
    }

    fn dispatch(&mut self) -> Result<()> {
        self.follow()?;
        self.flush()
    }

    fn state(&self) -> KeyboardState {
        let told = match self.told {
            None => "nothing since the keymap".to_string(),
            Some([depressed, latched, locked, group]) => {
                let keymap = self.xkb.get_keymap();
                let names = |mask: u32| -> String {
                    let names: Vec<&str> = (0..keymap.num_mods())
                        .filter(|index| mask & (1 << index) != 0)
                        .map(|index| keymap.mod_get_name(index))
                        .collect();
                    if names.is_empty() {
                        "none".into()
                    } else {
                        names.join("+")
                    }
                };
                let layout = self.base.layout_names().get(group as usize).cloned();
                let mut words = format!(
                    "mods {}, layout {}",
                    names(depressed),
                    layout.unwrap_or_else(|| group.to_string())
                );
                if latched != 0 {
                    words.push_str(&format!(", latched {}", names(latched)));
                }
                if locked != 0 {
                    words.push_str(&format!(", locked {}", names(locked)));
                }
                words
            }
        };
        KeyboardState {
            held: self.down.names(),
            told: format!(
                "{told}; keymap: {}",
                if self.read_keymap {
                    "the user's"
                } else {
                    "the system default"
                },
            ),
        }
    }
}

impl Drop for Wlr {
    /// Nothing stays down: a smithay compositor would leave the key pressed
    /// in the client, repeating.
    fn drop(&mut self) {
        while let Some(&code) = self.codes.last() {
            self.raw_key(code, false);
        }
        self.pointer.destroy();
        self.keyboard.destroy();
        if let Some(method) = &self.method {
            method.destroy();
        }
        let _ = self.queue.flush();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

delegate_noop!(State: ZwpInputMethodManagerV2);

impl Dispatch<ZwpInputMethodV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let method = &mut state.method;
        match event {
            zwp_input_method_v2::Event::Activate => method.pending = true,
            zwp_input_method_v2::Event::Deactivate => method.pending = false,
            zwp_input_method_v2::Event::Done => {
                method.active = method.pending;
                method.done += 1;
            }
            zwp_input_method_v2::Event::Unavailable => {
                method.unavailable = true;
                method.active = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            state.has_keyboard = capabilities.contains(wl_seat::Capability::Keyboard);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Later keymaps may be the virtual keyboard's own coming back:
        // `follow` tells.
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            state.keymap = Some((fd, size));
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut state.outputs[*index];
        match event {
            wl_output::Event::Geometry { x, y, .. } if output.position.is_none() => {
                output.position = Some((x, y))
            }
            wl_output::Event::Name { name } => output.name = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_output_v1::Event::LogicalPosition { x, y } = event {
            state.outputs[*index].position = Some((x, y));
        }
    }
}

delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
delegate_noop!(State: ZxdgOutputManagerV1);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::outputs::{Rect, Transform};

    fn shared(x: f64, y: f64, width: f64, height: f64, transform: Transform) -> SharedOutput {
        SharedOutput {
            name: Some("DP-3".into()),
            logical: Rect {
                x,
                y,
                width,
                height,
            },
            transform,
            mapping_id: None,
        }
    }

    #[test]
    fn a_pointer_bound_to_an_offset_output_moves_in_that_outputs_own_points() {
        // Two monitors: a 3840x2160 one at scale 1.5, at (1080, 350) beside a
        // portrait one. The pointer is bound to it: its place on the desk
        // is the compositor's to add, never the helper's.
        let desk = shared(1080.0, 350.0, 2560.0, 1440.0, Transform::Normal);
        assert_eq!(motion(&desk, (0.0, 0.0)), (0, 0, 2560, 1440));
        assert_eq!(motion(&desk, (1280.0, 720.0)), (1280, 720, 2560, 1440));
        assert_eq!(motion(&desk, (853.4, 480.0)), (853, 480, 2560, 1440));
        // The far edge is the last point of the output, not the next one's
        // first.
        assert_eq!(motion(&desk, (2560.0, 1440.0)), (2559, 1439, 2560, 1440));
    }

    #[test]
    fn a_turned_output_gets_the_motion_in_its_panels_space() {
        // A 1920x1080 panel turned a quarter: 1080x1920 points upright.
        let turned = shared(0.0, 0.0, 1080.0, 1920.0, Transform::_90);
        let (x, y, width, height) = motion(&turned, (100.0, 1800.0));
        assert_eq!((width, height), (1920, 1080));
        // Near the bottom left of what the user sees is near the panel's
        // bottom right, which niri and wlroots turn back
        // (`desktop::outputs::to_panel`).
        assert_eq!((x, y), (1800, 980));
    }
}
