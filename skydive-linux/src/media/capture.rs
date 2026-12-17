//! The shared monitor as the pictures the model gets: the PipeWire stream
//! of the portal session, upright, scaled to the picture's size (or the
//! inspect size while an inspection runs), with a pointer in it; and what
//! goes into every encoded frame on its way out: the SEI stamps.
//!
//! **Sizes.** As macOS: `picture::Picture::of(Display{pixels, points})`,
//! the stream's upright pixels and the shared output's logical size. The
//! frames are scaled to `size` exactly; nothing is letterboxed or padded.
//! When the stream's size or turn changes, or the session says the
//! output's points changed, the picture is computed again; where it
//! changed the scaler's caps are switched on the running pipeline (the
//! encoder takes the new size on the same track) and a keyframe is asked
//! for. The first frame of the new picture that is sent is posted
//! (`Seen::Picture`) with its capture time. `inspect(size)` switches the
//! scaler to that size until `inspect_done()`; its first frame is posted
//! (`Seen::Inspecting`). A picture change while inspecting ends the
//! inspection. Only frames captured at or after a request count as its
//! first.
//!
//! A stream is the monitor either as the desktop shows it or as the panel
//! has it, turned, with a note of how (xdg-desktop-portal-wlr on a rotated
//! output); `pipewiresrc` passes the note on as the image orientation, and
//! the picture and the pointer's place in it are put upright by it.
//!
//! **Frames** go at a steady 30 a second, as macOS's do, the screen still
//! or not (fewer only where the stream says its monitor runs slower): the
//! compositor sends a frame on damage, at most one a frame time gets
//! through, and when none came for a frame time the last one is sent
//! again. A still screen costs the few bits of frames with nothing new. The heavy work, a monitor's worth of pixels a
//! frame, is done by the GPU where GStreamer's GL can be had without a
//! display (EGL surfaceless): the compositor's DMA-BUFs are imported,
//! never copied to the CPU, and only the small picture comes back. Without
//! GL the CPU does it.
//!
//! **Capture stamps.** Every frame is stamped where it leaves the source:
//! wall time for the abs-capture-time RTP extension and the session clock
//! for STIME; after the encoder, the two SEI messages of `sei` go into
//! each access unit.
//!
//! This is a part of the session's pipeline, as text, and the probes that
//! read and steer the stream. What the readings mean is not decided here:
//! they are posted.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_video as gst_video;
use gstreamer_video::VideoOrientationMethod as Orientation;

use super::abs_capture_time;
use super::sei;
use crate::desktop::Stream;
use crate::picture::{Display, Picture};

const CURSOR_PNG: &[u8] = include_bytes!("cursor.png");
/// The arrow's tip in the picture of it.
const CURSOR_TIP: i32 = 2;
/// The frames a second that go to the encoder: macOS's expected rate.
pub const FRAME_RATE: u32 = 30;
/// How long the screen goes without a frame before its last one is sent
/// again: a frame time, so that a still screen keeps the rate.
const KEEPALIVE_MS: u32 = 1000 / FRAME_RATE;

/// What the stream tells.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// The stream's upright size, first and after every change.
    Stream((u32, u32)),
    /// The first frame of a new picture went to the payloader: the first
    /// of the session, or the first after the stream or display changed.
    /// Its capture time, NTP ms.
    Picture {
        picture: Picture,
        captured_ntp_ms: u64,
    },
    /// The first frame at the inspect size went out.
    Inspecting {
        size: (u32, u32),
        captured_ntp_ms: u64,
    },
    /// Where a frame shows the pointer, in picture pixels.
    Cursor(f64, f64),
}

/// `pipewiresrc` passes the cursor position on from PipeWire 1.6 (seen
/// working in 1.6.12; 1.4 has no such code). Older plugins get the cursor
/// drawn by the compositor.
pub fn reads_cursor_position() -> bool {
    let Some(plugin) = gst::Registry::get().find_plugin("pipewire") else {
        return false;
    };
    let version = plugin.version();
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major, minor) >= (1, 6)
}

/// Who turns and scales the monitor's frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaler {
    /// GStreamer's GL on a surfaceless EGL display.
    Gpu,
    Cpu,
}

impl Scaler {
    pub fn name(self) -> &'static str {
        match self {
            Scaler::Gpu => "GPU",
            Scaler::Cpu => "CPU",
        }
    }
}

