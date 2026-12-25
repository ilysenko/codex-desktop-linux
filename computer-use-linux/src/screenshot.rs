use crate::x11_display::{is_native_x11_session, with_x11_display, X11_CAPTURE_TIMEOUT};
use crate::{diagnostics::hydrate_session_bus_env, windowing::backends::gnome};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::StreamExt;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Cursor, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::process::Command;
use zbus::{
    message::{Message, Type as MessageType},
    names::{BusName, OwnedUniqueName, WellKnownName},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    MatchRule, MessageStream, Proxy,
};

const PORTAL_DESKTOP_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_SCREENSHOT_INTERFACE: &str = "org.freedesktop.portal.Screenshot";
const PORTAL_REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
const PORTAL_REQUEST_PATH_NAMESPACE: &str = "/org/freedesktop/portal/desktop/request";
pub(crate) const MAX_SCREENSHOT_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCREENSHOT_SOURCE_PIXELS: u64 = 128 * 1024 * 1024;

pub const DEFAULT_SCREENSHOT_MAX_DIMENSION: u32 = 1920;
pub const DEFAULT_SCREENSHOT_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const ABSOLUTE_SCREENSHOT_MAX_DIMENSION: u32 = 4096;
pub const ABSOLUTE_SCREENSHOT_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_SCREENSHOT_JPEG_QUALITY: u8 = 80;
pub const MIN_SCREENSHOT_JPEG_QUALITY: u8 = 1;
pub const MAX_SCREENSHOT_JPEG_QUALITY: u8 = 95;
const MIN_SCREENSHOT_MAX_BYTES: usize = 1024;

/// `source` of a capture the XDG Screenshot portal returned.
pub(crate) const PORTAL_SOURCE: &str = "xdg-desktop-portal";

#[derive(Debug, Clone)]
pub struct RawScreenshotCapture {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub source: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ScreenshotCapture {
    pub mime_type: String,
    pub data_url: String,
    pub source: String,
    /// Width of the returned image payload.
    pub width: u32,
    /// Height of the returned image payload.
    pub height: u32,
    /// Coordinate-space width before payload downscaling.
    pub coordinate_width: u32,
    /// Coordinate-space height before payload downscaling.
    pub coordinate_height: u32,
    /// Returned pixels per coordinate-space pixel.
    pub scale: f32,
    pub resized: bool,
    pub bytes: usize,
    pub original_bytes: usize,
    pub max_bytes: usize,
    pub format: ScreenshotOutputFormat,
    pub quality: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScreenshotPayloadOptions {
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub max_bytes: Option<usize>,
    pub scale: Option<f32>,
    pub format: Option<ScreenshotOutputFormat>,
    pub quality: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotOutputFormat {
    Png,
    Jpeg,
}

impl ScreenshotOutputFormat {
    fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ResolvedScreenshotPayloadOptions {
    max_width: u32,
    max_height: u32,
    max_bytes: usize,
    scale: f32,
    format: ScreenshotOutputFormat,
    quality: u8,
}

#[derive(Debug)]
struct PortalScreenshotRequest {
    requested_at: SystemTime,
    pictures: Option<PortalPicturesSnapshot>,
}

#[derive(Debug)]
struct PortalPicturesSnapshot {
    path: PathBuf,
    directory: File,
    names: HashSet<std::ffi::OsString>,
}

impl PortalPicturesSnapshot {
    fn new(path: PathBuf) -> std::io::Result<Self> {
        let path = fs::canonicalize(path)?;
        let directory = File::open(&path)?;
        let names = fs::read_dir(&path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<HashSet<_>>>()?;
        Ok(Self {
            path,
            directory,
            names,
        })
    }

    fn contains_new_path(&self, path: &Path) -> bool {
        if path.parent() != Some(self.path.as_path()) {
            return false;
        }
        let same_directory = self
            .directory
            .metadata()
            .ok()
            .zip(fs::metadata(&self.path).ok())
            .is_some_and(|(before, current)| {
                (before.dev(), before.ino()) == (current.dev(), current.ino())
            });
        same_directory
            && path
                .file_name()
                .is_some_and(|name| !self.names.contains(name))
    }
}

#[derive(Debug)]
enum ScreenshotCleanup {
    DeletePath(PathBuf),
    #[cfg(test)]
    Preserve,
    PortalPath {
        path: PathBuf,
        request: PortalScreenshotRequest,
    },
}

struct OwnedScreenshotCleanup {
    strategy: Option<ScreenshotCleanup>,
    portal_file: Option<File>,
}

impl OwnedScreenshotCleanup {
    fn new(strategy: ScreenshotCleanup) -> Self {
        let portal_file = match &strategy {
            ScreenshotCleanup::PortalPath { path, request } => OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .ok()
                .filter(|file| {
                    file.metadata().is_ok_and(|metadata| {
                        if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
                            return false;
                        }
                        if let Some(pictures) = &request.pictures {
                            if path.parent() == Some(pictures.path.as_path()) {
                                return pictures.contains_new_path(path);
                            }
                        }
                        // Unknown locations need proof of creation after the request.
                        // Missing birth times preserve the file.
                        metadata
                            .created()
                            .is_ok_and(|created| created >= request.requested_at)
                    })
                }),
            _ => None,
        };
        Self {
            strategy: Some(strategy),
            portal_file,
        }
    }
}

impl OwnedScreenshotCleanup {
    fn cleanup_now(&mut self) {
        if let Some(strategy) = self.strategy.take() {
            cleanup_screenshot_path(strategy, self.portal_file.take());
        }
    }
}

impl Drop for OwnedScreenshotCleanup {
    fn drop(&mut self) {
        let Some(strategy) = self.strategy.take() else {
            return;
        };
        let portal_file = self.portal_file.take();
        if matches!(strategy, ScreenshotCleanup::PortalPath { .. }) {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                // A queued read can be cancelled on the single-thread runtime.
                // Keep the pinned file alive and unlink on a blocking worker.
                runtime.spawn_blocking(move || cleanup_screenshot_path(strategy, portal_file));
                return;
            }
        }
        cleanup_screenshot_path(strategy, portal_file);
    }
}

fn cleanup_screenshot_path(strategy: ScreenshotCleanup, portal_file: Option<File>) {
    let path = match &strategy {
        ScreenshotCleanup::DeletePath(path) => Some(path),
        ScreenshotCleanup::PortalPath { path, .. } => portal_file.as_ref().and_then(|file| {
            file.metadata()
                .ok()
                .zip(fs::symlink_metadata(path).ok())
                .filter(|(original, current)| {
                    current.file_type().is_file()
                        && (original.dev(), original.ino()) == (current.dev(), current.ino())
                })
                .map(|_| path)
        }),
        #[cfg(test)]
        ScreenshotCleanup::Preserve => None,
    };
    if let Some(path) = path {
        if let Err(error) = fs::remove_file(path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("Failed to remove screenshot capture file: {error}");
            }
        }
    }
}

impl ScreenshotPayloadOptions {
    fn resolve(self) -> ResolvedScreenshotPayloadOptions {
        let max_width = self
            .max_width
            .unwrap_or(DEFAULT_SCREENSHOT_MAX_DIMENSION)
            .clamp(1, ABSOLUTE_SCREENSHOT_MAX_DIMENSION);
        let max_height = self
            .max_height
            .unwrap_or(DEFAULT_SCREENSHOT_MAX_DIMENSION)
            .clamp(1, ABSOLUTE_SCREENSHOT_MAX_DIMENSION);
        let max_bytes = self
            .max_bytes
            .unwrap_or(DEFAULT_SCREENSHOT_MAX_BYTES)
            .clamp(MIN_SCREENSHOT_MAX_BYTES, ABSOLUTE_SCREENSHOT_MAX_BYTES);
        let scale = self
            .scale
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(1.0)
            .min(1.0);
        let format = self.format.unwrap_or(ScreenshotOutputFormat::Png);
        let quality = self
            .quality
            .unwrap_or(DEFAULT_SCREENSHOT_JPEG_QUALITY)
            .clamp(MIN_SCREENSHOT_JPEG_QUALITY, MAX_SCREENSHOT_JPEG_QUALITY);

        ResolvedScreenshotPayloadOptions {
            max_width,
            max_height,
            max_bytes,
            scale,
            format,
            quality,
        }
    }
}

/// Environment variable forcing a single capture backend, skipping the
/// fallback chain. Accepts `gnome-shell`, `gnome-extension`, `portal`, `x11`,
/// `gnome-screenshot`, `dms`, `grim`, or `pixelflux`.
const SCREENSHOT_BACKEND_ENV: &str = "CODEX_COMPUTER_USE_SCREENSHOT_BACKEND";
/// Standalone computer-use-linux name for [`SCREENSHOT_BACKEND_ENV`], read
/// when the Codex name is unset or blank.
const SCREENSHOT_BACKEND_ENV_STANDALONE: &str = "COMPUTER_USE_LINUX_SCREENSHOT_BACKEND";
/// How long grim may take to answer; a hung capture must not block the tool.
const GRIM_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotBackend {
    GnomeShell,
    GnomeExtension,
    Portal,
    X11,
    GnomeScreenshot,
    Dms,
    Grim,
    Pixelflux,
}

impl ScreenshotBackend {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gnome-shell" | "gnome_shell" | "shell" => Some(Self::GnomeShell),
            "gnome-extension" | "gnome_extension" | "extension" => Some(Self::GnomeExtension),
            "portal" | "xdg-portal" | "xdg_portal" => Some(Self::Portal),
            "x11" | "x11-native" | "x11_native" | "xgetimage" => Some(Self::X11),
            "gnome-screenshot" | "gnome_screenshot" => Some(Self::GnomeScreenshot),
            "dms" | "dms-screenshot" | "dms_screenshot" => Some(Self::Dms),
            "grim" => Some(Self::Grim),
            "pixelflux" => Some(Self::Pixelflux),
            _ => None,
        }
    }

