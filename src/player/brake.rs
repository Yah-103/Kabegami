//! Notices when the driver slows us down on purpose.
//!
//! Some people limit the pictures per second of all programs in the settings of
//! their graphics card. The driver then keeps us waiting, and NVIDIA's waits by
//! running in circles, which alone took 57 % of a processor core. So we find out
//! how much time it wants between two pictures, and arrive later by ourselves.
//!
//! On a laptop that saves power, the driver may also just be slow. At first both
//! look the same. But a brake lets go of us if we come later, and a slow driver
//! stays slow. If we took one for the other, we would come later and later.

use super::rhythm::{MILLISECOND, SECOND};

pub struct Brake {
    /// When the driver had taken the last picture.
    taken: i64,
    /// How long it needs for one if nothing holds us back.
    usual: i64,
    /// How many pictures in a row were held back, and how far they were apart.
    held_back: u32,
    distance: i64,
    /// Until when we believe in the brake, and for how long the next time.
    until: i64,
    trust: i64,
}

impl Brake {
    /// One slow picture can have many reasons. So many in a row, always at the
    /// same distance, have only one.
    const PROOF: u32 = 3;
    const TOLERANCE: i64 = 2 * MILLISECOND;
    /// No driver goes below 20 pictures per second.
    const LONGEST_DISTANCE: i64 = 51 * MILLISECOND;
    /// We come so much too early. Nobody wakes up in time, and what we lose with a
    /// brake we never get back.
    const MARGIN: i64 = 3 * MILLISECOND / 4;
    /// A mistake must not last. If it was none, we believe it longer next time.
    const FIRST_TRUST: i64 = SECOND;
    const MOST_TRUST: i64 = 16 * SECOND;
    /// If a driver takes even longer than this, it is not because it is slow.
    const SLOWEST: i64 = 7 * MILLISECOND;

    pub fn new() -> Self {
        Self { taken: 0, usual: MILLISECOND / 4, held_back: 0, distance: 0, until: 0, trust: Self::FIRST_TRUST }
    }

    /// Before this moment, the driver would not take the next picture.
    pub fn earliest(&self) -> Option<i64> {
        self.is_on().then(|| self.taken + self.distance - self.usual - Self::MARGIN)
    }

    fn is_on(&self) -> bool {
        self.taken < self.until
    }

    /// The driver has taken the picture that we brought at `start`.
    pub fn learn(&mut self, start: i64, end: i64) {
        let was_on = self.is_on();
        let (needed, distance) = (end - start, end - self.taken);
        self.taken = end;
        if needed <= 2 * self.usual + MILLISECOND {
            self.usual = self.usual.min(needed);
            self.held_back = 0;
            self.trust = if was_on { self.trust } else { Self::FIRST_TRUST };
        } else if was_on {
            self.doubt(needed);
        } else {
            self.suspect(distance);
        }
    }

    /// The driver has kept us waiting. Is there a system behind it?
    fn suspect(&mut self, distance: i64) {
        let is_regular = self.held_back > 0 && (distance - self.distance).abs() <= Self::TOLERANCE;
        self.held_back = if is_regular { self.held_back + 1 } else { 1 };
        self.distance = distance;
        if self.held_back == Self::PROOF && distance <= Self::LONGEST_DISTANCE {
            self.held_back = 0;
            self.until = self.taken + self.trust;
            self.trust = Self::MOST_TRUST.min(self.trust * 2);
        }
    }

    /// We came later, and it has not helped.
    fn doubt(&mut self, needed: i64) {
        self.held_back += 1;
        if self.held_back > 1 {
            *self = Self { taken: self.taken, usual: needed.min(Self::SLOWEST), ..Self::new() };
        }
    }
}