/// Have GStreamer's GL work without a display: EGL's surfaceless platform,
/// so frames are scaled on the GPU whatever the session's display is.
/// An environment the user set is kept.
///
/// # Safety
///
/// Changes the environment: call it before any other thread runs.
pub unsafe fn gl_without_display() {
    for (name, value) in [("GST_GL_WINDOW", "surfaceless"), ("GST_GL_PLATFORM", "egl")] {
        if std::env::var_os(name).is_none() {
            // SAFETY: the caller's promise that no other thread runs.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

/// Who scales the screen, decided once per process: `SKYDIVE_SCALER`
/// (`gpu` or `cpu`) where it is set, otherwise the GPU where GStreamer's GL
/// makes a context with no display (a frame drawn and read back is the
/// proof), otherwise the CPU. Says which on stderr, and why.
/// `gl_without_display` has been called.
pub fn scaler() -> Result<Scaler> {
    static FOUND: OnceLock<Result<Scaler, String>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let (scaler, why) = match std::env::var("SKYDIVE_SCALER").as_deref() {
                Ok("gpu") => (Scaler::Gpu, "SKYDIVE_SCALER=gpu".to_string()),
                Ok("cpu") => (Scaler::Cpu, "SKYDIVE_SCALER=cpu".to_string()),
                Ok(other) => return Err(format!("SKYDIVE_SCALER is gpu or cpu, not {other:?}")),
                Err(_) => match gl_works() {
                    Ok(true) => (Scaler::Gpu, "GL works without a display".to_string()),
                    Ok(false) => (
                        Scaler::Cpu,
                        "GL drew no frame without a display".to_string(),
                    ),
                    Err(err) => (Scaler::Cpu, format!("no GL without a display: {err:#}")),
                },
            };
            eprintln!(
                "skydive: the screen is scaled on the {}: {why}",
                scaler.name()
            );
            Ok(scaler)
        })
        .clone()
        .map_err(|err| anyhow!(err))
}

/// Whether GStreamer's GL draws and reads back a frame with no display.
fn gl_works() -> Result<bool> {
    let probe = gst::parse::launch(
        "gltestsrc num-buffers=1 ! video/x-raw(memory:GLMemory),width=64,height=64 \
         ! glcolorscale ! video/x-raw(memory:GLMemory),width=32,height=32 \
         ! gldownload ! fakesink",
    )?;
    probe.set_state(gst::State::Playing)?;
    let ended = probe.bus().and_then(|bus| {
        bus.timed_pop_filtered(
            gst::ClockTime::from_seconds(5),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
    });
    let _ = probe.set_state(gst::State::Null);
    Ok(matches!(
        ended.as_ref().map(|message| message.view()),
        Some(gst::MessageView::Eos(_))
    ))
}

/// The picture of the pointer that the pipeline draws, in a file of this
/// session; gone with it.
pub struct CursorImage(PathBuf);

impl CursorImage {
    pub fn write(dir: &Path, session: u64) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("cursor-{session}.png"));
        std::fs::write(&path, CURSOR_PNG).context("writing the pointer picture")?;
        Ok(Self(path))
    }
}

impl Drop for CursorImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The name of the element the screen share comes in through.
pub const SOURCE: &str = "capture";
/// The queue that hands frames on at most `FRAME_RATE` a second.
const PACER: &str = "pacer";
/// The elements that size the picture: the last step, and on the GPU the
/// halving before it. Both are set again when the size changes.
const SCALED: &str = "scaled";
const HALVED: &str = "halved";

fn scaled_caps(memory: &str, (width, height): (u32, u32)) -> String {
    format!("video/x-raw{memory},width={width},height={height},pixel-aspect-ratio=1/1")
}

const GL: &str = "(memory:GLMemory)";

/// The GPU's first step: twice the picture where the frame is at least
/// that large (one linear step from a 4K monitor would skip pixels of
/// text, and a halving is an exact average), the picture itself where it
/// is not.
fn halved_size((width, height): (u32, u32), frame: Option<(u32, u32)>) -> (u32, u32) {
    match frame {
        Some((fw, fh)) if fw >= width * 2 && fh >= height * 2 => (width * 2, height * 2),
        Some(_) => (width, height),
        None => (width * 2, height * 2),
    }
}