    async fn capture(self) -> Result<RawScreenshotCapture> {
        match self {
            Self::GnomeShell => capture_with_gnome_shell().await,
            Self::GnomeExtension => capture_with_gnome_extension().await,
            Self::Portal => capture_with_portal().await,
            Self::X11 => capture_with_x11().await,
            Self::GnomeScreenshot => capture_with_gnome_screenshot().await,
            Self::Dms => capture_with_dms().await,
            Self::Grim => capture_with_grim().await,
            Self::Pixelflux => {
                let config = crate::pixelflux::PixelfluxConfig::from_env()
                    .context("PIXELFLUX_CU and PIXELFLUX_CU_TOKEN are required")?;
                capture_with_pixelflux(&config).await
            }
        }
    }
}

/// Size of the latest raw capture, for a window backend whose bounds are
/// only valid under a capture of every output.
static LAST_CAPTURE_SIZE: std::sync::Mutex<Option<(u32, u32)>> = std::sync::Mutex::new(None);

pub(crate) fn last_capture_size() -> Option<(u32, u32)> {
    LAST_CAPTURE_SIZE.lock().ok().and_then(|guard| *guard)
}

/// Whether the next capture on an Umbriel session is expected to cover every
/// output, in the order `capture_screenshot_raw` picks a route: a forced
/// backend decides alone, then Pixelflux when configured, then `dms` or `grim`
/// when available. A guess for before the first capture; `last_capture_size`
/// is the fact afterwards.
pub(crate) fn all_outputs_capture_expected() -> bool {
    if cfg!(test) {
        return false;
    }
    all_outputs_route_expected(
        forced_backend(),
        crate::pixelflux::PixelfluxConfig::from_env().is_some(),
        dms_on_path(),
        grim_preferred_now(),
        grim_available(),
    )
}

fn all_outputs_route_expected(
    forced: Result<Option<ScreenshotBackend>>,
    pixelflux_configured: bool,
    dms_on_path: bool,
    grim_preferred: bool,
    grim_available: bool,
) -> bool {
    match forced {
        Ok(Some(ScreenshotBackend::Dms)) => dms_on_path,
        Ok(Some(ScreenshotBackend::Grim)) => grim_available,
        Ok(Some(_)) | Err(_) => false,
        Ok(None) => !pixelflux_configured && (dms_on_path || grim_preferred),
    }
}

/// Whether an executable `dms` is on `PATH`.
pub(crate) fn dms_on_path() -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            fs::metadata(dir.join("dms"))
                .is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o111 != 0)
        })
    })
}

/// The latest raw capture this process attempted, from any tool, for the
/// readiness block of a later request that skips capture.
static LAST_CAPTURE_ATTEMPT: std::sync::Mutex<Option<CaptureAttempt>> = std::sync::Mutex::new(None);

#[derive(Debug, Clone)]
struct CaptureAttempt {
    /// The route that captured the image; `None` when the attempt failed.
    source: Option<String>,
    at: std::time::Instant,
}

impl CaptureAttempt {
    fn new(result: Result<&RawScreenshotCapture, &anyhow::Error>, at: std::time::Instant) -> Self {
        Self {
            source: result.ok().map(|capture| capture.source.clone()),
            at,
        }
    }

    fn report(&self, now: std::time::Instant) -> crate::diagnostics::LastScreenshotCapture {
        crate::diagnostics::LastScreenshotCapture {
            ok: self.source.is_some(),
            source: self.source.clone(),
            age_seconds: now.saturating_duration_since(self.at).as_secs(),
        }
    }
}

/// Record a raw capture attempt, successful or not.
pub(crate) fn record_capture_attempt(result: Result<&RawScreenshotCapture, &anyhow::Error>) {
    if let Ok(mut last) = LAST_CAPTURE_ATTEMPT.lock() {
        *last = Some(CaptureAttempt::new(result, std::time::Instant::now()));
    }
}

/// The latest raw capture attempt of this process, aged to now.
pub(crate) fn last_capture_attempt() -> Option<crate::diagnostics::LastScreenshotCapture> {
    let last = LAST_CAPTURE_ATTEMPT.lock().ok()?;
    last.as_ref()
        .map(|attempt| attempt.report(std::time::Instant::now()))
}

pub async fn capture_screenshot_raw() -> Result<RawScreenshotCapture> {
    let capture = capture_screenshot_raw_unrecorded().await;
    record_capture_attempt(capture.as_ref());
    let capture = capture?;
    if let Ok(mut last) = LAST_CAPTURE_SIZE.lock() {
        *last = Some((capture.width, capture.height));
    }
    Ok(capture)
}

async fn capture_screenshot_raw_unrecorded() -> Result<RawScreenshotCapture> {
    hydrate_session_bus_env();

    // Explicit override: use exactly the requested backend, no fallback. Lets
    // background/systemd contexts pin `gnome-screenshot` when the DBus paths are
    // blocked, and aids debugging.
    if let Some(forced) = forced_backend()? {
        return forced.capture().await;
    }

    if let Some(config) = crate::pixelflux::PixelfluxConfig::from_env() {
        match capture_with_pixelflux(&config).await {
            Ok(capture) => return Ok(capture),
            Err(error) if crate::pixelflux::is_unreachable(&error) => {}
            Err(error) => return Err(error),
        }
    }

    // xdg-desktop-portal-umbriel answers a non-interactive screenshot with one
    // output, so on Umbriel a second screen would stay invisible. `dms
    // screenshot all` stitches every output; any failure falls through to
    // the portal.
    let dms_error = if !cfg!(test) && crate::windowing::backends::umbriel::is_umbriel_session() {
        match capture_with_dms().await {
            Ok(capture) => return Ok(capture),
            Err(error) => Some(error),
        }
    } else {
        None
    };

    // grim reads wlr-screencopy directly on the compositors that implement it,
    // the ones wtype works on: no consent dialog, nothing written to disk, and
    // exact at fractional scales where older niri DBus paths are not. Elsewhere
    // it is not tried, and a grim that fails hands over to the DBus routes.
    let grim_error = if grim_preferred_now() {
        match capture_with_grim().await {
            Ok(capture) => return Ok(capture),
            Err(error) => Some(error),
        }
    } else {
        None
    };

    // The Shell and portal DBus paths can fail for background processes (systemd
    // user services, non-interactive parent shells): GNOME Shell's
    // DBusSenderChecker rejects unknown bus names, and a portal consent dialog
    // may be denied when the caller is not the focused app. Response code 2
    // can also indicate other portal failures. `gnome-screenshot` claims an
    // allowlisted bus name, so try it as the final fallback. See issue #20.
    let extension_error = match capture_with_gnome_extension().await {
        Ok(capture) => return Ok(capture),
        Err(error) => error,
    };
    let gnome_error = match capture_with_gnome_shell().await {
        Ok(capture) => return Ok(capture),
        Err(error) => error,
    };
    let portal_error = match capture_with_portal().await {
        Ok(capture) => return Ok(capture),
        Err(error) => error,
    };
    // Native X11 only, and ahead of gnome-screenshot: gnome-screenshot 41 masks
    // everything outside the GDK monitor geometry, which is 1/4 of the frame at
    // window-scaling-factor 2 on MATE (issue #155). GetImage has no GDK layer.
    let x11_error = match capture_with_x11().await {
        Ok(capture) => return Ok(capture),
        Err(error) => error,
    };
    let cli_error = match capture_with_gnome_screenshot().await {
        Ok(capture) => return Ok(capture),
        Err(error) => error,
    };

    let dms_error = dms_error
        .map(|error| format!("dms screenshot failed: {error:#}; "))
        .unwrap_or_default();
    let grim_error = grim_error
        .map(|error| format!("grim screenshot failed: {error:#}; "))
        .unwrap_or_default();
    Err(anyhow!(
        "{dms_error}{grim_error}GNOME Shell screenshot failed: {gnome_error:#}; \
         GNOME Shell extension screenshot failed: {extension_error:#}; \
         XDG portal screenshot failed: {portal_error:#}; \
         native X11 screenshot failed: {x11_error:#}; \
         gnome-screenshot fallback failed: {cli_error:#}"
    ))
}

