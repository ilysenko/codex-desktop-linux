//! The session's media: the screen and the microphone up over WebRTC, and
//! the data channel the two sides talk on. Nothing comes down but the data
//! channel: the model's voice is never played.
//!
//! One GStreamer pipeline, owned by the session and built whole before it
//! plays: nothing is added to it or taken from it while it runs (but a
//! sink for whatever the server sends down). Its threads tell the session
//! what happens by posting events; nothing here waits on the session.
//!
//! # API
//!
//! - `init()` once per process; `Media::start(setup, post)` builds and
//!   plays the pipeline, or says why not (`NoMedia`).
//! - `set_answer(sdp)` gives the server's answer to the `Offer`.
//! - `send(&json)` / `send_raw(text)`: one message down the data channel;
//!   `send_raw` sends the text exactly as given (the session's
//!   `{"type":"audio_clear"}` literal).
//! - `set_voice(on)`: the microphone's sender. Off, no RTP goes out at all
//!   (macOS's inactive sender); on, the mic's audio from that moment on.
//!   Turning it off drops what is pending. The session sends
//!   `audio_clear` itself.
//! - `set_points(points)`: the shared output's logical size changed.
//! - `inspect(size)` / `inspect_done()`: frames at the inspect size on the
//!   same track, until done.
//! - `picture()`, `frame_size()`, `equipment()`, `voice()`.
//! - `close()`: end the stream (EOS); `Eos` follows. Dropping `Media`
//!   stops the pipeline at once.
//!
//! # Events (`MediaEvent`)
//!
//! - `Stream(size)`: the stream's upright pixels, first and on change.
//! - `Picture { picture, captured_ntp_ms }`: the first frame of a picture
//!   was sent: the session's first, and after every stream or display
//!   change. The display fence lifts here.
//! - `Inspecting { size, captured_ntp_ms }`: the first frame at the
//!   inspect size, captured at or after `inspect()`.
//! - `Cursor(x, y)`: the pointer in picture pixels (streams that report it).
//! - `Offer(sdp)`: once, when ICE gathering is complete.
//! - `ChannelOpen`, `Message(text)`, `ChannelClosed`.
//! - `ConnectionFailed(why)`: the peer connection or ICE failed or closed.
//! - `Level(0..1)`: the microphone's loudness, whether or not it is sent.
//! - `Stats(Counters)`: once a second, for the debug panel.
//! - `Error { part, text }`, `Eos`.
//!
//! # Video
//!
//! As macOS's VideoToolbox sender: H.264 constrained baseline offered as
//! `profile-level-id=42e01f;packetization-mode=1;level-asymmetry-allowed=1`
//! with RTX, NACK, PLI, FIR, REMB and transport-cc; no keyframe of the
//! encoder's own accord (keyframes when the server asks, or when the
//! picture changes size); BT.601 full range; a steady 30 frames a second,
//! a still screen too; the bitrate starts at macOS's cap
//! `max(4·W·H, 500000) · max(fps, 60)/60 · quality` and the connection's
//! losses lower it. The frames carry the
//! abs-capture-time RTP extension and, in-band, macOS's two SEI messages
//! (`sei`, put in by `capture`).

use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_sdp as gst_sdp;
use gstreamer_webrtc as gst_webrtc;

pub mod abs_capture_time;
pub mod capture;
pub mod sei;

use crate::desktop::Stream;
use crate::picture::{Display, Picture};
use capture::{CursorImage, Scaler, Screen, Seen};

/// What the media tells the session.
#[derive(Debug)]
pub enum MediaEvent {
    Stream((u32, u32)),
    Picture {
        picture: Picture,
        captured_ntp_ms: u64,
    },
    Inspecting {
        size: (u32, u32),
        captured_ntp_ms: u64,
    },
    Cursor(f64, f64),
    Offer(String),
    ChannelOpen,
    Message(String),
    ChannelClosed,
    ConnectionFailed(String),
    Level(f32),
    Stats(Counters),
    Error {
        part: Part,
        text: String,
    },
    Eos,
}

/// Where a pipeline error came from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    /// The screen share.
    Capture,
    Microphone,
    /// Anything else: encoding, the connection.
    Call,
}

const MICROPHONE: &str = "microphone";
const MIC_LEVEL: &str = "miclevel";
const OPUS: &str = "opus";
const ENCODER: &str = "encoder";
/// The encoder's access units, where the SEI goes in.
const ENCODED: &str = "encoded";
const STATS_EVERY: Duration = Duration::from_secs(1);
/// The receive jitter buffer; nothing is received but RTCP.
const JITTER_MS: u32 = 100;
const LEAST_KBPS: u32 = 300;
/// macOS's quality factor in the bitrate cap.
pub const QUALITY: f64 = 1.0;
/// Packets the loss is measured over.
const LOSS_SAMPLE: u64 = 50;
pub const VIDEO_PT: u32 = 98;
pub const AUDIO_PT: u32 = 111;

