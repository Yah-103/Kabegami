//! How exact the light copy is.
//!
//! H.264 and HEVC round everything in a picture to steps. The standards count
//! the sizes of these steps and call the number QP: six more, and the steps are
//! twice as big. Bigger steps make a smaller file. What they take away is seen
//! first where a picture is dark and smooth. Smoke falls apart into squares, and
//! slow movement stands still for two seconds and then jumps.
//!
//! The memory of the player does not depend on it, only the disk does. So a copy
//! is made as exact as anybody can see, unless it would become very big.

use crate::platform::geometry::Size;

/// How exact a copy has to be. There are two ways of saying it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Precision {
    pub qp: u32,
    /// From 0 to 100. With this number NVIDIA, Intel and Microsoft all choose
    /// the same `qp`.
    pub quality: u32,
}

/// From fine to coarse. Below 17 the picture gets worse again: the standard
/// switches off the filter that hides the borders between blocks. And 22 is what
/// every copy had before there was a choice, so no video ends up with less.
pub const PRECISIONS: [Precision; 3] =
    [Precision { qp: 17, quality: 96 }, Precision { qp: 20, quality: 86 }, Precision { qp: 22, quality: 78 }];

/// For an encoder that does what it wants. Every copy was made like this before
/// anybody looked at the result.
pub const ANYTHING: Precision = Precision { qp: 51, quality: 78 };

/// Which of the two numbers the encoder gets. Microsoft wants every encoder of a
/// graphics card to know the first one, but not all of them listen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wording {
    Qp,
    Quality,
}

/// What is wrong with a copy that is still being made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Objection {
    TooBig,
    /// The encoder does what it wants.
    TooCoarse,
}

/// How much a copy may take before it has to be less exact.
#[derive(Clone, Copy, Debug)]
pub struct Allowance {
    /// For the whole copy, in bytes.
    pub room: u64,
    pub size: Size,
    /// How many pictures the video has, as far as anybody knows.
    pub pictures: u64,
}

impl Allowance {
    /// `seen` is how many pictures there have been already.
    fn bytes(&self, seen: u64) -> u64 {
        /// So many bits for so many pixels. Pouring rain needs almost that much.
        /// What needs more is noise, and in noise nobody sees the steps.
        const BITS: u64 = 3;
        const PIXELS: u64 = 10;
        /// A short video may take what this many pictures would.
        const FEWEST_PICTURES: u64 = 600;
        let pictures = self.pictures.max(seen).max(FEWEST_PICTURES);
        let pixels = self.size.width as u64 * self.size.height as u64;
        self.room.min(pixels.saturating_mul(pictures) / PIXELS * BITS / 8)
    }
}

/// Watches what an encoder makes of its order.
pub struct Inspector {
    precision: Precision,
    /// `None` if the copy may become as big as it wants.
    allowance: Option<Allowance>,
    pictures: u64,
    bytes: u64,
    /// The sum of all numbers that have been read, and how many those are.
    qps: (u64, u64),
}

impl Inspector {
    pub fn new(precision: Precision, allowance: Option<Allowance>) -> Self {
        Self { precision, allowance, pictures: 0, bytes: 0, qps: (0, 0) }
    }

    /// Takes the next picture: how big it is, and the numbers that stand in it.
    pub fn look(&mut self, bytes: usize, qps: impl IntoIterator<Item = u32>) -> Result<(), Objection> {
        /// An encoder that counts bits may need a moment.
        const FIRST_JUDGEMENT: u64 = 30;
        self.pictures += 1;
        self.bytes += bytes as u64;
        for qp in qps {
            self.qps = (self.qps.0 + qp as u64, self.qps.1 + 1);
        }
        if self.allowance.is_some_and(|allowance| self.bytes > allowance.bytes(self.pictures)) {
            return Err(Objection::TooBig);
        }
        if self.pictures >= FIRST_JUDGEMENT { self.finish() } else { Ok(()) }
    }