/// Whether grim is tried ahead of the DBus routes: a Wayland session on a
/// compositor that implements wlr-screencopy, with grim installed.
fn grim_preferred(is_wayland: bool, compatible_desktop: bool, available: bool) -> bool {
    is_wayland && compatible_desktop && available
}

fn grim_preferred_now() -> bool {
    if cfg!(test) {
        return false;
    }
    grim_preferred(
        crate::server::session_is_wayland(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        ),
        crate::diagnostics::wtype_compatible_wayland_desktop(
            std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        ),
        grim_available(),
    )
}

/// True when PATH holds an executable `grim`.
pub(crate) fn grim_available() -> bool {
    std::env::var_os("PATH").is_some_and(|path| crate::server::executable_in(&path, "grim"))
}

async fn capture_with_grim() -> Result<RawScreenshotCapture> {
    capture_with_grim_at(Path::new("grim")).await
}

/// `grim -` writes every output, at its physical scale, as one PNG to stdout:
/// no file on disk, no clipboard, no consent dialog.
async fn capture_with_grim_at(program: &Path) -> Result<RawScreenshotCapture> {
    let mut command = Command::new(program);
    command.arg("-");
    // The frame is the whole screenshot, so stdout gets the screenshot source
    // limit the file-based routes use, not the command runner's cap.
    let output = crate::command_runner::output_with_limit(
        command,
        "grim screenshot",
        GRIM_TIMEOUT,
        MAX_SCREENSHOT_SOURCE_BYTES as usize,
    )
    .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!("grim exited with {}: {stderr}", output.status);
    }
    let (width, height) = png_dimensions(&output.stdout).context("grim did not write a PNG")?;
    Ok(RawScreenshotCapture {
        mime_type: "image/png".to_string(),
        bytes: output.stdout,
        source: "grim".to_string(),
        width,
        height,
    })
}

/// `GetImage` on the root window of a native X11 session. Pixels are device
/// pixels, the space xdotool/XTEST input and X11 window origins use.
async fn capture_with_x11() -> Result<RawScreenshotCapture> {
    if !is_native_x11_session() {
        bail!("not a native X11 session (needs DISPLAY on an X11, not Wayland, session)");
    }
    let image = with_x11_display(X11_CAPTURE_TIMEOUT, |display| display.capture_root()).await??;
    let (width, height) = (image.width, image.height);
    let bytes =
        tokio::task::spawn_blocking(move || encode_rgb_png(image.width, image.height, image.rgb))
            .await
            .context("X11 screenshot encoder task failed")??;
    Ok(RawScreenshotCapture {
        mime_type: "image/png".to_string(),
        bytes,
        source: "x11".to_string(),
        width,
        height,
    })
}

fn encode_rgb_png(width: u32, height: u32, rgb: Vec<u8>) -> Result<Vec<u8>> {
    let buffer = image::RgbImage::from_raw(width, height, rgb)
        .context("X11 root image did not match its dimensions")?;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(buffer)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .context("failed to encode X11 screenshot PNG")?;
    Ok(out)
}

async fn capture_with_pixelflux(
    config: &crate::pixelflux::PixelfluxConfig,
) -> Result<RawScreenshotCapture> {
    let reply =
        crate::pixelflux::send(config, &crate::pixelflux::PixelfluxAction::Screenshot).await?;
    let bytes = reply.data.context("pixelflux screenshot had no image")?;
    // Read only the PNG header: a full decode here would inflate an
    // arbitrary-size image just to learn its dimensions.
    let (width, height) = png_dimensions(&bytes).context("pixelflux screenshot was not a PNG")?;
    Ok(RawScreenshotCapture {
        mime_type: "image/png".to_string(),
        bytes,
        source: "pixelflux".to_string(),
        width,
        height,
    })
}

fn forced_backend() -> Result<Option<ScreenshotBackend>> {
    for key in [SCREENSHOT_BACKEND_ENV, SCREENSHOT_BACKEND_ENV_STANDALONE] {
        match std::env::var(key) {
            Ok(value) if !value.trim().is_empty() => {
                return ScreenshotBackend::parse(&value).map(Some).ok_or_else(|| {
                    anyhow!(
                        "{key}={value:?} is not a recognized backend \
                         (expected gnome-shell, gnome-extension, portal, x11, gnome-screenshot, dms, grim, or pixelflux)"
                    )
                });
            }
            _ => {}
        }
    }
    Ok(None)
}

/// True when the environment pins a screenshot backend, including an invalid
/// value that will be rejected by `forced_backend`.
pub(crate) fn screenshot_backend_forced() -> bool {
    [SCREENSHOT_BACKEND_ENV, SCREENSHOT_BACKEND_ENV_STANDALONE]
        .into_iter()
        .any(|key| screenshot_backend_forced_value(std::env::var(key).ok().as_deref()))
}

fn screenshot_backend_forced_value(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}

pub async fn capture_screenshot() -> Result<ScreenshotCapture> {
    let _pipeline = screenshot_pipeline_permit().await?;
    let raw = capture_screenshot_raw().await?;
    run_image_task(move || prepare_screenshot_payload(raw, ScreenshotPayloadOptions::default()))
        .await
}

pub(crate) async fn screenshot_pipeline_permit() -> Result<tokio::sync::SemaphorePermit<'static>> {
    static CAPTURE_PIPELINE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    Ok(CAPTURE_PIPELINE.acquire().await?)
}

pub(crate) async fn run_image_task<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static IMAGE_WORKER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = IMAGE_WORKER.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .context("screenshot processing task failed")?
}

pub fn prepare_screenshot_payload(
    raw: RawScreenshotCapture,
    options: ScreenshotPayloadOptions,
) -> Result<ScreenshotCapture> {
    if raw.bytes.is_empty() {
        bail!("screenshot file was empty");
    }
    let (coordinate_width, coordinate_height) = png_dimensions(&raw.bytes)?;
    let original_bytes = raw.bytes.len();
    let options = options.resolve();
    let (target_width, target_height) =
        target_dimensions(coordinate_width, coordinate_height, options);

    let (bytes, width, height) = if options.format == ScreenshotOutputFormat::Png
        && target_width == coordinate_width
        && target_height == coordinate_height
        && original_bytes <= options.max_bytes
    {
        (raw.bytes, coordinate_width, coordinate_height)
    } else {
        encode_screenshot_to_fit_bytes(
            &raw.bytes,
            coordinate_width,
            coordinate_height,
            target_width,
            target_height,
            options,
        )?
    };

    let encoded = STANDARD.encode(&bytes);
    let scale = if coordinate_width == 0 {
        1.0
    } else {
        width as f32 / coordinate_width as f32
    };

    Ok(ScreenshotCapture {
        mime_type: options.format.mime_type().to_string(),
        data_url: format!("data:{};base64,{encoded}", options.format.mime_type()),
        source: raw.source,
        width,
        height,
        coordinate_width,
        coordinate_height,
        scale,
        resized: width != coordinate_width || height != coordinate_height,
        bytes: bytes.len(),
        original_bytes,
        max_bytes: options.max_bytes,
        format: options.format,
        quality: (options.format == ScreenshotOutputFormat::Jpeg).then_some(options.quality),
    })
}

async fn capture_with_gnome_shell() -> Result<RawScreenshotCapture> {
    let connection = zbus::Connection::session()
        .await
        .context("failed to connect to session bus")?;
    let proxy = Proxy::new(
        &connection,
        "org.gnome.Shell.Screenshot",
        "/org/gnome/Shell/Screenshot",
        "org.gnome.Shell.Screenshot",
    )
    .await
    .context("failed to create GNOME Shell screenshot proxy")?;
    let path = temp_png_path("gnome-shell");
    let filename = path
        .to_str()
        .context("temporary screenshot path is not valid UTF-8")?;
    let result = proxy.call("Screenshot", &(false, false, filename)).await;
    let (success, filename_used): (bool, String) = match result {
        Ok(result) => result,
        Err(error) => {
            cleanup_gnome_requested_path(&path);
            return Err(error).context("GNOME Shell Screenshot call failed");
        }
    };

    if !success {
        cleanup_gnome_requested_path(&path);
        bail!("GNOME Shell reported screenshot failure");
    }

    read_png_as_capture(
        PathBuf::from(filename_used),
        "gnome-shell",
        ScreenshotCleanup::DeletePath(path),
    )
    .await
}

/// Private directory for the one PNG the GNOME Shell extension writes. The
/// Shell is its own process, possibly in its own mount namespace, so the
/// directory sits under `XDG_RUNTIME_DIR`, which the session shares with it,
/// and not under a `/tmp` a sandbox may have made private. It is owner-only,
/// and made before the request is sent: dropping it, including when the
/// capture future is cancelled while the reply is pending, removes the file
/// and the directory, so a late Shell write cannot recreate the PNG.
struct ExtensionScreenshotDir(PathBuf);

