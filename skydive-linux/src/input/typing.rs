//! From a keysym or a text to what a keyboard has to do: the one typing
//! plan, shared by both backends and tested without a compositor.
//!
//! A plan is a list of steps. Which steps it may use depends on what the
//! backend can do (`Means`): the virtual keyboard carries a copy of the
//! user's keymap and can change layout; libei presses
//! keys of the compositor's keymap, and reaches the rest by keysym where the
//! compositor has `ei_text`, else through the clipboard.

use xkbcommon::xkb::Keysym;

use super::keymap::{KeyPos, Keymap};
use super::{Refusal, refused};

/// One thing for a backend to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A key by its evdev code, down or up.
    Key(u32, bool),
    /// Put the keyboard into this layout.
    Group(u32),
    /// A character by keysym, pressed and released (`ei_text`).
    Keysym(Keysym),
    /// This text through the clipboard: the runner offers it, pastes it
    /// and waits until it was taken before the next step.
    Paste(String),
}

/// The keyboard the plan is made for, at this moment.
pub struct Board<'a> {
    pub keymap: &'a Keymap,
    /// The layout the keyboard is in.
    pub group: u32,
    /// Shift is down already.
    pub shift: bool,
    /// Caps Lock is on.
    pub caps: bool,
    /// Ctrl, Alt or Super is down: the next key is a shortcut, matched by
    /// its place on the keyboard and not by what it prints.
    pub chord: bool,
}

/// What the backend can do beyond pressing keys of the current layout.
pub struct Means {
    /// Switch between the layouts of its keymap.
    pub groups: bool,
    /// Send a character by keysym.
    pub keysyms: bool,
    /// Offer text on a clipboard.
    pub paste: bool,
}

/// The keysym a character is typed with. The model's line breaks arrive as
/// U+2029, and a line break in a text field is the Return key.
pub fn keysym_for_char(character: char) -> Keysym {
    match character {
        '\n' | '\r' | '\u{2028}' | '\u{2029}' => Keysym::Return,
        '\t' => Keysym::Tab,
        character => Keysym::from_char(character),
    }
}

fn character_of(keysym: Keysym) -> Option<char> {
    keysym
        .key_char()
        .filter(|character| !character.is_control())
}

/// Whether Shift has to be down for the key at `pos` to give `keysym`. Caps
/// Lock turns the letters around and leaves the rest alone.
fn wants_shift(pos: KeyPos, keysym: Keysym, caps: bool) -> bool {
    let letter = keysym
        .key_char()
        .is_some_and(|c| c.is_alphabetic() && (c.is_lowercase() || c.is_uppercase()));
    if caps && letter {
        !pos.shift
    } else {
        pos.shift
    }
}

fn shift_code(keymap: &Keymap) -> Result<u32, anyhow::Error> {
    keymap
        .locate(Keysym::Shift_L)
        .map(|pos| pos.code)
        .ok_or_else(|| refused(Refusal::Invalid, "the keymap has no Shift"))
}

/// Where and how a keysym can be produced.
enum Way {
    /// A key, after switching to this layout when it is another one.
    Key(KeyPos, Option<u32>),
    Keysym,
    Paste(char),
}

fn way(board: &Board, group: u32, means: &mut Means, keysym: Keysym) -> Result<Way, anyhow::Error> {
    if let Some(pos) = board.keymap.locate_in(keysym, group) {
        return Ok(Way::Key(pos, None));
    }
    let character = character_of(keysym);
    if let Some(pos) = board.keymap.locate(keysym) {
        if means.groups {
            return Ok(Way::Key(pos, Some(pos.group)));
        }
        // Desktops match shortcuts by key, so the key of another layout is
        // the right one for a chord, and the wrong one for a character.
        if board.chord || character.is_none() {
            return Ok(Way::Key(pos, None));
        }
    }
    match character {
        Some(_) if means.keysyms => Ok(Way::Keysym),
        Some(character) if means.paste => Ok(Way::Paste(character)),
        _ => Err(refused(
            Refusal::Invalid,
            format!(
                "{} is not on this keyboard",
                xkbcommon::xkb::keysym_get_name(keysym)
            ),
        )),
    }
}