/// The RTP header extensions, by macOS's ids where macOS has them. The
/// others macOS offers (abs-send-time, toffset, video-orientation,
/// playout-delay, video-content-type, video-timing, rid) have no
/// GStreamer element to write them; ssrc-audio-level has one, which
/// offers itself with `vad=on` and needs a level meta the Opus encoder
/// drops, so it is left out too. abs-capture-time macOS does not offer;
/// the server reads it.
const TWCC: (u32, &str) = (
    3,
    "http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01",
);
const MID: (u32, &str) = (4, "urn:ietf:params:rtp-hdrext:sdes:mid");
const COLOR_SPACE: (u32, &str) = (
    8,
    "http://www.webrtc.org/experiments/rtp-hdrext/color-space",
);
const ABS_CAPTURE_TIME: u32 = 9;

/// The video's caps after the payloader: feedback and extensions added
/// (the profile and level are set where webrtcbin takes the caps,
/// `offered`).
pub fn video_rtp_caps() -> String {
    format!(
        "application/x-rtp,media=video,encoding-name=H264,payload={VIDEO_PT},clock-rate=90000,\
         packetization-mode=(string)1,rtcp-fb-transport-cc=(boolean)true,extmap-{}=(string){},extmap-{}=(string){},\
         extmap-{}=(string){},extmap-{ABS_CAPTURE_TIME}=(string){}",
        TWCC.0,
        TWCC.1,
        MID.0,
        MID.1,
        COLOR_SPACE.0,
        COLOR_SPACE.1,
        crate::media::abs_capture_time::URI,
    )
}

/// The microphone's caps as offered: Opus with macOS's fmtp.
pub fn audio_rtp_caps() -> String {
    format!(
        "application/x-rtp,media=audio,encoding-name=OPUS,payload={AUDIO_PT},clock-rate=48000,\
         minptime=(string)10,useinbandfec=(string)1,rtcp-fb-transport-cc=(boolean)true,\
         extmap-{}=(string){},extmap-{}=(string){}",
        TWCC.0, TWCC.1, MID.0, MID.1,
    )
}

/// macOS's bitrate cap, bit/s: `max(4·W·H, 500000) · max(fps, 60)/60 ·
/// quality`, truncated.
pub fn bitrate_cap((width, height): (u32, u32), fps: f64, quality: f64) -> u32 {
    let pixels = 4.0 * width as f64 * height as f64;
    (pixels.max(500_000.0) * fps.max(60.0) / 60.0 * quality) as u32
}

/// Where the bitrate starts, kbit/s: at the cap of the picture, as macOS's
/// encoder does; the connection's estimate lowers it from there.
pub fn start_kbps(picture: (u32, u32)) -> u32 {
    bitrate_cap(picture, capture::frame_rate(None), QUALITY) / 1000
}

/// What has gone over the connection so far, by webrtcbin's statistics and
/// the pipeline's own counts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counters {
    /// Pictures the screen share has delivered.
    pub frames: u64,
    /// Pictures encoded and sent, and how many of them were keyframes.
    pub frames_sent: u64,
    pub keyframes: u64,
    pub audio_sent: u64,
    pub video_sent: u64,
    /// What the server sends down (and is not played).
    pub audio_received: u64,
    /// Keyframe and retransmission requests from the server.
    pub keyframe_requests: u64,
    pub nacks: u64,
    /// Video packets sent, and lost by the server's receiver reports.
    pub video_packets: u64,
    pub video_lost: u64,
    /// From the server's receiver reports: the round trip, where they
    /// carry it, and the share of video packets lost over the last
    /// `LOSS_SAMPLE` packets or more (set by the reader of the counters).
    pub rtt_ms: Option<u32>,
    pub loss: Option<f64>,
    /// The bitrate the encoder is told.
    pub target_kbps: u32,
    /// The peer connection's state: new, connecting, connected, failed…
    pub connection: String,
}

impl Counters {
    /// Read webrtcbin's `get-stats` reply. An RTP stream says what it
    /// carries by `kind`; where it does not, by its codec.
    fn read(reply: &gst::StructureRef, connection: String) -> Self {
        use gst_webrtc::WebRTCStatsType as Type;
        let mut counters = Counters {
            connection,
            ..Default::default()
        };
        let stats: Vec<gst::Structure> = reply
            .iter()
            .filter_map(|(_, value)| value.get::<gst::Structure>().ok())
            .collect();
        let codec = |id: &str| {
            stats
                .iter()
                .find(|s| s.get::<Type>("type") == Ok(Type::Codec) && s.get::<&str>("id") == Ok(id))
        };
        let kind = |stat: &gst::Structure| {
            stat.get::<&str>("kind")
                .ok()
                .map(str::to_string)
                .or_else(|| {
                    let codec = codec(stat.get::<&str>("codec-id").ok()?)?;
                    let mime = codec.get::<&str>("mime-type").ok()?;
                    Some(mime.split('/').next()?.to_ascii_lowercase())
                })
        };
        for stat in &stats {
            let video = kind(stat).as_deref() == Some("video");
            match stat.get::<Type>("type") {
                Ok(Type::OutboundRtp) if video => {
                    counters.video_sent += number(stat, "bytes-sent");
                    counters.video_packets += number(stat, "packets-sent");
                    counters.keyframe_requests +=
                        number(stat, "pli-count") + number(stat, "fir-count");
                    counters.nacks += number(stat, "nack-count");
                }
                Ok(Type::OutboundRtp) => counters.audio_sent += number(stat, "bytes-sent"),
                Ok(Type::InboundRtp) if !video => {
                    counters.audio_received += number(stat, "bytes-received")
                }
                Ok(Type::RemoteInboundRtp) if video => {
                    // Zero where the reports have no timing of their own.
                    if let Ok(rtt) = stat.get::<f64>("round-trip-time")
                        && rtt > 0.0
                    {
                        counters.rtt_ms = Some((rtt * 1000.0).round() as u32);
                    }
                    counters.video_lost += number(stat, "packets-lost");
                }
                _ => {}
            }
        }
        counters
    }
}

