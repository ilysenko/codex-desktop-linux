//! `computer.ink` read as macOS reads it: its JSON-to-ink-language
//! translator, then its ink parser. Every check that does not need a
//! tool's state is here, in macOS's order, with macOS's words; the engine
//! makes the rest.

use serde_json::Value;

use super::color;
use super::tool::Tool;

/// The most points one command carries.
const MOST_POINTS: usize = 2048;
const POINT_CHARS: &str = "0123456789+-.,";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Stroke,
    Hold,
    Lift,
    Move,
    Down,
    On,
    Off,
    Copy,
    Cut,
    Paste,
}

impl Gesture {
    fn named(name: &str) -> Option<Gesture> {
        Some(match name {
            "stroke" => Gesture::Stroke,
            "hold" => Gesture::Hold,
            "lift" => Gesture::Lift,
            "move" => Gesture::Move,
            "down" => Gesture::Down,
            "on" => Gesture::On,
            "off" => Gesture::Off,
            "copy" => Gesture::Copy,
            "cut" => Gesture::Cut,
            "paste" => Gesture::Paste,
            _ => return None,
        })
    }
}

/// What a command does, once its tool and gesture are read together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Draw (or write) and lift: no gesture, or `stroke`.
    Single,
    /// Draw and keep the tool down.
    Hold,
    /// Lift the tool, going to the one point first where there is one.
    Lift,
    /// The marker goes to the points: painting when it is down.
    BgMove,
    /// The marker goes down where it is.
    BgDown,
    /// Labels written from now on get this background, or the system's.
    BackgroundOn,
    BackgroundOff,
    Copy,
    Cut,
    Paste,
}

/// One coordinate pair of a command, picture pixels. An axis written with
/// a sign is an offset from the tool's last point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub relative_x: bool,
    pub relative_y: bool,
}

/// A `computer.ink` that passed every check that needs no state.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub tool: Tool,
    pub action: Action,
    pub color: Option<u32>,
    /// Picture pixels.
    pub size: Option<f64>,
    /// Picture pixels a second, before the multiplier.
    pub speed: Option<f64>,
    pub points: Vec<Point>,
    /// A label's text; never empty.
    pub text: Option<String>,
}

/// The fields of the command, as JSON decoding takes them.
struct Fields<'a> {
    tool: Tool,
    gesture: Option<Gesture>,
    color: Option<&'a str>,
    size: Option<f64>,
    speed: Option<f64>,
    points: Vec<&'a str>,
    text: Option<&'a str>,
}

fn fields(value: &Value) -> Result<Fields<'_>, String> {
    let bad = || "Invalid Skydive command.".to_string();
    let object = value.as_object().ok_or_else(bad)?;
    let string = |key: &str| match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(bad()),
    };
    let number = |key: &str| match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_f64().map(Some).ok_or_else(bad),
    };
    let tool = string("tool")?.ok_or_else(bad)?;
    let tool = Tool::named(tool).ok_or_else(|| "Unknown ink tool.".to_string())?;
    let gesture = match string("gesture")? {
        None => None,
        Some(name) => Some(Gesture::named(name).ok_or_else(bad)?),
    };
    let points = object
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
        .iter()
        .map(|point| point.as_str().ok_or_else(bad))
        .collect::<Result<_, _>>()?;
    Ok(Fields {
        tool,
        gesture,
        color: string("color")?,
        size: number("size")?,
        speed: number("speed")?,
        points,
        text: string("text")?,
    })
}

/// One `X,Y` of the parser. Absolute coordinates must be in the picture;
/// the eraser may also touch its right and bottom edges.
fn point(token: &str, picture: (u32, u32), eraser: bool) -> Result<Point, String> {
    let format = || {
        "Use moveX,Y with two finite coordinates. Absolute coordinates must be within the picture."
            .to_string()
    };
    let parts: Vec<&str> = token.split(',').map(str::trim).collect();
    let [x, y] = parts[..] else {
        return Err(format());
    };
    let axis = |part: &str, size: u32| -> Result<(f64, bool), String> {
        let value: f64 = part.parse().map_err(|_| format())?;
        if !value.is_finite() {
            return Err(format());
        }
        let relative = part.starts_with('+') || part.starts_with('-');
        let size = size as f64;
        if !relative && !(value >= 0.0 && (value < size || (eraser && value <= size))) {
            return Err(
                "Absolute mouse coordinates must be within the picture. Use + or - in \
                        move for relative offsets."
                    .into(),
            );
        }
        Ok((value, relative))
    };
    let (x, relative_x) = axis(x, picture.0)?;
    let (y, relative_y) = axis(y, picture.1)?;
    Ok(Point {
        x,
        y,
        relative_x,
        relative_y,
    })
}