/// The pipeline text from the shared monitor to raw frames of `size`, at
/// most `FRAME_RATE` a second, the last one again when none comes. `cursor` is given where the
/// stream reports the pointer instead of showing it.
pub fn branch(
    pipewire: BorrowedFd,
    stream: &Stream,
    size: (u32, u32),
    cursor: Option<&CursorImage>,
    scaler: Scaler,
) -> String {
    let (fd, node) = (pipewire.as_raw_fd(), stream.node);
    // The monitor's own size is stated as the preference and any other is
    // accepted. Without it the scaler below proposes the video's size, and
    // a compositor that lets a stream choose (KWin up to 6.8.4 on a virtual
    // output) resizes the output to it. The portal's size is logical; a
    // HiDPI stream differs from it and falls through to the next entry. The
    // rate is capped at the source, so a 144 Hz monitor is not copied 144
    // times a second to be thinned out afterwards. With GL the compositor's
    // DMA-BUFs come first.
    let (mw, mh) = stream.size;
    let fps = FRAME_RATE;
    let raw = |memory: &str| {
        format!(
            "video/x-raw{memory},width={mw},height={mh},max-framerate={fps}/1; \
             video/x-raw{memory},max-framerate={fps}/1; video/x-raw{memory}"
        )
    };
    let caps = match scaler {
        Scaler::Gpu => format!("{}; {}", raw("(memory:DMABuf)"), raw("")),
        Scaler::Cpu => raw(""),
    };
    // The picture is put upright before it is scaled: the picture's size
    // is the upright one.
    let scale = match scaler {
        Scaler::Gpu => format!(
            "glupload ! glcolorconvert ! glvideoflip video-direction=auto \
             ! glcolorscale ! capsfilter name={HALVED} caps=\"{}\" \
             ! glcolorscale ! capsfilter name={SCALED} caps=\"{}\" ! gldownload",
            scaled_caps(GL, halved_size(size, None)),
            scaled_caps(GL, size),
        ),
        // The monitor fills the picture exactly: a stream whose caps leave
        // the pixel shape open must not get borders of its own.
        Scaler::Cpu => format!(
            "videoconvert ! videoflip video-direction=auto ! videoscale add-borders=false \
             ! capsfilter name={SCALED} caps=\"{}\"",
            scaled_caps("", size),
        ),
    };
    let cursor = cursor.map_or_else(String::new, |image| {
        format!(
            "! videoconvert ! gdkpixbufoverlay name=cursor location=\"{}\" offset-x=-100 offset-y=-100 ",
            image.0.display()
        )
    });
    format!(
        "pipewiresrc name={SOURCE} fd={fd} path={node} do-timestamp=true keepalive-time={KEEPALIVE_MS} \
           ! capsfilter caps=\"{caps}\" \
           ! queue name={PACER} max-size-buffers=1 max-size-bytes=0 max-size-time=0 leaky=downstream \
           ! {scale} {cursor}"
    )
}

/// Size the frames anew in a running pipeline; `frame` is the upright
/// stream's size, where known. The encoder takes the new frames as they
/// come, on the same track.
pub fn set_size(pipeline: &gst::Pipeline, size: (u32, u32), frame: Option<(u32, u32)>) {
    let gpu = pipeline.by_name(HALVED).is_some();
    let memory = if gpu { GL } else { "" };
    for (name, size) in [(HALVED, halved_size(size, frame)), (SCALED, size)] {
        if let Some(filter) = pipeline.by_name(name)
            && let Ok(caps) = scaled_caps(memory, size).parse::<gst::Caps>()
        {
            let unchanged = filter
                .property::<Option<gst::Caps>>("caps")
                .is_some_and(|now| now == caps);
            if !unchanged {
                filter.set_property("caps", caps);
            }
        }
    }
}

/// Where a point of a frame is once the frame is upright, and the upright
/// frame's size: what `videoflip` does to the picture, done to a place.
fn upright(
    orientation: Orientation,
    (x, y): (f64, f64),
    (width, height): (f64, f64),
) -> ((f64, f64), (f64, f64)) {
    match orientation {
        Orientation::_90r => ((height - y, x), (height, width)),
        Orientation::_180 => ((width - x, height - y), (width, height)),
        Orientation::_90l => ((y, width - x), (height, width)),
        Orientation::Horiz => ((width - x, y), (width, height)),
        Orientation::Vert => ((x, height - y), (width, height)),
        Orientation::UlLr => ((y, x), (height, width)),
        Orientation::UrLl => ((height - y, width - x), (height, width)),
        _ => ((x, y), (width, height)),
    }
}

/// Where the stream's pointer goes: the arrow's offset in the frames made
/// now (`drawn` wide: the picture, or an inspection), and the place in the
/// picture's pixels (`picture` wide) that the witness is told, whatever
/// size the frames are made at.
fn cursor_place(
    orientation: Orientation,
    at: (f64, f64),
    frame: (f64, f64),
    drawn: u32,
    picture: Option<u32>,
) -> ((i32, i32), Option<(f64, f64)>) {
    let ((x, y), (width, _)) = upright(orientation, at, frame);
    let width = width.max(1.0);
    let scale = drawn as f64 / width;
    let offset = (
        (x * scale).round() as i32 - CURSOR_TIP,
        (y * scale).round() as i32 - CURSOR_TIP,
    );
    let seen = picture.map(|picture| {
        let scale = picture as f64 / width;
        (x * scale, y * scale)
    });
    (offset, seen)
}

fn frame_size(caps: &gst::CapsRef) -> Option<(f64, f64)> {
    let caps = caps.structure(0)?;
    Some((
        caps.get::<i32>("width").ok()? as f64,
        caps.get::<i32>("height").ok()? as f64,
    ))
}

/// The frame rate the stream's monitor runs at, where its caps say:
/// PipeWire states the most it sends as `max-framerate`, a fixed rate as
/// `framerate`.
fn stream_fps(caps: &gst::CapsRef) -> Option<f64> {
    let caps = caps.structure(0)?;
    ["max-framerate", "framerate"]
        .into_iter()
        .find_map(|field| {
            let rate = caps.get::<gst::Fraction>(field).ok()?;
            let fps = rate.numer() as f64 / rate.denom().max(1) as f64;
            (fps > 0.0).then_some(fps)
        })
}

