use std::sync::mpsc;
use std::time::Instant;

use super::*;

#[test]
fn loss_is_measured_over_enough_packets() {
    let sample = Mutex::new((0, 0));
    let counters = |video_packets, video_lost| Counters {
        video_packets,
        video_lost,
        ..Counters::default()
    };
    // A still screen: a few packets, one of them reported lost.
    assert_eq!(interval_loss(&sample, &counters(10, 1)), None);
    assert_eq!(interval_loss(&sample, &counters(100, 1)), Some(0.01));
    assert_eq!(interval_loss(&sample, &counters(140, 30)), None);
    assert_eq!(interval_loss(&sample, &counters(200, 26)), Some(0.25));
}

#[test]
fn the_bitrate_follows_the_loss_within_the_cap() {
    // Clean: up by a twentieth, to the cap.
    assert_eq!(next_bitrate(2000, 0.0, 2359), 2101);
    assert_eq!(next_bitrate(2300, 0.01, 2359), 2359);
    // Some loss: held.
    assert_eq!(next_bitrate(2000, 0.05, 2359), 2000);
    // Heavy loss: down by half the share lost, to the floor.
    assert_eq!(next_bitrate(2000, 0.2, 2359), 1800);
    assert_eq!(next_bitrate(400, 0.9, 2359), LEAST_KBPS);
}

#[test]
fn the_cap_is_macos_formula() {
    // 4·1024·576.
    assert_eq!(bitrate_cap((1024, 576), 60.0, QUALITY), 2_359_296);
    assert_eq!(bitrate_cap((1504, 846), 60.0, QUALITY), 5_089_536);
    // The floor, and fewer frames do not lower it.
    assert_eq!(bitrate_cap((320, 240), 30.0, QUALITY), 500_000);
    // Truncated.
    assert_eq!(bitrate_cap((1024, 576), 60.0, 0.33), 778_567);
    assert_eq!(bitrate_cap((1024, 576), 120.0, QUALITY), 4_718_592);
    // The video starts there, as macOS's 2621 kbit/s at 1024×640.
    assert_eq!(start_kbps((1024, 640)), 2621);
}

/// Voice on sends only what the microphone captured from then on: audio
/// buffered while it was off (the user's words before they unmuted) never
/// goes out, and nothing goes while it is off.
#[test]
fn the_microphone_sends_only_what_came_after_voice_went_on() {
    let gate = Gate::default();
    let at = |ms| Some(gst::ClockTime::from_mseconds(ms));
    assert!(!gate.passes(at(5)), "voice off");
    gate.since
        .store(at(100).unwrap().nseconds(), Ordering::Release);
    gate.open.store(true, Ordering::Release);
    assert!(!gate.passes(at(99)), "captured before voice went on");
    assert!(gate.passes(at(100)));
    assert!(gate.passes(None), "untimed buffers are not held back");
}

