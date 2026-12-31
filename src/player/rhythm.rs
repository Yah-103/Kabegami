//! The rhythm of the screens.
//!
//! The compositor of Windows takes new pictures at fixed moments, for example
//! sixty times per second. A picture that comes right before such a moment is
//! seen one refresh earlier than one that comes right after it, and nobody is
//! exact enough to hit the right side every time. Close to that border some
//! pictures stay too long, and others are never seen. So we stay away from it.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// The clock counts all times in 100 ns, like a pack.
pub const SECOND: i64 = 10_000_000;
pub const MILLISECOND: i64 = SECOND / 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rhythm {
    /// One of the moments at which the compositor takes new pictures.
    pub tick: i64,
    /// From one of them to the next.
    pub period: i64,
}

impl Rhythm {
    /// For a computer that does not tell: the rhythm in which `time` is the best
    /// moment of all.
    pub fn that_suits(time: i64, period: i64) -> Self {
        Self { tick: time - period / 4, period }
    }

    /// Numbers the time between two ticks. If two pictures come in the same
    /// refresh, only the second one is ever seen.
    pub fn refresh_of(&self, time: i64) -> i64 {
        (time - self.tick).div_euclid(self.period)
    }

    /// The best moment in the refresh that `time` belongs to: early, because we
    /// can be late but never too early, and the card may still be painting.
    pub fn moment_for(&self, time: i64) -> i64 {
        self.tick + self.refresh_of(time) * self.period + self.period / 4
    }

    /// The first moment from `time` on that is not close to a tick.
    pub fn next_moment(&self, time: i64) -> i64 {
        time.max(self.moment_for(time + self.period / 8))
    }

    /// Pulls `time` away from the ticks, but by no more than `most`. The best
    /// place is the middle of a half refresh, because many films need two and a
    /// half refreshes for each picture.
    pub fn pull(&self, time: i64, most: i64) -> i64 {
        let first = self.moment_for(time);
        let middle = if time < first + self.period / 4 { first } else { first + self.period / 2 };
        time + (middle - time).clamp(-most, most)
    }

    /// Goes on with what Windows has just said. But some drivers are wrong about a
    /// tick once in a while, so no word of theirs may move the ticks very far.
    pub fn follow(&self, newer: Rhythm) -> Rhythm {
        let Rhythm { tick, period } = newer;
        if tick.abs_diff(self.tick) > SECOND as u64 {
            return newer;
        }
        let expected = self.tick + (tick - self.tick + period / 2).div_euclid(period) * period;
        let most = period / 16;
        Self { tick: expected + (tick - expected).clamp(-most, most), period }
    }

    /// True if this rhythm counts for a screen with the period `expected`. Either
    /// the screen refreshes at every tick, or at every second one, or every third.
    /// Or the compositor is slower, and then the screen has to wait for it.
    fn fits(&self, expected: i64) -> bool {
        /// Windows says 59 Hz when it means 59.94.
        const TOLERANCE: i64 = 40;
        let ticks = (expected + self.period / 2) / self.period;
        self.period > expected || (ticks * self.period - expected).abs() <= expected / TOLERANCE
    }
}

/// Counts the time since it was made, with the same counter as the compositor.
pub struct Stopwatch {
    start: i64,
    frequency: f64,
}

impl Stopwatch {
    pub fn new() -> Self {
        let mut frequency = 0;
        // Windows promises that these two calls always work.
        let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
        Self { start: counter(), frequency: frequency.max(1) as f64 }
    }

    pub fn now(&self) -> i64 {
        self.time_of(counter())
    }

    fn time_of(&self, counter: i64) -> i64 {
        self.length_of(counter.wrapping_sub(self.start))
    }

    fn length_of(&self, count: i64) -> i64 {
        (count as f64 * SECOND as f64 / self.frequency) as i64
    }

