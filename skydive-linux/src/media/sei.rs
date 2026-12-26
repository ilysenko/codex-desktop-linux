//! The two SEI messages macOS puts in every access unit of the video, as
//! they come out of its encoder (seen in its stream, `r12-video.h264`):
//!
//! ```text
//! keyframe: SEI(STIME) SPS PPS SEI(second) IDR…
//! others:   SEI(STIME) SEI(second) slice…
//! ```
//!
//! Both are `user_data_unregistered` (payload type 5):
//!
//! - **STIME**, UUID `768bb58b-6d65-473f-a68d-5354494d4503` (its last bytes
//!   spell "STIME"), 24 bytes: three big-endian u64. The first is the
//!   frame's capture time, NTP 64-bit (the same time the abs-capture-time
//!   extension carries). The second is a monotonic clock in microseconds
//!   that advances with the frames, a little after their capture: the time
//!   the frame is handed on. The third is the same clock, refreshed about
//!   every 200 ms and otherwise repeated; what macOS samples there is not
//!   known, so the cadence is what is copied.
//! - **second**, UUID `0387f44e-cd0a-4bdc-a194-3ac3d49b171f`, one byte,
//!   0x00 in every one of the 187 access units seen.
//!
//! The messages go in after the encoder, into its byte-stream access
//! units, before the payloader: STIME first, the second right before the
//! first slice. The access unit is made macOS's in two more ways here:
//! the parameter sets go before every keyframe exactly once, whatever the
//! encoder does (NVENC sends them only when it starts, x264 with every
//! keyframe; the payloader adds none), and access unit delimiters are left
//! out. The monotonic clock is the session clock (`clock::Seconds`).

/// STIME's UUID.
pub const STIME: [u8; 16] = [
    0x76, 0x8b, 0xb5, 0x8b, 0x6d, 0x65, 0x47, 0x3f, 0xa6, 0x8d, 0x53, 0x54, 0x49, 0x4d, 0x45, 0x03,
];
/// The second message's UUID.
pub const SECOND: [u8; 16] = [
    0x03, 0x87, 0xf4, 0x4e, 0xcd, 0x0a, 0x4b, 0xdc, 0xa1, 0x94, 0x3a, 0xc3, 0xd4, 0x9b, 0x17, 0x1f,
];
/// The second message's one byte.
pub const SECOND_PAYLOAD: u8 = 0x00;
/// How long STIME's third time is repeated before it is sampled again.
pub const THIRD_EVERY_US: u64 = 200_000;

const NAL_IDR: u8 = 5;
const NAL_SEI: u8 = 6;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;
const USER_DATA_UNREGISTERED: u8 = 5;

/// What STIME says of one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// Capture time, NTP 64-bit (seconds since 1900 << 32 | fraction).
    pub capture_ntp64: u64,
    /// When the frame is handed on, monotonic µs.
    pub sent_us: u64,
    /// The time sampled about every 200 ms, monotonic µs.
    pub sampled_us: u64,
}

/// Keeps STIME's third time: sampled from the frame's own time when the
/// last sample is `THIRD_EVERY_US` old, repeated otherwise.
#[derive(Debug, Default)]
pub struct Sampler {
    last: Option<u64>,
}

impl Sampler {
    pub fn sample(&mut self, now_us: u64) -> u64 {
        match self.last {
            Some(last) if now_us.saturating_sub(last) < THIRD_EVERY_US => last,
            _ => {
                self.last = Some(now_us);
                now_us
            }
        }
    }
}

/// Insert emulation-prevention bytes: no 00 00 0x (x ≤ 3) in a NAL.
fn escaped(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + rbsp.len() / 64 + 2);
    let mut zeros = 0;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// One SEI NAL unit (header on, no start code) with one
/// `user_data_unregistered` message.
pub fn user_data(uuid: &[u8; 16], payload: &[u8]) -> Vec<u8> {
    let mut rbsp = vec![USER_DATA_UNREGISTERED];
    let mut size = uuid.len() + payload.len();
    while size >= 255 {
        rbsp.push(255);
        size -= 255;
    }
    rbsp.push(size as u8);
    rbsp.extend_from_slice(uuid);
    rbsp.extend_from_slice(payload);
    // rbsp_trailing_bits.
    rbsp.push(0x80);
    let mut nal = vec![NAL_SEI];
    nal.extend(escaped(&rbsp));
    nal
}