/// The share of video packets lost since the last measure, once enough
/// have gone for one; the measure moves on then.
fn interval_loss(sample: &Mutex<(u64, u64)>, counters: &Counters) -> Option<f64> {
    let mut last = lock(sample);
    let sent = counters.video_packets.saturating_sub(last.0);
    if sent < LOSS_SAMPLE {
        return None;
    }
    let lost = counters.video_lost.saturating_sub(last.1);
    *last = (counters.video_packets, counters.video_lost);
    Some((lost as f64 / sent as f64).clamp(0.0, 1.0))
}

/// A counter, whatever integer type the element gave it.
fn number(stat: &gst::StructureRef, field: &str) -> u64 {
    stat.get::<u64>(field)
        .ok()
        .or_else(|| stat.get::<i64>(field).ok().map(|n| n.max(0) as u64))
        .or_else(|| stat.get::<u32>(field).ok().map(u64::from))
        .or_else(|| stat.get::<i32>(field).ok().map(|n| n.max(0) as u64))
        .unwrap_or(0)
}

/// The next video bitrate from the loss the server reported, as libwebrtc's
/// loss-based estimate does: back off under heavy loss, hold under some,
/// grow slowly while the link is clean; never above `most`.
pub fn next_bitrate(kbps: u32, loss: f64, most: u32) -> u32 {
    let next = if loss > 0.10 {
        kbps as f64 * (1.0 - 0.5 * loss)
    } else if loss < 0.02 {
        kbps as f64 * 1.05 + 1.0
    } else {
        kbps as f64
    };
    (next.round() as u32).clamp(LEAST_KBPS, most.max(LEAST_KBPS))
}

/// Why there is no pipeline.
#[derive(Debug)]
pub enum NoMedia {
    /// GStreamer has no H.264 encoder at all.
    NoEncoder,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for NoMedia {
    fn from(err: anyhow::Error) -> Self {
        Self::Failed(err)
    }
}

type Post = Arc<dyn Fn(MediaEvent) + Send + Sync>;

/// Said with a failure of the screen's pipeline where the GPU scales it:
/// the choice is the user's to change, never made again silently.
const GPU_HINT: &str = "the screen is scaled on the GPU (SKYDIVE_SCALER=cpu scales it on the CPU)";

/// Start GStreamer for the life of the process.
pub fn init() -> Result<()> {
    gst::init().context("GStreamer")?;
    crate::media::abs_capture_time::register().context("registering the capture-time element")
}

/// The H.264 encoders, best first. Each is set for real time: constant
/// bitrate, no B-frames, no lookahead, and no keyframe of its own accord
/// (the longest interval the encoder takes): keyframes come when the
/// server asks.
/// `SKYDIVE_ENCODER` picks one by name, for trouble-shooting.
///
/// The parameter sets must come once before a keyframe: twice (NVENC's
/// `repeat-sequence-header`, or x264's and openh264's own with the
/// payloader's) and the server decodes nothing, asks for a keyframe every
/// second, and the model never answers. `sei::insert` sees to it for
/// every encoder; the payloader adds none (`config-interval=0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    Nvidia,
    VaApi,
    /// The software ones, for a machine with neither.
    X264,
    OpenH264,
}

impl Encoder {
    const ALL: [Encoder; 4] = [
        Encoder::Nvidia,
        Encoder::VaApi,
        Encoder::X264,
        Encoder::OpenH264,
    ];

    pub fn element(self) -> &'static str {
        match self {
            Encoder::Nvidia => "nvh264enc",
            Encoder::VaApi => "vah264enc",
            Encoder::X264 => "x264enc",
            Encoder::OpenH264 => "openh264enc",
        }
    }

    pub fn find() -> Option<Encoder> {
        let wanted = std::env::var("SKYDIVE_ENCODER").ok();
        Self::ALL.into_iter().find(|encoder| {
            wanted
                .as_deref()
                .is_none_or(|name| name == encoder.element())
                && gst::ElementFactory::find(encoder.element()).is_some()
        })
    }

    fn description(self, kbps: u32) -> String {
        let element = self.element();
        let half_second = kbps / 2;
        let settings = match self {
            Encoder::Nvidia => format!(
                "rc-mode=cbr bitrate={kbps} vbv-buffer-size={half_second} gop-size=-1 bframes=0 \
                 rc-lookahead=0 zerolatency=true tune=ultra-low-latency preset=p4"
            ),
            Encoder::VaApi => format!(
                "rate-control=cbr bitrate={kbps} cpb-size={half_second} key-int-max=1024 \
                 b-frames=0 target-usage=7"
            ),
            Encoder::X264 => format!(
                "tune=zerolatency speed-preset=ultrafast bitrate={kbps} vbv-buf-capacity=500 \
                 key-int-max=7200 bframes=0 b-adapt=false rc-lookahead=0 cabac=false aud=false"
            ),
            Encoder::OpenH264 => format!(
                "usage-type=screen rate-control=bitrate bitrate={} gop-size=4294967295 \
                 enable-frame-skip=false",
                kbps * 1000
            ),
        };
        format!("{element} name={ENCODER} {settings}")
    }

    /// Whether the bitrate follows the connection's losses while it runs:
    /// x264enc stopped encoding in a live session after its bitrate was
    /// changed, so the software encoders keep the one they start with.
    fn follows_the_connection(self) -> bool {
        matches!(self, Encoder::Nvidia | Encoder::VaApi)
    }

    /// The raw format the encoder takes.
    fn input(self) -> &'static str {
        match self {
            Encoder::Nvidia | Encoder::VaApi => "NV12",
            Encoder::X264 | Encoder::OpenH264 => "I420",
        }
    }

    /// Tell a running encoder another bitrate.
    fn set_bitrate(self, encoder: &gst::Element, kbps: u32) {
        match self {
            Encoder::OpenH264 => encoder.set_property("bitrate", kbps * 1000),
            _ => encoder.set_property("bitrate", kbps),
        }
    }
}

