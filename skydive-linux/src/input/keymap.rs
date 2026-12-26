//! Finding keys in an xkb keymap, and the copy of the user's keymap the
//! virtual keyboard carries.

use std::collections::HashMap;
use std::os::fd::OwnedFd;

use anyhow::{Result, anyhow};
use xkbcommon::xkb;

/// Where a keysym sits: evdev keycode, whether Shift produces it, and the
/// layout (xkb group) it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPos {
    pub code: u32,
    pub shift: bool,
    pub group: u32,
}

pub struct Keymap {
    xkb: xkb::Keymap,
    /// Per layout: keysym → key, the plain level before the shifted one.
    layouts: Vec<HashMap<u32, KeyPos>>,
}

fn context() -> xkb::Context {
    xkb::Context::new(xkb::CONTEXT_NO_FLAGS)
}

impl Keymap {
    fn index(xkb: xkb::Keymap) -> Self {
        let shift = 1 << xkb.mod_get_index(xkb::MOD_NAME_SHIFT);
        let mut state = xkb::State::new(&xkb);
        let mut layouts = Vec::new();
        for group in 0..xkb.num_layouts().max(1) {
            let mut keys = HashMap::new();
            for shifted in [false, true] {
                state.update_mask(if shifted { shift } else { 0 }, 0, 0, 0, 0, group);
                for code in xkb.min_keycode().raw()..=xkb.max_keycode().raw() {
                    let sym = state.key_get_one_sym(xkb::Keycode::new(code)).raw();
                    // Keycodes below 8 have no evdev code.
                    if sym != 0 && code >= 8 {
                        keys.entry(sym).or_insert(KeyPos {
                            code: code - 8,
                            shift: shifted,
                            group,
                        });
                    }
                }
            }
            layouts.push(keys);
        }
        Self { xkb, layouts }
    }