pub fn stime(stamp: Stamp) -> Vec<u8> {
    let mut payload = [0u8; 24];
    payload[..8].copy_from_slice(&stamp.capture_ntp64.to_be_bytes());
    payload[8..16].copy_from_slice(&stamp.sent_us.to_be_bytes());
    payload[16..].copy_from_slice(&stamp.sampled_us.to_be_bytes());
    user_data(&STIME, &payload)
}

pub fn second() -> Vec<u8> {
    user_data(&SECOND, &[SECOND_PAYLOAD])
}

/// The NAL units of a byte-stream access unit, without their start codes.
fn nal_units(au: &[u8]) -> Vec<&[u8]> {
    // Where each start code (00 00 01) ends; a four-byte one's leading zero
    // is trailing_zero_8bits of the unit before and is cut below.
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (k, &start) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(au.len(), |next| next - 3);
        while end > start && au[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            units.push(&au[start..end]);
        }
    }
    units
}

fn is_slice(nal: &[u8]) -> bool {
    matches!(nal.first().map(|header| header & 0x1f), Some(1..=5))
}

/// The parameter sets last seen in the stream, for the keyframes that
/// come without them.
#[derive(Debug, Default)]
pub struct ParameterSets {
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |header| header & 0x1f)
}

/// The access unit as macOS's encoder makes it, every unit behind a
/// four-byte start code: STIME first, the parameter sets before every
/// keyframe exactly once (the encoder's own where it repeats them, else
/// the last ones it sent: twice, and the server decodes nothing), the
/// second message right before the first slice; access unit delimiters,
/// which macOS does not send, left out. `None` where the bytes hold no NAL
/// unit.
pub fn insert(au: &[u8], stamp: Stamp, sets: &mut ParameterSets) -> Option<Vec<u8>> {
    let units: Vec<&[u8]> = nal_units(au)
        .into_iter()
        .filter(|nal| nal_type(nal) != NAL_AUD)
        .collect();
    if units.is_empty() {
        return None;
    }
    for nal in &units {
        match nal_type(nal) {
            NAL_SPS => sets.sps = Some(nal.to_vec()),
            NAL_PPS => sets.pps = Some(nal.to_vec()),
            _ => {}
        }
    }
    let keyframe = units.iter().any(|nal| nal_type(nal) == NAL_IDR);
    let has = |kind| units.iter().any(|nal| nal_type(nal) == kind);
    let (stime, second) = (stime(stamp), second());
    let mut out = Vec::with_capacity(au.len() + stime.len() + second.len() + 64);
    let mut push = |nal: &[u8]| {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    };
    push(&stime);
    if keyframe && !(has(NAL_SPS) && has(NAL_PPS)) {
        for set in [&sets.sps, &sets.pps].into_iter().flatten() {
            push(set);
        }
    }
    let mut second_sent = false;
    for nal in &units {
        if !second_sent && is_slice(nal) {
            push(&second);
            second_sent = true;
        }
        push(nal);
    }
    if !second_sent {
        push(&second);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    /// macOS's own, from its stream (evidence/sei-samples.jsonl).
    const MAC_STIME: &str = "060528768bb58b6d65473fa68d5354494d4503eecc2363cf77ac4d\
                             0000030000044cbce50000030000044cbbc680";
    const MAC_SECOND: &str = "0605110387f44ecd0a4bdca1943ac3d49b171f0080";

    #[test]
    fn stime_is_byte_for_byte_macos() {
        let stamp = Stamp {
            capture_ntp64: 0xeecc_2363_cf77_ac4d,
            sent_us: 0x044c_bce5,
            sampled_us: 0x044c_bbc6,
        };
        assert_eq!(stime(stamp), hex(MAC_STIME));
        assert_eq!(hex(MAC_STIME)[2], 40, "16 bytes of UUID and 24 of times");
    }

    #[test]
    fn the_second_message_is_byte_for_byte_macos() {
        assert_eq!(second(), hex(MAC_SECOND));
    }

    #[test]
    fn emulation_prevention_breaks_every_start_code_lookalike() {
        assert_eq!(escaped(&[0, 0, 0, 0, 4]), [0, 0, 3, 0, 0, 4]);
        assert_eq!(
            escaped(&[0, 0, 1, 0, 0, 2, 0, 0, 3]),
            [0, 0, 3, 1, 0, 0, 3, 2, 0, 0, 3, 3]
        );
        assert_eq!(escaped(&[0, 0, 4, 0, 0]), [0, 0, 4, 0, 0]);
    }

    #[test]
    fn a_long_payload_counts_its_size_in_255s() {
        let nal = user_data(&STIME, &[7u8; 300]);
        assert_eq!(&nal[..4], [6, 5, 255, 61]);
    }

    const STAMP: Stamp = Stamp {
        capture_ntp64: 1,
        sent_us: 2,
        sampled_us: 3,
    };

    fn types(au: &[u8]) -> Vec<u8> {
        nal_units(au).iter().map(|nal| nal[0] & 0x1f).collect()
    }

    #[test]
    fn a_keyframe_gets_stime_first_and_the_second_before_its_slices() {
        // x264's: three-byte and four-byte start codes, its own SEI.
        let au = [
            &[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f][..],
            &[0, 0, 1, 0x68, 0xce, 0x3c, 0x80],
            &[0, 0, 1, 0x06, 0x05, 0x01, 0xaa, 0x80],
            &[0, 0, 1, 0x65, 0x88, 0x84, 0x00],
            &[0, 0, 0, 1, 0x65, 0x88, 0x99],
        ]
        .concat();
        let out = insert(&au, STAMP, &mut ParameterSets::default()).unwrap();
        assert_eq!(types(&out), [6, 7, 8, 6, 6, 5, 5]);
        let units = nal_units(&out);
        assert_eq!(units[0], stime(STAMP).as_slice());
        assert_eq!(units[4], second().as_slice());
        assert_eq!(units[1], [0x67, 0x42, 0xc0, 0x1f]);
        // Zero bytes after a unit are the stream's (trailing_zero_8bits),
        // not the unit's: a NAL unit never ends in one.
        assert_eq!(units[5], [0x65, 0x88, 0x84]);
        assert!(out.starts_with(&[0, 0, 0, 1, 6, 5, 40]));
    }

    #[test]
    fn a_delta_frame_gets_both_ahead_of_its_slice() {
        let au = [0, 0, 0, 1, 0x41, 0x9a, 0x02];
        let out = insert(&au, STAMP, &mut ParameterSets::default()).unwrap();
        assert_eq!(types(&out), [6, 6, 1]);
        assert_eq!(nal_units(&out)[1], second().as_slice());
    }

    #[test]
    fn delimiters_are_left_out() {
        let au = [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x41, 0x9a];
        let out = insert(&au, STAMP, &mut ParameterSets::default()).unwrap();
        assert_eq!(types(&out), [6, 6, 1]);
    }

    #[test]
    fn a_keyframe_without_parameter_sets_gets_the_last_ones_once() {
        let mut sets = ParameterSets::default();
        // NVENC's first keyframe: its own sets, once.
        let first = [
            &[0, 0, 0, 1, 0x09, 0x10][..],
            &[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f],
            &[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80],
            &[0, 0, 0, 1, 0x65, 0x88, 0x84],
        ]
        .concat();
        let out = insert(&first, STAMP, &mut sets).unwrap();
        assert_eq!(types(&out), [6, 7, 8, 6, 5]);
        // Its later ones come bare.
        let later = [0, 0, 0, 1, 0x65, 0x88, 0x99];
        let out = insert(&later, STAMP, &mut sets).unwrap();
        assert_eq!(types(&out), [6, 7, 8, 6, 5]);
        assert_eq!(nal_units(&out)[1], [0x67, 0x42, 0xc0, 0x1f]);
        // Delta frames get none.
        let delta = [0, 0, 0, 1, 0x41, 0x9a];
        assert_eq!(types(&insert(&delta, STAMP, &mut sets).unwrap()), [6, 6, 1]);
    }

    #[test]
    fn bytes_without_a_unit_are_left() {
        assert_eq!(
            insert(&[1, 2, 3], STAMP, &mut ParameterSets::default()),
            None
        );
    }

    #[test]
    fn the_third_time_is_sampled_every_200_ms() {
        let mut sampler = Sampler::default();
        assert_eq!(sampler.sample(1_000), 1_000);
        assert_eq!(sampler.sample(34_000), 1_000);
        assert_eq!(sampler.sample(200_999), 1_000);
        assert_eq!(sampler.sample(201_000), 201_000);
    }
}
