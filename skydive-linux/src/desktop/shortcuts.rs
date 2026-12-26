//! Skydive's own global shortcuts, through the GlobalShortcuts portal where
//! the desktop has one (KDE Plasma, GNOME 48 and later, Hyprland; niri
//! through xdg-desktop-portal-gnome from its next release). Ctrl+Alt+Space
//! opens Skydive (macOS's Ctrl+Space is the input method's on Linux),
//! Ctrl+Shift+Period stops it, as on macOS. Pause and Continue are Linux's
//! (`crate::takeover`): Ctrl+Shift+Comma pauses or resumes,
//! Ctrl+Shift+Slash lets the model go on now (a review, or the countdown
//! after the user took the desktop). A press is seat input the takeover
//! would otherwise take for the user's: the core excuses it. The desktop asks the user once
//! and keeps them; the user may pick other keys there, or from the settings
//! page where the portal has ConfigureShortcuts (version 2). A desktop
//! without the portal (sway and other wlroots desktops, niri 26.04) binds
//! the CLI instead: `codex-skydive-linux toggle`, `stop`, `pause` and
//! `continue`.

use anyhow::{Context as _, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use super::Bus;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Open Skydive, or hide it.
    Open,
    Stop,
    /// Pause the model, or resume it.
    Pause,
    /// Let a review go on now (macOS: Tab), or give the model back what
    /// the user took.
    Continue,
}

impl Shortcut {
    const ALL: [Shortcut; 4] = [
        Shortcut::Open,
        Shortcut::Stop,
        Shortcut::Pause,
        Shortcut::Continue,
    ];

    fn id(self) -> &'static str {
        match self {
            Shortcut::Open => "open",
            Shortcut::Stop => "stop",
            Shortcut::Pause => "pause",
            Shortcut::Continue => "continue",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Shortcut::Open => "Open or hide Skydive",
            Shortcut::Stop => "Stop Skydive’s task",
            Shortcut::Pause => "Pause Skydive, or resume it",
            Shortcut::Continue => "Let Skydive go on now, without waiting",
        }
    }

    /// In the shortcuts specification's words: the row of Comma, Period
    /// and Slash for pause, stop and continue. Open is Ctrl+Alt+Space, not
    /// macOS's Ctrl+Space, which Linux input methods (fcitx5, IBus) and
    /// editors' completion already take. (macOS continues a review with
    /// Tab, taken only while it counts down, which a desktop's shortcuts
    /// cannot do.)
    fn preferred(self) -> Option<&'static str> {
        Some(match self {
            Shortcut::Open => "CTRL+ALT+space",
            Shortcut::Stop => "CTRL+SHIFT+period",
            Shortcut::Pause => "CTRL+SHIFT+comma",
            Shortcut::Continue => "CTRL+SHIFT+slash",
        })
    }

    fn named(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shortcut| shortcut.id() == id)
    }
}

/// The shortcuts the desktop bound, each with its keys as the desktop
/// describes them (empty: bound to nothing yet).
pub type Bound = Vec<(Shortcut, String)>;

/// What the desktop does with Skydive's shortcuts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Desk {
    /// No GlobalShortcuts portal (or not asked yet): the CLI is bound in
    /// the desktop's own settings.
    #[default]
    Absent,
    /// The portal bound them. `configurable`: it has ConfigureShortcuts
    /// (version 2), where the user changes them in the desktop's dialog.
    Portal { configurable: bool, bound: Bound },
}

impl Desk {
    /// The keys a shortcut is bound to, in the desktop's words.
    pub fn keys(&self, shortcut: Shortcut) -> Option<&str> {
        match self {
            Desk::Absent => None,
            Desk::Portal { bound, .. } => bound
                .iter()
                .find(|(bound, keys)| *bound == shortcut && !keys.is_empty())
                .map(|(_, keys)| keys.as_str()),
        }
    }
}

