//! When may a file's stamp be believed?
//!
//! A stamp (place on the disk, size, both times) tells "the same file as before" from "changed since" only when
//! every later change is sure to move one of the two times. Two things can break that:
//!
//! - Coarse steps. A disk keeps file times in steps: a few milliseconds on older Linux kernels, a second on HFS+,
//!   two seconds on FAT. A change that lands in the same step as the time the stamp already shows moves nothing.
//!   So a stamp is believed only once both of its times are older than the longest step ([`SETTLE`]), or still lie
//!   safely ahead of the clock ([`rests`]). Whoever needs a fresher stamp waits first ([`settle`]) and does not get
//!   a yes when the wait runs out.
//! - A clock that goes back. Then later changes get earlier times and may land in the step of an old stamp. The
//!   wall clock is compared with the clock that only counts forward ([`Clock`]); once it has fallen behind, no
//!   stamp of this run is believed.
use crate::walk::Stamp;
use crate::Error;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a file must have been left alone before its stamp is believed: longer than the longest step of file
/// times we know of (two seconds on FAT).
pub const SETTLE: Duration = Duration::from_secs(3);
const NEAR: i128 = SETTLE.as_nanos() as i128;
/// How far the wall clock may fall behind before stamps are no longer believed. It has to stay below SETTLE minus
/// the longest step, which is one second: within that, a later change still lands in a later step.
const BACK: i128 = 750_000_000;
/// The longest one wait. A time within SETTLE on either side of now needs at most twice SETTLE.
const LIMIT: Duration = Duration::from_millis(2 * 3000 + 200);

thread_local! {
    static SHIFT: Cell<i128> = const { Cell::new(0) };
}

/// Tests only: from now on this thread reads the wall clock shifted by `ns` nanoseconds (negative: set back).
/// The files and the clock of the system are untouched.
#[doc(hidden)]
pub fn shift_wall_for_tests(ns: i128) {
    SHIFT.with(|s| s.set(ns));
}

fn wall_ns() -> i128 {
    let now = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    now + SHIFT.with(|s| s.get())
}

/// Watches the wall clock against the clock that only counts forward, from the start of a run to its last look.
pub struct Clock {
    start: Instant,
    /// The furthest the wall clock was seen ahead of the forward clock. A jump ahead and back again shows against it.
    peak: Cell<i128>,
    back: Cell<bool>,
}

impl Clock {
    pub fn start() -> Clock {
        let c = Clock { start: Instant::now(), peak: Cell::new(i128::MIN), back: Cell::new(false) };
        c.look();
        c
    }

    /// Reads the wall clock (nanoseconds since 1970) and notes whether it has fallen behind.
    pub fn look(&self) -> i128 {
        // The two clocks cannot be read at one instant. The forward clock is read on both sides of the wall clock,
        // and the tightest of a few tries is taken: what the system did in between stays out of the judgement.
        let mut best: Option<(Duration, Duration, i128)> = None;
        for _ in 0..5 {
            let a = self.start.elapsed();
            let wall = wall_ns();
            let b = self.start.elapsed();
            if best.is_none_or(|(x, y, _)| b - a < y - x) {
                best = Some((a, b, wall));
            }
            if b - a < Duration::from_millis(1) {
                break;
            }
        }
        let (a, b, wall) = best.unwrap();
        self.note(wall - b.as_nanos() as i128, wall - a.as_nanos() as i128);
        wall
    }

    /// `low..=high`: how far the wall clock is ahead of the forward clock, as closely as it could be read.
    fn note(&self, low: i128, high: i128) {
        if self.peak.get() != i128::MIN && high < self.peak.get() - BACK {
            self.back.set(true);
        }
        self.peak.set(self.peak.get().max(low));
    }

    /// The wall clock has fallen behind at some point of this run. It stays true.
    pub fn went_back(&self) -> bool {
        self.look();
        self.back.get()
    }
}

