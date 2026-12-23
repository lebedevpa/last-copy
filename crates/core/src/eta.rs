//! Time left, from the speed measured over the last half minute. Never from a guess.
use std::collections::VecDeque;

const WINDOW: f64 = 30.0;
const WARM_UP: f64 = 3.0;

#[derive(Default)]
pub struct Eta {
    samples: VecDeque<(f64, u64)>,
}

impl Eta {
    pub fn new() -> Self {
        Self::default()
    }

    /// `at` is seconds on any steady clock, `done` is bytes finished so far.
    pub fn update(&mut self, at: f64, done: u64) {
        if let Some(&(t, d)) = self.samples.back() {
            if at < t || done < d {
                self.samples.clear(); // a new phase started
            }
        }
        self.samples.push_back((at, done));
        while self.samples.len() > 2 && at - self.samples[1].0 >= WINDOW {
            self.samples.pop_front();
        }
    }

    /// Bytes per second over the window, once there is enough to measure.
    pub fn speed(&self) -> Option<f64> {
        let (&(t0, d0), &(t1, d1)) = (self.samples.front()?, self.samples.back()?);
        if t1 - t0 < WARM_UP || d1 <= d0 {
            return None;
        }
        Some((d1 - d0) as f64 / (t1 - t0))
    }

    /// Seconds left until `total` bytes are done. `None` while there is nothing to measure.
    pub fn remaining(&self, total: u64) -> Option<f64> {
        let done = self.samples.back()?.1;
        if done >= total {
            return Some(0.0);
        }
        Some((total - done) as f64 / self.speed()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_until_measured() {
        let mut e = Eta::new();
        assert_eq!(e.remaining(1000), None);
        e.update(0.0, 0);
        e.update(1.0, 100);
        assert_eq!(e.remaining(1000), None, "one second is not a measurement");
    }

    #[test]
    fn follows_the_live_speed() {
        let mut e = Eta::new();
        for s in 0..=10 {
            e.update(s as f64, s * 100);
        }
        assert_eq!(e.remaining(2000).unwrap().round(), 10.0);
        for s in 11..=60 {
            e.update(s as f64, 1000 + (s - 10) * 10); // the disk slowed down tenfold
        }
        let left = e.remaining(2000).unwrap();
        assert!((left - 50.0).abs() < 1.0, "old fast minutes must not flatter the estimate: {left}");
    }

    #[test]
    fn stalled_disk_gives_no_number() {
        let mut e = Eta::new();
        for s in 0..=40 {
            e.update(s as f64, 500);
        }
        assert_eq!(e.remaining(1000), None);
    }
}