/// BT.601 matrix, full range, sRGB transfer, BT.709 primaries: macOS's
/// capture format (420f, ITU-R 601, sRGB).
pub const COLORIMETRY: &str = "1:4:7:1";

/// Whether there is a microphone: a source of the sound server
/// (PulseAudio, or PipeWire's) that is not the monitor of an output. A
/// server that answers with no source would fail the microphone's branch,
/// and with it the offer.
fn microphone() -> bool {
    let Some(provider) = gst::DeviceProviderFactory::by_name("pulsedeviceprovider") else {
        return false;
    };
    if provider.start().is_err() {
        return false;
    }
    let found = provider.devices().iter().any(|device| {
        device.has_classes("Audio/Source")
            && device
                .properties()
                .is_none_or(|properties| properties.get::<&str>("device.class") != Ok("monitor"))
    });
    provider.stop();
    found
}

/// What the pipeline is built around.
pub struct Setup<'a> {
    pub pipewire: OwnedFd,
    pub stream: &'a Stream,
    /// The shared output's logical size, upright.
    pub points: (f64, f64),
    /// Where the stream reports the pointer instead of drawing it.
    pub cursor: Option<CursorImage>,
}

/// What the pipeline was made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Equipment {
    pub encoder: Encoder,
    pub scaler: Scaler,
    /// There is a microphone.
    pub microphone: bool,
}

/// The microphone's sender: closed, nothing goes; open, what was captured
/// from `since` on (pipeline running time, ns).
#[derive(Default)]
struct Gate {
    open: AtomicBool,
    since: AtomicU64,
}

impl Gate {
    fn passes(&self, pts: Option<gst::ClockTime>) -> bool {
        self.open.load(Ordering::Acquire)
            && pts.is_none_or(|pts| pts.nseconds() >= self.since.load(Ordering::Acquire))
    }
}

pub struct Media {
    pipeline: gst::Pipeline,
    rtc: gst::Element,
    channel: gst_webrtc::WebRTCDataChannel,
    equipment: Equipment,
    screen: Arc<Screen>,
    gate: Arc<Gate>,
    stats: Arc<AtomicBool>,
    _cursor: Option<CursorImage>,
    _pipewire: Option<OwnedFd>,
}

/// What a pipeline is assembled from.
struct Parts {
    /// The screen branch's text, ending in raw frames of `guess`.
    screen: String,
    guess: (u32, u32),
    points: (f64, f64),
    /// The microphone's source element.
    source: String,
    equipment: Equipment,
    cursor: Option<CursorImage>,
    pipewire: Option<OwnedFd>,
}

/// The pipeline's text around the screen branch and the microphone.
/// The video starts at `kbps`.
fn description(screen: &str, microphone: &str, encoder: Encoder, kbps: u32) -> String {
    let video = encoder.description(kbps);
    let raw = encoder.input();
    format!(
        "webrtcbin name=rtc bundle-policy=max-bundle latency={JITTER_MS} \
         {microphone} ! audioconvert ! audioresample \
           ! audio/x-raw,format=S16LE,rate=48000,channels=1 \
           ! level name={MIC_LEVEL} interval=60000000 post-messages=true \
           ! opusenc name={OPUS} bitrate=32000 frame-size=20 inband-fec=true packet-loss-percentage=10 \
           ! rtpopuspay pt={AUDIO_PT} ! {audio} ! rtc. \
         {screen} ! videoconvert ! video/x-raw,format={raw},colorimetry={COLORIMETRY} ! {video} \
           ! capsfilter name={ENCODED} \
               caps=\"video/x-h264,profile=constrained-baseline,stream-format=byte-stream,alignment=au\" \
           ! rtph264pay config-interval=0 pt={VIDEO_PT} aggregate-mode=zero-latency \
           ! {video_rtp} ! rtc.",
        audio = audio_rtp_caps(),
        video_rtp = video_rtp_caps(),
    )
}

