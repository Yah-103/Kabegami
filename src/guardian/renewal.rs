//! Better copies for wallpapers that already have one.
//!
//! A light copy is made once, with what the program knows on that day and for
//! the screens of that day. Later there may be a better recipe, or a bigger
//! screen. Then the wallpaper on the screens gets a second copy with a number of
//! its own, while the first one goes on playing. The new one has to play for a
//! while before the old one is deleted. So nobody loses a wallpaper that works.
//!
//! This is only the memory of it. What has to be done is in `guardian/mod.rs`.

use std::time::{Duration, Instant};

/// So long the wallpaper must have been playing without a break. A computer that
/// has just started has other things to do.
const CALM: Duration = Duration::from_secs(60);
/// So long the new copy must have been playing.
pub const PROBATION: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Renewal {
    /// The number of the wallpaper, and of the copy that it still has.
    pub old: u32,
    /// The number of the new copy. Later it is the one of the wallpaper.
    pub new: u32,
    /// True if the new copy only has to show that it can play.
    pub is_on_probation: bool,
}

#[derive(Default)]
pub struct Renewer {
    pub current: Option<Renewal>,
    calm_since: Option<Instant>,
    /// Somebody has looked at the copy since something has changed.
    is_checked: bool,
    /// The wallpapers that had their chance since the program was started.
    had_chance: Vec<u32>,
}

impl Renewer {
    /// Something else is on the screens now, or the screens are other ones.
    pub fn on_change(&mut self) {
        (self.calm_since, self.is_checked) = (None, false);
    }

    /// True once after every change, as soon as nobody would mind.
    pub fn may_check(&mut self, is_calm: bool, now: Instant) -> bool {
        if !is_calm {
            self.calm_since = None;
            return false;
        }
        let since = *self.calm_since.get_or_insert(now);
        let may = self.current.is_none() && !self.is_checked && now.duration_since(since) >= CALM;
        self.is_checked |= may;
        may
    }

    pub fn had_chance(&self, wallpaper: u32) -> bool {
        self.had_chance.contains(&wallpaper)
    }

    pub fn begin(&mut self, old: u32, new: u32) {
        self.had_chance.push(old);
        self.current = Some(Renewal { old, new, is_on_probation: false });
    }

    /// The new copy is complete.
    pub fn try_it(&mut self) {
        if let Some(renewal) = &mut self.current {
            renewal.is_on_probation = true;
        }
    }

    /// Whether the copy with this number is being made right now.
    pub fn is_making(&self, copy: u32) -> bool {
        self.current.is_some_and(|renewal| renewal.new == copy && !renewal.is_on_probation)
    }

    /// Which copy of a wallpaper belongs on the screens.
    pub fn copy_of(&self, wallpaper: u32) -> u32 {
        let new = self.current.filter(|renewal| renewal.is_on_probation && renewal.old == wallpaper);
        new.map_or(wallpaper, |renewal| renewal.new)
    }

    /// Which wallpaper a copy belongs to.
    pub fn wallpaper_of(&self, copy: u32) -> u32 {
        self.current.filter(|renewal| renewal.new == copy).map_or(copy, |renewal| renewal.old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_until_nobody_would_mind() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut renewer = Renewer::default();
        assert!(!renewer.may_check(true, start) && !renewer.may_check(true, after(59)));
        assert!(!renewer.may_check(false, after(60)), "a game has started");
        assert!(!renewer.may_check(true, after(100)) && !renewer.may_check(true, after(159)));
        assert!(renewer.may_check(true, after(160)));
        assert!(!renewer.may_check(true, after(1000)), "once is enough");
        renewer.on_change();
        assert!(!renewer.may_check(true, after(1001)));
        assert!(renewer.may_check(true, after(1061)));
    }

    #[test]
    fn one_at_a_time() {
        let start = Instant::now();
        let mut renewer = Renewer::default();
        assert!(!renewer.may_check(true, start));
        renewer.begin(3, 8);
        assert!(!renewer.may_check(true, start + CALM));
        assert!(renewer.had_chance(3) && !renewer.had_chance(8));
        renewer.current = None;
        assert!(renewer.may_check(true, start + CALM));
        assert!(renewer.had_chance(3), "until the program starts the next time");
    }

    #[test]
    fn the_old_copy_plays_until_the_new_one_is_complete() {
        let mut renewer = Renewer::default();
        assert_eq!((renewer.copy_of(3), renewer.wallpaper_of(3)), (3, 3));
        renewer.begin(3, 8);
        assert!(renewer.is_making(8) && !renewer.is_making(3));
        assert_eq!((renewer.copy_of(3), renewer.copy_of(4)), (3, 4));
        renewer.try_it();
        assert!(!renewer.is_making(8));
        assert_eq!((renewer.copy_of(3), renewer.copy_of(4)), (8, 4));
        assert_eq!((renewer.wallpaper_of(8), renewer.wallpaper_of(4)), (3, 4));
    }
}