impl ExtensionScreenshotDir {
    fn new() -> Result<Self> {
        let fallback = std::env::temp_dir();
        let fallback = if fallback.is_absolute() {
            fallback
        } else {
            std::env::current_dir()?.join(fallback)
        };
        let base = extension_screenshot_base(std::env::var_os("XDG_RUNTIME_DIR"), fallback);
        let suffix =
            getrandom::u64().context("cannot pick a GNOME extension screenshot directory")?;
        let dir = base.join(format!(
            "cul-extension-shot-{}-{suffix:016x}",
            std::process::id()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .with_context(|| {
                format!(
                    "failed to create GNOME extension screenshot directory {}",
                    dir.display()
                )
            })?;
        Ok(Self(dir))
    }

    fn path(&self) -> PathBuf {
        self.0.join("screen.png")
    }
}

impl Drop for ExtensionScreenshotDir {
    fn drop(&mut self) {
        remove_private_dir(&self.0);
    }
}

/// How long `remove_private_dir` keeps retrying a directory a late writer
/// refilled.
const PRIVATE_DIR_REMOVAL_WINDOW: Duration = Duration::from_secs(1);

/// Removes `dir` and what it holds. A writer that creates its file after
/// `remove_dir_all` scanned the directory but before the final `rmdir` makes
/// the removal fail with `DirectoryNotEmpty`: retry until the directory is
/// gone, so that file cannot outlive the capture. Once the directory is gone
/// the writer has nowhere to create it again.
fn remove_private_dir(dir: &Path) {
    let deadline = std::time::Instant::now() + PRIVATE_DIR_REMOVAL_WINDOW;
    loop {
        match fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                if std::time::Instant::now() >= deadline {
                    return;
                }
                std::thread::yield_now();
            }
            Err(_) => return,
        }
    }
}

fn extension_screenshot_base(runtime: Option<std::ffi::OsString>, fallback: PathBuf) -> PathBuf {
    match runtime.map(PathBuf::from) {
        Some(runtime) if runtime.is_absolute() => runtime,
        _ => fallback,
    }
}

async fn capture_with_gnome_extension() -> Result<RawScreenshotCapture> {
    let connection = zbus::Connection::session()
        .await
        .context("failed to connect to session bus")?;
    let proxy = gnome::verified_extension_proxy(&connection).await?;
    // Owns the file from before the request: every return below, and the
    // cancellation of this future, drops it and removes the capture.
    let dir = ExtensionScreenshotDir::new()?;
    let path = dir.path();
    let filename = path
        .to_str()
        .context("temporary screenshot path is not valid UTF-8")?;
    let (ok, message): (bool, String) = proxy
        .call("CaptureScreenshot", &(filename,))
        .await
        .context(
            "Codex GNOME Shell extension CaptureScreenshot call failed \
             (an extension that predates this method needs setup_window_targeting, then a new login)",
        )?;
    if !ok {
        if message.contains(gnome::CAPTURE_PATH_REFUSED) {
            bail!(
                "GNOME Shell extension screenshot failed: {}",
                gnome::OLD_EXTENSION
            );
        }
        bail!("GNOME Shell extension screenshot failed: {message}");
    }
    let capture = read_png_as_capture(
        path.clone(),
        "gnome-shell-extension",
        ScreenshotCleanup::DeletePath(path),
    )
    .await;
    drop(dir);
    capture
}

async fn capture_with_portal() -> Result<RawScreenshotCapture> {
    let connection = zbus::Connection::session()
        .await
        .context("failed to connect to session bus")?;
    let portal_owner = portal_desktop_owner(&connection).await?;
    let token = request_token();
    // Some portals rewrite the request handle, so subscribe before calling Screenshot
    // and filter by the returned handle instead of subscribing after the call.
    let mut response_stream = portal_response_stream(&connection, &portal_owner).await?;

    let portal_proxy = Proxy::new(
        &connection,
        portal_owner.clone(),
        PORTAL_DESKTOP_PATH,
        PORTAL_SCREENSHOT_INTERFACE,
    )
    .await
    .context("failed to create XDG portal screenshot proxy")?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("interactive", Value::from(false));
    let mut pictures_command = Command::new("xdg-user-dir");
    pictures_command.arg("PICTURES");
    let pictures = crate::command_runner::output(pictures_command, "locate Pictures directory")
        .await
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|path| PathBuf::from(path.trim_end_matches('\n')))
        .filter(|path| path.is_absolute());
    let pictures = match pictures {
        // Match the command helper's one-second metadata budget. A stalled
        // Pictures mount must not prevent the portal request from starting.
        Some(path) => match tokio::time::timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || PortalPicturesSnapshot::new(path)),
        )
        .await
        {
            Ok(Ok(Ok(snapshot))) => Some(snapshot),
            _ => None,
        },
        None => None,
    };
    let request = PortalScreenshotRequest {
        requested_at: SystemTime::now(),
        pictures,
    };
    let handle: OwnedObjectPath = portal_proxy
        .call("Screenshot", &("", options))
        .await
        .context("XDG portal Screenshot call failed")?;

    let (response_code, results) = tokio::time::timeout(
        Duration::from_secs(20),
        wait_for_portal_response(&mut response_stream, handle.as_str(), portal_owner.as_str()),
    )
    .await
    .context("timed out waiting for XDG portal screenshot response")??;

    match response_code {
        0 => {}
        1 => bail!("XDG portal screenshot was cancelled by the user (response code 1)"),
        2 => bail!(
            "XDG portal screenshot ended without success (response code 2); \
             check the desktop portal logs for permission or backend errors"
        ),
        _ => bail!("XDG portal screenshot returned unknown response code {response_code}"),
    }

    let uri_value = results
        .get("uri")
        .context("XDG portal screenshot response did not include a uri")?;
    let uri: String = uri_value
        .try_clone()
        .context("failed to clone XDG portal screenshot uri")?
        .try_into()
        .context("XDG portal screenshot uri was not a string")?;
    let path = file_uri_to_path(&uri)?;

    read_portal_png_as_capture(path, request).await
}

async fn read_portal_png_as_capture(
    path: PathBuf,
    request: PortalScreenshotRequest,
) -> Result<RawScreenshotCapture> {
    // Portal URIs can reference user files. Snapshot names before requesting
    // capture, and pin the returned file until cleanup to prevent inode reuse.
    let cleanup = ScreenshotCleanup::PortalPath {
        path: path.clone(),
        request,
    };
    read_png_as_capture(path, PORTAL_SOURCE, cleanup).await
}

/// Upper bound on a `dms screenshot` run. It is tried ahead of the portal on
/// Umbriel, so a stalled one must not hold every capture for long; a normal
/// run of two 2880x1800 outputs takes about 150 ms.
const DMS_SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);

/// Every output stitched into one image by the DMS shell's screenshot CLI
/// (`dms screenshot all`), which captures through the compositor's Wayland
/// capture protocol without a portal. The cursor is drawn so a caller can
/// see where its last pointer action landed.
async fn capture_with_dms() -> Result<RawScreenshotCapture> {
    let path = temp_png_path("dms");
    let directory = path
        .parent()
        .and_then(Path::to_str)
        .context("temporary screenshot directory is not valid UTF-8")?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("temporary screenshot name is not valid UTF-8")?;

    let mut command = Command::new("dms");
    command
        .args([
            "screenshot",
            "all",
            "--no-clipboard",
            "--no-notify",
            "--cursor=on",
            "-d",
            directory,
            "--filename",
            filename,
        ])
        // A cancelled request drops the wait below before its kill runs.
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match crate::command_runner::spawn_retrying_busy(&mut command).await {
        Ok(child) => child,
        Err(error) => {
            cleanup_gnome_requested_path(&path);
            return Err(error).context("failed to spawn dms screenshot");
        }
    };
    let status = match tokio::time::timeout(DMS_SCREENSHOT_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            cleanup_gnome_requested_path(&path);
            return Err(error).context("failed to wait for dms screenshot");
        }
        Err(_) => {
            let _ = child.kill().await;
            cleanup_gnome_requested_path(&path);
            bail!("dms screenshot timed out");
        }
    };
    if !status.success() {
        cleanup_gnome_requested_path(&path);
        bail!("dms screenshot exited with {status}");
    }

    read_png_as_capture(path.clone(), "dms", ScreenshotCleanup::DeletePath(path)).await
}

/// Upper bound on how long we wait for `gnome-screenshot` before killing it.
/// Matches the portal timeout: a hung capture must not block the tool forever.
const GNOME_SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);

