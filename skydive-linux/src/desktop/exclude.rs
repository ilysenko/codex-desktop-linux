//! Skydive's own surfaces out of the model's picture, as macOS keeps them,
//! where the desktop lets a client ask for that.
//!
//! - KWin (Plasma 6.6 and later): a KWin script, loaded over D-Bus, sets
//!   `excludeFromCapture` on every window of this process, layer-shell
//!   surfaces included (KWin's own window rule does not reach those).
//! - niri from its next release: the user's layer rule
//!   `block-out-from "screencast" kind="hide"` for `namespace="^skydive-"`
//!   (the README has it); the helper cannot ask for it.
//! - GNOME (mutter!5466 is open), sway, Hyprland (black boxes only) and
//!   COSMIC have nothing: the surfaces stay in the picture, the model is
//!   told so, and the hands keep its clicks off them.

use anyhow::{Context as _, Result, bail};
use ashpd::zbus;

use super::Bus;
use crate::config;

const KWIN: &str = "org.kde.KWin";
const PLUGIN: &str = "skydive-hide-from-capture";

/// The script: this process's windows, now and to come.
fn script(pid: u32) -> String {
    format!(
        "function hide(window) {{\n    \
             if (window.pid == {pid}) window.excludeFromCapture = true;\n\
         }}\n\
         workspace.windowList().forEach(hide);\n\
         workspace.windowAdded.connect(hide);\n"
    )
}

/// Ask the desktop to leave this process's surfaces out of every capture.
/// True when it does.
pub async fn hide_from_capture(bus: &Bus) -> Result<bool> {
    let connection = bus.connection();
    let names = zbus::fdo::DBusProxy::new(connection).await?;
    if !names.name_has_owner(KWIN.try_into()?).await? {
        return Ok(false);
    }
    let path = config::runtime_dir().join(format!("{PLUGIN}.js"));
    std::fs::create_dir_all(config::runtime_dir())?;
    std::fs::write(&path, script(std::process::id()))
        .with_context(|| format!("writing {}", path.display()))?;
    let scripting =
        zbus::Proxy::new(connection, KWIN, "/Scripting", "org.kde.kwin.Scripting").await?;
    // An earlier helper's script names an earlier process.
    let loaded: bool = scripting.call("isScriptLoaded", &(PLUGIN,)).await?;
    if loaded {
        let _: bool = scripting.call("unloadScript", &(PLUGIN,)).await?;
    }
    let Some(path) = path.to_str() else {
        bail!("the runtime directory is not UTF-8");
    };
    let id: i32 = scripting
        .call("loadScript", &(path, PLUGIN))
        .await
        .context("KWin did not load the script")?;
    if id < 0 {
        bail!("KWin refused the script");
    }
    let script = zbus::Proxy::new(
        connection,
        KWIN,
        format!("/Scripting/Script{id}"),
        "org.kde.kwin.Script",
    )
    .await?;
    let () = script
        .call("run", &())
        .await
        .context("running the script")?;
    Ok(true)
}