/// webrtcbin's statistics as the loss controller needs them. A stream
/// without `kind` (older GStreamer) is told by its codec, else the video's
/// loss would be read as audio and the bitrate never adapt; a receiver
/// report's negative loss (duplicates) is no loss, not 2^64; a zero round
/// trip is a report without timing.
#[test]
fn the_statistics_tell_video_from_audio_and_read_the_reports() {
    use gst_webrtc::WebRTCStatsType as Type;
    gst::init().unwrap();
    let stat = |kind: Type| gst::Structure::builder("stat").field("type", kind);
    let reply = gst::Structure::builder("application/x-webrtc-stats")
        .field(
            "codec-video",
            stat(Type::Codec)
                .field("id", "codec-video")
                .field("mime-type", "video/H264")
                .build(),
        )
        .field(
            "out-video",
            stat(Type::OutboundRtp)
                .field("codec-id", "codec-video")
                .field("bytes-sent", 9000u64)
                .field("packets-sent", 120u64)
                .field("pli-count", 2u32)
                .field("fir-count", 1u32)
                .field("nack-count", 4u32)
                .build(),
        )
        .field(
            "out-audio",
            stat(Type::OutboundRtp)
                .field("kind", "audio")
                .field("bytes-sent", 300u64)
                .build(),
        )
        .field(
            "remote-video",
            stat(Type::RemoteInboundRtp)
                .field("kind", "video")
                .field("packets-lost", -2i32)
                .field("round-trip-time", 0.0f64)
                .build(),
        )
        .build();
    let counters = Counters::read(&reply, "connected".into());
    assert_eq!(
        (
            counters.video_sent,
            counters.video_packets,
            counters.audio_sent
        ),
        (9000, 120, 300)
    );
    assert_eq!((counters.keyframe_requests, counters.nacks), (3, 4));
    assert_eq!((counters.video_lost, counters.rtt_ms), (0, None));

    let reply = gst::Structure::builder("application/x-webrtc-stats")
        .field(
            "remote-video",
            stat(Type::RemoteInboundRtp)
                .field("kind", "video")
                .field("packets-lost", 7i64)
                .field("round-trip-time", 0.0504f64)
                .build(),
        )
        .build();
    let counters = Counters::read(&reply, "connected".into());
    assert_eq!((counters.video_lost, counters.rtt_ms), (7, Some(50)));
}

#[test]
fn the_rtp_caps_are_macos_offer() {
    gst::init().unwrap();
    let mut video: gst::Caps = video_rtp_caps().parse().unwrap();
    // As the payloader has them at an inspection's size.
    video
        .make_mut()
        .structure_mut(0)
        .unwrap()
        .set("profile-level-id", "42c020");
    video
        .make_mut()
        .structure_mut(0)
        .unwrap()
        .set("sprop-parameter-sets", "Z0LAINkA,aMuMsg==");
    offered(video.make_mut().structure_mut(0).unwrap());
    let video = video.structure(0).unwrap();
    assert_eq!(video.get::<&str>("profile-level-id"), Ok("42e01f"));
    assert_eq!(video.get::<&str>("packetization-mode"), Ok("1"));
    assert_eq!(video.get::<&str>("level-asymmetry-allowed"), Ok("1"));
    assert!(!video.has_field("sprop-parameter-sets"));
    assert_eq!(video.get::<i32>("payload"), Ok(98));
    assert_eq!(video.get::<bool>("rtcp-fb-transport-cc"), Ok(true));
    assert_eq!(
        video.get::<&str>("extmap-9"),
        Ok(crate::media::abs_capture_time::URI)
    );
    let mut audio: gst::Caps = audio_rtp_caps().parse().unwrap();
    audio
        .make_mut()
        .structure_mut(0)
        .unwrap()
        .set("sprop-stereo", "0");
    offered(audio.make_mut().structure_mut(0).unwrap());
    let audio = audio.structure(0).unwrap();
    assert_eq!(audio.get::<&str>("minptime"), Ok("10"));
    assert_eq!(audio.get::<&str>("useinbandfec"), Ok("1"));
    assert_eq!(audio.get::<i32>("payload"), Ok(111));
    assert!(!audio.has_field("sprop-stereo") && !audio.has_field("profile-level-id"));
}

/// A screen branch of test frames for `capture::Screen`: the named source,
/// pacer and scaler it steers.
fn test_screen(guess: (u32, u32)) -> String {
    format!(
        "videotestsrc name={} is-live=true pattern=ball \
           ! video/x-raw,width=1920,height=1080,framerate=30/1 \
           ! queue name=pacer max-size-buffers=1 max-size-bytes=0 max-size-time=0 leaky=downstream \
           ! videoconvert ! videoscale add-borders=false \
           ! capsfilter name=scaled caps=\"video/x-raw,width={},height={},pixel-aspect-ratio=1/1\"",
        capture::SOURCE,
        guess.0,
        guess.1
    )
}