impl Media {
    /// Build the pipeline around the shared monitor and set it going. The
    /// first events to come are `Picture` and `Offer`, in either order.
    pub fn start(
        setup: Setup,
        post: impl Fn(MediaEvent) + Send + Sync + 'static,
    ) -> Result<Self, NoMedia> {
        let post: Post = Arc::new(post);
        let encoder = Encoder::find().ok_or(NoMedia::NoEncoder)?;
        let scaler = capture::scaler()?;
        // The size before the stream's own is known: the portal's.
        let guess = Picture::of(Display {
            pixels: setup.stream.size,
            points: setup.points,
        })
        .size;
        let screen = capture::branch(
            setup.pipewire.as_fd(),
            setup.stream,
            guess,
            setup.cursor.as_ref(),
            scaler,
        );
        let microphone = microphone();
        let source = if microphone {
            format!("pulsesrc name={MICROPHONE} do-timestamp=true")
        } else {
            "audiotestsrc is-live=true wave=silence".to_string()
        };
        Self::assemble(
            Parts {
                screen,
                guess,
                points: setup.points,
                source,
                equipment: Equipment {
                    encoder,
                    scaler,
                    microphone,
                },
                cursor: setup.cursor,
                pipewire: Some(setup.pipewire),
            },
            post,
        )
        .map_err(|no| match no {
            NoMedia::Failed(err) if scaler == Scaler::Gpu => NoMedia::Failed(err.context(GPU_HINT)),
            no => no,
        })
    }

    /// Build and play the pipeline from its parts.
    fn assemble(parts: Parts, post: Post) -> Result<Self, NoMedia> {
        let Parts {
            screen,
            guess,
            points,
            source,
            equipment,
            cursor,
            pipewire,
        } = parts;
        let encoder = equipment.encoder;
        let kbps = start_kbps(guess);
        let pipeline = gst::parse::launch(&description(&screen, &source, encoder, kbps))
            .context("building the pipeline")?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("the pipeline description is not a pipeline"))?;
        let rtc = pipeline
            .by_name("rtc")
            .context("the pipeline's webrtcbin")?;
        // Both ways in the offer, as macOS's, with lost video packets sent
        // again. Said before webrtcbin starts, so that it is in the one
        // offer.
        set_up_transceivers(&rtc);
        let encoder_element = pipeline.by_name(ENCODER).context("the encoder")?;
        let encoder_out = encoder_element
            .static_pad("src")
            .context("the encoder's output")?;
        let encoded = pipeline
            .by_name(ENCODED)
            .and_then(|filter| filter.static_pad("src"))
            .context("the encoder's access units")?;

        let seen = post.clone();
        let screen = Arc::new(Screen::watch(
            &pipeline,
            encoder_out.clone(),
            &encoded,
            points,
            guess,
            move |what| {
                seen(match what {
                    Seen::Stream(size) => MediaEvent::Stream(size),
                    Seen::Picture {
                        picture,
                        captured_ntp_ms,
                    } => MediaEvent::Picture {
                        picture,
                        captured_ntp_ms,
                    },
                    Seen::Inspecting {
                        size,
                        captured_ntp_ms,
                    } => MediaEvent::Inspecting {
                        size,
                        captured_ntp_ms,
                    },
                    Seen::Cursor(x, y) => MediaEvent::Cursor(x, y),
                })
            },
        )?);
        let sent = count_sent(&encoder_out);
        let gate = Arc::new(Gate::default());
        gate_microphone(&pipeline, gate.clone())?;
        rewrite_rtp_caps(&rtc);
        watch_bus(&pipeline, equipment.scaler, post.clone())?;
        drain_downlink(&pipeline, &rtc);
        negotiate(&rtc, post.clone());
        watch_connection(&rtc, post.clone());

