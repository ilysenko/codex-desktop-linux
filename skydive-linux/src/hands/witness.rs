//! What the hands see of the user's hand. The witness reports; the
//! session's arbiter (`crate::takeover`) judges.
//!
//! Two witnesses, as on macOS where the client watches the pointer and the
//! keyboard itself:
//!
//! - **The cursor**: where the stream shows the pointer. Away from every
//!   place the hands put it lately (their trail: frames are late, by up to
//!   seconds on a still screen), it is somebody else's hand.
//! - **The seat**: the compositor's idle notifier. Input on the seat that
//!   the hands' own does not explain is the user's. Compositors differ in
//!   which virtual input they count as activity (niri counts the virtual
//!   pointer, not the virtual keyboard; wlroots both), so the witness
//!   learns it: the first event of a kind on an idle seat either wakes the
//!   notifier or does not. Only kinds that wake it can hide the user's
//!   input. Every use of the devices is stamped before and after the call
//!   (`Thread::inject`), so a call that takes long (text waits for an input
//!   method before it types) is never mistaken for the user.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::FromHands;
use super::idle::Idle;
use crate::takeover::{Evidence, SeatWitness};

/// What the witness reads of the compositor's idle notifier: [`Idle`] on
/// the hands' connection.
pub(super) trait Notifier {
    /// Take in what arrived. True when input started on an idle seat since
    /// the last call.
    fn dispatch(&mut self) -> Result<bool>;
    fn witness(&self) -> SeatWitness;
    /// Input is arriving now, where the notifier can tell.
    fn active(&self) -> Option<bool>;
    /// The seat idled and no input came since.
    fn idle(&self) -> bool;
}

impl Notifier for Idle {
    fn dispatch(&mut self) -> Result<bool> {
        Idle::dispatch(self)
    }
    fn witness(&self) -> SeatWitness {
        Idle::witness(self)
    }
    fn active(&self) -> Option<bool> {
        Idle::active(self)
    }
    fn idle(&self) -> bool {
        Idle::idle(self)
    }
}

/// Input that wakes the idle notifier this soon after the hands' own of a
/// kind that wakes it is theirs.
const ECHO_RESUME: Duration = Duration::from_millis(150);
/// How long the seat may stay busy after the hands' last event of such a
/// kind before the input is somebody else's: the idle timeout and the time
/// an event takes through the compositor.
const ECHO: Duration = Duration::from_millis(450);
/// How long a first event of a kind on an idle seat has to wake the
/// notifier.
const PROBE: Duration = Duration::from_millis(300);
/// How long input during a review's countdown waits to be reported: the
/// shortcut that continues the review is input on the seat too, and its
/// word comes the long way round (portal, core, session).
const REVIEW_GRACE: Duration = Duration::from_millis(300);
/// How often a seat that stays busy is reported: well within the arbiter's
/// quiet period.
const SEAT_EVERY: Duration = Duration::from_millis(100);
/// How often a hand that keeps moving the pointer is reported.
const CURSOR_EVERY: Duration = Duration::from_millis(50);
/// How many of its own pointer positions the hands remember.
const TRAIL: usize = 512;
/// How many suspect samples wait for the arbiter's verdict.
const SUSPECTS: usize = 16;
/// Samples this close are one place: the stream rounds.
const JITTER: f64 = 2.0;
/// A hidden cursor is reported at the origin or off the output; such a
/// sample counts only when the one before was this close to it.
const EDGE_NEAR: f64 = 40.0;

/// The kinds of input the hands give, as the idle notifier may count them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Pointer = 0,
    Keys = 1,
}

/// Whether the compositor counts a kind of the hands' input as activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Echo {
    /// Not seen yet: taken as waking it, which can hide the user but
    /// never blames them.
    Unknown,
    Wakes,
    Silent,
}

/// How the cursor is read, by who has the devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// The model has them: a sample off the trail is evidence.
    Watch,
    /// A suspicion is being judged: samples off the trail are evidence,
    /// and none is adopted yet.
    Suspect,
    /// The user has them, or a review waits for them: every sample is
    /// where the pointer is now.
    Follow,
}

fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

pub(super) struct Witness {
    /// Cursor travel, in points, that is not the hands' own.
    user_move: f64,
    /// The shared output's size, in points.
    bounds: (f64, f64),
    /// The stream reports where the pointer is.
    sees_pointer: bool,
    look: Look,
    /// Where the pointer is, when that is known.
    pointer: Option<(f64, f64)>,
    /// Where the hands put it lately, and where the stream showed it to
    /// them.
    trail: VecDeque<(f64, f64)>,
    /// The latest sample.
    sample: Option<(f64, f64)>,
    /// Samples off the trail since the last verdict.
    suspects: VecDeque<(f64, f64)>,
    /// When a moving hand was last reported.
    followed: Option<Instant>,
    idle: Option<Box<dyn Notifier>>,
    /// When the hands last gave the desktop input of each kind.
    injected: [Option<Instant>; 2],
    echo: [Echo; 2],
    /// A first event of a kind on an idle seat, waiting to wake it.
    probe: Option<(Kind, Instant)>,
    /// When to look whether the seat is still busy with somebody else.
    check_at: Option<Instant>,
    /// When unexplained input was last reported.
    seat_reported: Option<Instant>,
    /// Input during a review's countdown, not reported yet.
    held_back: Option<Instant>,
}

impl Witness {
    pub(super) fn new(
        idle: Option<Box<dyn Notifier>>,
        bounds: (f64, f64),
        sees_pointer: bool,
        user_move: f64,
    ) -> Self {
        Self {
            user_move,
            bounds,
            sees_pointer,
            look: Look::Watch,
            pointer: None,
            trail: VecDeque::new(),
            sample: None,
            suspects: VecDeque::new(),
            followed: None,
            idle,
            injected: [None, None],
            echo: [Echo::Unknown, Echo::Unknown],
            probe: None,
            check_at: None,
            seat_reported: None,
            held_back: None,
        }
    }

    pub(super) fn seat_witness(&self) -> SeatWitness {
        self.idle
            .as_ref()
            .map_or(SeatWitness::None, |idle| idle.witness())
    }

    // ------------------------------------------------------------ pointer

    /// Where the pointer is, when that is known.
    pub(super) fn pointer(&self) -> Option<(f64, f64)> {
        self.pointer
    }

    /// The pointer is here: the hands put it here, or the stream showed it
    /// here while the user had it. It goes on the trail as well, so a late
    /// frame of this moment is not taken for the user's hand.
    pub(super) fn put(&mut self, at: (f64, f64)) {
        self.pointer = Some(at);
        if self.trail.len() == TRAIL {
            self.trail.pop_front();
        }
        self.trail.push_back(at);
    }

    /// Where the pointer is or was put lately.
    fn ours(&self, at: (f64, f64)) -> bool {
        let near = |place: &(f64, f64)| distance(*place, at) <= self.user_move;
        self.pointer.iter().chain(self.trail.iter()).any(near)
    }

    /// Who has the devices changed.
    pub(super) fn look(&mut self, look: Look) {
        let was = std::mem::replace(&mut self.look, look);
        match (was, look) {
            // Dismissed: the samples were late frames. On the trail, they
            // are not judged again.
            (Look::Suspect, Look::Watch) => {
                for at in std::mem::take(&mut self.suspects) {
                    if self.trail.len() == TRAIL {
                        self.trail.pop_front();
                    }
                    self.trail.push_back(at);
                }
            }
            // Taken: the pointer is where the stream last showed it.
            // Without the stream nobody knows.
            (Look::Watch | Look::Suspect, Look::Follow) => match self.suspects.back() {
                Some(&at) => self.put(at),
                None if self.sees_pointer => {}
                None => self.pointer = None,
            },
            _ => {}
        }
        if look != Look::Suspect {
            self.suspects.clear();
        }
    }

