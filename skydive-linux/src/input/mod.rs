//! Pointer and keyboard input: one trait, two backends.
//!
//! `ei` talks libei on the socket of a RemoteDesktop portal session; `wlr`
//! drives the compositor's virtual pointer and virtual keyboard. Which one a
//! session gets is the route it opened. Positions are display points of the
//! shared output, from its top-left corner (logical pixels); the backend
//! knows where that output is and maps them. What a click, a glide or a
//! held key is, is decided by the hands.

pub mod ei;
pub mod keymap;
pub mod typing;
pub mod wlr;

use std::os::fd::BorrowedFd;
use std::time::Duration;

use anyhow::Result;
use xkbcommon::xkb;
pub use xkbcommon::xkb::Keysym;

use crate::desktop::describe::Keyboard;
use crate::server::wire::Failure;
use typing::Step;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            _ => None,
        }
    }

    /// The evdev button code.
    fn code(self) -> u32 {
        match self {
            Self::Left => 0x110,
            Self::Right => 0x111,
            Self::Middle => 0x112,
        }
    }
}

/// How long typing waits after each key event, as macOS
/// (`skydive.textEventMilliseconds`, 0.25 ms) whatever the mouse speed.
pub const KEY_EVENT_GAP: Duration = Duration::from_micros(250);

pub trait Input {
    /// The devices are there and take input. A backend may need a moment
    /// after it is opened; `dispatch` moves it along.
    fn ready(&self) -> bool;
    /// The keymap in use and how text gets in. Meaningful once ready.
    fn keyboard(&self) -> Keyboard;
    /// Pointer to a point of the shared output, in its points from the
    /// top-left corner.
    fn pointer_to(&mut self, x: f64, y: f64) -> Result<()>;
    fn button(&mut self, button: Button, pressed: bool) -> Result<()>;
    /// Scroll by logical pixels, as Wayland and libei count them: positive
    /// is down and right. One step of a scroll that `scroll_stop` ends.
    fn scroll(&mut self, dx: f64, dy: f64) -> Result<()>;
    /// The scroll is over: the window may end its own motion of it.
    fn scroll_stop(&mut self) -> Result<()>;
    /// One key by what it produces.
    fn key(&mut self, keysym: Keysym, pressed: bool) -> Result<()>;
    /// Any text, by the typing plan; key events are `KEY_EVENT_GAP` apart.
    fn text(&mut self, text: &str) -> Result<()>;
    /// The descriptor of the backend's own connection, for the hands' loop.
    /// None when it lives on the hands' Wayland connection.
    fn source(&self) -> Option<BorrowedFd<'_>>;
    /// Take in what arrived. An error means the devices are gone.
    fn dispatch(&mut self) -> Result<()>;
    /// What the keyboard holds and what it last told the compositor.
    fn state(&self) -> KeyboardState;
}

/// The keyboard as the debug panel shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    /// The keys down, by keysym name, oldest first.
    pub held: Vec<String>,
    /// The last word to the compositor about modifiers and layout, or what
    /// the compositor said they are, in words.
    pub told: String,
}

/// Why a command cannot be done on this keyboard. The model gets
/// macOS's code for it (`failure_of`); the detail stays in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The command asks for what this keyboard does not have (a key no
    /// layout makes): `invalid_command`.
    Invalid,
    /// Text the route cannot type: `execution_failed`.
    Untypeable,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::Invalid => "invalid",
            Refusal::Untypeable => "untypeable",
        })
    }
}

impl std::error::Error for Refusal {}

pub fn refused(refusal: Refusal, detail: impl std::fmt::Display) -> anyhow::Error {
    anyhow::Error::new(refusal).context(detail.to_string())
}

/// What a failure is to the model: a refusal's code, or
/// `execution_failed` for the backend's own errors.
pub fn failure_of(err: &anyhow::Error) -> Failure {
    match err.downcast_ref::<Refusal>() {
        Some(Refusal::Invalid) => Failure::InvalidCommand,
        Some(Refusal::Untypeable) | None => Failure::ExecutionFailed,
    }
}

/// Keysym for a key name from the model: the Windows profile's names
/// (the server's profile here) and macOS's 89 names, case-insensitive.
pub fn keysym_for_key(name: &str) -> Option<Keysym> {
    let lower = name.to_ascii_lowercase();
    let named = match lower.as_str() {
        "ctrl" | "control" => "Control_L",
        "right_ctrl" | "right_control" => "Control_R",
        "alt" | "option" => "Alt_L",
        "right_alt" | "right_option" | "altgr" => "Alt_R",
        "shift" => "Shift_L",
        "right_shift" => "Shift_R",
        "win" | "super" | "cmd" | "command" | "meta" | "windows" => "Super_L",
        "right_win" | "right_super" | "right_cmd" | "right_command" | "right_meta" => "Super_R",
        "enter" | "return" => "Return",
        "escape" | "esc" => "Escape",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "delete" | "del" | "forward_delete" => "Delete",
        "insert" | "ins" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "Prior",
        "pagedown" | "page_down" => "Next",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "space" => "space",
        "capslock" | "caps_lock" => "Caps_Lock",
        "printscreen" | "print" => "Print",
        "menu" | "apps" => "Menu",
        "equal" => "equal",
        "minus" => "minus",
        "left_bracket" => "bracketleft",
        "right_bracket" => "bracketright",
        "apostrophe" => "apostrophe",
        "semicolon" => "semicolon",
        "backslash" => "backslash",
        "comma" => "comma",
        "slash" => "slash",
        "period" => "period",
        "grave" => "grave",
        // macOS's Fn has no key a Linux keyboard sends.
        _ => "",
    };
    if !named.is_empty() {
        return Some(xkb::keysym_from_name(named, xkb::KEYSYM_NO_FLAGS));
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=24).contains(&n)
    {
        return Some(xkb::keysym_from_name(
            &format!("F{n}"),
            xkb::KEYSYM_NO_FLAGS,
        ));
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(typing::keysym_for_char(c)),
        _ => None,
    }
}