    /// Asks the compositor for its rhythm, which takes about a microsecond. Our
    /// screens should have the period `expected`. But the compositor follows the
    /// fastest screen of all, or the main one in older versions of Windows. So
    /// this may be the rhythm of another screen, and not every one of them helps.
    pub fn rhythm(&self, expected: i64) -> Option<Rhythm> {
        let mut info = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        // If this fails, everything stays 0.
        let _ = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) };
        let tick = self.time_of(info.qpcVBlank as i64);
        let period = self.length_of(info.qpcRefreshPeriod as i64);
        let is_sane = (MILLISECOND..SECOND / 20).contains(&period) && tick.abs_diff(self.now()) < SECOND as u64;
        Some(Rhythm { tick, period }).filter(|rhythm| is_sane && rhythm.fits(expected))
    }
}

fn counter() -> i64 {
    let mut counter = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    counter
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 62.5 refreshes per second, because that is easy to divide.
    const RHYTHM: Rhythm = Rhythm { tick: 123_456, period: 160_000 };

    #[test]
    fn a_moment_lies_in_its_refresh_and_not_at_the_border() {
        for time in (-500_000..500_000).step_by(1777) {
            let moment = RHYTHM.moment_for(time);
            assert_eq!(RHYTHM.refresh_of(moment - 40_000), RHYTHM.refresh_of(time));
            assert_eq!(RHYTHM.refresh_of(moment + 119_999), RHYTHM.refresh_of(time));
        }
    }

    #[test]
    fn a_time_is_pulled_away_from_the_ticks() {
        let Rhythm { tick, period } = RHYTHM;
        let half = period / 2;
        for time in (tick - 500_000..tick + 500_000).step_by(1777) {
            assert_eq!((RHYTHM.pull(time, half) - tick).rem_euclid(half), half / 2);
            assert!((RHYTHM.pull(time, 100) - time).abs() <= 100);
        }
        // Later in the first quarter of a refresh, earlier in the second.
        assert_eq!(RHYTHM.pull(tick + 5000, 100), tick + 5100);
        assert_eq!(RHYTHM.pull(tick + half - 5000, 100), tick + half - 5100);
    }

    #[test]
    fn a_rhythm_that_suits_changes_nothing() {
        for time in [-300_000, 0, 1, 777, 5_000_000] {
            let rhythm = Rhythm::that_suits(time, 166_666);
            assert_eq!((rhythm.moment_for(time), rhythm.pull(time, 9000)), (time, time));
        }
    }

    #[test]
    fn a_wrong_tick_hardly_moves_the_others() {
        let after = |ticks, error| Rhythm { tick: RHYTHM.tick + ticks * RHYTHM.period + error, ..RHYTHM };
        assert_eq!(RHYTHM.follow(after(3, 900)), after(3, 900));
        assert_eq!(RHYTHM.follow(after(3, 70_000)), after(3, 10_000));
        assert_eq!(RHYTHM.follow(after(-2, -70_000)), after(-2, -10_000));
        // After a break, what we knew before is worth nothing.
        assert_eq!(RHYTHM.follow(after(100, 70_000)), after(100, 70_000));
    }

    #[test]
    fn only_a_rhythm_that_fits_helps() {
        // What Windows says about our screen, and how fast the compositor really is.
        let same = [(60, 60.0), (59, 59.94), (143, 143.98)];
        let faster = [(60, 239.76), (60, 119.98), (120, 239.99)];
        let slower = [(144, 60.0), (120, 59.95), (75, 60.0), (60, 30.0)];
        let useless = [(60, 143.98), (60, 165.0), (60, 75.0), (75, 144.0), (144, 165.0)];
        let fits =
            |(ours, real): (i64, f64)| Rhythm { tick: 0, period: (SECOND as f64 / real) as i64 }.fits(SECOND / ours);
        assert!(same.into_iter().chain(faster).chain(slower).all(fits));
        assert!(!useless.into_iter().any(fits));
    }

    #[test]
    fn the_stopwatch_counts_in_100_ns() {
        let (watch, start) = (Stopwatch::new(), std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (measured, real) = (watch.now(), start.elapsed().as_nanos() as i64 / 100);
        assert!((measured - real).abs() < 20_000, "{measured} instead of {real}");
    }
}