async fn capture_with_gnome_screenshot() -> Result<RawScreenshotCapture> {
    let path = temp_png_path("gnome-screenshot");
    let filename = path
        .to_str()
        .context("temporary screenshot path is not valid UTF-8")?;

    // `-f <file>` writes a full-screen PNG without prompting; no portal, no
    // foreground window required. `tokio::process::Command` searches PATH and
    // provides an async, non-polling wait.
    let mut command = Command::new("gnome-screenshot");
    command
        .args(["-f", filename])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match crate::command_runner::spawn_retrying_busy(&mut command).await {
        Ok(child) => child,
        Err(error) => {
            cleanup_gnome_requested_path(&path);
            return Err(error).context("failed to spawn gnome-screenshot");
        }
    };

    // A hung capture must not block the tool forever, so bound the wait and
    // kill the child if it outlives the deadline.
    let status = match tokio::time::timeout(GNOME_SCREENSHOT_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            cleanup_gnome_requested_path(&path);
            return Err(error).context("failed to wait for gnome-screenshot");
        }
        Err(_) => {
            let _ = child.kill().await;
            cleanup_gnome_requested_path(&path);
            bail!("gnome-screenshot timed out");
        }
    };

    if !status.success() {
        cleanup_gnome_requested_path(&path);
        bail!("gnome-screenshot exited with {status}");
    }

    read_png_as_capture(
        path.clone(),
        "gnome-screenshot",
        ScreenshotCleanup::DeletePath(path),
    )
    .await
}

async fn portal_desktop_owner(connection: &zbus::Connection) -> Result<OwnedUniqueName> {
    let dbus = zbus::fdo::DBusProxy::new(connection)
        .await
        .context("failed to create session-bus identity proxy")?;
    // A supervised portal can already own the name without an activation
    // file, as in an isolated desktop. Use that owner before requesting start.
    match dbus
        .get_name_owner(BusName::try_from(PORTAL_DESKTOP_SERVICE)?)
        .await
    {
        Ok(owner) => return Ok(owner),
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => {}
        Err(error) => return Err(error).context("failed to resolve the XDG desktop portal owner"),
    }
    let _: u32 = dbus
        .start_service_by_name(WellKnownName::try_from(PORTAL_DESKTOP_SERVICE)?, 0)
        .await
        .context("failed to activate the XDG desktop portal")?;
    dbus.get_name_owner(BusName::try_from(PORTAL_DESKTOP_SERVICE)?)
        .await
        .context("failed to resolve the XDG desktop portal owner")
}

async fn portal_response_stream(
    connection: &zbus::Connection,
    portal_owner: &OwnedUniqueName,
) -> Result<MessageStream> {
    let response_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(portal_owner.clone())?
        .interface(PORTAL_REQUEST_INTERFACE)?
        .member("Response")?
        .path_namespace(PORTAL_REQUEST_PATH_NAMESPACE)?
        .build();

    MessageStream::for_match_rule(response_rule, connection, None)
        .await
        .context("failed to subscribe to XDG portal screenshot responses")
}

async fn wait_for_portal_response(
    response_stream: &mut MessageStream,
    request_path: &str,
    portal_owner: &str,
) -> Result<(u32, HashMap<String, OwnedValue>)> {
    loop {
        let response = response_stream
            .next()
            .await
            .context("XDG portal screenshot response stream ended")?
            .context("XDG portal screenshot response stream failed")?;

        if !portal_response_matches(&response, request_path, portal_owner) {
            continue;
        }

        return response
            .body()
            .deserialize()
            .context("failed to decode XDG portal screenshot response");
    }
}

fn portal_response_matches(response: &Message, request_path: &str, portal_owner: &str) -> bool {
    let header = response.header();
    header
        .sender()
        .is_some_and(|sender| sender.as_str() == portal_owner)
        && header
            .path()
            .is_some_and(|path| path.as_str() == request_path)
}

async fn read_png_as_capture(
    path: PathBuf,
    source: &str,
    cleanup: ScreenshotCleanup,
) -> Result<RawScreenshotCapture> {
    let source = source.to_string();
    let (path, mut cleanup) = if matches!(cleanup, ScreenshotCleanup::PortalPath { .. }) {
        tokio::time::timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || {
                // Resolve parent aliases without following the final symlink.
                let path = path
                    .parent()
                    .and_then(|parent| fs::canonicalize(parent).ok())
                    .zip(path.file_name())
                    .map(|(parent, name)| parent.join(name))
                    .unwrap_or(path);
                let cleanup = match cleanup {
                    ScreenshotCleanup::PortalPath { request, .. } => {
                        ScreenshotCleanup::PortalPath {
                            path: path.clone(),
                            request,
                        }
                    }
                    other => other,
                };
                (path, OwnedScreenshotCleanup::new(cleanup))
            }),
        )
        .await
        .context("timed out preparing portal screenshot file")?
        .context("portal screenshot preparation task failed")?
    } else {
        (path, OwnedScreenshotCleanup::new(cleanup))
    };
    run_image_task(move || {
        let result = read_png_as_capture_inner(&path, &source);
        cleanup.cleanup_now();
        result
    })
    .await
}

fn read_png_as_capture_inner(path: &Path, source: &str) -> Result<RawScreenshotCapture> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("failed to open screenshot file {}", path.display()))?;
    let metadata = file
        .metadata()
        .with_context(|| format!("failed to inspect screenshot file {}", path.display()))?;
    if !metadata.file_type().is_file() {
        bail!("screenshot path is not a regular file: {}", path.display());
    }
    if metadata.len() > MAX_SCREENSHOT_SOURCE_BYTES {
        bail!(
            "screenshot file is {} bytes, over the {}-byte source limit",
            metadata.len(),
            MAX_SCREENSHOT_SOURCE_BYTES
        );
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_SCREENSHOT_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("failed to read screenshot file {}", path.display()))?;
    if bytes.len() as u64 > MAX_SCREENSHOT_SOURCE_BYTES {
        bail!(
            "screenshot file grew beyond the {}-byte source limit",
            MAX_SCREENSHOT_SOURCE_BYTES
        );
    }
    if bytes.is_empty() {
        bail!("screenshot file was empty: {}", path.display());
    }
    let (width, height) = png_dimensions(&bytes)?;
    Ok(RawScreenshotCapture {
        mime_type: "image/png".to_string(),
        bytes,
        source: source.to_string(),
        width,
        height,
    })
}

fn target_dimensions(
    width: u32,
    height: u32,
    options: ResolvedScreenshotPayloadOptions,
) -> (u32, u32) {
    let width_scale = options.max_width as f64 / width as f64;
    let height_scale = options.max_height as f64 / height as f64;
    let scale = f64::from(options.scale)
        .min(width_scale)
        .min(height_scale)
        .min(1.0);

    let target_width = ((width as f64 * scale).round() as u32).clamp(1, width);
    let target_height = ((height as f64 * scale).round() as u32).clamp(1, height);
    (target_width, target_height)
}

fn encode_screenshot_to_fit_bytes(
    raw: &[u8],
    original_width: u32,
    original_height: u32,
    mut target_width: u32,
    mut target_height: u32,
    options: ResolvedScreenshotPayloadOptions,
) -> Result<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory_with_format(raw, image::ImageFormat::Png)
        .context("failed to decode screenshot PNG for encoding")?;

    loop {
        let bytes = if options.format == ScreenshotOutputFormat::Png
            && target_width == original_width
            && target_height == original_height
        {
            raw.to_vec()
        } else {
            let output = if target_width == original_width && target_height == original_height {
                img.clone()
            } else {
                img.resize_exact(target_width, target_height, FilterType::Lanczos3)
            };
            encode_image(&output, options)?
        };

        if bytes.len() <= options.max_bytes {
            return Ok((bytes, target_width, target_height));
        }

        if target_width == 1 && target_height == 1 {
            bail!(
                "screenshot payload is {} bytes at 1x1, over max_bytes {}",
                bytes.len(),
                options.max_bytes
            );
        }

        (target_width, target_height) = next_dimensions_for_byte_cap(
            target_width,
            target_height,
            bytes.len(),
            options.max_bytes,
        );
    }
}

fn encode_image(
    img: &image::DynamicImage,
    options: ResolvedScreenshotPayloadOptions,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match options.format {
        ScreenshotOutputFormat::Png => {
            img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
                .context("failed to encode screenshot PNG")?;
        }
        ScreenshotOutputFormat::Jpeg => {
            let rgb = img.to_rgb8();
            JpegEncoder::new_with_quality(&mut out, options.quality)
                .encode_image(&rgb)
                .context("failed to encode screenshot JPEG")?;
        }
    }
    Ok(out)
}

fn next_dimensions_for_byte_cap(
    width: u32,
    height: u32,
    encoded_bytes: usize,
    max_bytes: usize,
) -> (u32, u32) {
    let shrink = ((max_bytes as f64 / encoded_bytes as f64).sqrt() * 0.9).clamp(0.1, 0.95);
    let mut next_width = ((width as f64 * shrink).floor() as u32).max(1);
    let mut next_height = ((height as f64 * shrink).floor() as u32).max(1);

    if next_width >= width && width > 1 {
        next_width = width - 1;
    }
    if next_height >= height && height > 1 {
        next_height = height - 1;
    }

    (next_width, next_height)
}

fn cleanup_gnome_requested_path(path: &Path) {
    let _ = fs::remove_file(path);
}

pub(crate) fn png_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        bail!("screenshot file was not a valid PNG");
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 {
        bail!("screenshot PNG had invalid dimensions {width}x{height}");
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_SCREENSHOT_SOURCE_PIXELS {
        bail!(
            "screenshot PNG has {pixels} pixels, over the {MAX_SCREENSHOT_SOURCE_PIXELS}-pixel source limit"
        );
    }
    Ok((width, height))
}