/// Bind Skydive's shortcuts, then pass on every press for as long as the
/// returned future runs. `told` hears what the desktop agreed to, again
/// whenever the user changes it there; a message on `configure` opens the
/// desktop's dialog for them (portal version 2).
pub async fn serve(
    bus: Bus,
    mut configure: tokio::sync::mpsc::UnboundedReceiver<()>,
    told: impl Fn(Desk) + 'static,
    pressed: impl Fn(Shortcut) + 'static,
) -> Result<()> {
    let portal = GlobalShortcuts::with_connection(bus.connection().clone())
        .await
        .context("the desktop has no GlobalShortcuts portal")?;
    let configurable = portal.version() >= 2;
    let session = portal
        .create_session(Default::default())
        .await
        .context("GlobalShortcuts: CreateSession")?;
    let wanted: Vec<NewShortcut> = Shortcut::ALL
        .into_iter()
        .map(|shortcut| {
            NewShortcut::new(shortcut.id(), shortcut.description())
                .preferred_trigger(shortcut.preferred())
        })
        .collect();
    let response = portal
        .bind_shortcuts(&session, &wanted, None, Default::default())
        .await
        .context("GlobalShortcuts: BindShortcuts")?
        .response()
        .context("the shortcuts were not bound")?;
    let desk = |shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut]| Desk::Portal {
        configurable,
        bound: shortcuts
            .iter()
            .filter_map(|shortcut| {
                Some((
                    Shortcut::named(shortcut.id())?,
                    shortcut.trigger_description().to_string(),
                ))
            })
            .collect(),
    };
    told(desk(response.shortcuts()));

    // The portal signals this connection only, and it has this one
    // session; the session lives as long as this future.
    let mut activated = portal.receive_activated().await?;
    let mut changed = portal.receive_shortcuts_changed().await?;
    loop {
        tokio::select! {
            Some(press) = activated.next() => {
                if let Some(shortcut) = Shortcut::named(press.shortcut_id()) {
                    pressed(shortcut);
                }
            }
            Some(change) = changed.next() => told(desk(change.shortcuts())),
            Some(()) = configure.recv() => {
                if configurable
                    && let Err(err) = portal
                        .configure_shortcuts(&session, None, Default::default())
                        .await
                {
                    eprintln!("skydive: GlobalShortcuts: ConfigureShortcuts: {err}");
                }
            }
            else => return Ok(()),
        }
    }
}

impl Shortcut {
    /// The settings page's control id.
    pub fn control(self) -> &'static str {
        match self {
            Shortcut::Open => "launcherShortcut",
            Shortcut::Stop => "stopShortcut",
            Shortcut::Pause => "pauseShortcut",
            Shortcut::Continue => "continueShortcut",
        }
    }

    pub fn label(self) -> &'static str {
        self.description()
    }

    /// The CLI command a desktop without the portal binds.
    pub fn command(self) -> &'static str {
        match self {
            Shortcut::Open => "codex-skydive-linux toggle",
            Shortcut::Stop => "codex-skydive-linux stop",
            Shortcut::Pause => "codex-skydive-linux pause",
            Shortcut::Continue => "codex-skydive-linux continue",
        }
    }

    /// What macOS binds, in words; Pause is Linux's own.
    pub fn macos(self) -> Option<&'static str> {
        match self {
            Shortcut::Open => Some("Control Space"),
            Shortcut::Stop => Some("Control Shift Period"),
            Shortcut::Pause => None,
            Shortcut::Continue => Some("Tab during a review"),
        }
    }

    pub fn all() -> [Shortcut; 4] {
        Self::ALL
    }

    pub fn of_control(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|shortcut| shortcut.control() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_and_settings_name_the_shortcuts_back_and_unbound_keys_are_none() {
        for shortcut in Shortcut::ALL {
            assert_eq!(Shortcut::named(shortcut.id()), Some(shortcut));
            assert_eq!(Shortcut::of_control(shortcut.control()), Some(shortcut));
        }
        let desk = Desk::Portal {
            configurable: true,
            bound: vec![
                (Shortcut::Open, "Ctrl+Space".to_string()),
                (Shortcut::Continue, String::new()),
            ],
        };
        assert_eq!(desk.keys(Shortcut::Open), Some("Ctrl+Space"));
        assert_eq!(desk.keys(Shortcut::Continue), None);
        assert_eq!(Desk::Absent.keys(Shortcut::Open), None);
    }
}
