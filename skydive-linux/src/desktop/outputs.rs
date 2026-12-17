//! The compositor's outputs, and the one a session shares.
//!
//! Which monitor the portal shared is answered once per session, here, and
//! the answer is the only description of that monitor anywhere: the input
//! backends, the surfaces and the click guard all work from it.

pub use wayland_client::protocol::wl_output::Transform;

use super::portal::Stream;

/// A rectangle: of the compositor's logical space, or of the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    pub fn scaled(&self, by: f64) -> Rect {
        Rect {
            x: self.x * by,
            y: self.y * by,
            width: self.width * by,
            height: self.height * by,
        }
    }
}

/// One output of the compositor, as `wl_output` and `xdg_output` describe
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// The connector name; None from a compositor older than `wl_output` 4.
    pub name: Option<String>,
    /// Its place in the compositor's logical space.
    pub logical: Rect,
    pub transform: Transform,
}

/// The output a session shares.
#[derive(Clone, Debug, PartialEq)]
pub struct SharedOutput {
    pub name: Option<String>,
    pub logical: Rect,
    pub transform: Transform,
    /// The portal's name for the stream; a libei region carries the same.
    pub mapping_id: Option<String>,
}

/// The output behind a portal stream: the one the stream names, else the one
/// at the stream's place with its size, else the only one there is. Anything
/// less certain is no answer.
pub fn shared_output(stream: &Stream, outputs: &[Output]) -> Option<SharedOutput> {
    let named = stream.mapping_id.as_ref().and_then(|id| {
        outputs
            .iter()
            .find(|output| output.name.as_ref() == Some(id))
    });
    // A fractional scale leaves the logical size between pixels, and the
    // portal's number and the output's own are two roundings of it: niri
    // cuts the one off and rounds the other. A pixel apart is the same size.
    let same = |ours: f64, theirs: u32| (ours - theirs as f64).abs() <= 1.0;
    let placed = || {
        let (x, y) = stream.position?;
        let (width, height) = stream.size;
        outputs.iter().find(|output| {
            let logical = &output.logical;
            (logical.x, logical.y) == (x as f64, y as f64)
                && same(logical.width, width)
                && same(logical.height, height)
        })
    };
    let only = || match outputs {
        [output] => Some(output),
        _ => None,
    };
    let output = named.or_else(placed).or_else(only)?;
    Some(SharedOutput {
        name: output.name.clone(),
        logical: output.logical,
        transform: output.transform,
        mapping_id: stream.mapping_id.clone(),
    })
}

/// Whether a transform swaps width and height.
pub fn turns(transform: Transform) -> bool {
    matches!(
        transform,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    )
}