    /// A frame of the stream shows the pointer here, `seen` now. `holding`:
    /// the model holds a mouse button.
    pub(super) fn cursor(
        &mut self,
        at: (f64, f64),
        holding: bool,
        seen: Instant,
        post: &dyn Fn(FromHands),
    ) {
        let hidden = at == (0.0, 0.0)
            || at.0 < 0.0
            || at.1 < 0.0
            || at.0 >= self.bounds.0
            || at.1 >= self.bounds.1;
        // A hidden sample is not the one before the next: niri reports a
        // hidden cursor at the origin on every frame it stays hidden.
        if hidden
            && self
                .sample
                .is_none_or(|before| distance(before, at) > EDGE_NEAR)
        {
            return;
        }
        self.sample = Some(at);
        match self.look {
            Look::Watch | Look::Suspect => {
                if self.pointer.is_none() && self.look == Look::Watch {
                    // The first sight: where the hands start from.
                    self.put(at);
                } else if !self.ours(at) {
                    if self.suspects.len() == SUSPECTS {
                        self.suspects.pop_front();
                    }
                    self.suspects.push_back(at);
                    post(FromHands::Evidence(Evidence::Cursor { at, holding, seen }));
                }
            }
            Look::Follow => {
                let moved = self
                    .pointer
                    .is_none_or(|pointer| distance(pointer, at) > JITTER);
                self.put(at);
                if moved
                    && self
                        .followed
                        .is_none_or(|at| seen.duration_since(at) >= CURSOR_EVERY)
                {
                    self.followed = Some(seen);
                    post(FromHands::Evidence(Evidence::Cursor { at, holding, seen }));
                }
            }
        }
    }

    // --------------------------------------------------------------- seat

    /// The hands are about to give input of this kind. On an idle seat
    /// whose notifier has not shown yet whether it counts this kind, that
    /// is a probe.
    pub(super) fn own(&mut self, kind: Kind, now: Instant) {
        self.injected[kind as usize] = Some(now);
        if self.echo[kind as usize] == Echo::Unknown
            && self.probe.is_none()
            && self.idle.as_ref().is_some_and(|idle| idle.idle())
            && self
                .injected
                .iter()
                .flatten()
                .all(|at| *at == now || now.duration_since(*at) > PROBE)
        {
            self.probe = Some((kind, now));
        }
    }

    /// The hands gave input of this kind until now: what the notifier
    /// reports next may still be theirs.
    pub(super) fn owned(&mut self, kind: Kind, now: Instant) {
        self.injected[kind as usize] = Some(now);
        if let Some((probing, at)) = &mut self.probe
            && *probing == kind
        {
            *at = now;
        }
    }

    /// The last of the hands' input that the notifier counts.
    pub(super) fn last_echo(&self) -> Option<Instant> {
        [Kind::Pointer, Kind::Keys]
            .into_iter()
            .filter(|kind| self.echo[*kind as usize] != Echo::Silent)
            .filter_map(|kind| self.injected[kind as usize])
            .max()
    }

    fn learned(&mut self, kind: Kind, echo: Echo, post: &dyn Fn(FromHands)) {
        self.echo[kind as usize] = echo;
        let kind = match kind {
            Kind::Pointer => "pointer",
            Kind::Keys => "keyboard",
        };
        post(FromHands::Learned(match echo {
            Echo::Silent => format!(
                "the compositor does not count Skydive's {kind} as activity: your input shows through it"
            ),
            _ => format!(
                "the compositor counts Skydive's {kind} as activity: your input hides under it"
            ),
        }));
    }

    /// Input the hands' own does not explain. During a review's countdown
    /// it waits `REVIEW_GRACE` for the continue shortcut's word.
    fn unexplained(&mut self, now: Instant, counting: bool, post: &dyn Fn(FromHands)) {
        if counting {
            self.held_back.get_or_insert(now);
            return;
        }
        if self
            .seat_reported
            .is_none_or(|at| now.duration_since(at) >= SEAT_EVERY / 2)
        {
            self.seat_reported = Some(now);
            post(FromHands::Evidence(Evidence::Seat { seen: now }));
        }
    }

    /// The review was decided: input held back was the decision's.
    pub(super) fn review_decided(&mut self) {
        self.held_back = None;
    }

