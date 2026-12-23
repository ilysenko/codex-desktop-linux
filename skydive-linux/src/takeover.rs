//! Who has the pointer and the keyboard: the model or the user.
//!
//! Linux has no event tap. The helper cannot tell its own input from the
//! user's at the source, and the model moves the user's one pointer. Two
//! witnesses stand in for the tap (`hands::witness`): the stream's cursor
//! away from where the hands put the pointer, and input on the seat that
//! the hands' own input does not explain. Both are late, and the cursor can
//! be wrong, so the [`Arbiter`] takes the user's hand in two steps and keeps
//! the outcome a named, visible state:
//!
//! - **Model**: the model acts.
//! - **Suspect**: a cursor sample off the model's trail. The hands hold
//!   still: nothing is cut, nothing is answered. A second witness confirms
//!   it; otherwise it is dismissed after `suspect_*`. A false sample costs a
//!   short freeze and nothing on the wire.
//! - **User**: the user's hand is on the machine. What runs is cut once
//!   (`interrupted/user_input`), everything held is let go, what the model
//!   planned before the user's input is stale, and what it sends meanwhile
//!   is held instead of started and cut.
//! - **Returning**: the user has been still for `quiet`. Control goes back
//!   after a fixed countdown (`returning`) the pill shows from full; any
//!   input of the user's in it is User again.
//! - **Paused**: sticky until its reason ends (Resume, the composer giving
//!   the keyboard back, the screen unlocking). Every command is answered
//!   `interrupted/user_input` at once. A takeover that goes on for `long`
//!   becomes one, and says so.
//!
//! Input that was the user working Skydive itself (a global shortcut, a
//! click on its pill or composer) is excused: the takeover it started is
//! undone as if it never was ([`Arbiter::excuse`]).
//!
//! A review (`computer.confirm`) is the one moment the user is asked to
//! watch: evidence freezes its countdown instead of taking over, and the
//! user continues or cancels it. While the model rests (its turn is over)
//! evidence takes nothing away: it only dates what the model planned.
//!
//! The arbiter is pure. It is given evidence, the user's wishes and the
//! clock; the session carries out what follows (`Mode` for the hands and
//! the executor, `Said` for the review and the debug panel).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

/// What a takeover takes away from the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// The pointer: moves, clicks, drags, scrolls, reviews, and the
    /// model's waits (what it waited for is the user's now). Keys and text
    /// go on.
    Pointer,
    /// Everything.
    Input,
}

impl Scope {
    pub fn covers(self, uses: Uses) -> bool {
        match (self, uses) {
            (_, Uses::Nothing) => false,
            (Scope::Pointer, uses) => uses != Uses::Keys,
            (Scope::Input, _) => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Scope::Pointer => "pointer",
            Scope::Input => "input",
        }
    }
}

/// What an action or a command uses of the desktop, as a scope sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uses {
    Pointer,
    Keys,
    /// A sleep or a wait: part of what the model does with the devices.
    Time,
    /// Letting go, drawing, looking closer, ending the turn: never taken
    /// away.
    Nothing,
}

/// Why the model waits to be told to go on. Each reason has its own end,
/// and the model goes on once none is left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pause {
    /// The Pause control (also while the user has control): until Resume.
    pub asked: bool,
    /// A takeover that went on too long: until Resume.
    pub long: bool,
    /// The composer has the keyboard: until it gives it back.
    pub composer: bool,
    /// The screen is locked: until it unlocks.
    pub locked: bool,
}

impl Pause {
    pub fn any(self) -> bool {
        self.asked || self.long || self.composer || self.locked
    }

    /// Resume ends it.
    pub fn resumable(self) -> bool {
        self.asked || self.long
    }
}

/// A reason to pause that the user's side sets and clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Asked,
    Composer,
    Locked,
}

/// Who has the devices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Model,
    Suspect {
        since: Instant,
    },
    User {
        scope: Scope,
        since: Instant,
        /// The user's latest input.
        last: Instant,
    },
    Returning {
        scope: Scope,
        since: Instant,
        last: Instant,
        /// When the countdown began, and when control goes back.
        began: Instant,
        until: Instant,
    },
    Paused(Pause),
}

/// A control as the hands and the executor carry it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The model acts.
    Act,
    /// Hold still: nothing new starts and a glide stops where it is. A
    /// command that arrives waits.
    Freeze,
    /// The devices are the user's. What the scope covers is cut where it
    /// runs and not started; everything held is let go. Paused, nothing
    /// but letting go starts.
    Off { scope: Scope, paused: bool },
}

impl Control {
    pub fn mode(&self) -> Mode {
        match *self {
            Control::Model => Mode::Act,
            Control::Suspect { .. } => Mode::Freeze,
            Control::User { scope, .. } | Control::Returning { scope, .. } => Mode::Off {
                scope,
                paused: false,
            },
            Control::Paused(_) => Mode::Off {
                scope: Scope::Input,
                paused: true,
            },
        }
    }
}