/// Read a `computer.ink` against the picture it was planned on. A preview
/// (`begin` and its deltas) may still lack its text and its points.
pub fn decode(value: &Value, picture: (u32, u32), preview: bool) -> Result<Decoded, String> {
    let f = fields(value)?;
    let invalid_path = || "Invalid ink path.".to_string();
    // The translator.
    if f.points.len() > MOST_POINTS
        || f.points
            .iter()
            .any(|p| !p.contains(',') || !p.chars().all(|c| POINT_CHARS.contains(c)))
    {
        return Err(invalid_path());
    }
    if f.text.is_some() && f.tool != Tool::Text1 {
        return Err(invalid_path());
    }
    if f.tool == Tool::Selection && (f.color.is_some() || f.size.is_some() || f.speed.is_some()) {
        return Err("Selection does not accept color, size or speed.".into());
    }
    let text = f.text.filter(|text| !text.is_empty());
    let action = match (f.tool, f.gesture) {
        (_, Some(gesture @ (Gesture::On | Gesture::Off))) => {
            let fits = f.tool == Tool::Bg
                && f.points.is_empty()
                && f.size.is_none()
                && f.speed.is_none()
                && (gesture == Gesture::On || f.color.is_none());
            if !fits {
                return Err("Use bg on [COLOR] or bg off.".into());
            }
            if gesture == Gesture::On {
                Action::BackgroundOn
            } else {
                Action::BackgroundOff
            }
        }
        (Tool::Text1, gesture) => {
            if f.points.len() > 1 || f.speed.is_some() {
                return Err("Invalid text label.".into());
            }
            match (text, gesture) {
                (None, Some(Gesture::Lift)) => Action::Lift,
                (None, None | Some(Gesture::Stroke | Gesture::Hold)) if preview => {
                    if gesture == Some(Gesture::Hold) {
                        Action::Hold
                    } else {
                        Action::Single
                    }
                }
                (Some(_), None | Some(Gesture::Stroke)) => Action::Single,
                (Some(_), Some(Gesture::Hold)) => Action::Hold,
                _ => return Err("Invalid text label.".into()),
            }
        }
        (Tool::Bg, Some(Gesture::Move)) => Action::BgMove,
        (Tool::Bg, Some(Gesture::Down)) => Action::BgDown,
        (Tool::Bg, Some(Gesture::Lift)) => Action::Lift,
        (Tool::Bg, _) => return Err("Background marker requires move, down, or lift.".into()),
        (_, Some(Gesture::Move | Gesture::Down)) => {
            return Err("Explicit move and down are background marker actions.".into());
        }
        (tool, Some(gesture @ (Gesture::Copy | Gesture::Cut | Gesture::Paste))) => {
            let most = if gesture == Gesture::Paste { 1 } else { 0 };
            if tool != Tool::Selection || f.points.len() > most {
                return Err("Invalid selection clipboard command.".into());
            }
            match gesture {
                Gesture::Copy => Action::Copy,
                Gesture::Cut => Action::Cut,
                _ => Action::Paste,
            }
        }
        (_, None | Some(Gesture::Stroke)) => Action::Single,
        (_, Some(Gesture::Hold)) => Action::Hold,
        (_, Some(Gesture::Lift)) => Action::Lift,
    };
    let color = match f.color {
        None => None,
        Some(token) => {
            if token.contains(':') || token.is_empty() || token.chars().any(char::is_whitespace) {
                return Err(color::parse(token).unwrap_err());
            }
            Some(token)
        }
    };
    if text.is_some_and(|text| text.contains(['\n', '\r'])) {
        return Err("Invalid line break in a Skydive command.".into());
    }

    // The parser.
    let color = match color {
        None => None,
        Some(_) if f.tool == Tool::Eraser => return Err("Unexpected ink color.".into()),
        Some(token) => Some(color::parse(token)?),
    };
    if let Some(speed) = f.speed
        && !(1.0..=10_000.0).contains(&speed)
    {
        return Err("Use @1 to @10000 on pens, bg or erase.".into());
    }
    if let Some(size) = f.size {
        let fits = f.tool.sizes().is_some_and(|(least, most)| {
            size > 0.0 && size <= most && (least == 0.0 || size >= least)
        });
        if !fits {
            let (least, most) = f.tool.sizes().unwrap_or((0.0, 0.0));
            return Err(format!("Invalid {size} size. Use {least}...{most}."));
        }
    }
    let points = f
        .points
        .iter()
        .map(|token| point(token, picture, f.tool == Tool::Eraser))
        .collect::<Result<Vec<_>, _>>()?;
    let styled = color.is_some() || f.size.is_some();
    match (f.tool, action) {
        (Tool::Bg, Action::Lift) if !points.is_empty() || styled || f.speed.is_some() => {
            return Err("Use bg up without arguments.".into());
        }
        (Tool::Bg, Action::BgMove) if (points.is_empty() && !preview) || styled => {
            return Err("Use bg move [@SPEED] X,Y. Set color and width with bg down.".into());
        }
        (Tool::Bg, Action::BgDown) if !points.is_empty() => {
            return Err("Position bg with move before down.".into());
        }
        (_, Action::Lift) if points.len() > 1 || styled || f.speed.is_some() => {
            return Err("Use up or up X,Y.".into());
        }
        (tool, Action::Single | Action::Hold)
            if tool != Tool::Text1 && points.is_empty() && !preview =>
        {
            return Err("Supply at least one drawing point.".into());
        }
        _ => {}
    }
    Ok(Decoded {
        tool: f.tool,
        action,
        color,
        size: f.size,
        speed: f.speed,
        points,
        text: text.map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PICTURE: (u32, u32) = (1024, 576);

    fn read(value: Value) -> Result<Decoded, String> {
        decode(&value, PICTURE, false)
    }

    fn error(value: Value) -> String {
        read(value).unwrap_err()
    }

    #[test]
    fn ink_as_live_sessions_sent_it() {
        let pen = read(
            json!({"type":"computer.ink","tool":"pen","points":["458,297","460,300"],
            "color":"yellow","size":6.0}),
        )
        .unwrap();
        assert_eq!(
            (pen.tool, pen.action, pen.color, pen.size),
            (Tool::Pen(1), Action::Single, Some(0xffd60aff), Some(6.0))
        );
        assert_eq!(pen.points.len(), 2);
        // The "draw a cat" session's background marker.
        let moved = read(json!({"tool":"bg","points":["485,326"],"gesture":"move"})).unwrap();
        assert_eq!(moved.action, Action::BgMove);
        let down = read(
            json!({"tool":"bg","points":[],"gesture":"down","color":"#161923ee",
            "size":430.0}),
        )
        .unwrap();
        assert_eq!(
            (down.action, down.color, down.size),
            (Action::BgDown, Some(0x161923ee), Some(430.0))
        );
        let lift = read(json!({"tool":"bg","points":[],"gesture":"lift"})).unwrap();
        assert_eq!(lift.action, Action::Lift);
        let label = read(
            json!({"tool":"text1","points":["957,404"],"color":"red","size":18.0,
            "text":"equals"}),
        )
        .unwrap();
        assert_eq!(label.text.as_deref(), Some("equals"));
    }

    #[test]
    fn relative_points_are_signed_per_axis() {
        let pen = read(json!({"tool":"pen","points":["+12,-5","+0,40","3.5,4"]})).unwrap();
        assert_eq!(
            pen.points,
            vec![
                Point {
                    x: 12.0,
                    y: -5.0,
                    relative_x: true,
                    relative_y: true
                },
                Point {
                    x: 0.0,
                    y: 40.0,
                    relative_x: true,
                    relative_y: false
                },
                Point {
                    x: 3.5,
                    y: 4.0,
                    relative_x: false,
                    relative_y: false
                },
            ]
        );
    }

    #[test]
    fn the_translators_checks() {
        let path = "Invalid ink path.";
        assert_eq!(error(json!({"tool":"pen","points":["1 ,2"]})), path);
        assert_eq!(error(json!({"tool":"pen","points":["1e3,2"]})), path);
        assert_eq!(error(json!({"tool":"pen","points":["12"]})), path);
        let many: Vec<String> = (0..2049).map(|i| format!("{},1", i % 1000)).collect();
        assert_eq!(error(json!({"tool":"pen","points":many})), path);
        let most: Vec<String> = (0..2048).map(|i| format!("{},1", i % 1000)).collect();
        assert!(read(json!({"tool":"pen","points":most})).is_ok());
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"text":"x"})),
            path
        );
        assert_eq!(
            error(json!({"tool":"selection","points":["1,2"],"color":"red"})),
            "Selection does not accept color, size or speed."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":[],"gesture":"on"})),
            "Use bg on [COLOR] or bg off."
        );
        assert_eq!(
            error(json!({"tool":"bg","points":[],"gesture":"off","color":"red"})),
            "Use bg on [COLOR] or bg off."
        );
        assert_eq!(
            read(json!({"tool":"bg","points":[],"gesture":"on","color":"black"}))
                .unwrap()
                .action,
            Action::BackgroundOn
        );
        assert_eq!(
            error(json!({"tool":"text1","points":["1,2","3,4"],"text":"x"})),
            "Invalid text label."
        );
        assert_eq!(
            error(json!({"tool":"text1","points":["1,2"],"text":"x","speed":5})),
            "Invalid text label."
        );
        assert_eq!(
            error(json!({"tool":"text1","points":["1,2"]})),
            "Invalid text label."
        );
        assert_eq!(
            error(json!({"tool":"text1","points":["1,2"],"text":"x","gesture":"lift"})),
            "Invalid text label."
        );
        assert_eq!(
            read(json!({"tool":"text1","points":[],"gesture":"lift"}))
                .unwrap()
                .action,
            Action::Lift
        );
        assert_eq!(
            error(json!({"tool":"bg","points":["1,2"]})),
            "Background marker requires move, down, or lift."
        );
        assert_eq!(
            error(json!({"tool":"bg","points":["1,2"],"gesture":"hold"})),
            "Background marker requires move, down, or lift."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"gesture":"move"})),
            "Explicit move and down are background marker actions."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":[],"gesture":"copy"})),
            "Invalid selection clipboard command."
        );
        assert_eq!(
            error(json!({"tool":"selection","points":["1,2"],"gesture":"cut"})),
            "Invalid selection clipboard command."
        );
        assert_eq!(
            read(json!({"tool":"selection","points":["1,2"],"gesture":"paste"}))
                .unwrap()
                .action,
            Action::Paste
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"color":"a:b"})),
            "Invalid ink color."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"color":""})),
            "Invalid Skydive command argument."
        );
        assert_eq!(
            error(json!({"tool":"text1","points":["1,2"],"text":"a\nb"})),
            "Invalid line break in a Skydive command."
        );
    }

    #[test]
    fn the_parsers_checks() {
        assert_eq!(
            error(json!({"tool":"eraser","points":["1,2"],"color":"red"})),
            "Unexpected ink color."
        );
        assert!(
            error(json!({"tool":"pen","points":["1,2"],"color":"mauve"})).starts_with("Use line")
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"speed":0.5})),
            "Use @1 to @10000 on pens, bg or erase."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"speed":10001})),
            "Use @1 to @10000 on pens, bg or erase."
        );
        // Sizes by tool.
        assert!(read(json!({"tool":"pen4","points":["1,2"],"size":9})).is_ok());
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"size":3})),
            "Invalid 3 size. Use 4...9."
        );
        assert!(read(json!({"tool":"eraser","points":["1,2"],"size":0.5})).is_ok());
        assert!(read(json!({"tool":"eraser","points":["1,2"],"size":0})).is_err());
        assert!(read(json!({"tool":"eraser","points":["1,2"],"size":4097})).is_err());
        assert!(read(json!({"tool":"bg","points":[],"gesture":"down","size":19})).is_err());
        assert!(read(json!({"tool":"text1","points":["1,2"],"text":"a","size":256})).is_ok());
        assert!(read(json!({"tool":"text1","points":["1,2"],"text":"a","size":257})).is_err());
        // Points.
        let outside = "Absolute mouse coordinates must be within the picture. Use + or - in move \
                       for relative offsets.";
        assert_eq!(error(json!({"tool":"pen","points":["1024,2"]})), outside);
        assert_eq!(error(json!({"tool":"pen","points":["1,576"]})), outside);
        assert!(read(json!({"tool":"eraser","points":["1024,576"]})).is_ok());
        assert!(error(json!({"tool":"pen","points":["1,2,3"]})).starts_with("Use moveX,Y"));
        assert!(error(json!({"tool":"pen","points":["+,2"]})).starts_with("Use moveX,Y"));
        assert!(error(json!({"tool":"pen","points":["1..2,2"]})).starts_with("Use moveX,Y"));
        // Gesture shapes.
        assert_eq!(
            error(json!({"tool":"bg","points":["1,2"],"gesture":"lift"})),
            "Use bg up without arguments."
        );
        assert_eq!(
            error(json!({"tool":"bg","points":["1,2"],"gesture":"move","size":40})),
            "Use bg move [@SPEED] X,Y. Set color and width with bg down."
        );
        assert_eq!(
            error(json!({"tool":"bg","points":["1,2"],"gesture":"down"})),
            "Position bg with move before down."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2","3,4"],"gesture":"lift"})),
            "Use up or up X,Y."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":["1,2"],"gesture":"lift","color":"red"})),
            "Use up or up X,Y."
        );
        assert_eq!(
            error(json!({"tool":"pen","points":[]})),
            "Supply at least one drawing point."
        );
        assert_eq!(
            error(json!({"tool":"marker","points":["1,2"]})),
            "Unknown ink tool."
        );
        assert!(read(json!({"tool":"pen","points":"1,2"})).is_err());
    }

    #[test]
    fn a_preview_may_lack_its_text_and_points() {
        let begun = json!({"type":"computer.ink","tool":"text1","points":["958,402"],
            "color":"red","size":15.0,"text":""});
        assert!(decode(&begun, PICTURE, false).is_err());
        assert_eq!(decode(&begun, PICTURE, true).unwrap().text, None);
        assert!(decode(&json!({"tool":"pen","points":[]}), PICTURE, true).is_ok());
    }
}