#[test]
fn every_pipeline_description_parses() {
    gst::init().unwrap();
    crate::media::abs_capture_time::register().unwrap();
    for encoder in Encoder::ALL {
        if gst::ElementFactory::find(encoder.element()).is_none() {
            continue;
        }
        let text = description(
            &test_screen((1024, 576)),
            "audiotestsrc is-live=true",
            encoder,
            start_kbps((1024, 576)),
        );
        gst::parse::launch(&text).unwrap_or_else(|err| panic!("{text}: {err}"));
    }
}

fn has(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// What the receiving side saw.
#[derive(Default)]
struct Received {
    /// Sizes of the H.264 access units, in order of first arrival.
    sizes: Vec<(i32, i32)>,
    units: u64,
    stamped: u64,
    /// The NAL unit types of access units without both.
    unstamped: Vec<Vec<u8>>,
    audio: bool,
}

/// The whole pipeline, behind test frames and a test tone, against a
/// second webrtcbin on this machine: the offer is macOS's in what matters,
/// the frames switch size on the one track for the inspection and back,
/// every access unit carries both SEI messages, and the microphone sends
/// nothing until voice is on.
#[test]
fn a_call_switches_sizes_on_one_track() {
    call(Encoder::X264);
}

/// The same with NVENC, where it can be opened (a CUDA device).
#[test]
fn a_call_switches_sizes_on_one_track_with_nvenc() {
    gst::init().unwrap();
    let opens = gst::parse::launch(
        "videotestsrc num-buffers=1 ! video/x-raw,format=NV12,width=256,height=256 \
         ! nvh264enc ! fakesink",
    )
    .ok()
    .is_some_and(|probe| {
        let ok = probe.set_state(gst::State::Playing).is_ok()
            && probe
                .bus()
                .and_then(|bus| {
                    bus.timed_pop_filtered(
                        gst::ClockTime::from_seconds(5),
                        &[gst::MessageType::Eos, gst::MessageType::Error],
                    )
                })
                .is_some_and(|message| matches!(message.view(), gst::MessageView::Eos(_)));
        let _ = probe.set_state(gst::State::Null);
        ok
    });
    if !opens {
        eprintln!("no NVENC here: not checked");
        return;
    }
    call(Encoder::Nvidia);
}

/// Wait, up to 10 s, until the far side has seen what `done` asks.
fn seen_by_far_side(received: &Mutex<Received>, what: &str, done: impl Fn(&Received) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(&lock(received)) {
        assert!(Instant::now() < deadline, "the far side never saw {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn call(encoder: Encoder) {
    gst::init().unwrap();
    crate::media::abs_capture_time::register().unwrap();
    if gst::ElementFactory::find(encoder.element()).is_none() {
        eprintln!("no {}: not checked", encoder.element());
        return;
    }
    let (tx, events) = mpsc::channel::<MediaEvent>();
    let tx = Mutex::new(tx);
    let post: Post = Arc::new(move |event| {
        let _ = lock(&tx).send(event);
    });
    let guess = (1024, 576);
    let media = Media::assemble(
        Parts {
            screen: test_screen(guess),
            guess,
            points: (1920.0, 1080.0),
            source: "audiotestsrc is-live=true wave=sine".into(),
            equipment: Equipment {
                encoder,
                scaler: Scaler::Cpu,
                microphone: true,
            },
            cursor: None,
            pipewire: None,
        },
        post,
    )
    .unwrap();
    // Events that came while another was waited for are kept for later.
    let backlog = std::cell::RefCell::new(Vec::<MediaEvent>::new());
    let wait = |what: &str, until: &mut dyn FnMut(&MediaEvent) -> bool| {
        let kept = backlog.borrow().iter().position(&mut *until);
        if let Some(index) = kept {
            return backlog.borrow_mut().remove(index);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(left) {
                Ok(event) if until(&event) => return event,
                Ok(MediaEvent::Error { text, .. }) => panic!("{what}: {text}"),
                Ok(event) => backlog.borrow_mut().push(event),
                Err(_) => panic!("no {what}"),
            }
        }
    };
    let MediaEvent::Offer(offer) = wait("offer", &mut |e| matches!(e, MediaEvent::Offer(_))) else {
        unreachable!()
    };
    for line in [
        "a=rtpmap:111 OPUS/48000/2",
        "a=fmtp:111 minptime=10;useinbandfec=1",
        "a=rtpmap:98 H264/90000",
        "a=rtcp-fb:98 nack\r\n",
        "rtx/90000",
        "a=extmap:4 urn:ietf:params:rtp-hdrext:sdes:mid",
        "a=rtcp-fb:98 nack pli",
        "a=rtcp-fb:98 ccm fir",
        "a=rtcp-fb:98 goog-remb",
        "a=rtcp-fb:98 transport-cc",
        "level-asymmetry-allowed=1",
        "profile-level-id=42e01f",
        "packetization-mode=1",
        "a=extmap:9 http://www.webrtc.org/experiments/rtp-hdrext/abs-capture-time",
        "a=extmap:3 http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01",
        "a=sctp-port:5000",
        "a=sendrecv",
    ] {
        assert!(offer.contains(line), "the offer has no {line:?}:\n{offer}");
    }
    assert!(!offer.contains("sprop-"), "{offer}");

    // The far side: a second webrtcbin that answers and takes the video.
    let far = gst::Pipeline::new();
    let rtc = gst::ElementFactory::make("webrtcbin")
        .property_from_str("bundle-policy", "max-bundle")
        .build()
        .unwrap();
    far.add(&rtc).unwrap();
    let received = Arc::new(Mutex::new(Received::default()));
    let (pipeline, seen) = (far.downgrade(), received.clone());
    rtc.connect_pad_added(move |_, pad| {
        let Some(pipeline) = pipeline.upgrade() else {
            return;
        };
        let caps = pad
            .current_caps()
            .map(|caps| caps.to_string())
            .unwrap_or_default();
        if caps.contains("OPUS") {
            lock(&seen).audio = true;
        }
        let tail = if caps.contains("H264") {
            "rtph264depay auto-header-extension=false \
             ! video/x-h264,stream-format=byte-stream,alignment=au ! identity name=units \
             ! h264parse ! fakesink name=video sync=false async=false"
        } else {
            "fakesink sync=false async=false"
        };
        let bin = gst::parse::bin_from_description(tail, true).unwrap();
        pipeline.add(&bin).unwrap();
        bin.sync_state_with_parent().unwrap();
        pad.link(&bin.static_pad("sink").unwrap()).unwrap();
        let (Some(units), Some(sink)) = (bin.by_name("units"), bin.by_name("video")) else {
            return;
        };
        let sized = seen.clone();
        sink.static_pad("sink")
            .unwrap()
            .add_probe(gst::PadProbeType::BUFFER, move |pad, _| {
                let caps = pad.current_caps().unwrap();
                let caps = caps.structure(0).unwrap();
                let size = (caps.get("width").unwrap(), caps.get("height").unwrap());
                let mut seen = lock(&sized);
                if seen.sizes.last() != Some(&size) {
                    seen.sizes.push(size);
                }
                gst::PadProbeReturn::Ok
            });
        // The access units as the depayloader puts them together by the
        // marker bit, as a WebRTC receiver does; from the first whole one
        // (packets before DTLS was up are lost).
        let seen = seen.clone();
        units
            .static_pad("src")
            .unwrap()
            .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                let au = info.buffer().unwrap().map_readable().unwrap();
                let (stime, second) = (
                    has(&au, &crate::media::sei::STIME),
                    has(&au, &crate::media::sei::SECOND),
                );
                let mut seen = lock(&seen);
                if seen.units == 0 && !stime {
                    return gst::PadProbeReturn::Ok;
                }
                seen.units += 1;
                if stime && second {
                    seen.stamped += 1;
                } else {
                    let types = au
                        .windows(4)
                        .filter(|w| w[..3] == [0, 0, 1])
                        .map(|w| w[3] & 0x1f)
                        .collect();
                    seen.unstamped.push(types);
                }
                gst::PadProbeReturn::Ok
            });
    });
    far.set_state(gst::State::Ready).unwrap();
    rtc.emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
        "create-data-channel",
        &[
            &"",
            &gst::Structure::builder("config")
                .field("negotiated", true)
                .field("id", 0i32)
                .build(),
        ],
    )
    .unwrap();
    far.set_state(gst::State::Playing).unwrap();
    let offer = gst_webrtc::WebRTCSessionDescription::new(
        gst_webrtc::WebRTCSDPType::Offer,
        gst_sdp::SDPMessage::parse_buffer(offer.as_bytes()).unwrap(),
    );
    let (answered, answer) = mpsc::channel();
    let answered = Mutex::new(Some(answered));
    rtc.connect_notify(Some("ice-gathering-state"), move |rtc, _| {
        if rtc.property::<gst_webrtc::WebRTCICEGatheringState>("ice-gathering-state")
            == gst_webrtc::WebRTCICEGatheringState::Complete
            && let Some(local) =
                rtc.property::<Option<gst_webrtc::WebRTCSessionDescription>>("local-description")
            && let Some(answered) = lock(&answered).take()
        {
            let _ = answered.send(local.sdp().as_text().unwrap());
        }
    });
    let promise = gst::Promise::new();
    rtc.emit_by_name::<()>("set-remote-description", &[&offer, &promise]);
    promise.wait();
    let described = rtc.clone();
    let promise = gst::Promise::with_change_func(move |reply| {
        let answer = reply
            .unwrap()
            .unwrap()
            .get::<gst_webrtc::WebRTCSessionDescription>("answer")
            .unwrap();
        described.emit_by_name::<()>("set-local-description", &[&answer, &None::<gst::Promise>]);
    });
    rtc.emit_by_name::<()>("create-answer", &[&None::<gst::Structure>, &promise]);
    let answer = answer.recv_timeout(Duration::from_secs(10)).unwrap();
    media.set_answer(&answer).unwrap();

    let picture = match wait("picture", &mut |e| matches!(e, MediaEvent::Picture { .. })) {
        MediaEvent::Picture { picture, .. } => picture,
        _ => unreachable!(),
    };
    assert_eq!(picture.size, (1024, 576));
    assert_eq!(picture.inspect, Some((1504, 846)));
    wait("channel", &mut |e| matches!(e, MediaEvent::ChannelOpen));
    media.send_raw(r#"{"type":"audio_clear"}"#).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        !lock(&received).audio,
        "the microphone went out with voice off"
    );

    let asked = crate::clock::ntp_ms_now();
    media.inspect((1504, 846));
    let MediaEvent::Inspecting {
        size,
        captured_ntp_ms,
    } = wait("inspection", &mut |e| {
        matches!(e, MediaEvent::Inspecting { .. })
    })
    else {
        unreachable!()
    };
    assert_eq!(size, (1504, 846));
    assert!(captured_ntp_ms + 1 >= asked);
    seen_by_far_side(&received, "the inspection's size", |seen| {
        seen.sizes.contains(&(1504, 846))
    });
    media.inspect_done();
    media.set_voice(true).unwrap();
    seen_by_far_side(&received, "the picture again, and voice", |seen| {
        seen.sizes.len() >= 3 && seen.audio && seen.units > 20
    });

    let seen = lock(&received);
    assert_eq!(
        seen.sizes,
        [(1024, 576), (1504, 846), (1024, 576)],
        "the sizes the far side decoded"
    );
    assert!(seen.units > 20, "{} access units", seen.units);
    assert_eq!(
        seen.stamped, seen.units,
        "every access unit has both SEI: {:?}",
        seen.unstamped
    );
    assert!(seen.audio, "voice on, the microphone goes out");
    drop(seen);
    // The end: EOS, or webrtcbin's own source failing as it goes down (the
    // session takes either as the end while it ends).
    media.close();
    wait("the end", &mut |e| {
        matches!(e, MediaEvent::Eos | MediaEvent::Error { .. })
    });
    far.set_state(gst::State::Null).unwrap();
}