/// The idle notifier, as far as the desktop has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeatWitness {
    /// None (GNOME): a key or a click with a still pointer is not seen.
    #[default]
    None,
    /// Only the moment input starts on an idle seat (`ext-idle-notify` v1).
    Edge,
    /// Also whether input is arriving now (v2).
    Level,
}

/// What this desktop lets the helper see of the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Witnesses {
    /// The stream reports where the pointer is.
    pub cursor: bool,
    pub seat: SeatWitness,
}

impl Witnesses {
    /// The user's input cannot be seen at all: only Pause stops the model.
    pub fn blind(self) -> bool {
        !self.cursor && self.seat == SeatWitness::None
    }
}

/// The figures of the mechanism. `settings.json` may override any of them
/// under the developer key `"takeover"` (milliseconds, points), for tuning.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Cursor travel, in points, away from every place the hands put the
    /// pointer, that is not theirs.
    pub user_move: f64,
    /// A second suspect sample this far from the first confirms: a late
    /// frame repeats one position, a hand moves.
    pub second_sample: f64,
    /// How long a suspicion may freeze the hands: with a seat witness that
    /// tells whether input is arriving, and without one.
    pub suspect_level: Duration,
    pub suspect_plain: Duration,
    /// A suspicion this soon after a dismissed one is a takeover.
    pub repeat: Duration,
    /// No input for this long and the user's control starts to return.
    pub quiet: Duration,
    /// The countdown of returning control, from the end of `quiet`: long
    /// enough to read, and to reach for Pause.
    pub returning: Duration,
    /// How long a command waits for control to return before it is
    /// answered `skipped/stale_context`.
    pub hold: Duration,
    /// A takeover this long becomes a pause.
    pub long: Duration,
    /// A review frozen this long without a choice is cancelled.
    pub review_frozen: Duration,
    /// The self-check: a pointer takeover the seat does not back within
    /// `check_window` is contradicted; `check_count` of them within
    /// `check_span` turn the cursor witness off.
    pub check_window: Duration,
    pub check_count: usize,
    pub check_span: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            user_move: 12.0,
            second_sample: 4.0,
            suspect_level: Duration::from_millis(350),
            suspect_plain: Duration::from_millis(250),
            repeat: Duration::from_secs(1),
            quiet: Duration::from_millis(1000),
            returning: Duration::from_millis(2500),
            hold: Duration::from_secs(4),
            long: Duration::from_secs(20),
            review_frozen: Duration::from_secs(10),
            check_window: Duration::from_secs(1),
            check_count: 3,
            check_span: Duration::from_secs(30),
        }
    }
}

impl Tuning {
    /// The defaults with what `value` (the developer key) overrides.
    pub fn read(value: &Value) -> Self {
        let mut tuning = Self::default();
        let ms = |key: &str, field: &mut Duration| {
            if let Some(ms) = value[key].as_u64() {
                *field = Duration::from_millis(ms);
            }
        };
        ms("suspect_level_ms", &mut tuning.suspect_level);
        ms("suspect_plain_ms", &mut tuning.suspect_plain);
        ms("repeat_ms", &mut tuning.repeat);
        ms("quiet_ms", &mut tuning.quiet);
        ms("returning_ms", &mut tuning.returning);
        ms("hold_ms", &mut tuning.hold);
        ms("long_ms", &mut tuning.long);
        ms("review_frozen_ms", &mut tuning.review_frozen);
        ms("check_window_ms", &mut tuning.check_window);
        ms("check_span_ms", &mut tuning.check_span);
        if let Some(points) = value["user_move_pt"].as_f64() {
            tuning.user_move = points;
        }
        if let Some(points) = value["second_sample_pt"].as_f64() {
            tuning.second_sample = points;
        }
        if let Some(count) = value["check_count"].as_u64() {
            tuning.check_count = count as usize;
        }
        tuning
    }
}

/// How soon after it a Skydive shortcut or a click on Skydive excuses the
/// input that started a takeover: the seat sees the key or the click
/// before the shortcut or the click reaches the helper.
const EXCUSE: Duration = Duration::from_millis(600);

/// What a witness saw of somebody else's hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Evidence {
    /// The stream showed the pointer away from where the model put it (or,
    /// while the user has it, somewhere new). `holding`: the model holds a
    /// mouse button.
    Cursor {
        at: (f64, f64),
        holding: bool,
        seen: Instant,
    },
    /// Input on the seat that the hands' own does not explain.
    Seat { seen: Instant },
}

/// What the user decided about a review, or what happens to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The user's hand came: the countdown stops and waits for a choice.
    Freeze,
    Continue,
    Cancel,
}

/// What the session is to carry out besides the new control.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// A line for the debug panel.
    Note(String),
    /// The review under way.
    Review(Decision),
}