/// May this stamp, looked at when the clock showed `seen`, be believed until the clock shows `now`?
/// Each of its two times must have been older than SETTLE at `seen`, or lie more than SETTLE ahead of `now`:
/// then no change made between `seen` and `now` can have landed in the step of that time.
pub fn rests(s: &Stamp, seen: i128, now: i128) -> bool {
    [s.mtime_ns, s.ctime_ns].iter().all(|&t| t <= seen - NEAR || t > now + NEAR)
}

/// Waits until the times given are old enough to be believed, and returns what the clock shows then.
/// Only times within SETTLE of now, on either side, are waited for, so the wait is at most twice SETTLE; nothing is
/// waited for when no time is that near. The wait also ends at its limit when the clock does not get there (it was
/// set back meanwhile): the stamps concerned then fail [`rests`] with the time returned here.
pub fn settle(clock: &Clock, times: impl Iterator<Item = i128>, cancel: &AtomicBool, waiting: &mut dyn FnMut()) -> Result<i128, Error> {
    let seen = clock.look();
    let Some(newest) = times.filter(|t| (seen - t).abs() < NEAR || *t == seen + NEAR).max() else {
        return Ok(seen);
    };
    let limit = Instant::now() + LIMIT;
    loop {
        let now = clock.look();
        if now >= newest + NEAR || Instant::now() >= limit {
            return Ok(now);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        waiting();
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: i128 = 1_000_000_000;

    fn clock() -> Clock {
        Clock { start: Instant::now(), peak: Cell::new(i128::MIN), back: Cell::new(false) }
    }

    #[test]
    fn a_small_correction_of_the_clock_is_no_alarm() {
        let c = clock();
        for off in [0, S / 4, -S / 4, S / 2, -S / 5, 0] {
            c.note(off, off);
        }
        assert!(!c.back.get());
    }

    #[test]
    fn a_laptop_that_slept_is_no_alarm() {
        // while it sleeps the forward clock stands still and the wall clock goes on: a jump ahead
        let c = clock();
        c.note(0, 0);
        c.note(8 * 3600 * S, 8 * 3600 * S);
        c.note(8 * 3600 * S - S / 2, 8 * 3600 * S - S / 2); // and a small correction after waking up
        assert!(!c.back.get());
    }

    #[test]
    fn a_clock_set_back_is_seen_and_stays_seen() {
        let c = clock();
        c.note(0, 0);
        c.note(-6 * S, -6 * S);
        assert!(c.back.get());
        c.note(0, 0);
        assert!(c.back.get());
    }

    #[test]
    fn a_jump_ahead_and_back_does_not_hide() {
        let c = clock();
        c.note(0, 0);
        c.note(3600 * S, 3600 * S);
        c.note(3600 * S - S, 3600 * S - S); // one second back from where it had been
        assert!(c.back.get());
    }

    #[test]
    fn a_slow_reading_of_the_two_clocks_is_no_alarm() {
        // the system held us for two seconds between the two readings: the range is wide, the clock did not move
        let c = clock();
        c.note(0, 0);
        c.note(-2 * S, 0);
        c.note(0, 0);
        assert!(!c.back.get());
    }

    #[test]
    fn what_rests() {
        let at = |m: i128, c: i128| Stamp { dev: 1, ino: 1, size: 1, mtime_ns: m, ctime_ns: c };
        let now = 1000 * S;
        assert!(rests(&at(now - 3 * S, now - 10 * S), now, now + 3600 * S));
        assert!(!rests(&at(now - 3 * S + 1, now - 10 * S), now, now));
        assert!(!rests(&at(now - 10 * S, now - 2 * S), now, now));
        // a date ahead of the clock is believed until the clock comes near it
        assert!(rests(&at(now + 100 * S, now - 10 * S), now, now + 96 * S));
        assert!(!rests(&at(now + 100 * S, now - 10 * S), now, now + 97 * S));
    }
}