/// The frames a second that go to the encoder: macOS's 30, fewer where the
/// monitor runs slower, never more.
pub fn frame_rate(stream_fps: Option<f64>) -> f64 {
    stream_fps.map_or(FRAME_RATE as f64, |fps| fps.min(FRAME_RATE as f64))
}

/// The stream as it is read: how its frames are turned and their size.
#[derive(Clone, Copy)]
struct Shape {
    orientation: Orientation,
    frame: Option<(f64, f64)>,
}

impl Shape {
    fn upright(&self) -> Option<(u32, u32)> {
        let (_, (width, height)) = upright(self.orientation, (0.0, 0.0), self.frame?);
        Some((width as u32, height as u32))
    }
}

/// The sizes the frames are made at, and the requests whose first frame
/// is waited for.
#[derive(Debug)]
struct Sizing {
    /// The shared output's logical size.
    points: (f64, f64),
    /// The stream's upright size, once known.
    pixels: Option<(u32, u32)>,
    picture: Option<Picture>,
    inspect: Option<(u32, u32)>,
    /// Since when (wall time, Unix ns) the first frame of the picture, and
    /// of the inspection, is waited for.
    picture_since: Option<u64>,
    inspect_since: Option<u64>,
    /// What the scaler was set to before the picture was known.
    guess: (u32, u32),
    /// A frame has been sent: changes ask for a keyframe from now on.
    sending: bool,
}

impl Sizing {
    fn new(points: (f64, f64), guess: (u32, u32)) -> Self {
        Self {
            points,
            pixels: None,
            picture: None,
            inspect: None,
            picture_since: None,
            inspect_since: None,
            guess,
            sending: false,
        }
    }

    /// The size frames are made at now.
    fn size(&self) -> (u32, u32) {
        self.inspect
            .or(self.picture.map(|picture| picture.size))
            .unwrap_or(self.guess)
    }

    /// Compute the picture again; whether it changed. A change ends an
    /// inspection.
    fn recompute(&mut self, now_ns: u64) -> bool {
        let Some(pixels) = self.pixels else {
            return false;
        };
        let picture = Picture::of(Display {
            pixels,
            points: self.points,
        });
        if self.picture == Some(picture) {
            return false;
        }
        self.picture = Some(picture);
        self.picture_since = Some(now_ns);
        self.inspect = None;
        self.inspect_since = None;
        true
    }

    /// A frame of `size` captured at `captured_ns` (Unix) was sent: what is
    /// to be told of it.
    fn sent(&mut self, size: (u32, u32), captured_ns: u64) -> Vec<Seen> {
        self.sending = true;
        let captured_ntp_ms = crate::clock::ntp_ms_of_unix_ms(captured_ns / 1_000_000);
        let mut seen = Vec::new();
        if let (Some(since), Some(picture)) = (self.picture_since, self.picture)
            && captured_ns >= since
            && (size == picture.size || Some(size) == self.inspect)
        {
            self.picture_since = None;
            seen.push(Seen::Picture {
                picture,
                captured_ntp_ms,
            });
        }
        if let (Some(since), Some(inspect)) = (self.inspect_since, self.inspect)
            && captured_ns >= since
            && size == inspect
        {
            self.inspect_since = None;
            seen.push(Seen::Inspecting {
                size,
                captured_ntp_ms,
            });
        }
        seen
    }
}

/// The screen branch of a running pipeline: its sizes and its stamps.
pub struct Screen {
    pipeline: gst::glib::WeakRef<gst::Pipeline>,
    sizing: Arc<Mutex<Sizing>>,
    /// The encoder's output, where keyframes are asked for.
    encoder: gst::Pad,
    frames: Arc<AtomicU64>,
}