        // The data channel can be made once the element is READY, and has
        // to be there before the offer is.
        pipeline
            .set_state(gst::State::Ready)
            .context("preparing the pipeline")?;
        let channel = rtc
            .emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
                "create-data-channel",
                &[
                    &"",
                    &gst::Structure::builder("config")
                        .field("negotiated", true)
                        .field("id", 0i32)
                        .field("ordered", true)
                        .build(),
                ],
            )
            .ok_or_else(|| anyhow!("webrtcbin refused the data channel"))?;
        let opened = post.clone();
        channel.connect_on_open(move |_| opened(MediaEvent::ChannelOpen));
        let received = post.clone();
        channel.connect_on_message_string(move |_, text| {
            if let Some(text) = text {
                received(MediaEvent::Message(text.to_string()));
            }
        });
        let closed = post.clone();
        channel.connect_on_close(move |_| closed(MediaEvent::ChannelClosed));

        let stats = poll_stats(
            &rtc,
            encoder_element,
            encoder,
            kbps,
            Probes {
                screen: screen.clone(),
                sent,
            },
            post.clone(),
        );
        let media = Self {
            pipeline,
            rtc,
            channel,
            equipment,
            screen,
            gate,
            stats,
            _cursor: cursor,
            _pipewire: pipewire,
        };
        // On failure `media` is dropped, which takes the pipeline down.
        media
            .pipeline
            .set_state(gst::State::Playing)
            .context("starting the pipeline")?;
        Ok(media)
    }

    pub fn equipment(&self) -> Equipment {
        self.equipment
    }

    /// Give the server's answer to the offer.
    pub fn set_answer(&self, sdp: &str) -> Result<()> {
        let sdp = gst_sdp::SDPMessage::parse_buffer(sdp.as_bytes())
            .map_err(|_| anyhow!("the answer is not valid SDP"))?;
        let answer =
            gst_webrtc::WebRTCSessionDescription::new(gst_webrtc::WebRTCSDPType::Answer, sdp);
        self.rtc
            .emit_by_name::<()>("set-remote-description", &[&answer, &None::<gst::Promise>]);
        Ok(())
    }

    /// One message down the data channel, as compact JSON.
    pub fn send(&self, message: &serde_json::Value) -> Result<()> {
        self.send_raw(&message.to_string())
    }

    /// One message down the data channel, exactly this text.
    pub fn send_raw(&self, text: &str) -> Result<()> {
        self.channel
            .send_string_full(Some(text))
            .map_err(|err| anyhow!("data channel: {err}"))
    }

    /// One binary message down the data channel (a page of the history
    /// stream).
    pub fn send_bytes(&self, bytes: &[u8]) -> Result<()> {
        self.channel
            .send_data_full(Some(&gst::glib::Bytes::from(bytes)))
            .map_err(|err| anyhow!("data channel: {err}"))
    }

    /// Whether the microphone is sent.
    pub fn voice(&self) -> bool {
        self.gate.open.load(Ordering::Acquire)
    }

    /// Send the microphone from now on, or nothing at all. Turning it off
    /// drops what was captured and not yet sent; turning it on sends only
    /// what is captured from now.
    pub fn set_voice(&self, on: bool) -> Result<()> {
        if on && !self.equipment.microphone {
            bail!("no microphone");
        }
        if on && !self.voice() {
            let now = self
                .pipeline
                .current_running_time()
                .map_or(0, gst::ClockTime::nseconds);
            self.gate.since.store(now, Ordering::Release);
        }
        self.gate.open.store(on, Ordering::Release);
        Ok(())
    }

    /// The shared output's logical size changed.
    pub fn set_points(&self, points: (f64, f64)) {
        self.screen.set_points(points);
    }

    /// Frames at `size` until `inspect_done`; `Inspecting` tells the first.
    pub fn inspect(&self, size: (u32, u32)) {
        self.screen.inspect(size);
    }

    pub fn inspect_done(&self) {
        self.screen.inspect_done();
    }

    /// End the stream: `Eos` comes when everything is out.
    pub fn close(&self) {
        let _ = self.set_voice(false);
        self.pipeline.send_event(gst::event::Eos::new());
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.stats.store(true, Ordering::Relaxed);
        let _ = self.pipeline.set_state(gst::State::Null);
        if let Some(bus) = self.pipeline.bus() {
            bus.unset_sync_handler();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Let the encoded microphone through only while the gate is open and only
/// what was captured since it opened: closed, no RTP goes out at all.
/// The encoder keeps running, so the RTP sequence has no holes.
fn gate_microphone(pipeline: &gst::Pipeline, gate: Arc<Gate>) -> Result<()> {
    let pad = pipeline
        .by_name(OPUS)
        .and_then(|opus| opus.static_pad("src"))
        .context("the microphone's encoder")?;
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        let pts = info.buffer().and_then(|buffer| buffer.pts());
        if gate.passes(pts) {
            gst::PadProbeReturn::Ok
        } else {
            gst::PadProbeReturn::Drop
        }
    });
    Ok(())
}

/// What macOS offers for H.264, whatever the encoder's SPS says: its
/// level follows the picture's size (3.1 for the picture, 3.2 or more for
/// an inspection), which the payloader would put in its caps and which
/// would refuse the larger size.
const PROFILE_LEVEL_ID: &str = "42e01f";

/// The caps as webrtcbin is to offer them: the payloaders' fields macOS
/// does not offer (the H.264 parameter sets, which change with the
/// picture's size, and Opus's `sprop-*`) are taken out, and H.264 is
/// macOS's constrained baseline 3.1 with level asymmetry, so a new size is
/// no new negotiation and the fmtp lines are macOS's.
pub fn offered(caps: &mut gst::StructureRef) {
    caps.remove_fields([
        "sprop-parameter-sets",
        "sprop-stereo",
        "sprop-maxcapturerate",
    ]);
    if caps.get::<&str>("encoding-name") == Ok("H264") {
        caps.set("profile-level-id", PROFILE_LEVEL_ID);
        caps.set("level-asymmetry-allowed", "1");
        caps.set("packetization-mode", "1");
    }
}

/// Have every caps event that reaches webrtcbin be `offered`.
fn rewrite_rtp_caps(rtc: &gst::Element) {
    for pad in rtc.sink_pads() {
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, |_, info| {
            let Some(gst::PadProbeData::Event(event)) = info.data.as_mut() else {
                return gst::PadProbeReturn::Ok;
            };
            let gst::EventView::Caps(caps) = event.view() else {
                return gst::PadProbeReturn::Ok;
            };
            let mut caps = caps.caps().to_owned();
            caps.make_mut().iter_mut().for_each(offered);
            *event = gst::event::Caps::new(&caps);
            gst::PadProbeReturn::Ok
        });
    }
}