    /// Take in what the notifier said. `counting`: a review counts down.
    pub(super) fn read(
        &mut self,
        counting: bool,
        now: Instant,
        post: &dyn Fn(FromHands),
    ) -> Result<()> {
        let resumed = match &mut self.idle {
            Some(idle) => idle.dispatch()?,
            None => false,
        };
        if !resumed {
            return Ok(());
        }
        if let Some((kind, at)) = self.probe.take()
            && now.duration_since(at) <= PROBE
        {
            // The hands' own first event woke it.
            self.learned(kind, Echo::Wakes, post);
        } else if self
            .last_echo()
            .is_none_or(|at| now.duration_since(at) > ECHO_RESUME)
        {
            self.unexplained(now, counting, post);
        }
        // Input that began under the hands' own may go on after it.
        self.check_at = Some(self.last_echo().map_or(now, |at| at.max(now)) + ECHO);
        Ok(())
    }

    /// When `check` wants to be called.
    pub(super) fn deadline(&self) -> Option<Instant> {
        [
            self.check_at,
            self.probe.map(|(_, at)| at + PROBE),
            self.held_back.map(|at| at + REVIEW_GRACE),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// A probe that woke nothing, input held back past its grace, and a
    /// seat still busy long after the hands' last event: somebody else is
    /// giving input. Looked at again for as long as that lasts.
    pub(super) fn check(&mut self, counting: bool, now: Instant, post: &dyn Fn(FromHands)) {
        if let Some(at) = self.held_back
            && now.duration_since(at) >= REVIEW_GRACE
        {
            self.held_back = None;
            self.unexplained(now, false, post);
        }
        if let Some((kind, at)) = self.probe
            && now.duration_since(at) > PROBE
        {
            self.probe = None;
            if self.idle.as_ref().is_some_and(|idle| idle.idle()) {
                self.learned(kind, Echo::Silent, post);
            }
        }
        let Some(at) = self.check_at else {
            return;
        };
        if now < at {
            return;
        }
        self.check_at = None;
        if self.idle.as_ref().and_then(|idle| idle.active()) != Some(true) {
            return;
        }
        match self.last_echo() {
            Some(last) if now.duration_since(last) <= ECHO => self.check_at = Some(last + ECHO),
            _ => {
                self.unexplained(now, counting, post);
                self.check_at = Some(now + SEAT_EVERY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// The idle notifier as the tests make it speak.
    #[derive(Clone, Copy, Default)]
    struct Seat {
        /// v2: it tells whether input is arriving.
        level: bool,
        active: bool,
        idle: bool,
        resumed: bool,
    }

    struct Fake(Rc<RefCell<Seat>>);

    impl Notifier for Fake {
        fn dispatch(&mut self) -> Result<bool> {
            Ok(std::mem::take(&mut self.0.borrow_mut().resumed))
        }
        fn witness(&self) -> SeatWitness {
            if self.0.borrow().level {
                SeatWitness::Level
            } else {
                SeatWitness::Edge
            }
        }
        fn active(&self) -> Option<bool> {
            let seat = self.0.borrow();
            seat.level.then_some(seat.active)
        }
        fn idle(&self) -> bool {
            let seat = self.0.borrow();
            seat.level && seat.idle
        }
    }

    /// What the witness posted, in short.
    fn word(message: FromHands) -> String {
        match message {
            FromHands::Evidence(Evidence::Seat { .. }) => "seat".into(),
            FromHands::Evidence(Evidence::Cursor { at, .. }) => {
                format!("cursor {:.0},{:.0}", at.0, at.1)
            }
            FromHands::Learned(what) => format!(
                "{} {}",
                if what.contains("does not count") {
                    "silent"
                } else {
                    "wakes"
                },
                if what.contains("keyboard") {
                    "keyboard"
                } else {
                    "pointer"
                }
            ),
            _ => "other".into(),
        }
    }

    /// A witness on a 1440×900 output, its notifier, and a clock in ms.
    struct Desk {
        witness: Witness,
        seat: Rc<RefCell<Seat>>,
        posted: Rc<RefCell<Vec<String>>>,
        t: Instant,
    }

    impl Desk {
        fn new(seat: Option<Seat>) -> Self {
            let notifier = seat.map(|seat| Rc::new(RefCell::new(seat)));
            let seat = notifier.clone().unwrap_or_default();
            let notifier = notifier.map(|seat| Box::new(Fake(seat)) as Box<dyn Notifier>);
            Self {
                witness: Witness::new(notifier, (1440.0, 900.0), true, 12.0),
                seat,
                posted: Rc::default(),
                t: Instant::now(),
            }
        }

        fn at(&self, ms: u64) -> Instant {
            self.t + Duration::from_millis(ms)
        }

        fn post(&self) -> impl Fn(FromHands) + use<> {
            let posted = self.posted.clone();
            move |message| posted.borrow_mut().push(word(message))
        }

        /// The hands' input of `kind`, a call from `from` to `to` ms.
        fn inject(&mut self, kind: Kind, from: u64, to: u64) {
            let (from, to) = (self.at(from), self.at(to));
            self.witness.own(kind, from);
            self.witness.owned(kind, to);
        }

        /// The notifier says input started on the idle seat; read at `ms`.
        fn resumed(&mut self, ms: u64, counting: bool) {
            {
                let mut seat = self.seat.borrow_mut();
                seat.active = true;
                seat.idle = false;
                seat.resumed = true;
            }
            let (now, post) = (self.at(ms), self.post());
            self.witness.read(counting, now, &post).unwrap();
        }

        fn idled(&mut self) {
            let mut seat = self.seat.borrow_mut();
            seat.active = false;
            seat.idle = true;
        }

        fn check(&mut self, ms: u64, counting: bool) {
            let (now, post) = (self.at(ms), self.post());
            self.witness.check(counting, now, &post);
        }

        fn cursor(&mut self, at: (f64, f64), ms: u64) {
            let (now, post) = (self.at(ms), self.post());
            self.witness.cursor(at, false, now, &post);
        }

        fn posted(&self) -> Vec<String> {
            std::mem::take(&mut *self.posted.borrow_mut())
        }
    }

    const LEVEL: Seat = Seat {
        level: true,
        active: false,
        idle: true,
        resumed: false,
    };

    #[test]
    fn the_seat_learns_which_of_the_hands_input_wakes_it() {
        // niri: the virtual pointer counts as activity, the keyboard not.
        let mut desk = Desk::new(Some(LEVEL));
        // The first move on an idle seat wakes it: the hands' own.
        desk.inject(Kind::Pointer, 0, 1);
        desk.resumed(20, false);
        assert_eq!(desk.posted(), ["wakes pointer"]);
        desk.idled();
        desk.check(470, false);
        // The first keys on an idle seat wake nothing.
        desk.inject(Kind::Keys, 1000, 1001);
        assert_eq!(desk.witness.deadline(), Some(desk.at(1301)));
        desk.check(1302, false);
        assert_eq!(desk.posted(), ["silent keyboard"]);
        // So input while the hands type shows through: it is the user's.
        desk.inject(Kind::Keys, 2000, 2001);
        desk.resumed(2010, false);
        assert_eq!(desk.posted(), ["seat"]);
        // Input during the hands' moves hides under them.
        desk.idled();
        desk.inject(Kind::Pointer, 3000, 3001);
        desk.resumed(3050, false);
        assert!(desk.posted().is_empty());
    }

    #[test]
    fn a_long_call_is_the_hands_until_it_returns() {
        // wlr text through an input method: the call waits up to seconds
        // for the field, and the keys it sends reach the compositor at its
        // end. They were once taken for the user's after `text`.
        let mut desk = Desk::new(Some(Seat {
            level: true,
            ..Seat::default()
        }));
        desk.inject(Kind::Keys, 0, 2000);
        desk.resumed(2040, false);
        // Busy while the last keys go through, idle after.
        desk.check(2440, false);
        desk.idled();
        desk.check(2490, false);
        assert!(desk.posted().is_empty());
        // The user's own input after that is seen.
        desk.resumed(3000, false);
        assert_eq!(desk.posted(), ["seat"]);
    }

    #[test]
    fn input_that_goes_on_after_the_hands_stop_is_the_users() {
        let mut desk = Desk::new(Some(Seat {
            level: true,
            ..Seat::default()
        }));
        // It began under a glide step, so it hid; the seat stays busy.
        desk.inject(Kind::Pointer, 0, 1);
        desk.resumed(10, false);
        assert!(desk.posted().is_empty());
        assert_eq!(desk.witness.deadline(), Some(desk.at(460)));
        desk.check(459, false);
        assert!(desk.posted().is_empty());
        desk.check(460, false);
        assert_eq!(desk.posted(), ["seat"]);
        // Reported again while it lasts, within the arbiter's quiet time.
        assert_eq!(desk.witness.deadline(), Some(desk.at(560)));
        desk.check(560, false);
        assert_eq!(desk.posted(), ["seat"]);
        desk.idled();
        desk.check(660, false);
        assert!(desk.posted().is_empty());
        // A seat that idles in time was only the hands.
        let mut desk = Desk::new(Some(Seat {
            level: true,
            ..Seat::default()
        }));
        desk.inject(Kind::Pointer, 0, 1);
        desk.resumed(10, false);
        desk.idled();
        desk.check(460, false);
        assert!(desk.posted().is_empty());
    }

    #[test]
    fn an_edge_notifier_tells_only_when_input_starts() {
        // ext-idle-notify v1: no level, so neither probes nor busy checks.
        let mut desk = Desk::new(Some(Seat::default()));
        assert_eq!(desk.witness.seat_witness(), SeatWitness::Edge);
        desk.inject(Kind::Keys, 0, 1);
        desk.resumed(100, false);
        assert!(desk.posted().is_empty());
        desk.check(1000, false);
        assert!(desk.posted().is_empty());
        desk.resumed(1200, false);
        assert_eq!(desk.posted(), ["seat"]);
    }

    #[test]
    fn input_during_a_review_waits_for_the_continue_shortcut() {
        // The shortcut that continues a review is input on the seat too.
        let mut desk = Desk::new(Some(Seat {
            level: true,
            ..Seat::default()
        }));
        desk.resumed(0, true);
        assert!(desk.posted().is_empty());
        desk.witness.review_decided();
        desk.idled();
        desk.check(300, true);
        assert!(desk.posted().is_empty());
        // Undecided after the grace, it is the user's hand.
        desk.resumed(1000, true);
        desk.idled();
        desk.check(1299, true);
        assert!(desk.posted().is_empty());
        desk.check(1300, true);
        assert_eq!(desk.posted(), ["seat"]);
    }

    #[test]
    fn a_hidden_cursor_counts_only_beside_the_sample_before() {
        let mut desk = Desk::new(None);
        desk.witness.put((300.0, 300.0));
        // Hidden: reported at the origin or off the output, on every frame
        // while it stays hidden.
        for at in [
            (0.0, 0.0),
            (0.0, 0.0),
            (-5.0, 300.0),
            (1440.0, 10.0),
            (0.0, 0.0),
        ] {
            desk.cursor(at, 0);
        }
        assert!(desk.posted().is_empty());
        // A hand that reaches the corner.
        desk.cursor((20.0, 20.0), 10);
        desk.cursor((0.0, 0.0), 20);
        assert_eq!(desk.posted(), ["cursor 20,20", "cursor 0,0"]);
    }

    #[test]
    fn a_hand_that_has_the_pointer_is_followed_without_flooding() {
        let mut desk = Desk::new(None);
        desk.witness.put((300.0, 300.0));
        desk.witness.look(Look::Follow);
        // Frames every 16 ms: reported at most every 50 ms; a still
        // pointer that the stream rounds is no movement.
        for (i, x) in [400.0, 410.0, 420.0, 430.0, 440.0].into_iter().enumerate() {
            desk.cursor((x, 300.0), 16 * i as u64);
        }
        desk.cursor((441.0, 301.0), 100);
        assert_eq!(desk.posted(), ["cursor 400,300", "cursor 440,300"]);
        assert_eq!(desk.witness.pointer(), Some((441.0, 301.0)));
    }
}
