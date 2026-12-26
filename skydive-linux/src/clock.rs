//! The session clock: monotonic seconds since the helper started.
//!
//! macOS stamps results and reads `computer.wait` on
//! `mach_absolute_time` with its origin at app start: a clock that does
//! not advance while the machine sleeps. `CLOCK_MONOTONIC` (what
//! `Instant` reads on Linux) is the same clock. The offer says
//! `timing.client_monotonic: true`, so the server takes these numbers as
//! they are.
//!
//! Capture times travel the other way in NTP milliseconds (the video's
//! capture stamps, `input_video_capture_ntp_ms`, `client.error`'s
//! `observed_at_ntp_ms`); those are wall time and live here too.

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds between the NTP epoch (1900) and the Unix epoch.
pub const NTP_UNIX_OFFSET_S: u64 = 2_208_988_800;

fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

/// Fix the origin now. Called first thing in `main`; anything that reads
/// the clock before that fixes it on the first read.
pub fn start() {
    origin();
}

/// A point on the session clock, in seconds since the helper started.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Seconds(pub f64);

impl Seconds {
    pub fn now() -> Self {
        Self::of(Instant::now())
    }

    pub fn of(instant: Instant) -> Self {
        Seconds(instant.saturating_duration_since(origin()).as_secs_f64())
    }

    /// The instant this point is, for timers. A point before the origin is
    /// the origin.
    pub fn instant(self) -> Instant {
        origin() + Duration::from_secs_f64(self.0.max(0.0))
    }
}

/// Wall time now, NTP milliseconds.
pub fn ntp_ms_now() -> u64 {
    ntp_ms_of_unix_ms(unix_ms_now())
}

pub fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

pub fn unix_ns_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// The wall time (NTP ms) an instant was, by today's distance between the
/// two clocks.
pub fn ntp_ms_of_instant(instant: Instant) -> u64 {
    ntp_ms_now().saturating_sub(instant.elapsed().as_millis() as u64)
}

pub fn ntp_ms_of_unix_ms(unix_ms: u64) -> u64 {
    unix_ms + NTP_UNIX_OFFSET_S * 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_of_the_session_clock_is_an_instant_and_back() {
        // `computer.wait` sleeps until `Seconds(t).instant()`; a result's
        // timestamp is `Seconds::of(start)`. The two must agree.
        start();
        let at = Seconds::of(Instant::now()).0 + 2.5;
        assert!((Seconds::of(Seconds(at).instant()).0 - at).abs() < 1e-6);
        // A point before the origin is the origin, not a panic.
        assert_eq!(Seconds(-3.0).instant(), Seconds(0.0).instant());
        assert_eq!(
            Seconds::of(origin() - Duration::from_millis(5).min(origin().elapsed())),
            Seconds(0.0)
        );
    }
}