/// Ctrl+V by the places of those keys, or Ctrl+Shift+V (terminals).
pub fn paste_keys(keymap: &Keymap, shift: bool) -> Result<Vec<Step>, anyhow::Error> {
    let key = |keysym| {
        keymap
            .locate(keysym)
            .map(|pos| pos.code)
            .ok_or_else(|| refused(Refusal::Untypeable, "the keymap has no Ctrl+V"))
    };
    let (control, v) = (key(Keysym::Control_L)?, key(Keysym::v)?);
    let shift = shift.then(|| key(Keysym::Shift_L)).transpose()?;
    let mut steps = vec![Step::Key(control, true)];
    steps.extend(shift.map(|code| Step::Key(code, true)));
    steps.extend([Step::Key(v, true), Step::Key(v, false)]);
    steps.extend(shift.map(|code| Step::Key(code, false)));
    steps.push(Step::Key(control, false));
    Ok(steps)
}

/// One key going down, and what lets go of it later. Shift is borrowed for
/// a keysym of the shifted level only when it is not down already, and is
/// given back with the key.
pub fn press(
    board: &Board,
    means: &mut Means,
    keysym: Keysym,
) -> Result<(Vec<Step>, Vec<Step>), anyhow::Error> {
    let way = way(board, board.group, means, keysym)?;
    let mut down = Vec::new();
    let mut up = Vec::new();
    match way {
        Way::Key(pos, group) => {
            down.extend(group.map(Step::Group));
            if wants_shift(pos, keysym, board.caps) && !board.shift {
                let shift = shift_code(board.keymap)?;
                down.push(Step::Key(shift, true));
                up.push(Step::Key(shift, false));
            }
            down.push(Step::Key(pos.code, true));
            up.insert(0, Step::Key(pos.code, false));
        }
        Way::Keysym => down.push(Step::Keysym(keysym)),
        Way::Paste(character) => down.push(Step::Paste(character.to_string())),
    }
    Ok((down, up))
}