fn file_uri_to_path(uri: &str) -> Result<PathBuf> {
    let Some(rest) = uri.strip_prefix("file://") else {
        bail!("unsupported screenshot uri: {uri}");
    };
    let path = PathBuf::from(percent_decode(rest));
    if !path.is_absolute() {
        bail!("screenshot uri did not contain an absolute file path: {uri}");
    }
    Ok(path)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    decoded.push(byte);
                    index += 3;
                    continue;
                }
            }
        }

        decoded.push(bytes[index]);
        index += 1;
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

fn temp_png_path(source: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "computer-use-linux-{source}-{}.png",
        unique_suffix()
    ))
}

fn request_token() -> String {
    format!("computer_use_linux_{}", unique_suffix().replace('-', "_"))
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_capture_attempt_reports_its_outcome_route_and_age() {
        let start = std::time::Instant::now();
        let capture = RawScreenshotCapture {
            mime_type: "image/png".to_string(),
            bytes: Vec::new(),
            source: PORTAL_SOURCE.to_string(),
            width: 1,
            height: 1,
        };
        let ok = CaptureAttempt::new(Ok(&capture), start);
        assert_eq!(
            ok.report(start + std::time::Duration::from_millis(12_400)),
            crate::diagnostics::LastScreenshotCapture {
                ok: true,
                source: Some(PORTAL_SOURCE.to_string()),
                age_seconds: 12,
            }
        );
        let error = anyhow!("portal denied");
        let failed = CaptureAttempt::new(Err(&error), start);
        let report = failed.report(start);
        assert!(!report.ok);
        assert_eq!(report.source, None);
        assert_eq!(report.age_seconds, 0);
        let json = serde_json::to_value(&report).unwrap();
        assert!(json.get("source").is_none(), "{json}");
    }

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "computer-use-linux-screenshot-test-{name}-{}",
            unique_suffix()
        ))
    }

    fn valid_png(width: u32, height: u32) -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13_u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png
    }

    fn solid_png(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([24, 96, 160, 255]));
        encode_test_png(img)
    }

    fn noisy_png(width: u32, height: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(width, height);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            let r = ((x * 31 + y * 17) % 256) as u8;
            let g = ((x * 13 + y * 47) % 256) as u8;
            let b = ((x * 97 + y * 7) % 256) as u8;
            *pixel = image::Rgba([r, g, b, 255]);
        }
        encode_test_png(img)
    }

    fn encode_test_png(img: image::RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn raw_capture(bytes: Vec<u8>) -> RawScreenshotCapture {
        let (width, height) = png_dimensions(&bytes).unwrap();
        RawScreenshotCapture {
            mime_type: "image/png".to_string(),
            bytes,
            source: "test".to_string(),
            width,
            height,
        }
    }

    #[test]
    fn decodes_file_uri_percent_escapes() {
        assert_eq!(
            file_uri_to_path("file:///tmp/Codex%20Screenshot.png").unwrap(),
            PathBuf::from("/tmp/Codex Screenshot.png")
        );
    }

    #[test]
    fn file_uri_requires_an_absolute_path() {
        assert!(file_uri_to_path("file://relative/path.png").is_err());
    }

    #[test]
    fn portal_response_requires_the_pinned_sender_and_exact_path() {
        let request_path = "/org/freedesktop/portal/desktop/request/1_7/token";
        let response = Message::signal(request_path, PORTAL_REQUEST_INTERFACE, "Response")
            .unwrap()
            .sender(":1.42")
            .unwrap()
            .build(&())
            .unwrap();

        assert!(portal_response_matches(&response, request_path, ":1.42"));
        assert!(!portal_response_matches(&response, request_path, ":1.99"));
        assert!(!portal_response_matches(
            &response,
            "/org/freedesktop/portal/desktop/request/1_7/other",
            ":1.42"
        ));
    }

    #[test]
    fn parses_known_backend_names() {
        assert_eq!(
            ScreenshotBackend::parse("gnome-shell"),
            Some(ScreenshotBackend::GnomeShell)
        );
        assert_eq!(
            ScreenshotBackend::parse("gnome-extension"),
            Some(ScreenshotBackend::GnomeExtension)
        );
        assert_eq!(
            ScreenshotBackend::parse("  Portal "),
            Some(ScreenshotBackend::Portal)
        );
        assert_eq!(
            ScreenshotBackend::parse("GNOME_SCREENSHOT"),
            Some(ScreenshotBackend::GnomeScreenshot)
        );
        assert_eq!(
            ScreenshotBackend::parse("x11"),
            Some(ScreenshotBackend::X11)
        );
        assert_eq!(
            ScreenshotBackend::parse(" X11-Native "),
            Some(ScreenshotBackend::X11)
        );
        assert_eq!(ScreenshotBackend::parse("nonsense"), None);
        assert_eq!(
            ScreenshotBackend::parse(" Grim "),
            Some(ScreenshotBackend::Grim)
        );
    }

    #[test]
    fn grim_runs_ahead_of_the_dbus_routes_only_where_wlr_screencopy_exists() {
        // (is_wayland, compatible_desktop, available)
        assert!(grim_preferred(true, true, true));
        // X11 has no wlr-screencopy, GNOME, KDE and COSMIC do not implement it.
        assert!(!grim_preferred(false, true, true));
        assert!(!grim_preferred(true, false, true));
        // Without grim the chain is unchanged.
        assert!(!grim_preferred(true, true, false));
    }

    #[tokio::test]
    async fn grim_capture_reads_the_png_from_stdout() {
        use image::ImageEncoder;
        let script = test_path("grim-stdout");
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[0u8; 24], 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s' '{}' | base64 -d\n",
                STANDARD.encode(png)
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let capture = capture_with_grim_at(&script).await.unwrap();
        std::fs::remove_file(&script).unwrap();
        assert_eq!(capture.source, "grim");
        assert_eq!(capture.mime_type, "image/png");
        assert_eq!((capture.width, capture.height), (3, 2));
        assert_eq!(png_dimensions(&capture.bytes).unwrap(), (3, 2));
    }

    #[tokio::test]
    async fn grim_capture_accepts_a_frame_over_the_command_output_cap() {
        use image::ImageEncoder;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[0u8; 24], 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        // A text chunk after IHDR pads the frame past the command runner's
        // 8 MiB cap; the screenshot source limit is 64 MiB.
        const PADDED_BYTES: usize = 8 * 1024 * 1024 + 1024;
        let ihdr_end = 8 + 12 + u32::from_be_bytes(png[8..12].try_into().unwrap()) as usize;
        let mut data = b"Comment\0".to_vec();
        data.resize(PADDED_BYTES - 12 - ihdr_end, b'x');
        let mut chunk = Vec::with_capacity(data.len() + 12);
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut typed = b"tEXt".to_vec();
        typed.extend_from_slice(&data);
        chunk.extend_from_slice(&typed);
        chunk.extend_from_slice(&crc32(&typed).to_be_bytes());
        let mut padded = png[..ihdr_end].to_vec();
        padded.extend_from_slice(&chunk);
        padded.extend_from_slice(&png[ihdr_end..]);
        assert!(padded.len() > PADDED_BYTES - 1024);

        let frame = test_path("grim-frame.png");
        let script = test_path("grim-large");
        std::fs::write(&frame, &padded).unwrap();
        std::fs::write(&script, format!("#!/bin/sh\ncat '{}'\n", frame.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let capture = capture_with_grim_at(&script).await.unwrap();
        std::fs::remove_file(&script).unwrap();
        std::fs::remove_file(&frame).unwrap();
        assert_eq!((capture.width, capture.height), (3, 2));
        assert_eq!(capture.bytes.len(), padded.len());
    }

    #[tokio::test]
    async fn grim_capture_drains_a_flooding_stderr() {
        use image::ImageEncoder;
        // Inherited WAYLAND_DEBUG=1 tracing can fill stderr before the frame
        // ends; a reader that waits for stdout first would deadlock.
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[0u8; 24], 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        let frame = test_path("grim-frame.png");
        let script = test_path("grim-stderr");
        std::fs::write(&frame, &png).unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nyes 'wayland debug trace line padding padding padding' | head -c 200000 >&2\ncat '{}'\n",
                frame.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let capture = capture_with_grim_at(&script).await.unwrap();
        std::fs::remove_file(&script).unwrap();
        std::fs::remove_file(&frame).unwrap();
        assert_eq!((capture.width, capture.height), (3, 2));
        assert_eq!(capture.bytes, png);
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[tokio::test]
    async fn grim_failure_names_its_stderr() {
        let script = test_path("grim-fail");
        std::fs::write(&script, "#!/bin/sh\necho 'no outputs' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let error = capture_with_grim_at(&script)
            .await
            .expect_err("a failing grim reports no capture");
        std::fs::remove_file(&script).unwrap();
        let message = format!("{error:#}");
        assert!(message.contains("grim exited with"), "{message}");
        assert!(message.contains("no outputs"), "{message}");
    }

    #[test]
    fn a_forced_backend_decides_the_all_outputs_route_ahead_of_pixelflux() {
        let forced = |backend| Ok(Some(backend));
        // Forced dms or grim wins over a configured Pixelflux, as in the capture chain.
        assert!(all_outputs_route_expected(
            forced(ScreenshotBackend::Dms),
            true,
            true,
            false,
            false
        ));
        assert!(!all_outputs_route_expected(
            forced(ScreenshotBackend::Dms),
            false,
            false,
            true,
            true
        ));
        assert!(all_outputs_route_expected(
            forced(ScreenshotBackend::Grim),
            true,
            false,
            false,
            true
        ));
        assert!(!all_outputs_route_expected(
            forced(ScreenshotBackend::Grim),
            false,
            true,
            false,
            false
        ));
        assert!(!all_outputs_route_expected(
            forced(ScreenshotBackend::Portal),
            false,
            true,
            true,
            true
        ));
        // Unforced: Pixelflux is tried first, then dms, then grim.
        assert!(!all_outputs_route_expected(
            Ok(None),
            true,
            true,
            true,
            true
        ));
        assert!(all_outputs_route_expected(
            Ok(None),
            false,
            true,
            false,
            false
        ));
        assert!(all_outputs_route_expected(
            Ok(None),
            false,
            false,
            true,
            true
        ));
        assert!(!all_outputs_route_expected(
            Ok(None),
            false,
            false,
            false,
            true
        ));
        assert!(!all_outputs_route_expected(
            Err(anyhow!("bad")),
            false,
            true,
            true,
            true
        ));
    }

    #[test]
    fn extension_screenshot_base_prefers_an_absolute_runtime_directory() {
        let fallback = PathBuf::from("/fallback");
        assert_eq!(
            extension_screenshot_base(Some("/run/user/1000".into()), fallback.clone()),
            PathBuf::from("/run/user/1000")
        );
        assert_eq!(
            extension_screenshot_base(Some("relative".into()), fallback.clone()),
            fallback
        );
        assert_eq!(extension_screenshot_base(None, fallback.clone()), fallback);
    }

    #[test]
    fn extension_screenshot_dir_is_owner_only_and_removed_on_drop() {
        let dir = ExtensionScreenshotDir::new().unwrap();
        let root = dir.0.clone();
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        fs::write(dir.path(), b"png").unwrap();
        drop(dir);
        assert!(!root.exists());
    }

    #[test]
    fn private_dir_removal_outlasts_a_writer_that_refills_the_directory() {
        let dir = ExtensionScreenshotDir::new().unwrap();
        let root = dir.0.clone();
        let late = dir.path();
        // A Shell handler that keeps creating files while the directory is
        // being removed, as a write landing between the scan and the rmdir.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (root, stop) = (root.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut index = 0u32;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    // Fails once the directory is gone.
                    let _ = fs::File::create_new(root.join(format!("late-{index}.png")));
                    index = index.wrapping_add(1);
                    std::thread::sleep(Duration::from_micros(50));
                }
            })
        };
        fs::write(&late, b"png").unwrap();
        drop(dir);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
        assert!(!root.exists(), "late writes left {}", root.display());
    }

    #[tokio::test]
    async fn extension_screenshot_dir_is_removed_when_the_capture_is_cancelled() {
        let dir = ExtensionScreenshotDir::new().unwrap();
        let root = dir.0.clone();
        let path = dir.path();
        // A capture future parked on a pending reply, as the D-Bus call is.
        let capture = tokio::spawn(async move {
            let _owned = dir;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        fs::write(&path, b"png").unwrap();
        capture.abort();
        let _ = capture.await;
        assert!(!root.exists(), "cancelled capture left {}", root.display());
        // A late Shell handler finds no directory to create the file in.
        assert!(fs::File::create_new(&path).is_err());
    }

    #[test]
    fn forced_backend_reads_env_override() {
        let _guard = crate::pixelflux::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Start from neither name, whatever the caller's environment exports.
        std::env::remove_var(SCREENSHOT_BACKEND_ENV_STANDALONE);
        std::env::set_var(SCREENSHOT_BACKEND_ENV, "gnome-screenshot");
        assert_eq!(
            forced_backend().unwrap(),
            Some(ScreenshotBackend::GnomeScreenshot)
        );

        std::env::set_var(SCREENSHOT_BACKEND_ENV, "pixelflux");
        assert_eq!(
            forced_backend().unwrap(),
            Some(ScreenshotBackend::Pixelflux)
        );

        std::env::set_var(SCREENSHOT_BACKEND_ENV, "   ");
        assert_eq!(forced_backend().unwrap(), None);

        std::env::set_var(SCREENSHOT_BACKEND_ENV, "bogus");
        let error = forced_backend().unwrap_err();
        assert!(error.to_string().contains("not a recognized backend"));

        std::env::remove_var(SCREENSHOT_BACKEND_ENV);
        assert_eq!(forced_backend().unwrap(), None);

        // The standalone name is an alias; the Codex name wins when both are set.
        std::env::set_var(SCREENSHOT_BACKEND_ENV_STANDALONE, "gnome-screenshot");
        assert_eq!(
            forced_backend().unwrap(),
            Some(ScreenshotBackend::GnomeScreenshot)
        );
        std::env::set_var(SCREENSHOT_BACKEND_ENV, "x11");
        assert_eq!(forced_backend().unwrap(), Some(ScreenshotBackend::X11));
        std::env::set_var(SCREENSHOT_BACKEND_ENV, "  ");
        assert_eq!(
            forced_backend().unwrap(),
            Some(ScreenshotBackend::GnomeScreenshot)
        );
        std::env::set_var(SCREENSHOT_BACKEND_ENV_STANDALONE, "bogus");
        let error = forced_backend().unwrap_err();
        assert!(error
            .to_string()
            .contains("COMPUTER_USE_LINUX_SCREENSHOT_BACKEND"));

        std::env::remove_var(SCREENSHOT_BACKEND_ENV);
        std::env::remove_var(SCREENSHOT_BACKEND_ENV_STANDALONE);
        assert_eq!(forced_backend().unwrap(), None);
    }

    #[test]
    fn forced_backend_flag_treats_blank_as_unset() {
        assert!(!screenshot_backend_forced_value(None));
        assert!(!screenshot_backend_forced_value(Some("")));
        assert!(!screenshot_backend_forced_value(Some("   ")));
        assert!(screenshot_backend_forced_value(Some("portal")));
        assert!(screenshot_backend_forced_value(Some("bogus")));
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // current-thread test: other env tests wait on the lock.
    async fn screenshot_prefers_pixelflux_when_configured() {
        let _guard = crate::pixelflux::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let png = solid_png(4, 5);
        let payload = serde_json::json!({"data": base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &png,
        )})
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{payload}",
            len = payload.len(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut sock, response.as_bytes()).await;
        });
        std::env::set_var("PIXELFLUX_CU", port.to_string());
        std::env::set_var("PIXELFLUX_CU_TOKEN", "secret");
        std::env::remove_var(SCREENSHOT_BACKEND_ENV);
        std::env::remove_var(SCREENSHOT_BACKEND_ENV_STANDALONE);
        let capture = capture_screenshot_raw().await.unwrap();
        std::env::remove_var("PIXELFLUX_CU");
        std::env::remove_var("PIXELFLUX_CU_TOKEN");
        assert_eq!(capture.source, "pixelflux");
        assert_eq!((capture.width, capture.height), (4, 5));
    }

    #[test]
    fn request_token_is_portal_safe() {
        let token = request_token();
        assert!(token.starts_with("computer_use_linux_"));
        assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }

    #[test]
    fn reads_png_dimensions_from_ihdr() {
        let png = valid_png(3840, 1080);

        assert_eq!(png_dimensions(&png).unwrap(), (3840, 1080));
    }

    #[test]
    fn default_payload_downscales_long_edge() {
        let capture =
            prepare_screenshot_payload(raw_capture(solid_png(4000, 1000)), Default::default())
                .unwrap();

        assert_eq!((capture.width, capture.height), (1920, 480));
        assert_eq!(
            (capture.coordinate_width, capture.coordinate_height),
            (4000, 1000)
        );
        assert!(capture.resized);
        assert!(capture.bytes <= DEFAULT_SCREENSHOT_MAX_BYTES);
        assert!(capture.data_url.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn larger_bounded_request_can_keep_more_detail() {
        let capture = prepare_screenshot_payload(
            raw_capture(solid_png(3000, 1000)),
            ScreenshotPayloadOptions {
                max_width: Some(3000),
                max_height: Some(3000),
                max_bytes: Some(DEFAULT_SCREENSHOT_MAX_BYTES),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!((capture.width, capture.height), (3000, 1000));
        assert_eq!(
            (capture.coordinate_width, capture.coordinate_height),
            (3000, 1000)
        );
        assert!(!capture.resized);
    }

    #[test]
    fn byte_cap_downscales_until_payload_fits() {
        let capture = prepare_screenshot_payload(
            raw_capture(noisy_png(512, 512)),
            ScreenshotPayloadOptions {
                max_width: Some(512),
                max_height: Some(512),
                max_bytes: Some(20_000),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(capture.bytes <= 20_000);
        assert!(capture.width < 512);
        assert_eq!(
            (capture.coordinate_width, capture.coordinate_height),
            (512, 512)
        );
        assert!(capture.resized);
    }

    #[test]
    fn jpeg_format_compresses_when_requested() {
        let capture = prepare_screenshot_payload(
            raw_capture(noisy_png(512, 512)),
            ScreenshotPayloadOptions {
                max_width: Some(512),
                max_height: Some(512),
                max_bytes: Some(DEFAULT_SCREENSHOT_MAX_BYTES),
                format: Some(ScreenshotOutputFormat::Jpeg),
                quality: Some(60),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(capture.mime_type, "image/jpeg");
        assert_eq!(capture.format, ScreenshotOutputFormat::Jpeg);
        assert_eq!(capture.quality, Some(60));
        assert_eq!((capture.width, capture.height), (512, 512));
        assert_eq!(
            (capture.coordinate_width, capture.coordinate_height),
            (512, 512)
        );
        assert!(capture.bytes < capture.original_bytes);
        assert!(capture.data_url.starts_with("data:image/jpeg;base64,"));
    }

    #[tokio::test]
    async fn cancelled_queued_capture_removes_its_owned_file() {
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache"));
        let path = cache.join(format!(
            "cul-cancelled-capture-{}.png",
            getrandom::u64().unwrap()
        ));
        fs::create_dir_all(&cache).unwrap();
        fs::write(&path, valid_png(1, 1)).unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let (started, ready) = tokio::sync::oneshot::channel();
        let busy = tokio::spawn(run_image_task(move || {
            started.send(()).unwrap();
            wait.recv().unwrap();
            Ok(())
        }));
        ready.await.unwrap();
        let mut queued = tokio::spawn(read_png_as_capture(
            path.clone(),
            "owned-test-capture",
            ScreenshotCleanup::DeletePath(path.clone()),
        ));
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut queued)
            .await
            .is_err());
        queued.abort();
        assert!(queued.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        busy.await.unwrap().unwrap();
        let removed = !path.exists();
        let _ = fs::remove_file(path);
        assert!(removed, "cancelled screenshot left its owned file behind");
    }

    #[tokio::test]
    async fn portal_capture_removes_new_returned_path() {
        let path = test_path("portal-valid");
        let requested_at = SystemTime::now();
        // Linux filesystem timestamps can lag the wall clock by one tick.
        // A real portal round trip also separates request and file creation.
        tokio::time::sleep(Duration::from_millis(20)).await;
        fs::write(&path, valid_png(1, 1)).unwrap();
        let capture = read_portal_png_as_capture(
            path.clone(),
            PortalScreenshotRequest {
                requested_at,
                pictures: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(capture.source, "xdg-desktop-portal");
        let retained = path.exists();
        let _ = fs::remove_file(&path);
        assert!(!retained, "portal screenshot was left behind");
    }

    #[tokio::test]
    async fn portal_capture_removes_new_invalid_returned_path() {
        let path = test_path("portal-invalid");
        let requested_at = SystemTime::now();
        // Linux filesystem timestamps can lag the wall clock by one tick.
        // A real portal round trip also separates request and file creation.
        tokio::time::sleep(Duration::from_millis(20)).await;
        fs::write(&path, b"").unwrap();
        let error = read_portal_png_as_capture(
            path.clone(),
            PortalScreenshotRequest {
                requested_at,
                pictures: None,
            },
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("screenshot file was empty"));
        let retained = path.exists();
        let _ = fs::remove_file(&path);
        assert!(!retained, "failed portal screenshot was left behind");
    }

    #[tokio::test]
    async fn portal_capture_preserves_preexisting_returned_path() {
        let path = test_path("portal-existing");
        fs::write(&path, valid_png(1, 1)).unwrap();
        let requested_at = SystemTime::now();
        let capture = read_portal_png_as_capture(
            path.clone(),
            PortalScreenshotRequest {
                requested_at,
                pictures: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(capture.source, "xdg-desktop-portal");
        assert!(path.exists(), "preexisting user image was removed");
        let _ = fs::remove_file(path);
    }

    #[tokio::test]
    async fn portal_capture_cleans_same_tick_picture_and_preserves_existing_name() {
        let directory = test_path("portal-pictures");
        fs::create_dir_all(&directory).unwrap();
        let existing = directory.join("existing.png");
        fs::write(&existing, valid_png(1, 1)).unwrap();
        let pictures = PortalPicturesSnapshot::new(directory.clone()).unwrap();
        let path = directory.join("new.png");
        let request = PortalScreenshotRequest {
            requested_at: SystemTime::now(),
            pictures: Some(pictures),
        };
        fs::write(&path, valid_png(1, 1)).unwrap();
        let capture = read_portal_png_as_capture(path.clone(), request)
            .await
            .unwrap();
        assert_eq!(capture.source, "xdg-desktop-portal");
        assert!(!path.exists(), "same-tick portal capture was left behind");
        let pictures = PortalPicturesSnapshot::new(directory.clone()).unwrap();
        fs::remove_file(&existing).unwrap();
        fs::write(&existing, valid_png(1, 1)).unwrap();
        let request = PortalScreenshotRequest {
            requested_at: UNIX_EPOCH,
            pictures: Some(pictures),
        };
        read_portal_png_as_capture(existing.clone(), request)
            .await
            .unwrap();
        assert!(existing.exists(), "preexisting filename was removed");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn portal_cleanup_preserves_a_replacement_file() {
        let path = test_path("portal-replaced");
        fs::write(&path, valid_png(1, 1)).unwrap();
        let created = fs::metadata(&path).unwrap().created().unwrap();
        let cleanup = OwnedScreenshotCleanup::new(ScreenshotCleanup::PortalPath {
            path: path.clone(),
            request: PortalScreenshotRequest {
                requested_at: created,
                pictures: None,
            },
        });
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"user replacement").unwrap();
        drop(cleanup);
        let result = fs::read(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(result.unwrap(), b"user replacement");
    }

    #[tokio::test]
    async fn screenshot_reader_rejects_symlinks() {
        let target = test_path("symlink-target");
        let link = test_path("symlink-link");
        fs::write(&target, valid_png(1, 1)).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let error = read_png_as_capture(link.clone(), "test", ScreenshotCleanup::Preserve)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("failed to open screenshot file"));
        let _ = fs::remove_file(link);
        let _ = fs::remove_file(target);
    }

    #[tokio::test]
    async fn screenshot_reader_rejects_oversized_source_files() {
        let path = test_path("oversized-source");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_SCREENSHOT_SOURCE_BYTES + 1).unwrap();

        let error = read_png_as_capture(path.clone(), "test", ScreenshotCleanup::Preserve)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("over the"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn png_dimensions_reject_decompression_bomb_dimensions() {
        let png = valid_png(u32::MAX, u32::MAX);

        assert!(png_dimensions(&png)
            .unwrap_err()
            .to_string()
            .contains("pixel source limit"));
    }

    #[tokio::test]
    async fn gnome_capture_deletes_backend_temp_path_on_success() {
        let path = test_path("gnome-valid");
        fs::write(&path, valid_png(1, 1)).unwrap();

        let capture = read_png_as_capture(
            path.clone(),
            "gnome-shell",
            ScreenshotCleanup::DeletePath(path.clone()),
        )
        .await
        .unwrap();

        assert_eq!(capture.source, "gnome-shell");
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn gnome_capture_deletes_backend_temp_path_on_parse_failure() {
        let path = test_path("gnome-invalid");
        fs::write(&path, b"").unwrap();

        let error = read_png_as_capture(
            path.clone(),
            "gnome-shell",
            ScreenshotCleanup::DeletePath(path.clone()),
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("screenshot file was empty"));
        assert!(!path.exists());
    }

    #[test]
    fn gnome_failure_cleanup_removes_requested_temp_path() {
        let path = test_path("gnome-pre-read-failure");
        fs::write(&path, b"partial").unwrap();

        cleanup_gnome_requested_path(&path);

        assert!(!path.exists());
    }

    #[tokio::test]
    async fn gnome_deletes_requested_temp_path_and_preserves_unexpected_returned_path() {
        let requested = test_path("gnome-requested");
        let returned = test_path("gnome-returned");
        fs::write(&requested, b"partial").unwrap();
        fs::write(&returned, valid_png(1, 1)).unwrap();

        let capture = read_png_as_capture(
            returned.clone(),
            "gnome-shell",
            ScreenshotCleanup::DeletePath(requested.clone()),
        )
        .await
        .unwrap();

        assert_eq!(capture.source, "gnome-shell");
        assert!(!requested.exists());
        assert!(returned.exists());
        let _ = fs::remove_file(returned);
    }
}