/// A point of the picture, as fractions of its width and height, in the
/// output's own untransformed space. Compositors take the absolute motion
/// of a pointer bound to an output there, the way they take a touchscreen's,
/// and apply the output's transform themselves (wlroots `wlr_cursor`, niri
/// `compute_absolute_location`).
pub fn to_panel(transform: Transform, (u, v): (f64, f64)) -> (f64, f64) {
    match transform {
        Transform::_90 => (v, 1.0 - u),
        Transform::_180 => (1.0 - u, 1.0 - v),
        Transform::_270 => (1.0 - v, u),
        Transform::Flipped => (1.0 - u, v),
        Transform::Flipped90 => (v, u),
        Transform::Flipped180 => (u, 1.0 - v),
        Transform::Flipped270 => (1.0 - v, 1.0 - u),
        _ => (u, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, x: f64, y: f64, width: f64, height: f64) -> Output {
        Output {
            name: Some(name.into()),
            logical: Rect {
                x,
                y,
                width,
                height,
            },
            transform: Transform::Normal,
        }
    }

    fn stream(mapping_id: Option<&str>, position: Option<(i32, i32)>, size: (u32, u32)) -> Stream {
        Stream {
            node: 1,
            size,
            position,
            mapping_id: mapping_id.map(str::to_string),
            cursor_metadata: false,
        }
    }

    #[test]
    fn the_shared_output_is_named_or_placed_or_the_only_one() {
        let outputs = [
            output("DP-1", 0.0, 0.0, 2560.0, 1440.0),
            output("DP-2", 2560.0, 0.0, 2560.0, 1440.0),
            output("HDMI-A-1", 5120.0, 0.0, 1920.0, 1080.0),
        ];
        let found = |stream: &Stream, outputs: &[Output]| {
            shared_output(stream, outputs).and_then(|shared| shared.name)
        };
        // KWin and COSMIC name the output.
        assert_eq!(
            found(&stream(Some("DP-2"), None, (2560, 1440)), &outputs).as_deref(),
            Some("DP-2")
        );
        // niri and Mutter give the place; Mutter's mapping id is its own.
        assert_eq!(
            found(
                &stream(Some("stream-7"), Some((2560, 0)), (2560, 1440)),
                &outputs
            )
            .as_deref(),
            Some("DP-2")
        );
        // The right place with another size is another monitor layout.
        assert_eq!(
            found(&stream(None, Some((2560, 0)), (1920, 1080)), &outputs),
            None
        );
        assert_eq!(
            found(&stream(None, Some((2560, 0)), (2558, 1440)), &outputs),
            None
        );
        // A size alone does not tell two monitors apart, and is not asked to.
        assert_eq!(found(&stream(None, None, (1920, 1080)), &outputs), None);
        assert_eq!(
            found(&stream(None, None, (1280, 720)), &outputs[..1]).as_deref(),
            Some("DP-1")
        );
        assert_eq!(found(&stream(None, None, (1280, 720)), &[]), None);
    }

    #[test]
    fn the_shared_output_is_found_at_a_fractional_scale_and_turned() {
        // A desk: a monitor turned a quarter at the origin, and a 3840x2160
        // one at scale 1.5 beside it and lower.
        let turned = Output {
            transform: Transform::_90,
            ..output("DP-2", 0.0, 0.0, 1080.0, 1920.0)
        };
        let outputs = [turned, output("DP-3", 1080.0, 350.0, 2560.0, 1440.0)];
        // niri: the place and the logical size, no name.
        let shared = shared_output(&stream(None, Some((1080, 350)), (2560, 1440)), &outputs);
        assert_eq!(shared.unwrap().name.as_deref(), Some("DP-3"));
        // Mutter: the place, and a mapping id of its own that a libei
        // region carries too; it stays with the output found.
        let shared = shared_output(
            &stream(Some("stream-3"), Some((1080, 350)), (2560, 1440)),
            &outputs,
        )
        .unwrap();
        assert_eq!(
            (shared.name.as_deref(), shared.mapping_id.as_deref()),
            (Some("DP-3"), Some("stream-3"))
        );
        let shared = shared_output(&stream(None, Some((0, 0)), (1080, 1920)), &outputs).unwrap();
        assert_eq!(
            (shared.name.as_deref(), shared.transform),
            (Some("DP-2"), Transform::_90)
        );
        // 1920x1200 at 1.75 is 1097.14x685.71: xdg-output says 1097x686,
        // niri's portal 1097x685.
        let outputs = [
            output("DP-1", 0.0, 0.0, 1097.0, 686.0),
            output("DP-2", 1097.0, 0.0, 1097.0, 686.0),
        ];
        let shared = shared_output(&stream(None, Some((1097, 0)), (1097, 685)), &outputs);
        assert_eq!(shared.unwrap().name.as_deref(), Some("DP-2"));
    }

    /// How niri (smithay's `Transform::transform_point_in`, from
    /// `compute_absolute_location`) and wlroots place an absolute motion
    /// given in the output's untransformed space, as fractions of the
    /// picture: the inverse `to_panel` must undo.
    fn compositor_places(transform: Transform, (x, y): (f64, f64)) -> (f64, f64) {
        match transform {
            Transform::_90 => (1.0 - y, x),
            Transform::_180 => (1.0 - x, 1.0 - y),
            Transform::_270 => (y, 1.0 - x),
            Transform::Flipped => (1.0 - x, y),
            Transform::Flipped90 => (y, x),
            Transform::Flipped180 => (x, 1.0 - y),
            Transform::Flipped270 => (1.0 - y, 1.0 - x),
            _ => (x, y),
        }
    }

    #[test]
    fn a_turned_output_takes_the_pointer_where_the_compositor_turns_it_back() {
        // The top left of the picture, on a panel turned a quarter: its
        // bottom left corner.
        assert_eq!(to_panel(Transform::_90, (0.0, 0.0)), (0.0, 1.0));
        // A point off every axis of symmetry, so a swapped or mirrored arm
        // shows.
        let point = (0.2, 0.7);
        for transform in [
            Transform::Normal,
            Transform::_90,
            Transform::_180,
            Transform::_270,
            Transform::Flipped,
            Transform::Flipped90,
            Transform::Flipped180,
            Transform::Flipped270,
        ] {
            let (x, y) = compositor_places(transform, to_panel(transform, point));
            assert!(
                (x - point.0).abs() < 1e-12 && (y - point.1).abs() < 1e-12,
                "{transform:?}: {:?}",
                (x, y)
            );
        }
        assert!(turns(Transform::_90) && turns(Transform::Flipped270));
        assert!(!turns(Transform::_180) && !turns(Transform::Flipped));
    }
}