/// A whole text, typed.
pub fn text(board: &Board, means: &mut Means, text: &str) -> Result<Vec<Step>, anyhow::Error> {
    let characters: Vec<char> = text.chars().collect();
    let in_layout = |character: &char| {
        board
            .keymap
            .locate_in(keysym_for_char(*character), board.group)
            .is_some()
    };
    // Where the clipboard is the only way for some of the text, a line the
    // layout cannot type whole is pasted whole: a paste lands later than
    // keys sent after it, so keys and pastes do not take turns within a
    // line. Line breaks stay Enter, which a form or a chat may act on.
    if !means.groups && !means.keysyms && !characters.iter().all(in_layout) {
        if !means.paste {
            return Err(refused(
                Refusal::Untypeable,
                "the text has characters the keyboard layout lacks, and this desktop offers \
                 neither ei_text nor a clipboard",
            ));
        }
        let characters: Vec<char> = characters
            .into_iter()
            .map(|character| match character {
                '\u{2028}' | '\u{2029}' => '\n',
                character => character,
            })
            .collect();
        let mut steps = Vec::new();
        for (index, line) in characters.split(|character| *character == '\n').enumerate() {
            if index > 0 {
                let (down, up) = press(board, means, keysym_for_char('\n'))?;
                steps.extend(down);
                steps.extend(up);
            }
            if line.iter().all(in_layout) {
                for character in line {
                    let (down, up) = press(board, means, keysym_for_char(*character))?;
                    steps.extend(down);
                    steps.extend(up);
                }
            } else {
                steps.push(Step::Paste(line.iter().collect()));
            }
        }
        return Ok(steps);
    }

    let mut steps = Vec::new();
    let mut group = board.group;
    for character in &characters {
        let keysym = keysym_for_char(*character);
        // Text is never a chord: a character of another layout is not typed
        // by that layout's key unless the keyboard can be put into it.
        let typed = Board {
            keymap: board.keymap,
            group,
            shift: board.shift,
            caps: board.caps,
            chord: false,
        };
        let way = way(&typed, group, means, keysym).map_err(|err| {
            if err.downcast_ref::<Refusal>().is_some() {
                refused(Refusal::Untypeable, format!("{err:#}"))
            } else {
                err
            }
        })?;
        match way {
            Way::Key(pos, switch) => {
                if let Some(to) = switch {
                    steps.push(Step::Group(to));
                    group = to;
                }
                let shift = (wants_shift(pos, keysym, board.caps) && !board.shift)
                    .then(|| shift_code(board.keymap))
                    .transpose()?;
                steps.extend(shift.map(|code| Step::Key(code, true)));
                steps.push(Step::Key(pos.code, true));
                steps.push(Step::Key(pos.code, false));
                steps.extend(shift.map(|code| Step::Key(code, false)));
            }
            Way::Keysym => steps.push(Step::Keysym(keysym)),
            Way::Paste(_) => unreachable!("a text that needs the clipboard is planned above"),
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::Step::{Group, Key, Paste};
    use super::*;
    use crate::input::failure_of;
    use crate::server::wire::Failure;

    const SHIFT: u32 = 42;
    const CTRL: u32 = 29;
    const A: u32 = 30;
    const V: u32 = 47;
    const SEMICOLON: u32 = 39;

    fn board(keymap: &Keymap, group: u32) -> Board<'_> {
        Board {
            keymap,
            group,
            shift: false,
            caps: false,
            chord: false,
        }
    }

    fn keys_only() -> Means {
        Means {
            groups: false,
            keysyms: false,
            paste: false,
        }
    }

    fn sym(character: char) -> Keysym {
        Keysym::from_char(character)
    }

    #[test]
    fn shift_is_borrowed_only_when_it_is_not_down() {
        let keymap = Keymap::named("us");
        let (down, up) = press(&board(&keymap, 0), &mut keys_only(), sym('A')).unwrap();
        assert_eq!(down, vec![Key(SHIFT, true), Key(A, true)]);
        assert_eq!(up, vec![Key(A, false), Key(SHIFT, false)]);

        // The model holds Shift itself: the client sees one press of it.
        let held = Board {
            shift: true,
            ..board(&keymap, 0)
        };
        let (down, up) = press(&held, &mut keys_only(), sym('A')).unwrap();
        assert_eq!(down, vec![Key(A, true)]);
        assert_eq!(up, vec![Key(A, false)]);

        let (down, up) = press(&board(&keymap, 0), &mut keys_only(), sym('a')).unwrap();
        assert_eq!((down, up), (vec![Key(A, true)], vec![Key(A, false)]));
    }

    #[test]
    fn caps_lock_turns_the_letters_around() {
        let keymap = Keymap::named("us");
        let caps = Board {
            caps: true,
            ..board(&keymap, 0)
        };
        assert_eq!(
            text(&caps, &mut keys_only(), "aB1").unwrap(),
            vec![
                Key(SHIFT, true),
                Key(A, true),
                Key(A, false),
                Key(SHIFT, false),
                Key(48, true),
                Key(48, false),
                Key(2, true),
                Key(2, false),
            ]
        );
    }

    #[test]
    fn a_line_break_from_the_model_is_the_return_key() {
        let keymap = Keymap::named("us");
        assert_eq!(
            text(&board(&keymap, 0), &mut keys_only(), "a\u{2029}a\n").unwrap(),
            vec![
                Key(A, true),
                Key(A, false),
                Key(28, true),
                Key(28, false),
                Key(A, true),
                Key(A, false),
                Key(28, true),
                Key(28, false),
            ]
        );
    }

    #[test]
    fn a_keyboard_with_its_own_keymap_changes_layout_and_refuses_the_rest() {
        let keymap = Keymap::named("us,ru");
        let mut means = Means {
            groups: true,
            keysyms: false,
            paste: false,
        };
        assert_eq!(
            text(&board(&keymap, 0), &mut means, "aжa").unwrap(),
            vec![
                Key(A, true),
                Key(A, false),
                Group(1),
                Key(SEMICOLON, true),
                Key(SEMICOLON, false),
                // Back to the first layout for a character only it has.
                Group(0),
                Key(A, true),
                Key(A, false),
            ]
        );
        // A character no layout has is refused before anything is typed.
        let err = text(&board(&keymap, 0), &mut means, "a✓").unwrap_err();
        assert_eq!(failure_of(&err), Failure::ExecutionFailed);
    }

    #[test]
    fn libei_types_the_layout_by_key_and_the_rest_by_keysym() {
        let keymap = Keymap::named("us,ru");
        let mut means = Means {
            keysyms: true,
            paste: true,
            ..keys_only()
        };
        assert_eq!(
            text(&board(&keymap, 0), &mut means, "aж").unwrap(),
            vec![Key(A, true), Key(A, false), Step::Keysym(sym('ж'))]
        );
        // In the Russian layout the same key types the letter.
        assert_eq!(
            text(&board(&keymap, 1), &mut means, "ж").unwrap(),
            vec![Key(SEMICOLON, true), Key(SEMICOLON, false)]
        );
    }

    #[test]
    fn without_ei_text_a_line_the_layout_lacks_is_pasted_whole() {
        let keymap = Keymap::named("us");
        let mut means = Means {
            paste: true,
            ..keys_only()
        };
        let enter = keymap.locate(Keysym::Return).unwrap().code;
        assert_eq!(
            text(&board(&keymap, 0), &mut means, "да\u{2029}a✓\na").unwrap(),
            vec![
                Paste("да".into()),
                Key(enter, true),
                Key(enter, false),
                Paste("a✓".into()),
                Key(enter, true),
                Key(enter, false),
                Key(A, true),
                Key(A, false),
            ]
        );
        assert_eq!(
            paste_keys(&keymap, false).unwrap(),
            vec![
                Key(CTRL, true),
                Key(V, true),
                Key(V, false),
                Key(CTRL, false)
            ]
        );
        // What the layout has is typed, clipboard or not.
        assert_eq!(
            text(&board(&keymap, 0), &mut means, "a").unwrap(),
            vec![Key(A, true), Key(A, false)]
        );
        let err = text(&board(&keymap, 0), &mut keys_only(), "да").unwrap_err();
        assert_eq!(failure_of(&err), Failure::ExecutionFailed);
    }

    #[test]
    fn a_shortcut_is_matched_by_the_place_of_its_key() {
        let keymap = Keymap::named("us,ru");
        // Ctrl+ж with the Russian letter asked for while the keyboard is in
        // the first layout: the key where ж is.
        let chord = Board {
            chord: true,
            ..board(&keymap, 0)
        };
        let (down, _) = press(&chord, &mut keys_only(), sym('ж')).unwrap();
        assert_eq!(down, vec![Key(SEMICOLON, true)]);
        // Alone it is a character, and that key would type a semicolon.
        let err = press(&board(&keymap, 0), &mut keys_only(), sym('ж')).unwrap_err();
        assert_eq!(failure_of(&err), Failure::InvalidCommand);
        let mut means = Means {
            keysyms: true,
            ..keys_only()
        };
        let (down, up) = press(&board(&keymap, 0), &mut means, sym('ж')).unwrap();
        assert_eq!((down, up), (vec![Step::Keysym(sym('ж'))], vec![]));
        // A key that prints nothing is the same key in every layout.
        let (down, _) = press(&board(&keymap, 1), &mut keys_only(), Keysym::Return).unwrap();
        assert_eq!(down, vec![Key(28, true)]);
    }
}