/// `held_modifiers` names. The server takes macOS's names on every
/// platform profile ("alt" and "win" are rejected), so Alt is `option`
/// and Super is `cmd`.
pub fn modifier_name(keysym: Keysym) -> Option<&'static str> {
    match keysym {
        Keysym::Control_L => Some("ctrl"),
        Keysym::Control_R => Some("right_ctrl"),
        Keysym::Alt_L | Keysym::Meta_L => Some("option"),
        Keysym::Alt_R | Keysym::Meta_R | Keysym::ISO_Level3_Shift => Some("right_option"),
        Keysym::Shift_L => Some("shift"),
        Keysym::Shift_R => Some("right_shift"),
        Keysym::Super_L | Keysym::Hyper_L => Some("cmd"),
        Keysym::Super_R | Keysym::Hyper_R => Some("right_cmd"),
        _ => None,
    }
}

/// The keys a backend holds down for the model, by the keysym each was
/// pressed for, with the steps that let go of it.
#[derive(Default)]
struct Down(Vec<(Keysym, Vec<Step>)>);

impl Down {
    fn holds(&self, keysym: Keysym) -> bool {
        self.0.iter().any(|(held, _)| *held == keysym)
    }

    fn shift(&self) -> bool {
        self.0
            .iter()
            .any(|(keysym, _)| matches!(*keysym, Keysym::Shift_L | Keysym::Shift_R))
    }

    /// Ctrl, Alt or Super is down.
    fn chord(&self) -> bool {
        self.0
            .iter()
            .any(|(keysym, _)| modifier_name(*keysym).is_some_and(|name| !name.ends_with("shift")))
    }

    fn press(&mut self, keysym: Keysym, release: Vec<Step>) {
        self.0.push((keysym, release));
    }

    /// The names of the keys down, oldest first.
    fn names(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(keysym, _)| xkb::keysym_get_name(*keysym))
            .collect()
    }

    fn release(&mut self, keysym: Keysym) -> Option<Vec<Step>> {
        let index = self.0.iter().rposition(|(held, _)| *held == keysym)?;
        Some(self.0.remove(index).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_from_the_model() {
        assert_eq!(keysym_for_key("ctrl"), Some(Keysym::Control_L));
        assert_eq!(keysym_for_key("Enter"), Some(Keysym::Return));
        assert_eq!(keysym_for_key("win"), Some(Keysym::Super_L));
        assert_eq!(keysym_for_key("F5"), Some(Keysym::F5));
        assert_eq!(keysym_for_key("ж"), Some(Keysym::from_char('ж')));
        assert_eq!(keysym_for_key("nonsense"), None);
        assert_eq!(keysym_for_key("fn"), None);
        // macOS's names.
        for (name, keysym) in [
            ("command", Keysym::Super_L),
            ("right_cmd", Keysym::Super_R),
            ("right_option", Keysym::Alt_R),
            ("right_control", Keysym::Control_R),
            ("right_shift", Keysym::Shift_R),
            ("esc", Keysym::Escape),
            ("delete", Keysym::Delete),
            ("pageup", Keysym::Prior),
            ("left_bracket", Keysym::bracketleft),
            ("grave", Keysym::grave),
            ("period", Keysym::period),
        ] {
            assert_eq!(keysym_for_key(name), Some(keysym), "{name}");
        }
    }

    #[test]
    fn held_keys_go_by_macos_names() {
        assert_eq!(modifier_name(Keysym::Super_L), Some("cmd"));
        assert_eq!(modifier_name(Keysym::Super_R), Some("right_cmd"));
        assert_eq!(modifier_name(Keysym::Alt_L), Some("option"));
        assert_eq!(modifier_name(Keysym::Alt_R), Some("right_option"));
        assert_eq!(modifier_name(Keysym::Control_R), Some("right_ctrl"));
        assert_eq!(modifier_name(Keysym::Shift_R), Some("right_shift"));
        assert_eq!(modifier_name(Keysym::a), None);
    }

    #[test]
    fn refusals_are_macos_codes() {
        assert_eq!(
            failure_of(&refused(Refusal::Invalid, "x")),
            Failure::InvalidCommand
        );
        assert_eq!(
            failure_of(&refused(Refusal::Untypeable, "x")),
            Failure::ExecutionFailed
        );
        assert_eq!(
            failure_of(&anyhow::anyhow!("broke")),
            Failure::ExecutionFailed
        );
    }

    #[test]
    fn what_is_down_knows_a_chord_from_a_shifted_key() {
        let mut down = Down::default();
        down.press(Keysym::Shift_L, vec![Step::Key(42, false)]);
        assert!(down.shift() && !down.chord());
        down.press(Keysym::Control_L, vec![Step::Key(29, false)]);
        assert!(down.chord());
        assert_eq!(
            down.release(Keysym::Control_L),
            Some(vec![Step::Key(29, false)])
        );
        assert_eq!(down.release(Keysym::Control_L), None);
        assert!(down.holds(Keysym::Shift_L));
    }
}