/// What `go` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Went {
    Nothing,
    /// The review under way goes on.
    Review,
    /// The user's control ended at once.
    HandedBack,
    /// A pause the user asked for, or a long takeover, ended.
    Resumed,
}

#[derive(Clone, Copy, Debug)]
struct Watch {
    /// Since when the review waits for the user.
    frozen: Option<Instant>,
    /// It was continued or cancelled: what comes now is no longer about
    /// it.
    decided: bool,
}

pub struct Arbiter {
    tuning: Tuning,
    witnesses: Witnesses,
    control: Control,
    pause: Pause,
    /// The user's latest input, in any state.
    last: Option<Instant>,
    /// The first sample of the suspicion under way.
    suspected: Option<(f64, f64)>,
    dismissed: Option<Instant>,
    /// A pointer takeover the seat has not backed yet, and until when it
    /// may.
    unbacked: Option<Instant>,
    contradicted: VecDeque<Instant>,
    /// The cursor witness disagreed with the seat too often.
    cursor_off: bool,
    review: Option<Watch>,
    said: Vec<Said>,
    /// What a takeover the seat started replaced, and when it saw the
    /// input: undone if that input turns out to be Skydive's own.
    excusable: Option<(Control, Option<Instant>, Instant)>,
}

fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn seconds(duration: Duration) -> String {
    format!("{:.1} s", duration.as_secs_f32())
}

impl Arbiter {
    pub fn new(tuning: Tuning, witnesses: Witnesses) -> Self {
        Self {
            tuning,
            witnesses,
            control: Control::Model,
            pause: Pause::default(),
            last: None,
            suspected: None,
            dismissed: None,
            unbacked: None,
            contradicted: VecDeque::new(),
            cursor_off: false,
            review: None,
            said: Vec::new(),
            excusable: None,
        }
    }

    pub fn control(&self) -> Control {
        self.control
    }

    pub fn tuning(&self) -> &Tuning {
        &self.tuning
    }

    /// What the desktop lets the helper see: known once the hands are up.
    pub fn witnesses(&mut self, witnesses: Witnesses) {
        self.witnesses = witnesses;
    }

    /// The user's latest input: commands planned on a picture captured
    /// before it are stale.
    pub fn last_input(&self) -> Option<Instant> {
        self.last
    }

    /// What happened since the last call, for the session to carry out.
    pub fn said(&mut self) -> Vec<Said> {
        std::mem::take(&mut self.said)
    }

    fn note(&mut self, text: impl Into<String>) {
        self.said.push(Said::Note(text.into()));
    }

    fn input(&mut self, seen: Instant) {
        self.last = Some(self.last.map_or(seen, |last| last.max(seen)));
    }

    fn suspect_max(&self) -> Duration {
        match self.witnesses.seat {
            SeatWitness::Level => self.tuning.suspect_level,
            SeatWitness::None | SeatWitness::Edge => self.tuning.suspect_plain,
        }
    }

    /// When `tick` wants to be called.
    pub fn deadline(&self) -> Option<Instant> {
        let control = match self.control {
            Control::Suspect { since } => Some(since + self.suspect_max()),
            Control::User { since, last, .. } => {
                Some((since + self.tuning.long).min(last + self.tuning.quiet))
            }
            Control::Returning { until, .. } => Some(until),
            Control::Model | Control::Paused(_) => None,
        };
        let review = self
            .review
            .filter(|watch| !watch.decided)
            .and_then(|watch| watch.frozen)
            .map(|frozen| frozen + self.tuning.review_frozen);
        [control, review, self.unbacked].into_iter().flatten().min()
    }

    // ---------------------------------------------------------- evidence

    /// What a witness saw. `working`: the model has work under way; while
    /// it rests the user's input only dates what the model planned before
    /// it, and nothing is taken from anybody.
    pub fn evidence(&mut self, evidence: Evidence, working: bool) {
        match evidence {
            Evidence::Cursor { seen, .. } | Evidence::Seat { seen } if !working => {
                self.input(seen);
                self.rest();
            }
            Evidence::Cursor { at, holding, seen } => self.cursor(at, holding, seen),
            Evidence::Seat { seen } => self.seat(seen),
        }
    }

    /// The model rests: what the user took is theirs anyway, and the model
    /// has it back for when it goes on.
    fn rest(&mut self) {
        if matches!(
            self.control,
            Control::Suspect { .. } | Control::User { .. } | Control::Returning { .. }
        ) {
            self.control = Control::Model;
            self.suspected = None;
            self.unbacked = None;
            self.note("the model rests");
        }
    }

