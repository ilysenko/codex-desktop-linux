//! Who the helper is, where its files are, and its settings.

use std::path::PathBuf;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::desktop::Route;
use crate::desktop::shortcuts::{Desk, Shortcut};

/// Who Skydive is to the desktop: the portal's application ID, the
/// Wayland `app_id`, the X11 `WM_CLASS` and the name of the desktop file
/// the package installs.
pub const APP_ID: &str = "io.github.volandevovan.CodexSkydiveLinux";
/// The name of the helper's own directories; ChatGPT Community reads the
/// settings there.
const DIR_NAME: &str = "codex-skydive-linux";
/// What "Reset Skydive's memory" does.
const RESET_MEMORY: &str =
    "This permanently deletes Skydive's notes, tasks and session history on this computer.";
/// The server's limit for custom instructions.
pub const INSTRUCTIONS_LIMIT: usize = 32_768;

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(fallback))
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(DIR_NAME)
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join(DIR_NAME)
}

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(DIR_NAME)
}

pub fn control_socket() -> PathBuf {
    runtime_dir().join("control.sock")
}

/// The portal's tokens for sharing the same screen again without a dialog:
/// one per route, because a token belongs to the kind of session that
/// earned it. A token is spent by the session it is given to.
pub mod restore {
    use super::*;

    fn path(route: Route) -> PathBuf {
        state_dir().join(format!("restore-token-{}", route.name()))
    }

    pub fn token(route: Route) -> Option<String> {
        std::fs::read_to_string(path(route))
            .ok()
            .map(|token| token.trim().to_string())
            .filter(|token| !token.is_empty())
    }

    /// Keep the token of the session that just started, or forget the spent
    /// one when the desktop gave none.
    pub fn keep(route: Route, token: Option<&str>) {
        match token {
            Some(token) => {
                let path = path(route);
                if let Err(err) =
                    std::fs::create_dir_all(state_dir()).and_then(|()| std::fs::write(&path, token))
                {
                    eprintln!(
                        "skydive: {}: {err}; the desktop will ask for the screen again",
                        path.display()
                    );
                }
            }
            None => forget(route),
        }
    }

    pub fn forget(route: Route) {
        let _ = std::fs::remove_file(path(route));
    }
}

const SPEEDS: [&str; 3] = ["deliberate", "balanced", "fast"];

/// The helper's settings, as `settings.json` keeps them. The page in
/// ChatGPT shows macOS's controls; two developer keys are kept in the file
/// only (see the README's Developer paragraph).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The user's own words for the model. Nothing is written here for them.
    pub instructions: String,
    pub open_with_voice: bool,
    pub mouse_speed: String,
    pub start_with_chatgpt: bool,
    /// Developer: keep a record of each session's messages.
    pub save_task_recordings: bool,
    /// Developer: a panel on the overlay that lists what the model sends
    /// and what came of it.
    pub debug_overlay: bool,
    /// Developer: the takeover mechanism's figures, as `crate::takeover::
    /// Tuning::read` takes them (kept as written).
    pub takeover: Value,
    /// What the desktop does with Skydive's shortcuts (not stored: the
    /// desktop keeps them).
    pub shortcuts: Desk,
}