impl Screen {
    /// Read the stream of a built pipeline: stamp capture times, hand
    /// frames on at most `frame_rate` a second, size the picture as the
    /// stream comes, draw the pointer where the stream carries its
    /// position, and put the SEI into every access unit leaving `encoded`
    /// (byte-stream, one access unit a buffer). `encoder` is the encoder's
    /// source pad; `points` the shared output's logical size; `guess` the
    /// size the branch was built with.
    pub fn watch(
        pipeline: &gst::Pipeline,
        encoder: gst::Pad,
        encoded: &gst::Pad,
        points: (f64, f64),
        guess: (u32, u32),
        seen: impl Fn(Seen) + Send + Sync + 'static,
    ) -> Result<Self> {
        let seen = Arc::new(seen);
        let capture = pipeline.by_name(SOURCE).context("the capture branch")?;
        let pad = capture
            .static_pad("src")
            .context("pipewiresrc has no source pad")?;
        abs_capture_time::stamp_captures(&pad);
        let spacing = Arc::new(AtomicU64::new(nanos(frame_rate(None))));
        pace(pipeline, spacing.clone())?;
        let sizing = Arc::new(Mutex::new(Sizing::new(points, guess)));
        let frames = Arc::new(AtomicU64::new(0));
        let screen = Self {
            pipeline: pipeline.downgrade(),
            sizing: sizing.clone(),
            encoder,
            frames: frames.clone(),
        };

        // How the stream's frames are turned and how large they are: said
        // before the first of them, and again whenever the monitor changes.
        // The scaler is set here, before the frame of the new size reaches
        // it.
        let shape = Arc::new(Mutex::new(Shape {
            orientation: Orientation::Identity,
            frame: None,
        }));
        let (reshaped, said, steer) = (shape.clone(), seen.clone(), screen.steering());
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
            let mut shape = lock(&reshaped);
            let before = shape.upright();
            match info.event().map(|event| event.view()) {
                Some(gst::EventView::Tag(tag)) => {
                    if let Some(orientation) = Orientation::from_tag(tag.tag()) {
                        shape.orientation = orientation;
                    }
                }
                Some(gst::EventView::Caps(caps)) => {
                    shape.frame = frame_size(caps.caps());
                    spacing.store(
                        nanos(frame_rate(stream_fps(caps.caps()))),
                        Ordering::Relaxed,
                    );
                }
                _ => return gst::PadProbeReturn::Ok,
            }
            let after = shape.upright();
            drop(shape);
            if after != before
                && let Some(size) = after
            {
                said(Seen::Stream(size));
                steer.change(|sizing| {
                    sizing.pixels = Some(size);
                    sizing.recompute(crate::clock::unix_ns_now())
                });
            }
            gst::PadProbeReturn::Ok
        });

        let overlay = pipeline.by_name("cursor");
        let (counted, sized, said) = (frames, sizing.clone(), seen.clone());
        pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
            counted.fetch_add(1, Ordering::Relaxed);
            let Some(overlay) = &overlay else {
                return gst::PadProbeReturn::Ok;
            };
            let Some(rect) = info.buffer().and_then(|buffer| {
                buffer
                    .iter_meta::<gst_video::VideoRegionOfInterestMeta>()
                    .find(|meta| meta.roi_type() == "cursor")
                    .map(|meta| meta.rect())
            }) else {
                return gst::PadProbeReturn::Ok;
            };
            // The pointer's place is in the frame as the stream has it.
            let Some(frame) = pad.current_caps().and_then(|caps| frame_size(&caps)) else {
                return gst::PadProbeReturn::Ok;
            };
            let orientation = lock(&shape).orientation;
            let (picture, out) = {
                let sizing = lock(&sized);
                (sizing.picture.map(|picture| picture.size), sizing.size())
            };
            let (offset, seen) = cursor_place(
                orientation,
                (rect.0 as f64, rect.1 as f64),
                frame,
                out.0,
                picture.map(|picture| picture.0),
            );
            overlay.set_property("offset-x", offset.0);
            overlay.set_property("offset-y", offset.1);
            if let Some((x, y)) = seen {
                said(Seen::Cursor(x, y));
            }
            gst::PadProbeReturn::Ok
        });

        stamp_access_units(encoded, sizing, seen);
        Ok(screen)
    }

    fn steering(&self) -> Steering {
        Steering {
            pipeline: self.pipeline.clone(),
            sizing: self.sizing.clone(),
            encoder: self.encoder.clone(),
        }
    }

    /// The shared output's logical size changed (a new scale or mode).
    pub fn set_points(&self, points: (f64, f64)) {
        self.steering().change(|sizing| {
            sizing.points = points;
            sizing.recompute(crate::clock::unix_ns_now())
        });
    }

    /// Send frames of `size` until `inspect_done`; the first one captured
    /// from now on is posted as `Seen::Inspecting`.
    pub fn inspect(&self, size: (u32, u32)) {
        self.steering().change(|sizing| {
            sizing.inspect = Some(size);
            sizing.inspect_since = Some(crate::clock::unix_ns_now());
            true
        });
    }

    /// Back to the picture's size.
    pub fn inspect_done(&self) {
        self.steering().change(|sizing| {
            let was = sizing.inspect.take().is_some();
            sizing.inspect_since = None;
            was
        });
    }

    /// The picture, once the stream's size is known.
    pub fn picture(&self) -> Option<Picture> {
        lock(&self.sizing).picture
    }

    /// The size frames are made at now: the picture's or the inspection's.
    pub fn size(&self) -> (u32, u32) {
        lock(&self.sizing).size()
    }

    /// Frames the stream has delivered.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }
}

/// What changes the sizes of a running pipeline, from any thread.
#[derive(Clone)]
struct Steering {
    pipeline: gst::glib::WeakRef<gst::Pipeline>,
    sizing: Arc<Mutex<Sizing>>,
    encoder: gst::Pad,
}

impl Steering {
    /// Apply `change`; where it says something changed, set the scaler to
    /// the size now wanted and, once frames are going, ask for a keyframe.
    fn change(&self, change: impl FnOnce(&mut Sizing) -> bool) {
        let (size, frame, keyframe) = {
            let mut sizing = lock(&self.sizing);
            if !change(&mut sizing) {
                return;
            }
            (sizing.size(), sizing.pixels, sizing.sending)
        };
        if let Some(pipeline) = self.pipeline.upgrade() {
            set_size(&pipeline, size, frame);
        }
        if keyframe {
            self.encoder.send_event(
                gst_video::UpstreamForceKeyUnitEvent::builder()
                    .all_headers(true)
                    .build(),
            );
        }
    }
}