    /// A held drag must never follow the user's hand: a sample off the
    /// trail while the model holds a button is believed at once.
    fn cursor(&mut self, at: (f64, f64), holding: bool, seen: Instant) {
        if self.cursor_off || self.review_waits(seen) {
            return;
        }
        match self.control {
            Control::Model => {
                let again = self
                    .dismissed
                    .is_some_and(|at| seen.saturating_duration_since(at) < self.tuning.repeat);
                if holding {
                    self.take_over(
                        Scope::Pointer,
                        seen,
                        seen,
                        "the pointer moved during a drag",
                    );
                    self.check_backing(seen);
                } else if again {
                    self.take_over(Scope::Pointer, seen, seen, "the pointer moved again");
                    self.check_backing(seen);
                } else {
                    self.control = Control::Suspect { since: seen };
                    self.suspected = Some(at);
                    self.note(format!(
                        "suspect: the stream shows the pointer at {:.0}, {:.0}",
                        at.0, at.1
                    ));
                }
            }
            Control::Suspect { since } => {
                let first = self.suspected.unwrap_or(at);
                if holding {
                    self.take_over(
                        Scope::Pointer,
                        since,
                        seen,
                        "the pointer moved during a drag",
                    );
                    self.check_backing(seen);
                } else if distance(first, at) >= self.tuning.second_sample {
                    self.take_over(Scope::Pointer, since, seen, "the pointer moved on");
                    self.check_backing(seen);
                }
            }
            Control::User { .. } | Control::Returning { .. } => {
                self.still_there(Scope::Pointer, seen)
            }
            Control::Paused(_) => self.input(seen),
        }
    }

    /// A takeover on the cursor's word alone: where the seat can tell
    /// whether input arrives, it should back it soon.
    fn check_backing(&mut self, seen: Instant) {
        if self.witnesses.seat == SeatWitness::Level {
            self.unbacked = Some(seen + self.tuning.check_window);
        }
    }

    fn seat(&mut self, seen: Instant) {
        self.unbacked = None;
        if self.review_waits(seen) {
            return;
        }
        match self.control {
            Control::Model => {
                self.excusable = Some((self.control, self.last, seen));
                self.take_over(Scope::Input, seen, seen, "input on the seat");
            }
            // The suspicion was the pointer; the seat confirms it.
            Control::Suspect { since } => {
                self.take_over(Scope::Pointer, since, seen, "the seat confirms the pointer")
            }
            Control::User { .. } | Control::Returning { .. } => {
                self.excusable = Some((self.control, self.last, seen));
                self.still_there(Scope::Input, seen)
            }
            Control::Paused(_) => {
                self.excusable = Some((self.control, self.last, seen));
                self.input(seen)
            }
        }
    }

    /// The user just worked Skydive itself (a shortcut, its pill, its
    /// composer) at `now`: seat input seen shortly before is that, not the
    /// user taking the desktop back. Undone as if it never came.
    pub fn excuse(&mut self, now: Instant) {
        let Some((control, last, seen)) = self.excusable.take() else {
            return;
        };
        if now.saturating_duration_since(seen) > EXCUSE {
            return;
        }
        // Only what that input did: a pause or a decision since stays.
        self.last = last;
        if matches!(
            self.control,
            Control::User { .. } | Control::Returning { .. }
        ) {
            self.control = control;
        }
        self.note("that input was a Skydive control");
    }

    /// Evidence while a review counts down stops the countdown: the user is
    /// most likely on the way to its card. It dates nothing: what the model
    /// planned after the review goes on if the user continues it. Once the
    /// user has decided, the review closes on their word (the hands glide
    /// back to the approved target): the hand that decided it is not judged.
    fn review_waits(&mut self, seen: Instant) -> bool {
        if self.control != Control::Model {
            return false;
        }
        let Some(watch) = self.review.as_mut() else {
            return false;
        };
        if watch.decided {
            return true;
        }
        let first = watch.frozen.is_none();
        watch.frozen.get_or_insert(seen);
        if first {
            self.said.push(Said::Review(Decision::Freeze));
            self.note("review: waiting for you");
        }
        true
    }

    fn take_over(&mut self, scope: Scope, since: Instant, seen: Instant, why: &str) {
        // Without a seat witness a key or a click of the user's is not
        // seen: what was seen of them takes everything.
        let scope = if self.witnesses.seat == SeatWitness::None {
            Scope::Input
        } else {
            scope
        };
        self.suspected = None;
        self.input(seen);
        self.control = Control::User {
            scope,
            since,
            last: seen,
        };
        self.note(format!("takeover ({}): {why}", scope.name()));
    }

    fn still_there(&mut self, scope: Scope, seen: Instant) {
        self.input(seen);
        if let Control::User {
            scope: was, since, ..
        }
        | Control::Returning {
            scope: was, since, ..
        } = self.control
        {
            self.control = Control::User {
                scope: scope.max(was),
                since,
                last: self.last.unwrap_or(seen),
            };
        }
    }

    // ------------------------------------------------------------ clock