    /// The keymap a compositor hands out (`wl_keyboard.keymap`,
    /// `ei_keyboard.keymap`).
    pub fn from_fd(fd: OwnedFd, size: usize) -> Result<Self> {
        // SAFETY: the descriptor is a keymap file of `size` bytes that the
        // compositor made for mapping; xkbcommon maps it read-only.
        let xkb = unsafe {
            xkb::Keymap::new_from_fd(
                &context(),
                fd,
                size,
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        match xkb {
            Ok(Some(xkb)) => Ok(Self::index(xkb)),
            Ok(None) => Err(anyhow!("the compositor's keymap does not compile")),
            Err(err) => Err(anyhow!("reading the compositor's keymap: {err}")),
        }
    }

    pub fn from_text(text: String) -> Result<Self> {
        xkb::Keymap::new_from_string(
            &context(),
            text,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .map(Self::index)
        .ok_or_else(|| anyhow!("the keymap does not compile"))
    }

    /// The system's default layout, for a seat that has no keyboard to ask.
    pub fn system_default() -> Result<Self> {
        xkb::Keymap::new_from_names(
            &context(),
            "",
            "",
            "",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .map(Self::index)
        .ok_or_else(|| anyhow!("no default xkb keymap on this system"))
    }

    pub fn xkb(&self) -> &xkb::Keymap {
        &self.xkb
    }

    /// The names of the layouts, in group order ("English (US)").
    pub fn layout_names(&self) -> Vec<String> {
        self.xkb.layouts().map(str::to_string).collect()
    }

    /// The bit of a modifier in the masks compositors send (`xkb::MOD_NAME_CAPS`).
    pub fn modifier_mask(&self, name: &str) -> u32 {
        match self.xkb.mod_get_index(name) {
            xkb::MOD_INVALID => 0,
            index => 1 << index,
        }
    }

    /// A keymap by layout names ("us,ru"), for tests.
    #[cfg(test)]
    pub fn named(layouts: &str) -> Self {
        xkb::Keymap::new_from_names(
            &context(),
            "evdev",
            "pc105",
            layouts,
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .map(Self::index)
        .expect("xkb data for the test layouts")
    }

    /// The key for `keysym` in one layout.
    pub fn locate_in(&self, keysym: xkb::Keysym, group: u32) -> Option<KeyPos> {
        self.layouts
            .get(group as usize)?
            .get(&keysym.raw())
            .copied()
    }

    /// The key for `keysym` in any layout, the first layout first.
    pub fn locate(&self, keysym: xkb::Keysym) -> Option<KeyPos> {
        self.layouts
            .iter()
            .find_map(|keys| keys.get(&keysym.raw()).copied())
    }

    /// The keymap as xkbcommon writes it: two keymaps are the same when
    /// these are.
    pub fn text(&self) -> String {
        self.xkb.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
    }

    /// The virtual keyboard's keymap: this one with a key it leaves empty
    /// set to `VoidSymbol`, so that it types exactly what the user's does
    /// and yet is another keymap. A compositor with one xkb state for the
    /// seat (smithay, so niri) then switches to it for the keyboard's keys
    /// and gives the user's keymap and state back with the user's next key,
    /// so the model's held Ctrl never meets the user's `q`. None when the
    /// keymap has no empty key.
    pub fn marked(&self) -> Option<String> {
        let empty = (self.xkb.min_keycode().raw()..=self.xkb.max_keycode().raw())
            .map(xkb::Keycode::new)
            .find(|key| {
                self.xkb.key_get_name(*key).is_some()
                    && (0..self.xkb.num_layouts_for_key(*key)).all(|layout| {
                        (0..self.xkb.num_levels_for_key(*key, layout)).all(|level| {
                            self.xkb
                                .key_get_syms_by_level(*key, layout, level)
                                .is_empty()
                        })
                    })
            })?;
        let name = self.xkb.key_get_name(empty)?;
        let text = self.text();
        // xkbcommon writes each section's closing brace at the start of a
        // line; the symbols section is the last one before the keymap's own.
        let keymap_end = text.rfind("\n};")?;
        let symbols_end = text[..keymap_end].rfind("\n};")?;
        Some(format!(
            "{}\treplace key <{name}> {{ [ VoidSymbol ] }};{}",
            &text[..symbols_end + 1],
            &text[symbols_end..]
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layouts(names: &str) -> Keymap {
        Keymap::named(names)
    }

    fn sym(character: char) -> xkb::Keysym {
        xkb::Keysym::from_char(character)
    }

    #[test]
    fn finds_keys_by_layout_and_shift() {
        let keymap = layouts("us,ru");
        assert_eq!(
            keymap.locate(sym('a')),
            Some(KeyPos {
                code: 30,
                shift: false,
                group: 0
            })
        );
        assert_eq!(
            keymap.locate(sym('A')),
            Some(KeyPos {
                code: 30,
                shift: true,
                group: 0
            })
        );
        // Cyrillic ef shares the key of Latin a, in the second layout.
        assert_eq!(
            keymap.locate(sym('ф')),
            Some(KeyPos {
                code: 30,
                shift: false,
                group: 1
            })
        );
        assert_eq!(keymap.locate_in(sym('ф'), 0), None);
        assert_eq!(keymap.locate(sym('✓')), None);
        assert_eq!(
            keymap.locate(xkb::Keysym::Return).map(|pos| pos.code),
            Some(28)
        );
    }

    #[test]
    fn the_marked_keymap_types_what_the_users_does_and_is_another() {
        let keymap = layouts("us,ru");
        let marked = Keymap::from_text(keymap.marked().unwrap()).unwrap();
        assert_ne!(marked.text(), keymap.text());
        for character in ['a', 'A', 'ж', 'Ж', '1', '!'] {
            assert_eq!(marked.locate(sym(character)), keymap.locate(sym(character)));
        }
        // Every key keeps its symbols: F20 stays XF86AudioMicMute.
        let mic = xkb::Keycode::new(190 + 8);
        assert_eq!(
            marked.xkb().key_get_syms_by_level(mic, 0, 0),
            keymap.xkb().key_get_syms_by_level(mic, 0, 0)
        );
        assert!(marked.locate(xkb::Keysym::VoidSymbol).is_some());
    }
}