    /// Must also be asked at the end. The video may have been too short.
    pub fn finish(&self) -> Result<(), Objection> {
        /// Less than half as big again. That is hard to see.
        const TOLERANCE: u64 = 3;
        let (sum, count) = self.qps;
        let is_too_coarse = sum > (self.precision.qp as u64 + TOLERANCE) * count;
        if is_too_coarse { Err(Objection::TooCoarse) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Size = Size { width: 1920, height: 1080 };

    fn inspector(room: u64, pictures: u64) -> Inspector {
        Inspector::new(PRECISIONS[0], Some(Allowance { room, size: FULL_HD, pictures }))
    }

    #[test]
    fn every_precision_is_coarser_than_the_one_before_it() {
        assert!(PRECISIONS.is_sorted_by(|fine, coarse| fine.qp < coarse.qp && fine.quality > coarse.quality));
    }

    #[test]
    fn an_encoder_that_obeys_is_left_alone() {
        let mut inspector = inspector(u64::MAX, 100);
        assert!((0..100).all(|_| inspector.look(50_000, [17]).is_ok()));
        assert_eq!(inspector.finish(), Ok(()));
    }

    #[test]
    fn an_encoder_that_does_what_it_wants_is_noticed() {
        let mut stubborn = inspector(u64::MAX, 100);
        let looks = (0..100).take_while(|_| stubborn.look(50_000, [26]).is_ok()).count();
        assert_eq!(looks, 29, "in the first second it may still be finding its way");

        let mut late = inspector(u64::MAX, 1000);
        assert!((0..100).all(|_| late.look(50_000, [17]).is_ok()));
        assert!((0..900).any(|_| late.look(50_000, [30]) == Err(Objection::TooCoarse)));

        let mut short = inspector(u64::MAX, 5);
        assert!((0..5).all(|_| short.look(50_000, [26]).is_ok()));
        assert_eq!(short.finish(), Err(Objection::TooCoarse));
    }

    #[test]
    fn it_only_judges_what_it_can_read() {
        let mut inspector = inspector(u64::MAX, 100);
        assert!((0..100).all(|_| inspector.look(50_000, None).is_ok()));
        assert_eq!(inspector.finish(), Ok(()));
    }

    #[test]
    fn noise_does_not_fill_the_disk() {
        // One minute of 60 pictures per second, with 77760 bytes for each.
        let pictures_until_it_is_too_big = |bytes| {
            let mut inspector = inspector(u64::MAX, 3600);
            (0..3600).position(|_| inspector.look(bytes, [17]) == Err(Objection::TooBig))
        };
        assert_eq!(pictures_until_it_is_too_big(77_760), None);
        assert_eq!(pictures_until_it_is_too_big(155_520), Some(1800), "twice as much is over in half the time");
    }

    #[test]
    fn a_quiet_beginning_leaves_more_for_the_rest() {
        let mut inspector = inspector(u64::MAX, 2000);
        assert!((0..1000).all(|_| inspector.look(10_000, [17]).is_ok()));
        assert!((0..1000).all(|_| inspector.look(140_000, [17]).is_ok()));
    }

    #[test]
    fn a_short_video_may_take_more() {
        let mut inspector = inspector(u64::MAX, 20);
        assert!((0..20).all(|_| inspector.look(1_000_000, [17]).is_ok()));
        assert_eq!(inspector.look(30_000_000, [17]), Err(Objection::TooBig), "but not without an end");
    }

    #[test]
    fn a_video_can_be_longer_than_it_says() {
        for claimed in [0, 700] {
            let mut inspector = inspector(u64::MAX, claimed);
            assert!((0..5000).all(|_| inspector.look(70_000, [17]).is_ok()));
        }
    }

    #[test]
    fn the_disk_has_the_last_word() {
        let mut inspector = inspector(1_000_000, 3600);
        assert_eq!((0..).position(|_| inspector.look(50_000, [17]).is_err()), Some(20));
        let strange = Allowance { room: u64::MAX, size: Size { width: 4096, height: 2304 }, pictures: u64::MAX };
        assert!(strange.bytes(u64::MAX) > 1 << 40, "no number is too big");
    }
}