    /// A deadline passed. `working` as for `evidence`.
    pub fn tick(&mut self, now: Instant, working: bool) {
        if !working {
            self.rest();
        }
        if self.unbacked.is_some_and(|until| until <= now) {
            self.unbacked = None;
            self.contradicted.push_back(now);
            while self
                .contradicted
                .front()
                .is_some_and(|at| now.saturating_duration_since(*at) > self.tuning.check_span)
            {
                self.contradicted.pop_front();
            }
            self.note("the desktop saw no input of yours with that pointer");
            if self.contradicted.len() >= self.tuning.check_count && !self.cursor_off {
                self.cursor_off = true;
                self.note("pointer watch off: it disagrees with the desktop's input report");
            }
        }
        if let Some(watch) = &mut self.review
            && !watch.decided
            && watch
                .frozen
                .is_some_and(|frozen| frozen + self.tuning.review_frozen <= now)
        {
            watch.decided = true;
            self.said.push(Said::Review(Decision::Cancel));
            self.note("review: no choice made, cancelled");
        }
        // A late tick may owe more than one step.
        for _ in 0..3 {
            match self.control {
                Control::Suspect { since } if since + self.suspect_max() <= now => {
                    self.control = Control::Model;
                    self.suspected = None;
                    self.dismissed = Some(now);
                    self.note("dismissed: nothing else showed the user");
                }
                Control::User { since, .. } if since + self.tuning.long <= now => {
                    self.pause.long = true;
                    self.control = Control::Paused(self.pause);
                    self.note(format!(
                        "paused: you kept control for {}",
                        seconds(self.tuning.long)
                    ));
                }
                Control::User { scope, since, last } if last + self.tuning.quiet <= now => {
                    let began = last + self.tuning.quiet;
                    self.control = Control::Returning {
                        scope,
                        since,
                        last,
                        began,
                        until: began + self.tuning.returning,
                    };
                }
                Control::Returning { since, until, .. } if until <= now => {
                    self.control = Control::Model;
                    self.note(format!(
                        "control returned after {}",
                        seconds(until.duration_since(since))
                    ));
                }
                _ => break,
            }
        }
    }

    // ------------------------------------------------------ the user's say

    /// Pause for a reason, or let that reason go.
    pub fn pause(&mut self, why: Why, on: bool) {
        match why {
            Why::Asked => self.pause.asked = on,
            Why::Composer => self.pause.composer = on,
            Why::Locked => self.pause.locked = on,
        }
        self.settle_pause();
    }

    fn settle_pause(&mut self) {
        let paused = matches!(self.control, Control::Paused(_));
        if self.pause.any() {
            if !paused {
                if self.review.is_some_and(|watch| !watch.decided) {
                    self.cancel_review();
                }
                self.suspected = None;
                self.note("paused");
            }
            self.control = Control::Paused(self.pause);
        } else if paused {
            self.control = Control::Model;
            self.note("resumed");
        }
    }

    /// Continue: the review under way goes on, the user's control ends at
    /// once, or a pause the user asked for ends.
    pub fn go(&mut self) -> Went {
        if let Some(watch) = &mut self.review
            && !watch.decided
        {
            watch.decided = true;
            self.said.push(Said::Review(Decision::Continue));
            self.note("review: continued");
            return Went::Review;
        }
        match self.control {
            Control::User { .. } | Control::Returning { .. } => {
                self.control = Control::Model;
                self.note("control handed back");
                Went::HandedBack
            }
            Control::Paused(pause) if pause.resumable() => {
                self.pause.asked = false;
                self.pause.long = false;
                self.settle_pause();
                Went::Resumed
            }
            _ => Went::Nothing,
        }
    }

    // ------------------------------------------------------------ review

    pub fn review_began(&mut self) {
        self.review = Some(Watch {
            frozen: None,
            decided: false,
        });
    }

    pub fn review_ended(&mut self) {
        self.review = None;
    }