/// Pass on what the pipeline posts, from the thread that posts it.
fn watch_bus(pipeline: &gst::Pipeline, scaler: Scaler, post: Post) -> Result<()> {
    let bus = pipeline.bus().context("the pipeline's bus")?;
    bus.set_sync_handler(move |_, message| {
        match message.view() {
            gst::MessageView::Error(err) => {
                // The element that failed, or the named branch it is in.
                let mut part = Part::Call;
                let mut at = err.src().cloned();
                while let Some(object) = at {
                    match object.name().as_str() {
                        capture::SOURCE => part = Part::Capture,
                        MICROPHONE => part = Part::Microphone,
                        _ => {}
                    }
                    at = object.parent();
                }
                let mut text = format!("{} ({})", err.error(), err.debug().unwrap_or_default());
                if part == Part::Capture && scaler == Scaler::Gpu {
                    text = format!("{text}; {GPU_HINT}");
                }
                post(MediaEvent::Error { part, text });
            }
            gst::MessageView::Eos(_) => post(MediaEvent::Eos),
            gst::MessageView::Element(element) => {
                if let Some(level) = level(element) {
                    post(MediaEvent::Level(level));
                }
            }
            _ => {}
        }
        gst::BusSyncReply::Drop
    });
    Ok(())
}

/// The loudness from a `level` message: -50 dB is silence, -10 dB is loud
/// speech.
fn level(element: &gst::message::Element) -> Option<f32> {
    let structure = element.structure().filter(|s| s.name() == "level")?;
    let rms = structure.get::<gst::glib::ValueArray>("rms").ok()?;
    let db = rms
        .iter()
        .filter_map(|value| value.get::<f64>().ok())
        .fold(-100.0, f64::max);
    Some(((db + 50.0) / 40.0).clamp(0.0, 1.0) as f32)
}

/// Whatever the server sends down goes nowhere: the model's voice is
/// never played (macOS does not play it either).
fn drain_downlink(pipeline: &gst::Pipeline, rtc: &gst::Element) {
    let pipeline = pipeline.downgrade();
    rtc.connect_pad_added(move |_, pad| {
        if pad.direction() != gst::PadDirection::Src {
            return;
        }
        let Some(pipeline) = pipeline.upgrade() else {
            return;
        };
        let Ok(sink) = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .property("async", false)
            .build()
        else {
            return;
        };
        if pipeline.add(&sink).is_ok()
            && sink.sync_state_with_parent().is_ok()
            && let Some(input) = sink.static_pad("sink")
        {
            let _ = pad.link(&input);
        }
    });
}

/// Make the one offer of the session, and hand it over when ICE gathering
/// is done: the server answers one HTTP request and takes no candidates
/// afterwards. Later negotiation webrtcbin asks for is not done.
fn negotiate(rtc: &gst::Element, post: Post) {
    let offered = AtomicBool::new(false);
    rtc.connect("on-negotiation-needed", false, move |values| {
        if offered.swap(true, Ordering::SeqCst) {
            return None;
        }
        let rtc = values[0].get::<gst::Element>().ok()?;
        let described = rtc.clone();
        let promise = gst::Promise::with_change_func(move |reply| {
            let offer = reply.ok().flatten().and_then(|reply| {
                reply
                    .get::<gst_webrtc::WebRTCSessionDescription>("offer")
                    .ok()
            });
            if let Some(offer) = offer {
                let offer = with_remb(&offer);
                described
                    .emit_by_name::<()>("set-local-description", &[&offer, &None::<gst::Promise>]);
            }
        });
        rtc.emit_by_name::<()>("create-offer", &[&None::<gst::Structure>, &promise]);
        None
    });
    let sent = AtomicBool::new(false);
    rtc.connect_notify(Some("ice-gathering-state"), move |rtc, _| {
        let state = rtc.property::<gst_webrtc::WebRTCICEGatheringState>("ice-gathering-state");
        if state != gst_webrtc::WebRTCICEGatheringState::Complete {
            return;
        }
        let Some(local) =
            rtc.property::<Option<gst_webrtc::WebRTCSessionDescription>>("local-description")
        else {
            return;
        };
        if let Ok(sdp) = local.sdp().as_text()
            && !sent.swap(true, Ordering::SeqCst)
        {
            post(MediaEvent::Offer(sdp));
        }
    });
}

/// The offer with `goog-remb` feedback on the video, as macOS offers it:
/// webrtcbin writes its own feedback lines and leaves that one out. The
/// server's REMB reports are received and not acted on.
fn with_remb(offer: &gst_webrtc::WebRTCSessionDescription) -> gst_webrtc::WebRTCSessionDescription {
    let mut sdp = offer.sdp().to_owned();
    for media in sdp.medias_mut() {
        if media.media() != Some("video") {
            continue;
        }
        let h264: Vec<String> = media
            .attributes()
            .filter(|attribute| attribute.key() == "rtpmap")
            .filter_map(|attribute| attribute.value())
            .filter(|value| value.contains("H264/"))
            .filter_map(|value| value.split(' ').next().map(str::to_string))
            .collect();
        for pt in h264 {
            let line = format!("{pt} goog-remb");
            let present = media
                .attributes()
                .any(|attribute| attribute.key() == "rtcp-fb" && attribute.value() == Some(&line));
            if !present {
                media.add_attribute("rtcp-fb", Some(&line));
            }
        }
    }
    gst_webrtc::WebRTCSessionDescription::new(offer.type_(), sdp)
}

