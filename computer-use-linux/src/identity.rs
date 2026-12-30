pub const DEFAULT_GNOME_EXTENSION_UUID: &str = "codex-window-control@openai.com";
pub const DEFAULT_DBUS_SERVICE: &str = "com.openai.Codex.WindowControl";
pub const DEFAULT_DBUS_OBJECT_PATH: &str = "/com/openai/Codex/WindowControl";
/// The extension serves its whole interface only to callers whose executable
/// file name starts with this: codex-computer-use-linux,
/// codex-computer-use-indicator and codex-computer-use-cosmic. A bundle that
/// renames its binaries sets its own prefix. The recorder of Record & Replay
/// and Chronicle may call the RECORDER_METHODS of extension.js.
pub const DEFAULT_CALLER_EXECUTABLE_PREFIX: &str = "codex-computer-use-";

pub const GNOME_EXTENSION_UUID: &str = match option_env!("CUL_GNOME_EXTENSION_UUID") {
    Some(value) => value,
    None => DEFAULT_GNOME_EXTENSION_UUID,
};

pub const DBUS_SERVICE: &str = match option_env!("CUL_DBUS_SERVICE") {
    Some(value) => value,
    None => DEFAULT_DBUS_SERVICE,
};

pub const DBUS_OBJECT_PATH: &str = match option_env!("CUL_DBUS_OBJECT_PATH") {
    Some(value) => value,
    None => DEFAULT_DBUS_OBJECT_PATH,
};

pub const CALLER_EXECUTABLE_PREFIX: &str = match option_env!("CUL_CALLER_EXECUTABLE_PREFIX") {
    Some(value) => value,
    None => DEFAULT_CALLER_EXECUTABLE_PREFIX,
};