/// What a change from the settings page asks of the helper.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// A setting has a new value.
    Setting,
    /// Forget which screen was shared.
    ForgetScreenShare,
    /// Open the desktop's dialog for Skydive's shortcuts.
    ConfigureShortcuts,
    /// "Reset Skydive's memory".
    ResetMemory,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            instructions: String::new(),
            open_with_voice: false,
            mouse_speed: "balanced".into(),
            start_with_chatgpt: true,
            save_task_recordings: false,
            debug_overlay: false,
            takeover: Value::Null,
            shortcuts: Desk::Absent,
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let stored: Value = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self::stored(&stored)
    }

    /// The settings `settings.json` holds; a value that is missing or
    /// not one of the control's is the default.
    fn stored(stored: &Value) -> Self {
        let default = Self::default();
        let flag = |key: &str, default: bool| stored[key].as_bool().unwrap_or(default);
        Self {
            instructions: stored["instructions"]
                .as_str()
                .map_or(default.instructions, str::to_string),
            open_with_voice: flag("open_with_voice", default.open_with_voice),
            mouse_speed: stored["mouse_speed"]
                .as_str()
                .filter(|speed| SPEEDS.contains(speed))
                .map_or(default.mouse_speed, str::to_string),
            start_with_chatgpt: flag("start_with_chatgpt", default.start_with_chatgpt),
            save_task_recordings: flag("save_task_recordings", default.save_task_recordings),
            debug_overlay: flag("debug_overlay", default.debug_overlay),
            takeover: stored["takeover"].clone(),
            shortcuts: Desk::Absent,
        }
    }

    pub fn save(&self) -> Result<()> {
        std::fs::create_dir_all(config_dir())?;
        let value = self.to_stored();
        std::fs::write(Self::path(), serde_json::to_string_pretty(&value)? + "\n")?;
        Ok(())
    }

    /// What `settings.json` holds of these settings, developer keys
    /// included.
    fn to_stored(&self) -> Value {
        let mut value = json!({
            "instructions": self.instructions,
            "open_with_voice": self.open_with_voice,
            "mouse_speed": self.mouse_speed,
            "start_with_chatgpt": self.start_with_chatgpt,
            "save_task_recordings": self.save_task_recordings,
            "debug_overlay": self.debug_overlay,
        });
        if !self.takeover.is_null() {
            value["takeover"] = self.takeover.clone();
        }
        value
    }

    /// The figures of the takeover mechanism.
    pub fn tuning(&self) -> crate::takeover::Tuning {
        crate::takeover::Tuning::read(&self.takeover)
    }

    /// How fast the hands move.
    pub fn pace(&self) -> crate::hands::Pace {
        crate::hands::Pace::named(&self.mouse_speed)
    }

    /// A shortcut's control: a button to the desktop's dialog where the
    /// portal has one, the keys and where to change them where it has
    /// none, the CLI command where there is no portal.
    fn shortcut(&self, shortcut: Shortcut) -> Value {
        let keys = self.shortcuts.keys(shortcut).unwrap_or("Not set");
        let (kind, value, hint) = match &self.shortcuts {
            Desk::Portal {
                configurable: true, ..
            } => ("action", keys.to_string(), None),
            Desk::Portal { .. } => (
                "info",
                keys.to_string(),
                Some("Change it in your desktop’s keyboard shortcut settings.".to_string()),
            ),
            Desk::Absent => (
                "info",
                shortcut.command().to_string(),
                Some(match shortcut.macos() {
                    Some(keys) => format!(
                        "Bind this command to a key in your desktop’s settings. Skydive on macOS uses {keys}."
                    ),
                    None => "Bind this command to a key in your desktop’s settings.".to_string(),
                }),
            ),
        };
        let mut control = json!({
            "id": shortcut.control(), "label": shortcut.label(), "kind": kind,
            "value": value, "enabled": true,
        });
        if let Some(hint) = hint {
            control["hint"] = json!(hint);
        }
        control
    }

    /// The settings as the page in ChatGPT renders them: the macOS settings
    /// socket's `sections` of `controls`.
    pub fn sections(&self) -> Value {
        let toggle = |on: bool| if on { "true" } else { "false" };
        let mut skydive: Vec<Value> = Shortcut::all()
            .into_iter()
            .map(|shortcut| self.shortcut(shortcut))
            .collect();
        skydive.extend([
            json!({
                "id": "customInstructions", "label": "Custom instructions", "kind": "text",
                "value": self.instructions, "enabled": true,
                "hint": "Skydive includes these instructions in every session.",
                "maximum": INSTRUCTIONS_LIMIT,
            }),
            json!({
                "id": "mouseSpeed", "label": "Mouse speed", "kind": "choice",
                "value": self.mouse_speed, "enabled": true,
                "choices": [
                    { "value": "deliberate", "label": "Deliberate" },
                    { "value": "balanced", "label": "Balanced" },
                    { "value": "fast", "label": "Fast" },
                ],
            }),
            json!({
                "id": "opensWithVoice", "label": "Open with voice", "kind": "toggle",
                "value": toggle(self.open_with_voice), "enabled": true,
                "hint": "Start listening when Skydive opens.",
            }),
            json!({
                "id": "startWithChatGPT", "label": "Start with ChatGPT", "kind": "toggle",
                "value": toggle(self.start_with_chatgpt), "enabled": true,
                "hint": "Keep Skydive ready in the background while ChatGPT runs.",
            }),
        ]);
        json!([
            { "title": "Skydive", "controls": skydive },
            {
                "title": "Memory",
                "controls": [{
                    "id": "resetMemory", "label": "Reset Skydive's memory", "kind": "action",
                    "value": "Reset", "enabled": true, "isDeleteAction": true,
                    "hint": RESET_MEMORY,
                    "confirm": {
                        "title": "Reset Skydive's memory?",
                        "message": RESET_MEMORY,
                        "button": "Reset",
                    },
                }],
            },
            {
                "title": "Screen sharing",
                "controls": [{
                    "id": "forgetScreenShare", "label": "Screen sharing choice", "kind": "action",
                    "value": "Forget", "enabled": true,
                    "hint": "Ask again which screen to share.",
                }],
            },
        ])
    }

    /// Take one control change from the settings page. Storing it is the
    /// caller's.
    pub fn apply(&mut self, id: &str, value: &str) -> Result<Change> {
        match id {
            "customInstructions" => {
                if value.len() > INSTRUCTIONS_LIMIT {
                    bail!("Custom instructions exceed {INSTRUCTIONS_LIMIT} bytes.");
                }
                self.instructions = value.to_string();
            }
            "opensWithVoice" => self.open_with_voice = value == "true",
            "startWithChatGPT" => self.start_with_chatgpt = value == "true",
            "mouseSpeed" => {
                if !SPEEDS.contains(&value) {
                    bail!("This setting does not accept that value.");
                }
                self.mouse_speed = value.to_string();
            }
            "forgetScreenShare" => return Ok(Change::ForgetScreenShare),
            "resetMemory" => return Ok(Change::ResetMemory),
            _ if Shortcut::of_control(id).is_some() => match self.shortcuts {
                Desk::Portal {
                    configurable: true, ..
                } => return Ok(Change::ConfigureShortcuts),
                _ => bail!("Change this shortcut in your desktop’s settings."),
            },
            _ => bail!("Skydive has no setting called {id}"),
        }
        Ok(Change::Setting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_application_id_is_one_the_portal_takes() {
        assert!(APP_ID.parse::<ashpd::AppID>().is_ok());
    }

    #[test]
    fn settings_reject_unknown_controls_and_long_text() {
        let mut settings = Settings::default();
        assert!(settings.apply("nope", "1").is_err());
        assert!(settings.apply("mouseSpeed", "warp").is_err());
        assert!(settings.apply("launcherShortcut", "").is_err());
        let long = "x".repeat(INSTRUCTIONS_LIMIT + 1);
        assert!(settings.apply("customInstructions", &long).is_err());
        assert_eq!(settings, Settings::default());
    }

    fn ids(sections: &Value, at: usize) -> Vec<String> {
        sections[at]["controls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|control| control["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn the_page_has_macos_controls_and_no_developer_keys() {
        let settings = Settings::default();
        assert!(settings.instructions.is_empty());
        assert!(!settings.save_task_recordings && !settings.debug_overlay);
        let sections = settings.sections();
        assert_eq!(
            ids(&sections, 0),
            [
                "launcherShortcut",
                "stopShortcut",
                "pauseShortcut",
                "continueShortcut",
                "customInstructions",
                "mouseSpeed",
                "opensWithVoice",
                "startWithChatGPT",
            ]
        );
        assert_eq!(sections[1]["title"], "Memory");
        assert_eq!(ids(&sections, 1), ["resetMemory"]);
        assert_eq!(
            sections[1]["controls"][0]["confirm"]["title"],
            "Reset Skydive's memory?"
        );
        assert_eq!(sections[2]["title"], "Screen sharing");
        assert_eq!(ids(&sections, 2), ["forgetScreenShare"]);
        // Without the portal: the CLI command, to bind.
        let open = &sections[0]["controls"][0];
        assert_eq!(open["kind"], "info");
        assert_eq!(open["value"], "codex-skydive-linux toggle");
    }

    #[test]
    fn shortcut_controls_follow_the_portal() {
        let mut settings = Settings {
            shortcuts: Desk::Portal {
                configurable: true,
                bound: vec![(Shortcut::Open, "Ctrl+Space".into())],
            },
            ..Settings::default()
        };
        let sections = settings.sections();
        let controls = &sections[0]["controls"];
        assert_eq!(
            (controls[0]["kind"].as_str(), controls[0]["value"].as_str()),
            (Some("action"), Some("Ctrl+Space"))
        );
        assert_eq!(controls[1]["value"], "Not set");
        assert_eq!(
            settings.apply("stopShortcut", "").unwrap(),
            Change::ConfigureShortcuts
        );
        settings.shortcuts = Desk::Portal {
            configurable: false,
            bound: Vec::new(),
        };
        assert_eq!(settings.sections()[0]["controls"][0]["kind"], "info");
    }

    #[test]
    fn a_change_on_the_page_keeps_the_developer_keys() {
        // The developer keys are written by hand into settings.json; a
        // change of a control rewrites the file and must not drop them.
        let written = json!({"mouse_speed": "warp", "debug_overlay": true,
            "save_task_recordings": true, "takeover": {"hold_ms": 1500}});
        let mut settings = Settings::stored(&written);
        assert_eq!(settings.mouse_speed, "balanced", "an unknown speed");
        assert!(settings.debug_overlay && settings.save_task_recordings);
        assert_eq!(
            settings.tuning().hold,
            std::time::Duration::from_millis(1500)
        );
        settings.apply("mouseSpeed", "deliberate").unwrap();
        let again = Settings::stored(&settings.to_stored());
        assert_eq!(again, settings);
        assert_eq!(again.tuning().hold, std::time::Duration::from_millis(1500));
    }

    #[test]
    fn changes_are_told_apart() {
        let mut settings = Settings::default();
        assert_eq!(
            settings.apply("mouseSpeed", "fast").unwrap(),
            Change::Setting
        );
        assert_eq!(settings.pace(), crate::hands::Pace::Fast);
        assert_eq!(
            settings.apply("opensWithVoice", "true").unwrap(),
            Change::Setting
        );
        assert!(settings.open_with_voice);
        assert_eq!(
            settings.apply("forgetScreenShare", "").unwrap(),
            Change::ForgetScreenShare
        );
        assert_eq!(
            settings.apply("resetMemory", "").unwrap(),
            Change::ResetMemory
        );
    }
}
