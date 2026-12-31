//! When each frame appears.
//!
//! The times in a video come from a stranger like everything else in there.
//! They may be rounded, missing, run backwards or jump by a thousand years. What
//! comes out of here always moves forward, and never by much.

use crate::pack::SHORTEST_DURATION;

/// Seconds are counted in units of 100 ns everywhere in Media Foundation.
const SECOND: i64 = 10_000_000;

/// More than 60 frames per second is not worth its price on a wallpaper.
const FASTEST: u32 = 60;
/// Frames per second. The encoder of Windows waits for ever if it is told that
/// the next frame comes in ten seconds.
const SLOWEST: u32 = 10;

/// Frames per second as a fraction, or an ordinary number of them if the file
/// says nothing or nonsense.
pub fn sane_frame_rate(frames_per_second: Option<(u32, u32)>) -> (u32, u32) {
    let is_sane = |&(frames, seconds): &(u32, u32)| {
        let (frames, seconds) = (frames as u64, seconds as u64);
        // From one frame per minute to a thousand per second.
        seconds > 0 && frames * 60 >= seconds && frames <= seconds * 1000
    };
    frames_per_second.filter(is_sane).unwrap_or((30, 1))
}

/// What the encoder is told. It only has to be ordinary: the real time of every
/// frame is kept apart from this.
pub fn calm_frame_rate((frames, seconds): (u32, u32)) -> (u32, u32) {
    let is_faster_than = |limit: u32| frames as u64 > limit as u64 * seconds as u64;
    match (is_faster_than(FASTEST), is_faster_than(SLOWEST)) {
        (true, _) => (FASTEST, 1),
        (_, true) => (frames, seconds),
        _ => (SLOWEST, 1),
    }
}

pub fn length_of_a_frame((frames, seconds): (u32, u32)) -> i64 {
    SECOND * seconds as i64 / frames as i64
}

/// Turns the times of the file into times that make sense.
pub struct Timeline {
    frame_length: i64,
    /// What the file says about its first frame.
    start: Option<i64>,
    now: i64,
}

impl Timeline {
    pub fn new(frame_length: i64) -> Self {
        Self { frame_length, start: None, now: 0 }
    }

    /// The place of the next frame. The first one is at zero.
    pub fn place(&mut self, time: i64) -> i64 {
        /// A video that stands still for longer than this is broken.
        const LONGEST_GAP: i64 = 60 * SECOND;
        /// Many files round to milliseconds. That must not make motion uneven.
        const ROUNDING: u64 = SECOND as u64 / 1000;
        let Some(start) = self.start else {
            self.start = Some(time);
            return self.now;
        };
        let expected = self.now + self.frame_length;
        let claimed = time.saturating_sub(start);
        let is_believable = (self.now + 1..=self.now + LONGEST_GAP).contains(&claimed);
        self.now = if is_believable && claimed.abs_diff(expected) > ROUNDING { claimed } else { expected };
        self.now
    }
}

/// Leaves out frames that come faster than [`FASTEST`].
#[derive(Default)]
pub struct FrameThinner {
    last_kept: Option<i64>,
}

impl FrameThinner {
    pub fn keeps(&mut self, time: i64) -> bool {
        // Not exactly a 60th of a second, because clocks are not exact.
        let keeps = self.last_kept.is_none_or(|last| time - last >= SHORTEST_DURATION as i64);
        if keeps {
            self.last_kept = Some(time);
        }
        keeps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_120_hz_video_keeps_every_second_frame() {
        let mut thinner = FrameThinner::default();
        let kept = (0..120).filter(|n| thinner.keeps(n * 83_333)).count();
        assert_eq!(kept, 60);
        assert_eq!(calm_frame_rate((120, 1)), (60, 1));
        assert_eq!(calm_frame_rate((1, 10)), (10, 1), "a slide show");
    }

    #[test]
    fn ordinary_videos_keep_every_frame() {
        for frame_rate in [(24_000, 1001), (25, 1), (30, 1), (60_000, 1001), (60, 1)] {
            let mut thinner = FrameThinner::default();
            let gap = length_of_a_frame(frame_rate);
            assert!((0..100).all(|n| thinner.keeps(n * gap)));
            assert_eq!((sane_frame_rate(Some(frame_rate)), calm_frame_rate(frame_rate)), (frame_rate, frame_rate));
        }
    }

    #[test]
    fn impossible_frame_rates_are_ignored() {
        for nonsense in [None, Some((0, 1)), Some((1, 0)), Some((0, 0)), Some((1, u32::MAX)), Some((u32::MAX, 1))] {
            assert_eq!(sane_frame_rate(nonsense), (30, 1));
        }
        assert_eq!(sane_frame_rate(Some((1, 5))), (1, 5), "a slide show");
        assert_eq!(sane_frame_rate(Some((u32::MAX, u32::MAX))), (u32::MAX, u32::MAX), "one per second");
    }

    /// Sends times in milliseconds through a video with 60 frames per second.
    fn places(times: &[i64]) -> Vec<i64> {
        let mut timeline = Timeline::new(length_of_a_frame((60, 1)));
        times.iter().map(|time| timeline.place(time.saturating_mul(SECOND / 1000))).collect()
    }

    #[test]
    fn rounded_times_become_even_and_do_not_drift() {
        let rounded: Vec<i64> = (0..6000).map(|n| 5000 + (n as f64 * 1000.0 / 60.0).round() as i64).collect();
        let places = places(&rounded);
        assert_eq!(places[..4], [0, 166_666, 333_332, 499_998]);
        for (n, pair) in places.windows(2).enumerate() {
            assert!((pair[1] - pair[0] - 166_666).abs() <= 10_000, "frame {n} is uneven: {pair:?}");
            assert!((pair[0] - n as i64 * SECOND / 60).abs() <= 15_000, "frame {n} has drifted away");
        }
    }

    #[test]
    fn real_pauses_stay() {
        assert_eq!(places(&[0, 17, 3000, 3017]), [0, 166_666, 30_000_000, 30_166_666]);
    }

    #[test]
    fn nonsense_does_not_stop_the_clock() {
        const EVEN: [i64; 4] = [0, 166_666, 333_332, 499_998];
        assert_eq!(places(&[0, 0, 0, 0]), EVEN, "a file without times");
        assert_eq!(places(&[0, -17, i64::MIN, -50]), EVEN, "a file that runs backwards");
        assert_eq!(places(&[0, i64::MAX, 33, 50]), EVEN, "one time is far in the future");
        assert_eq!(places(&[i64::MIN, i64::MAX, 0, 1]), EVEN);
        assert_eq!(places(&[0, 0, 33, 33]), EVEN, "every time appears twice");
    }
}
