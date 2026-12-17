//! Ink colours: macOS's 23 names and `#RRGGBB[AA]`, as RGBA
//! (`0xRRGGBBAA`).
//!
//! The names are the AppKit system colours they stand for on macOS, in the
//! dark appearance (Skydive draws over the desktop in its own vibrant
//! style); `accent` is the default blue accent. Names are matched exactly,
//! as macOS matches them.

/// `NSColor.controlAccentColor` with the default (blue) accent.
pub const ACCENT: u32 = 0x0a84ffff;
/// The colour of a label with no colour of its own: the system foreground.
pub const FOREGROUND: u32 = 0xffffffff;
/// The background a label gets from `bg on` with no colour: a platter that
/// keeps the text legible on any desktop.
pub const SYSTEM_BACKGROUND: u32 = 0x1c1c1ee0;
/// The background marker's colour when the model gave none.
pub const MARKER: u32 = 0xffd60a66;

/// macOS's error for a colour it cannot read: the shape grammar's usage
/// line, which the ink parser shares.
const USAGE: &str = "Use line X1,Y1,X2,Y2 [COLOR] [stroke COLOR] [width N] [id NAME]; COLOR is a \
    color name, #RRGGBB, or #RRGGBBAA.";

fn named(name: &str) -> Option<u32> {
    Some(match name {
        "red" => 0xff453aff,
        "orange" => 0xff9f0aff,
        "yellow" => 0xffd60aff,
        "green" => 0x30d158ff,
        "cyan" => 0x64d2ffff,
        "blue" => 0x0a84ffff,
        "purple" => 0xbf5af2ff,
        "pink" => 0xff375fff,
        "white" => 0xffffffff,
        "black" => 0x000000ff,
        "gray" => 0x8e8e93ff,
        "primary" => 0xffffffd9,
        "secondary" => 0xffffff8c,
        "tertiary" => 0xffffff40,
        "quaternary" => 0xffffff1a,
        "primaryfill" => 0x7878805c,
        "secondaryfill" => 0x78788052,
        "tertiaryfill" => 0x7676803d,
        "quaternaryfill" => 0x7474802e,
        "accent" => ACCENT,
        "link" => 0x419cffff,
        "separator" => 0xffffff1a,
        "placeholder" => 0xffffff40,
        _ => return None,
    })
}

/// A colour token of `computer.ink`, with macOS's checks: the translator's
/// first, then the parser's.
pub fn parse(token: &str) -> Result<u32, String> {
    if token.contains(':') {
        return Err("Invalid ink color.".into());
    }
    if token.is_empty() || token.chars().any(char::is_whitespace) {
        return Err("Invalid Skydive command argument.".into());
    }
    if let Some(hex) = token.strip_prefix('#') {
        let digits = hex.len();
        if (digits == 6 || digits == 8) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let value = u32::from_str_radix(hex, 16).map_err(|_| USAGE.to_string())?;
            return Ok(if digits == 6 {
                value << 8 | 0xff
            } else {
                value
            });
        }
        return Err(USAGE.into());
    }
    named(token).ok_or_else(|| USAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_names_and_hex() {
        for name in [
            "red",
            "orange",
            "yellow",
            "green",
            "cyan",
            "blue",
            "purple",
            "pink",
            "white",
            "black",
            "gray",
            "primary",
            "secondary",
            "tertiary",
            "quaternary",
            "primaryfill",
            "secondaryfill",
            "tertiaryfill",
            "quaternaryfill",
            "accent",
            "link",
            "separator",
            "placeholder",
        ] {
            assert!(parse(name).is_ok(), "{name}");
        }
        assert_eq!(parse("#161923ee"), Ok(0x161923ee));
        assert_eq!(parse("#ff0000"), Ok(0xff0000ff));
        assert_eq!(parse("accent"), Ok(ACCENT));
    }

    #[test]
    fn what_macos_refuses() {
        // Not macOS names, or not its case.
        for bad in [
            "brown", "teal", "grey", "Red", "#fff", "#12345g", "#1234567",
        ] {
            assert_eq!(parse(bad), Err(USAGE.to_string()), "{bad}");
        }
        assert_eq!(parse("red:1"), Err("Invalid ink color.".into()));
        assert_eq!(parse(""), Err("Invalid Skydive command argument.".into()));
        assert_eq!(
            parse("dark red"),
            Err("Invalid Skydive command argument.".into())
        );
    }
}