/// Tell the session, once, that the connection is gone: the peer
/// connection or ICE failed, or the peer connection closed.
fn watch_connection(rtc: &gst::Element, post: Post) {
    use gst_webrtc::{WebRTCICEConnectionState as Ice, WebRTCPeerConnectionState as Peer};
    let told = Arc::new(AtomicBool::new(false));
    let (peer_told, peer_post) = (told.clone(), post.clone());
    rtc.connect_notify(Some("connection-state"), move |rtc, _| {
        let why = match rtc.property::<Peer>("connection-state") {
            Peer::Failed => "the peer connection failed",
            Peer::Closed => "the peer connection closed",
            _ => return,
        };
        if !peer_told.swap(true, Ordering::SeqCst) {
            peer_post(MediaEvent::ConnectionFailed(why.into()));
        }
    });
    rtc.connect_notify(Some("ice-connection-state"), move |rtc, _| {
        if rtc.property::<Ice>("ice-connection-state") == Ice::Failed
            && !told.swap(true, Ordering::SeqCst)
        {
            post(MediaEvent::ConnectionFailed("ICE failed".into()));
        }
    });
}

/// Frames and keyframes out of the encoder.
#[derive(Clone)]
struct Sent {
    frames: Arc<AtomicU64>,
    keyframes: Arc<AtomicU64>,
}

fn count_sent(pad: &gst::Pad) -> Sent {
    let sent = Sent {
        frames: Arc::new(AtomicU64::new(0)),
        keyframes: Arc::new(AtomicU64::new(0)),
    };
    let counted = sent.clone();
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(buffer) = info.buffer() {
            counted.frames.fetch_add(1, Ordering::Relaxed);
            if !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT) {
                counted.keyframes.fetch_add(1, Ordering::Relaxed);
            }
        }
        gst::PadProbeReturn::Ok
    });
    sent
}

/// The pipeline's own counts the statistics are read with.
struct Probes {
    screen: Arc<Screen>,
    sent: Sent,
}

/// Read the connection's counters once a second, from a thread of its own,
/// until the flag is raised or the element is gone; and set the video
/// bitrate by the loss they report, within macOS's cap for the size the
/// frames are made at, from the `kbps` the encoder started at.
fn poll_stats(
    rtc: &gst::Element,
    encoder_element: gst::Element,
    encoder: Encoder,
    kbps: u32,
    probes: Probes,
    post: Post,
) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let rtc = rtc.downgrade();
    let encoder_element = encoder_element.downgrade();
    let target = Arc::new(AtomicU32::new(kbps));
    // Packets sent and lost when the loss was last measured.
    let sample = Arc::new(Mutex::new((0u64, 0u64)));
    let spawned = std::thread::Builder::new()
        .name("skydive-stats".into())
        .spawn(move || {
            loop {
                std::thread::sleep(STATS_EVERY);
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let Some(rtc) = rtc.upgrade() else {
                    return;
                };
                let connection = format!(
                    "{:?}",
                    rtc.property::<gst_webrtc::WebRTCPeerConnectionState>("connection-state")
                )
                .to_lowercase();
                let (post, target, encoder_element, sample) = (
                    post.clone(),
                    target.clone(),
                    encoder_element.clone(),
                    sample.clone(),
                );
                let frames = probes.screen.frames();
                let most =
                    bitrate_cap(probes.screen.size(), capture::frame_rate(None), QUALITY) / 1000;
                let frames_sent = probes.sent.frames.load(Ordering::Relaxed);
                let keyframes = probes.sent.keyframes.load(Ordering::Relaxed);
                let promise = gst::Promise::with_change_func(move |reply| {
                    let Ok(Some(reply)) = reply else {
                        return;
                    };
                    let mut counters = Counters::read(reply, connection);
                    counters.frames = frames;
                    counters.frames_sent = frames_sent;
                    counters.keyframes = keyframes;
                    counters.loss = interval_loss(&sample, &counters);
                    let kbps = target.load(Ordering::Relaxed);
                    if encoder.follows_the_connection() {
                        let next = match counters.loss {
                            Some(loss) => next_bitrate(kbps, loss, most),
                            None => kbps.min(most),
                        };
                        if next != kbps
                            && let Some(element) = encoder_element.upgrade()
                        {
                            encoder.set_bitrate(&element, next);
                            target.store(next, Ordering::Relaxed);
                        }
                    }
                    counters.target_kbps = target.load(Ordering::Relaxed);
                    post(MediaEvent::Stats(counters));
                });
                rtc.emit_by_name::<()>("get-stats", &[&None::<gst::Pad>, &promise]);
            }
        });
    if let Err(err) = spawned {
        eprintln!("skydive: no connection counters: {err}");
    }
    stop
}

/// Both transceivers send and receive, as macOS offers them; the video
/// resends what the server reports lost.
fn set_up_transceivers(rtc: &gst::Element) {
    for pad in rtc.sink_pads() {
        let Some(transceiver) =
            pad.property::<Option<gst_webrtc::WebRTCRTPTransceiver>>("transceiver")
        else {
            continue;
        };
        transceiver.set_property(
            "direction",
            gst_webrtc::WebRTCRTPTransceiverDirection::Sendrecv,
        );
        // The transceiver's kind is known once caps have come; what is
        // linked to the pad says it before.
        let video = pad
            .peer_query_caps(None)
            .structure(0)
            .is_some_and(|caps| caps.get::<&str>("media") == Ok("video"));
        if video {
            transceiver.set_property("do-nack", true);
        }
    }
}

#[cfg(test)]
mod tests;
