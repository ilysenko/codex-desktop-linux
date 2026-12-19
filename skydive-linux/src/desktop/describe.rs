//! What a session's context tells the model about this desktop.
//!
//! Built for every session from what that session found: the size of the
//! picture, the input route it got and what that route can type, the
//! layouts of the keymap in use. The user's own instructions follow it and
//! are the only part anyone edits.

use super::survey::Route;
use crate::picture::Picture;

/// How text outside the keyboard's layouts gets in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    /// Text in any language straight into the field (an input method),
    /// keys of the layouts where a window takes no input method.
    Fields,
    /// The compositor takes characters by keysym (`ei_text`).
    Keysyms,
    /// Through the clipboard and Ctrl+V.
    Paste,
    /// Not at all: only what the layouts have.
    Layouts,
}

/// What the hands found when they took the devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyboard {
    /// The layouts of the keymap in use; None when the compositor gave the
    /// helper no keymap to read.
    pub layouts: Option<Vec<String>>,
    pub typing: Typing,
}

/// A number as Swift prints a Double that holds a whole one: without the
/// point.
fn number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

pub struct Facts<'a> {
    /// The picture's size and the inspect size, and the text size.
    pub picture: &'a Picture,
    /// `XDG_CURRENT_DESKTOP`.
    pub desktop: Option<&'a str>,
    pub route: Route,
    pub keyboard: &'a Keyboard,
    /// The user's custom instructions.
    pub instructions: &'a str,
    /// The developer debug panel is on the overlay.
    pub debug_panel: bool,
    /// The desktop leaves Skydive's own surfaces out of the picture.
    pub own_hidden: bool,
}

/// The text the model gets at the start of a session: macOS's lines, with
/// what Linux forces in macOS's slot for extra lines (after the text size,
/// before the save folder). The ink profile is always on, so the text size
/// line is always there.
pub fn context(facts: &Facts) -> String {
    let mut text = facts.picture.header();
    let size = facts.picture.text_size();
    text.push_str(&format!("\nDefault text1 SIZE={}", number(size)));
    for line in linux(facts) {
        text.push('\n');
        text.push_str(&line);
    }
    text.push_str("\nDefault save folder: \"~/Documents/Skydive\"");
    let instructions = facts.instructions.trim();
    if !instructions.is_empty() {
        text.push_str("\n\nUser's custom instructions:\n");
        text.push_str(instructions);
    }
    text
}

/// What the model must know because this is Linux and not macOS.
fn linux(facts: &Facts) -> Vec<String> {
    let mut lines = vec![format!(
        "This is a Linux desktop ({}), not Windows; the keyboard profile is the Windows one: \
         `win` is the Super key. Shortcuts in applications use Ctrl (ctrl+c, ctrl+v, ctrl+t).",
        facts
            .desktop
            .filter(|name| !name.is_empty())
            .unwrap_or("Wayland")
    )];
    lines.push(if facts.own_hidden {
        "Skydive's own pills at the top centre of the screen are not in the picture; a click \
         there fails."
            .to_string()
    } else {
        "Skydive's own pills at the top centre of the screen, your drawings and the halo around \
         the pointer are in the picture. They are not part of the desktop; a click on a pill \
         fails."
            .to_string()
    });
    let layouts = facts
        .keyboard
        .layouts
        .as_ref()
        .filter(|layouts| !layouts.is_empty())
        .map(|layouts| format!(" ({})", layouts.join(", ")))
        .unwrap_or_default();
    match facts.keyboard.typing {
        Typing::Paste => lines.push(format!(
            "A line with text outside the keyboard layouts{layouts} is pasted whole with ctrl+v: \
             it replaces the clipboard and does not arrive in applications that paste with another shortcut \
             (terminals)."
        )),
        Typing::Layouts => lines.push(format!(
            "Only characters of the keyboard layouts{layouts} can be typed; other text fails."
        )),
        Typing::Fields | Typing::Keysyms => {}
    }
    if facts.route == Route::Wlr {
        lines.push(
            "Keys are pressed on a virtual keyboard. The compositor may keep its own shortcuts \
             (those with `win`) for physical keyboards: when one does nothing, use the pointer."
                .to_string(),
        );
    }
    if facts.debug_panel && !facts.own_hidden {
        lines.push(
            "A debug panel of Skydive's sits in the bottom-right corner of the screen and lists \
             your commands for the user. It is not part of the desktop and not for you: ignore \
             it; clicks go through it to whatever is under it."
                .to_string(),
        );
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::Display;

    fn picture() -> Picture {
        Picture::of(Display {
            pixels: (2880, 1800),
            points: (1440.0, 900.0),
        })
    }

    #[test]
    fn the_context_is_macos_lines_around_what_linux_forces() {
        let picture = picture();
        let keyboard = Keyboard {
            layouts: Some(vec!["English (US)".into(), "Russian".into()]),
            typing: Typing::Paste,
        };
        let text = context(&Facts {
            picture: &picture,
            desktop: Some("niri"),
            route: Route::Wlr,
            keyboard: &keyboard,
            instructions: "  Mod+T opens a terminal.\n",
            debug_panel: false,
            own_hidden: false,
        });
        assert!(text.starts_with("Screen 1024×640, inspect 1126×704.\nDefault text1 SIZE=14.2\n"));
        assert!(text.contains("Linux desktop (niri)"));
        assert!(text.contains("outside the keyboard layouts (English (US), Russian) is pasted"));
        assert!(text.contains("virtual keyboard"));
        assert!(text.contains(
            "use the pointer.\nDefault save folder: \"~/Documents/Skydive\"\n\nUser's custom instructions:\nMod+T opens a terminal."
        ));
        assert!(!text.contains("debug panel"));
    }

    #[test]
    fn the_context_says_only_what_this_session_needs() {
        let picture = picture();
        let keyboard = Keyboard {
            layouts: None,
            typing: Typing::Fields,
        };
        let mut facts = Facts {
            picture: &picture,
            desktop: None,
            route: Route::Portal,
            keyboard: &keyboard,
            instructions: "  ",
            debug_panel: true,
            own_hidden: false,
        };
        let text = context(&facts);
        assert!(text.contains("Linux desktop (Wayland)"));
        assert!(!text.contains("typed") && !text.contains("pasted"));
        assert!(!text.contains("virtual keyboard"));
        assert!(!text.contains("custom instructions"));
        assert!(text.contains("debug panel"));
        assert!(text.ends_with("Default save folder: \"~/Documents/Skydive\""));
        facts.own_hidden = true;
        let text = context(&facts);
        assert!(text.contains("are not in the picture"));
        assert!(!text.contains("debug panel"));
        // A route that can type only the layouts says so, and names them.
        let layouts = Keyboard {
            layouts: Some(vec!["German".into()]),
            typing: Typing::Layouts,
        };
        facts.keyboard = &layouts;
        assert!(
            context(&facts)
                .contains("Only characters of the keyboard layouts (German) can be typed")
        );
    }
}