    pub fn cancel_review(&mut self) {
        if let Some(watch) = &mut self.review
            && !watch.decided
        {
            watch.decided = true;
            self.said.push(Said::Review(Decision::Cancel));
            self.note("review: cancelled");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: Witnesses = Witnesses {
        cursor: true,
        seat: SeatWitness::Level,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn fresh(witnesses: Witnesses) -> (Arbiter, Instant) {
        (Arbiter::new(Tuning::default(), witnesses), Instant::now())
    }

    fn reviews(said: &[Said]) -> Vec<Decision> {
        said.iter()
            .filter_map(|said| match said {
                Said::Review(decision) => Some(*decision),
                Said::Note(_) => None,
            })
            .collect()
    }

    /// The review under way waits for the user.
    fn review_frozen(arbiter: &Arbiter) -> bool {
        arbiter
            .review
            .is_some_and(|watch| watch.frozen.is_some() && !watch.decided)
    }

    #[test]
    fn a_lone_late_sample_is_dismissed_and_costs_only_a_freeze() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(
            Evidence::Cursor {
                at: (700.0, 500.0),
                holding: false,
                seen: t,
            },
            true,
        );
        assert_eq!(arbiter.control(), Control::Suspect { since: t });
        assert_eq!(arbiter.control().mode(), Mode::Freeze);
        // The same stale position again confirms nothing.
        arbiter.evidence(
            Evidence::Cursor {
                at: (701.0, 500.0),
                holding: false,
                seen: t + ms(20),
            },
            true,
        );
        assert_eq!(arbiter.deadline(), Some(t + ms(350)));
        arbiter.tick(t + ms(349), true);
        assert!(matches!(arbiter.control(), Control::Suspect { .. }));
        arbiter.tick(t + ms(350), true);
        assert_eq!(arbiter.control(), Control::Model);
        // A dismissed sample is no input of the user's.
        assert_eq!(arbiter.last_input(), None);
        // A second suspicion within a second is believed.
        arbiter.evidence(
            Evidence::Cursor {
                at: (300.0, 200.0),
                holding: false,
                seen: t + ms(900),
            },
            true,
        );
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Pointer,
                ..
            }
        ));
    }

    #[test]
    fn a_hand_that_moves_on_is_a_pointer_takeover() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(
            Evidence::Cursor {
                at: (700.0, 500.0),
                holding: false,
                seen: t,
            },
            true,
        );
        arbiter.evidence(
            Evidence::Cursor {
                at: (706.0, 503.0),
                holding: false,
                seen: t + ms(16),
            },
            true,
        );
        assert_eq!(
            arbiter.control(),
            Control::User {
                scope: Scope::Pointer,
                since: t,
                last: t + ms(16)
            }
        );
        assert_eq!(
            arbiter.control().mode(),
            Mode::Off {
                scope: Scope::Pointer,
                paused: false
            }
        );
        assert_eq!(arbiter.last_input(), Some(t + ms(16)));
        // A key raises it to everything, never back.
        arbiter.evidence(Evidence::Seat { seen: t + ms(40) }, true);
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Input,
                ..
            }
        ));
        arbiter.evidence(
            Evidence::Cursor {
                at: (720.0, 510.0),
                holding: false,
                seen: t + ms(60),
            },
            true,
        );
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Input,
                ..
            }
        ));
    }

    #[test]
    fn the_seat_is_believed_at_once_and_a_held_drag_never_follows_the_hand() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Input,
                ..
            }
        ));
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(
            Evidence::Cursor {
                at: (10.0, 10.0),
                holding: true,
                seen: t,
            },
            true,
        );
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Pointer,
                ..
            }
        ));
        // A suspicion the seat confirms.
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(
            Evidence::Cursor {
                at: (10.0, 10.0),
                holding: false,
                seen: t,
            },
            true,
        );
        arbiter.evidence(Evidence::Seat { seen: t + ms(100) }, true);
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Pointer,
                since,
                ..
            } if since == t
        ));
        // More input on the seat takes everything.
        arbiter.evidence(Evidence::Seat { seen: t + ms(200) }, true);
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Input,
                ..
            }
        ));
    }

    #[test]
    fn without_a_seat_witness_a_pointer_takeover_takes_everything() {
        let (mut arbiter, t) = fresh(Witnesses {
            cursor: true,
            seat: SeatWitness::None,
        });
        arbiter.evidence(
            Evidence::Cursor {
                at: (10.0, 10.0),
                holding: false,
                seen: t,
            },
            true,
        );
        assert_eq!(arbiter.deadline(), Some(t + ms(250)));
        arbiter.evidence(
            Evidence::Cursor {
                at: (30.0, 10.0),
                holding: false,
                seen: t + ms(16),
            },
            true,
        );
        assert!(matches!(
            arbiter.control(),
            Control::User {
                scope: Scope::Input,
                ..
            }
        ));
        assert!(
            Witnesses {
                cursor: false,
                seat: SeatWitness::None
            }
            .blind()
        );
    }

    #[test]
    fn control_returns_after_a_second_of_quiet_and_a_countdown_read_from_full() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        arbiter.evidence(Evidence::Seat { seen: t + ms(2000) }, true);
        // A pause shorter than the quiet period changes nothing the pill
        // shows: the user still has control.
        arbiter.tick(t + ms(2900), true);
        assert!(matches!(arbiter.control(), Control::User { .. }));
        assert_eq!(arbiter.deadline(), Some(t + ms(3000)));
        arbiter.tick(t + ms(3000), true);
        let Control::Returning { began, until, .. } = arbiter.control() else {
            panic!("{:?}", arbiter.control())
        };
        // The countdown starts full where returning starts, however long
        // the user worked.
        assert_eq!((began, until), (t + ms(3000), t + ms(5500)));
        // The hand again: the user has it again.
        arbiter.evidence(
            Evidence::Cursor {
                at: (5.0, 5.0),
                holding: false,
                seen: t + ms(3500),
            },
            true,
        );
        assert!(matches!(arbiter.control(), Control::User { .. }));
        arbiter.tick(t + ms(4500), true);
        let Control::Returning { began, until, .. } = arbiter.control() else {
            panic!("{:?}", arbiter.control())
        };
        assert_eq!(until - began, Tuning::default().returning);
        arbiter.tick(t + ms(6999), true);
        assert!(matches!(arbiter.control(), Control::Returning { .. }));
        arbiter.tick(t + ms(7000), true);
        assert_eq!(arbiter.control(), Control::Model);
        assert_eq!(arbiter.last_input(), Some(t + ms(3500)));
    }

    #[test]
    fn a_skydive_shortcut_or_click_is_not_a_takeover() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        assert!(matches!(arbiter.control(), Control::User { .. }));
        // The shortcut reaches the helper a moment after the seat saw it.
        arbiter.excuse(t + ms(80));
        assert_eq!(arbiter.control(), Control::Model);
        assert_eq!(arbiter.last_input(), None);
        // Input long before a shortcut was the user's.
        arbiter.evidence(Evidence::Seat { seen: t + ms(1000) }, true);
        arbiter.excuse(t + ms(2000));
        assert!(matches!(arbiter.control(), Control::User { .. }));
        // While paused, the shortcut that resumes does not date the plans.
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.pause(Why::Asked, true);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        arbiter.excuse(t + ms(50));
        assert_eq!(arbiter.last_input(), None);
        assert_eq!(arbiter.go(), Went::Resumed);
    }

    #[test]
    fn a_takeover_that_goes_on_becomes_a_pause_that_resume_ends() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        let mut now = t;
        while now < t + Duration::from_secs(20) {
            now += ms(100);
            arbiter.evidence(Evidence::Seat { seen: now }, true);
            arbiter.tick(now, true);
        }
        assert_eq!(
            arbiter.control(),
            Control::Paused(Pause {
                long: true,
                ..Pause::default()
            })
        );
        assert_eq!(
            arbiter.control().mode(),
            Mode::Off {
                scope: Scope::Input,
                paused: true
            }
        );
        // Input while paused only moves the last input on.
        arbiter.evidence(Evidence::Seat { seen: now + ms(50) }, true);
        assert!(matches!(arbiter.control(), Control::Paused(_)));
        assert_eq!(arbiter.go(), Went::Resumed);
        assert_eq!(arbiter.control(), Control::Model);
        assert_eq!(arbiter.last_input(), Some(now + ms(50)));
    }

    #[test]
    fn pause_reasons_end_on_their_own_terms() {
        let (mut arbiter, _) = fresh(LEVEL);
        arbiter.pause(Why::Composer, true);
        arbiter.pause(Why::Asked, true);
        arbiter.pause(Why::Composer, false);
        assert_eq!(
            arbiter.control(),
            Control::Paused(Pause {
                asked: true,
                ..Pause::default()
            })
        );
        arbiter.pause(Why::Locked, true);
        assert_eq!(arbiter.go(), Went::Resumed);
        // Still locked.
        assert!(matches!(arbiter.control(), Control::Paused(pause) if pause.locked));
        assert_eq!(arbiter.go(), Went::Nothing);
        arbiter.pause(Why::Locked, false);
        assert_eq!(arbiter.control(), Control::Model);
        // Pause while the user has control turns it into a pause.
        let t = Instant::now();
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        arbiter.pause(Why::Asked, true);
        assert!(matches!(arbiter.control(), Control::Paused(pause) if pause.asked));
        // Continue hands back at once.
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, true);
        assert_eq!(arbiter.go(), Went::HandedBack);
        assert_eq!(arbiter.control(), Control::Model);
    }

    #[test]
    fn a_review_waits_for_the_user_instead_of_being_taken_over() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.review_began();
        arbiter.evidence(
            Evidence::Cursor {
                at: (900.0, 20.0),
                holding: false,
                seen: t,
            },
            true,
        );
        arbiter.evidence(Evidence::Seat { seen: t + ms(10) }, true);
        assert_eq!(arbiter.control(), Control::Model);
        assert!(review_frozen(&arbiter));
        assert_eq!(reviews(&arbiter.said()), [Decision::Freeze]);
        // The user on the way to the card dates none of the model's plans.
        assert_eq!(arbiter.last_input(), None);
        assert_eq!(arbiter.deadline(), Some(t + Duration::from_secs(10)));
        assert_eq!(arbiter.go(), Went::Review);
        assert_eq!(reviews(&arbiter.said()), [Decision::Continue]);
        assert!(!review_frozen(&arbiter));
        // Decided: the frozen limit, a second press and the hand that
        // pressed change nothing while the hands glide back.
        arbiter.tick(t + Duration::from_secs(10), true);
        assert_eq!(arbiter.go(), Went::Nothing);
        arbiter.evidence(
            Evidence::Cursor {
                at: (100.0, 600.0),
                holding: false,
                seen: t + Duration::from_secs(10),
            },
            true,
        );
        assert_eq!(arbiter.control(), Control::Model);
        assert!(reviews(&arbiter.said()).is_empty());
        arbiter.review_ended();
        // Left frozen, it is cancelled.
        arbiter.review_began();
        arbiter.evidence(
            Evidence::Cursor {
                at: (900.0, 20.0),
                holding: false,
                seen: t,
            },
            true,
        );
        arbiter.tick(t + Duration::from_secs(10), true);
        assert_eq!(
            reviews(&arbiter.said()),
            [Decision::Freeze, Decision::Cancel]
        );
        arbiter.tick(t + Duration::from_secs(11), true);
        assert!(reviews(&arbiter.said()).is_empty());
        arbiter.review_ended();
        // Pause cancels it.
        arbiter.review_began();
        arbiter.pause(Why::Asked, true);
        assert_eq!(reviews(&arbiter.said()), [Decision::Cancel]);
    }

    #[test]
    fn a_cursor_the_seat_keeps_contradicting_is_switched_off() {
        let (mut arbiter, t) = fresh(LEVEL);
        let mut now = t;
        for _ in 0..3 {
            arbiter.evidence(
                Evidence::Cursor {
                    at: (100.0, 100.0),
                    holding: false,
                    seen: now,
                },
                true,
            );
            arbiter.evidence(
                Evidence::Cursor {
                    at: (140.0, 100.0),
                    holding: false,
                    seen: now + ms(16),
                },
                true,
            );
            assert!(matches!(arbiter.control(), Control::User { .. }));
            now += ms(1100);
            arbiter.tick(now, true);
            arbiter.go();
            now += ms(2000);
        }
        assert!(
            arbiter.said().iter().any(
                |said| matches!(said, Said::Note(text) if text.starts_with("pointer watch off"))
            )
        );
        arbiter.evidence(
            Evidence::Cursor {
                at: (500.0, 500.0),
                holding: false,
                seen: now,
            },
            true,
        );
        assert_eq!(arbiter.control(), Control::Model);
        // A takeover the seat backs is not contradicted.
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(
            Evidence::Cursor {
                at: (100.0, 100.0),
                holding: false,
                seen: t,
            },
            true,
        );
        arbiter.evidence(
            Evidence::Cursor {
                at: (140.0, 100.0),
                holding: false,
                seen: t + ms(16),
            },
            true,
        );
        arbiter.evidence(Evidence::Seat { seen: t + ms(200) }, true);
        assert_ne!(arbiter.deadline(), Some(t + ms(1016)));
    }

    #[test]
    fn contradictions_far_apart_leave_the_cursor_on() {
        // Three unbacked pointer takeovers, but not within 30 s: the
        // witness stays on, and a fourth hand is still seen.
        let (mut arbiter, t) = fresh(LEVEL);
        let mut now = t;
        for _ in 0..3 {
            for (x, after) in [(100.0, 0), (140.0, 16)] {
                arbiter.evidence(
                    Evidence::Cursor {
                        at: (x, 100.0),
                        holding: false,
                        seen: now + ms(after),
                    },
                    true,
                );
            }
            now += ms(1100);
            arbiter.tick(now, true);
            arbiter.go();
            now += Duration::from_secs(15);
        }
        assert!(
            !arbiter.said().iter().any(
                |said| matches!(said, Said::Note(text) if text.starts_with("pointer watch off"))
            )
        );
        arbiter.evidence(
            Evidence::Cursor {
                at: (500.0, 500.0),
                holding: false,
                seen: now,
            },
            true,
        );
        assert!(matches!(arbiter.control(), Control::Suspect { .. }));
    }

    #[test]
    fn scopes_cover_what_they_take_away() {
        assert!(Scope::Pointer.covers(Uses::Pointer));
        assert!(!Scope::Pointer.covers(Uses::Keys));
        assert!(Scope::Pointer.covers(Uses::Time));
        assert!(Scope::Input.covers(Uses::Keys) && Scope::Input.covers(Uses::Time));
        assert!(!Scope::Input.covers(Uses::Nothing));
    }

    #[test]
    fn the_figures_can_be_tuned() {
        let tuning = Tuning::read(&serde_json::json!({"hold_ms": 1500, "second_sample_pt": 6}));
        assert_eq!(tuning.hold, ms(1500));
        assert_eq!(tuning.second_sample, 6.0);
        assert_eq!(tuning.quiet, Tuning::default().quiet);
    }

    #[test]
    fn while_the_model_rests_input_only_dates_its_plans() {
        let (mut arbiter, t) = fresh(LEVEL);
        arbiter.evidence(Evidence::Seat { seen: t }, false);
        assert_eq!(arbiter.control(), Control::Model);
        assert_eq!(arbiter.last_input(), Some(t));
        // Taken while it worked, given back when it rests.
        arbiter.evidence(Evidence::Seat { seen: t + ms(10) }, true);
        assert!(matches!(arbiter.control(), Control::User { .. }));
        arbiter.tick(t + Duration::from_secs(30), false);
        assert_eq!(arbiter.control(), Control::Model);
    }
}