/// Put STIME and the second SEI into every access unit leaving `pad`, and
/// tell the first frames of new sizes.
fn stamp_access_units(
    pad: &gst::Pad,
    sizing: Arc<Mutex<Sizing>>,
    seen: Arc<dyn Fn(Seen) + Send + Sync>,
) {
    let sampler = Mutex::new(sei::Sampler::default());
    let sets = Mutex::new(sei::ParameterSets::default());
    pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
        let Some(gst::PadProbeData::Buffer(buffer)) = info.data.as_mut() else {
            return gst::PadProbeReturn::Ok;
        };
        let captured_ns = abs_capture_time::captured_at(buffer);
        let sent_us = abs_capture_time::session_us_now();
        let captured_us = abs_capture_time::captured_session_us(buffer).unwrap_or(sent_us);
        let stamp = sei::Stamp {
            capture_ntp64: abs_capture_time::ntp64(
                captured_ns.unwrap_or_else(crate::clock::unix_ns_now),
            ),
            sent_us,
            sampled_us: lock(&sampler).sample(captured_us),
        };
        let stamped = buffer
            .map_readable()
            .ok()
            .and_then(|au| sei::insert(&au, stamp, &mut lock(&sets)));
        if let Some(stamped) = stamped {
            let mut out = gst::Buffer::from_mut_slice(stamped);
            {
                let out = out.get_mut().expect("a new buffer is writable");
                let _ = buffer.copy_into(
                    out,
                    gst::BufferCopyFlags::FLAGS
                        | gst::BufferCopyFlags::TIMESTAMPS
                        | gst::BufferCopyFlags::META,
                    ..,
                );
            }
            *buffer = out;
        }
        let size = pad.current_caps().and_then(|caps| frame_size(&caps));
        if let (Some((width, height)), Some(captured_ns)) = (size, captured_ns) {
            let told = lock(&sizing).sent((width as u32, height as u32), captured_ns);
            for what in told {
                seen(what);
            }
        }
        gst::PadProbeReturn::Ok
    });
}

