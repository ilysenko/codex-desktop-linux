// SPDX-License-Identifier: MIT
//! The Codex GNOME Shell extension serves its WindowControl interface only to
//! codex-computer-use executables (standalone computer-use-linux #558), and
//! ListWindows and CaptureScreenshot also to the recorder of Record & Replay
//! and Chronicle.
//!
//! gjs runs the extension's D-Bus section, caller check included, on a
//! private D-Bus daemon (scripts/gnome_extension_caller_fixture.js). The
//! fixture owns org.gnome.Shell too, so the server's owner check passes.
//! Nothing reaches the desktop session running the tests.
use std::{
    env, fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::{Duration, Instant},
};

#[path = "../src/test_sockets.rs"]
#[allow(dead_code)]
mod test_sockets;

const BINARY: &str = env!("CARGO_BIN_EXE_codex-computer-use-linux");
const EXTENSION_JS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/gnome-shell-extension/extension.js"
);
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/scripts/gnome_extension_caller_fixture.js"
);
// The default build identity. A build with CUL_* identity overrides skips
// the test (see src/identity.rs).
const IDENTITY_OVERRIDES: [Option<&str>; 4] = [
    option_env!("CUL_GNOME_EXTENSION_UUID"),
    option_env!("CUL_DBUS_SERVICE"),
    option_env!("CUL_DBUS_OBJECT_PATH"),
    option_env!("CUL_CALLER_EXECUTABLE_PREFIX"),
];
const SERVICE: &str = "com.openai.Codex.WindowControl";
const OBJECT_PATH: &str = "/com/openai/Codex/WindowControl";
/// Every method of the interface, with arguments.
const CALLS: [(&str, &[&str]); 9] = [
    ("ListWindows", &[]),
    ("ActivateWindow", &["1"]),
    ("CaptureScreenshot", &["/nonexistent/capture.png"]),
    ("MoveWindow", &["1", "0", "0"]),
    ("ResizeWindow", &["1", "10", "10"]),
    ("ShowIndicator", &[r#"{"tool":"click"}"#, "0"]),
    ("HideIndicator", &[]),
    ("GetIndicatorState", &[]),
    ("GetMonitorLayout", &[]),
];
/// The names the Record & Replay and Chronicle plugins run
/// record-replay-linux under, and the methods it needs.
const RECORDERS: [&str; 2] = ["SkyLinuxComputerUseClient", "codex-record-replay-linux"];
const RECORDER_METHODS: [&str; 2] = ["ListWindows", "CaptureScreenshot"];

fn program(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn gdbus_call(gdbus: &Path, bus: &str, method: &str, args: &[&str]) -> Output {
    std::process::Command::new(gdbus)
        .args([
            "call",
            "--session",
            "--dest",
            SERVICE,
            "--object-path",
            OBJECT_PATH,
        ])
        .arg("--method")
        .arg(format!("{SERVICE}.{method}"))
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

async fn wait_for_names(bus: &str) {
    let connection = zbus::connection::Builder::address(bus)
        .unwrap()
        .build()
        .await
        .unwrap();
    let dbus = zbus::fdo::DBusProxy::new(&connection).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    for name in ["org.gnome.Shell", SERVICE] {
        while !dbus.name_has_owner(name.try_into().unwrap()).await.unwrap() {
            assert!(
                Instant::now() < deadline,
                "the gjs fixture never owned {name}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn a_failed_caller_check_is_answered() {
    if IDENTITY_OVERRIDES.iter().any(Option::is_some) {
        eprintln!("skipped: the fixture serves the default extension identity only");
        return;
    }
    let (Some(gjs), Some(gdbus)) = (program("gjs"), program("gdbus")) else {
        eprintln!("skipped: needs gjs and gdbus");
        return;
    };
    let bus = test_sockets::PrivateBus::start("cul-check-bus");
    let address = bus.address().to_string();
    let mut fixture = tokio::process::Command::new(gjs)
        .arg("-m")
        .args([FIXTURE, EXTENSION_JS, "failing-check"])
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for_names(&address).await;
    let asked = Instant::now();
    let output = gdbus_call(&gdbus, &address, "ListWindows", &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && stderr.contains("org.freedesktop.DBus.Error.Failed")
            && stderr.contains("could not check the caller"),
        "{stderr}"
    );
    assert!(asked.elapsed() < Duration::from_secs(10));
    fixture.kill().await.unwrap();
}

#[tokio::test]
async fn window_control_serves_only_codex_computer_use_callers() {
    if IDENTITY_OVERRIDES.iter().any(Option::is_some) {
        eprintln!("skipped: the fixture serves the default extension identity only");
        return;
    }
    let (Some(gjs), Some(gdbus)) = (program("gjs"), program("gdbus")) else {
        eprintln!("skipped: needs gjs and gdbus");
        return;
    };
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("caller-check-{}", getrandom::u64().unwrap()));
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for dir in ["home", "config", "data", "cache", "state", "runtime"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::set_permissions(root.join("runtime"), fs::Permissions::from_mode(0o700)).unwrap();
    // gdbus under a name the extension accepts. A copy, since the extension
    // reads /proc/PID/exe, which resolves symlinks.
    let renamed = root.join("codex-computer-use-linux");
    fs::copy(&gdbus, &renamed).unwrap();
    // The standalone executable name is refused: this build's extension
    // serves only the codex-computer-use- prefix.
    let standalone = root.join("computer-use-linux-indicator");
    fs::copy(&gdbus, &standalone).unwrap();
    let recorders = RECORDERS.map(|name| root.join(name));
    // The recorder names are exact: a longer name is refused.
    let lookalike = root.join("SkyLinuxComputerUseClient-other");
    for copy in recorders.iter().chain([&lookalike]) {
        fs::copy(&gdbus, copy).unwrap();
    }
    // The server finds gdbus on PATH, so a probe that goes through gdbus
    // is refused.
    symlink(&gdbus, bin.join("gdbus")).unwrap();

    let bus = test_sockets::PrivateBus::start("cul-caller-bus");
    let address = bus.address().to_string();
    let mut fixture = tokio::process::Command::new(gjs)
        .arg("-m")
        .arg(FIXTURE)
        .arg(EXTENSION_JS)
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for_names(&address).await;

    let refused = [gdbus.as_path(), standalone.as_path(), lookalike.as_path()];
    for caller in refused
        .into_iter()
        .chain(recorders.iter().map(PathBuf::as_path))
    {
        let recorder = recorders.iter().any(|path| path == caller);
        for (method, args) in CALLS {
            if recorder && RECORDER_METHODS.contains(&method) {
                continue;
            }
            let output = gdbus_call(caller, &address, method, args);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !output.status.success()
                    && stderr.contains("org.freedesktop.DBus.Error.AccessDenied")
                    && stderr.contains("serves only codex-computer-use executables"),
                "{} called {method}: {}{stderr}",
                caller.display(),
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }
    for caller in recorders.iter().chain([&renamed]) {
        for (method, args) in CALLS {
            if *caller != renamed && !RECORDER_METHODS.contains(&method) {
                continue;
            }
            let output = gdbus_call(caller, &address, method, args);
            assert!(
                output.status.success(),
                "{} called {method}: {}",
                caller.display(),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    let dir = |name: &str| root.join(name);
    let output = tokio::process::Command::new(BINARY)
        .arg("doctor")
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", dir("home"))
        .env("XDG_CONFIG_HOME", dir("config"))
        .env("XDG_DATA_HOME", dir("data"))
        .env("XDG_CACHE_HOME", dir("cache"))
        .env("XDG_STATE_HOME", dir("state"))
        .env("XDG_RUNTIME_DIR", dir("runtime"))
        // Every key session discovery fills when it is empty, so nothing is
        // borrowed from the desktop session running the tests.
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .env("DISPLAY", ":4271")
        .env("WAYLAND_DISPLAY", "cul-test-no-wayland")
        .env("XAUTHORITY", dir("no-xauthority"))
        .env("XDG_SESSION_TYPE", "wayland")
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .env("XDG_SESSION_DESKTOP", "gnome")
        .env("DESKTOP_SESSION", "gnome")
        .env("HYPRLAND_INSTANCE_SIGNATURE", "cul-test-no-hyprland")
        .env("NIRI_SOCKET", dir("no-niri"))
        .env("UMBRIEL_SOCKET", dir("no-umbriel"))
        .env("YDOTOOL_SOCKET", dir("no-ydotool"))
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let extension = &report["windowing"]["codex_gnome_shell_extension"];
    assert_eq!(extension["ok"], true, "{extension:#}");
    // The Codex screenshot route reads the interface through Introspect,
    // which GDBus answers itself, outside the caller check.
    let screenshot = &report["windowing"]["codex_gnome_shell_extension_screenshot"];
    assert_eq!(screenshot["ok"], true, "{screenshot:#}");

    fixture.kill().await.unwrap();
    let _ = fs::remove_dir_all(&root);
}
