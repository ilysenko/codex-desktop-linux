//! The ink tools and what each keeps between commands.

/// macOS's ink tools: seven separate pens, the background marker, the
/// eraser, the lasso and the label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// `pen`, `pen2` … `pen7`: 1 to 7.
    Pen(u8),
    Bg,
    Eraser,
    Selection,
    Text1,
}

/// Pens and the eraser draw `speed` picture pixels a second times this
/// (macOS's `skydive.rasterSpeedMultiplier` default).
pub const SPEED_MULTIPLIER: f64 = 4.0;

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Pen(1),
        Tool::Pen(2),
        Tool::Pen(3),
        Tool::Pen(4),
        Tool::Pen(5),
        Tool::Pen(6),
        Tool::Pen(7),
        Tool::Bg,
        Tool::Eraser,
        Tool::Selection,
        Tool::Text1,
    ];

    pub fn named(name: &str) -> Option<Tool> {
        Some(match name {
            "pen" => Tool::Pen(1),
            "pen2" => Tool::Pen(2),
            "pen3" => Tool::Pen(3),
            "pen4" => Tool::Pen(4),
            "pen5" => Tool::Pen(5),
            "pen6" => Tool::Pen(6),
            "pen7" => Tool::Pen(7),
            "bg" => Tool::Bg,
            "eraser" => Tool::Eraser,
            "selection" => Tool::Selection,
            "text1" => Tool::Text1,
            _ => return None,
        })
    }

    /// The tool's word in macOS's ink language (the eraser is `erase`).
    pub fn word(self) -> String {
        match self {
            Tool::Pen(1) => "pen".into(),
            Tool::Pen(n) => format!("pen{n}"),
            Tool::Bg => "bg".into(),
            Tool::Eraser => "erase".into(),
            Tool::Selection => "selection".into(),
            Tool::Text1 => "text1".into(),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Tool::Pen(n) => (n.clamp(1, 7) - 1) as usize,
            Tool::Bg => 7,
            Tool::Eraser => 8,
            Tool::Selection => 9,
            Tool::Text1 => 10,
        }
    }

    /// The sizes the tool takes, picture pixels: `(least, most)`; the
    /// eraser's least is exclusive (any size above 0). The lasso takes
    /// none.
    pub fn sizes(self) -> Option<(f64, f64)> {
        match self {
            Tool::Pen(_) => Some((4.0, 9.0)),
            Tool::Eraser => Some((0.0, 4096.0)),
            Tool::Bg => Some((20.0, 1000.0)),
            Tool::Text1 => Some((1.0, 256.0)),
            Tool::Selection => None,
        }
    }

    pub fn default_size(self) -> f64 {
        match self {
            Tool::Pen(_) | Tool::Selection => 8.36,
            Tool::Eraser | Tool::Bg => 30.0,
            Tool::Text1 => 18.0,
        }
    }

    /// Picture pixels a second, before the multiplier.
    pub fn default_speed(self) -> f64 {
        match self {
            Tool::Selection => 1440.0,
            _ => 480.0,
        }
    }

    /// The accent for the pens, the eraser and the lasso; none for the
    /// marker and labels (they fall back to their own).
    pub fn default_color(self) -> Option<u32> {
        match self {
            Tool::Bg | Tool::Text1 => None,
            _ => Some(super::color::ACCENT),
        }
    }
}

/// What a tool has down between commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A pen or the eraser held down (`hold`): its next command goes on
    /// from where it is.
    Pen,
    /// A label still being written: its mark.
    Label(u64),
    /// A lasso not yet closed.
    Lasso,
}

/// What a tool keeps between commands (macOS's `ToolState`).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolState {
    /// The last point, as a share of the picture's width and height.
    pub position: Option<(f64, f64)>,
    pub color: Option<u32>,
    /// Picture pixels.
    pub size: f64,
    /// Picture pixels a second, before the multiplier.
    pub speed: f64,
    pub held: Option<Held>,
    /// The background marker is down (between `bg down` and `bg lift`).
    pub lowered: bool,
}

impl ToolState {
    pub fn new(tool: Tool) -> Self {
        Self {
            position: None,
            color: tool.default_color(),
            size: tool.default_size(),
            speed: tool.default_speed(),
            held: None,
            lowered: false,
        }
    }

    /// Down in any way: a held pen, label or lasso, or a lowered marker.
    pub fn down(&self) -> bool {
        self.held.is_some() || self.lowered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine keeps one state per tool at its index: two tools on one
    /// slot would share colour, place and pen-down. Every wire name is a
    /// tool of its own.
    #[test]
    fn every_tool_has_a_slot_of_its_own() {
        for (index, tool) in Tool::ALL.iter().enumerate() {
            assert_eq!(tool.index(), index, "{tool:?}");
        }
        let names = [
            "pen",
            "pen2",
            "pen3",
            "pen4",
            "pen5",
            "pen6",
            "pen7",
            "bg",
            "eraser",
            "selection",
            "text1",
        ];
        let tools: Vec<Tool> = names.iter().filter_map(|name| Tool::named(name)).collect();
        assert_eq!(tools, Tool::ALL);
    }
}