fn nanos(fps: f64) -> u64 {
    (1e9 / fps.max(1.0)) as u64
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Hand frames on from the pacer at most one per `spacing` (ns). The
/// pacer keeps the newest frame while its thread waits, so the last frame
/// of a burst is never the one left out.
fn pace(pipeline: &gst::Pipeline, spacing: Arc<AtomicU64>) -> Result<()> {
    let pacer = pipeline
        .by_name(PACER)
        .context("the capture branch's pacer")?;
    // A new picture or inspect size is the scaler's business: the source
    // keeps its format. Let through, a RECONFIGURE makes pipewiresrc
    // disconnect and negotiate its stream anew, dropping the last frame a
    // still screen is kept alive with.
    pacer
        .static_pad("sink")
        .context("the capture branch's pacer")?
        .add_probe(gst::PadProbeType::EVENT_UPSTREAM, |_, info| {
            match info.event().map(|event| event.view()) {
                Some(gst::EventView::Reconfigure(_)) => gst::PadProbeReturn::Drop,
                _ => gst::PadProbeReturn::Ok,
            }
        });
    let pad = pacer
        .static_pad("src")
        .context("the capture branch's pacer")?;
    let last = Mutex::new(None::<Instant>);
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        let mut last = lock(&last);
        let spacing = Duration::from_nanos(spacing.load(Ordering::Relaxed));
        if let Some(due) = last.map(|at| at + spacing) {
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
        }
        *last = Some(Instant::now());
        gst::PadProbeReturn::Ok
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_in_a_turned_frame_is_put_upright_with_the_picture() {
        // A 1920x1080 panel on its side: the frame is the panel's, the
        // picture 1080x1920.
        let frame = (1920.0, 1080.0);
        let at = |orientation, point| upright(orientation, point, frame);
        // Turned clockwise, the frame's top left is the picture's top right
        // and its bottom left the picture's top left.
        assert_eq!(
            at(Orientation::_90r, (0.0, 0.0)),
            ((1080.0, 0.0), (1080.0, 1920.0))
        );
        assert_eq!(at(Orientation::_90r, (0.0, 1080.0)).0, (0.0, 0.0));
        assert_eq!(at(Orientation::_90r, (100.0, 1000.0)).0, (80.0, 100.0));
        // Turned the other way, the frame's top right is the picture's top
        // left.
        assert_eq!(
            at(Orientation::_90l, (1920.0, 0.0)),
            ((0.0, 0.0), (1080.0, 1920.0))
        );
        assert_eq!(at(Orientation::_90l, (100.0, 1000.0)).0, (1000.0, 1820.0));
        assert_eq!(
            at(Orientation::_180, (100.0, 1000.0)),
            ((1820.0, 80.0), frame)
        );
        assert_eq!(at(Orientation::Horiz, (100.0, 1000.0)).0, (1820.0, 1000.0));
        assert_eq!(at(Orientation::Vert, (100.0, 1000.0)).0, (100.0, 80.0));
        // Across the diagonals.
        assert_eq!(
            at(Orientation::UlLr, (100.0, 1000.0)),
            ((1000.0, 100.0), (1080.0, 1920.0))
        );
        assert_eq!(at(Orientation::UrLl, (1920.0, 0.0)).0, (1080.0, 0.0));
        assert_eq!(at(Orientation::UrLl, (100.0, 1000.0)).0, (80.0, 1820.0));
        assert_eq!(
            at(Orientation::Identity, (100.0, 1000.0)),
            ((100.0, 1000.0), frame)
        );
    }

    #[test]
    fn the_pointer_is_told_in_picture_pixels_whatever_the_frames_are_made_at() {
        // A 2560x1440 monitor at 1.5 (niri): picture 1024 wide, an
        // inspection's frames 1344 wide.
        let frame = (2560.0, 1440.0);
        let at = (1280.0, 720.0);
        let (offset, seen) = cursor_place(Orientation::Identity, at, frame, 1024, Some(1024));
        assert_eq!(seen, Some((512.0, 288.0)));
        assert_eq!(offset, (512 - CURSOR_TIP, 288 - CURSOR_TIP));
        // During an inspection the arrow is drawn on the larger frames, but
        // the witness still gets the picture's pixels: a place scaled by the
        // inspection would be off the hands' trail, a hand that is not there.
        let (offset, seen) = cursor_place(Orientation::Identity, at, frame, 1344, Some(1024));
        assert_eq!(seen, Some((512.0, 288.0)));
        assert_eq!(offset, (672 - CURSOR_TIP, 378 - CURSOR_TIP));
        // A monitor on its side: the frame is the panel's, the place upright.
        let (_, seen) = cursor_place(Orientation::_90r, (0.0, 1440.0), frame, 576, Some(576));
        assert_eq!(seen, Some((0.0, 0.0)));
        // Before the first picture nothing is told.
        assert_eq!(
            cursor_place(Orientation::Identity, at, frame, 1024, None).1,
            None
        );
    }

    /// Run the capture branch, from its first filter on, behind frames of
    /// our own for the screen share: four pixels by two, the top left one
    /// white, said to be turned a quarter. The pictures of the upright
    /// two-by-four monitor come back: one per frame, `between` run after
    /// the first.
    fn through_the_branch(
        scaler: Scaler,
        size: (u32, u32),
        between: impl FnOnce(&gst::Pipeline),
        frames: usize,
    ) -> Vec<gst::Sample> {
        gst::init().unwrap();
        let stream = Stream {
            node: 0,
            size: (2, 4),
            position: None,
            mapping_id: None,
            cursor_metadata: false,
        };
        let fd = std::fs::File::open("/dev/null").unwrap();
        let text = branch(std::os::fd::AsFd::as_fd(&fd), &stream, size, None, scaler);
        assert!(!text.contains("videobox"), "nothing is letterboxed");
        let (_, tail) = text.split_once("! capsfilter").unwrap();
        let pipeline = gst::parse::launch(&format!(
            "appsrc name=in format=time \
               caps=\"video/x-raw,format=BGRx,width=4,height=2,framerate=30/1\" \
             ! taginject tags=\"image-orientation=rotate-90\" ! capsfilter{tail} \
             ! videoconvert ! video/x-raw,format=BGRx ! appsink name=out sync=false"
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let (source, out) = (
            pipeline.by_name("in").unwrap(),
            pipeline.by_name("out").unwrap(),
        );
        pipeline.set_state(gst::State::Playing).unwrap();
        let mut samples = Vec::new();
        let mut between = Some(between);
        for index in 0..frames {
            let mut pixels = vec![0u8; 4 * 2 * 4];
            pixels[..4].fill(255);
            let mut frame = gst::Buffer::from_slice(pixels);
            {
                let frame = frame.get_mut().unwrap();
                frame.set_pts(gst::ClockTime::from_mseconds(index as u64 * 33));
                abs_capture_time::stamp(frame, 1_234_000_000);
            }
            let flow = source.emit_by_name::<gst::FlowReturn>("push-buffer", &[&frame]);
            assert_eq!(flow, gst::FlowReturn::Ok);
            samples.push(
                out.emit_by_name::<Option<gst::Sample>>("pull-sample", &[])
                    .unwrap(),
            );
            if let Some(between) = between.take() {
                between(&pipeline);
            }
        }
        pipeline.set_state(gst::State::Null).unwrap();
        samples
    }

    fn size_of(sample: &gst::Sample) -> (i32, i32) {
        let caps = sample.caps().unwrap().structure(0).unwrap();
        (caps.get("width").unwrap(), caps.get("height").unwrap())
    }

    fn check_the_picture(scaler: Scaler) {
        let samples = through_the_branch(scaler, (20, 40), |_| {}, 1);
        let sample = &samples[0];
        assert_eq!(size_of(sample), (20, 40), "scaled to the size, no bars");
        let buffer = sample.buffer().unwrap();
        // The capture time goes all the way through, to the encoder.
        assert_eq!(abs_capture_time::captured_at(buffer), Some(1_234_000_000));
        let picture = buffer.map_readable().unwrap();
        let white = |x: usize, y: usize| picture[(y * 20 + x) * 4] > 127;
        // A source pixel is 10 square; the white one is now the top right.
        assert!(white(15, 5), "the white pixel, upright");
        assert!(!white(5, 5), "the top left");
        assert!(!white(15, 25), "below it");
    }

    #[test]
    fn the_picture_is_upright_and_fills_the_frame() {
        check_the_picture(Scaler::Cpu);
    }

    /// GL needs `GST_GL_WINDOW=surfaceless` in the environment, as the
    /// helper sets it; without it, or without a GPU, there is nothing to
    /// check.
    #[test]
    fn the_gpu_makes_the_same_picture() {
        gst::init().unwrap();
        if std::env::var_os("GST_GL_WINDOW").is_none() || scaler().ok() != Some(Scaler::Gpu) {
            eprintln!("no surfaceless GL here: not checked");
            return;
        }
        check_the_picture(Scaler::Gpu);
    }

    #[test]
    fn a_running_branch_switches_size() {
        let samples = through_the_branch(
            Scaler::Cpu,
            (20, 40),
            |pipeline| set_size(pipeline, (30, 60), Some((2, 4))),
            2,
        );
        assert_eq!(size_of(&samples[0]), (20, 40));
        assert_eq!(size_of(&samples[1]), (30, 60));
    }

    #[test]
    fn the_gpu_halves_only_what_is_twice_as_large() {
        assert_eq!(halved_size((1024, 576), Some((2560, 1440))), (2048, 1152));
        assert_eq!(halved_size((1504, 846), Some((1920, 1080))), (1504, 846));
        assert_eq!(halved_size((1024, 576), None), (2048, 1152));
    }

    #[test]
    fn the_rate_is_60_or_the_monitors() {
        gst::init().unwrap();
        assert_eq!(frame_rate(None), 30.0);
        assert_eq!(frame_rate(Some(144.0)), 30.0);
        assert_eq!(frame_rate(Some(24.0)), 24.0);
        let caps = gst::Caps::builder("video/x-raw")
            .field("framerate", gst::Fraction::new(0, 1))
            .field("max-framerate", gst::Fraction::new(48, 1))
            .build();
        assert_eq!(stream_fps(&caps), Some(48.0));
        let caps = gst::Caps::builder("video/x-raw")
            .field("framerate", gst::Fraction::new(0, 1))
            .build();
        assert_eq!(stream_fps(&caps), None);
    }

    const MS: u64 = 1_000_000;

    #[test]
    fn the_first_frame_of_a_picture_is_told_once() {
        // niri at 1.5: 2560x1440 pixels, 1706.67x960 points.
        let mut sizing = Sizing::new((1706.67, 960.0), (1024, 576));
        assert!(!sizing.recompute(0), "no picture before the stream's size");
        sizing.pixels = Some((2560, 1440));
        assert!(sizing.recompute(10 * MS));
        let picture = sizing.picture.unwrap();
        assert_eq!(picture.size, (1024, 576));
        assert_eq!(picture.inspect, Some((1344, 756)));
        assert!(!sizing.recompute(11 * MS), "the same picture is no change");
        assert_eq!(sizing.sent((1024, 576), 9 * MS), [], "captured before");
        let told = sizing.sent((1024, 576), 12 * MS);
        assert_eq!(
            told,
            [Seen::Picture {
                picture,
                captured_ntp_ms: crate::clock::ntp_ms_of_unix_ms(12)
            }]
        );
        assert_eq!(sizing.sent((1024, 576), 13 * MS), []);
    }

    #[test]
    fn an_inspection_is_told_by_its_first_frame_captured_after_it_began() {
        let mut sizing = Sizing::new((1920.0, 1080.0), (1024, 576));
        sizing.pixels = Some((1920, 1080));
        sizing.recompute(0);
        sizing.sent((1024, 576), MS);
        sizing.inspect = Some((1504, 846));
        sizing.inspect_since = Some(100 * MS);
        assert_eq!(sizing.size(), (1504, 846));
        assert_eq!(sizing.sent((1024, 576), 101 * MS), [], "the old size");
        assert_eq!(sizing.sent((1504, 846), 99 * MS), [], "captured before");
        assert_eq!(
            sizing.sent((1504, 846), 102 * MS),
            [Seen::Inspecting {
                size: (1504, 846),
                captured_ntp_ms: crate::clock::ntp_ms_of_unix_ms(102)
            }]
        );
        // A new display ends it.
        sizing.points = (960.0, 540.0);
        assert!(sizing.recompute(200 * MS));
        assert_eq!(sizing.inspect, None);
        assert_eq!(sizing.size(), sizing.picture.unwrap().size);
    }
}
