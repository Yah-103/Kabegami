//! What comes after a player that has fallen or stumbled: another method, a
//! rest, or the end.

use crate::player::{Method, Trouble};
use std::time::{Duration, Instant};

/// After this many falls in a row the computer obviously cannot do it.
const MOST_FALLS: u32 = 5;
/// A player that ran this long was fine. Its fall is a new story.
const GOOD_RUN: Duration = Duration::from_secs(60);
/// So long the pictures are copied after a player has stumbled. If the next one
/// on the short way stumbles too, it is twice as long, and so on.
const FIRST_DETOUR: Duration = Duration::from_secs(10 * 60);
const MOST_DOUBLINGS: u32 = 5;
/// A player that ran this long without stumbling has proven that the computer
/// can do it.
const RUN_WITHOUT_STUMBLING: Duration = Duration::from_secs(60 * 60);

/// A player has ended although nobody asked it to.
pub struct Fall {
    pub run: Duration,
    /// False if nobody has ever seen its wallpaper.
    pub was_showing: bool,
    pub trouble: Option<Trouble>,
}

#[derive(Default)]
pub struct Recovery {
    /// How the next player does its work.
    pub method: Method,
    /// Why there is no wallpaper although there should be one.
    pub trouble: Option<Trouble>,
    /// How often the player has fallen in a row, and when it may try again.
    falls: u32,
    rests_until: Option<Instant>,
    /// How often the short way was too slow in a row, and when it gets another
    /// chance.
    stumbles: u32,
    detour_ends: Option<Instant>,
}

impl Recovery {
    pub fn on_fall(&mut self, fall: &Fall) {
        let is_first = self.falls == 0 && !fall.was_showing;
        if fall.run > GOOD_RUN {
            self.falls = 0;
        } else if fall.trouble == Some(Trouble::CannotPlay) {
            self.method = self.method.next();
            // Somebody is waiting for the wallpaper, so all methods get their
            // chance at once.
            if is_first && self.method != Method::Lightest {
                return;
            }
        }
        if !fall.was_showing {
            self.trouble = fall.trouble;
        }
        self.rest();
    }

    /// The pictures come too late, because they have to wait for the screens. If
    /// they are copied, nobody waits for anybody, but it costs more. Most often
    /// only some other program was busy, so this is not for ever.
    pub fn on_stumble(&mut self, run: Duration) {
        if run > RUN_WITHOUT_STUMBLING {
            self.stumbles = 0;
        }
        self.method = Method::Copies;
        self.detour_ends = Some(Instant::now() + FIRST_DETOUR * (1 << self.stumbles.min(MOST_DOUBLINGS)));
        self.stumbles += 1;
    }

    /// True once, when it is time to try the short way again.
    pub fn ends_detour(&mut self) -> bool {
        let is_over = self.detour_ends.take_if(|end| Instant::now() >= *end).is_some();
        if is_over {
            self.method = Method::Lightest;
        }
        is_over
    }

    /// Whatever it was may need a moment to get better. Longer every time.
    pub fn rest(&mut self) {
        self.falls += 1;
        self.rests_until = Some(Instant::now() + Duration::from_secs(1 << self.falls));
    }

    pub fn may_start(&self) -> bool {
        !self.has_given_up() && self.rests_until.is_none_or(|until| Instant::now() >= until)
    }

    /// From now on only something new can help.
    pub fn has_given_up(&self) -> bool {
        self.falls >= MOST_FALLS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fall(seconds: u64, was_showing: bool, trouble: Trouble) -> Fall {
        Fall { run: Duration::from_secs(seconds), was_showing, trouble: Some(trouble) }
    }

    #[test]
    fn all_methods_are_tried_at_once_before_the_user_hears_about_it() {
        let mut recovery = Recovery::default();
        let failure = fall(0, false, Trouble::CannotPlay);
        for method in [Method::Lightest, Method::Copies, Method::OtherCopies] {
            assert_eq!((recovery.method, recovery.trouble, recovery.may_start()), (method, None, true));
            recovery.on_fall(&failure);
        }
        assert_eq!((recovery.method, recovery.trouble), (Method::Lightest, Some(Trouble::CannotPlay)));
        assert!(!recovery.may_start(), "now it needs a rest");
        let mut tries = 0;
        while !recovery.has_given_up() {
            recovery.on_fall(&failure);
            tries += 1;
        }
        assert_eq!(tries, 4, "one after every rest");
    }

    #[test]
    fn a_method_that_worked_for_long_stays() {
        let mut recovery = Recovery { method: Method::Copies, ..Default::default() };
        recovery.on_fall(&fall(3600, true, Trouble::CannotPlay));
        assert_eq!((recovery.method, recovery.trouble, recovery.falls), (Method::Copies, None, 1));
    }

    #[test]
    fn a_method_that_fails_after_some_pictures_does_not() {
        let mut recovery = Recovery::default();
        recovery.on_fall(&fall(5, true, Trouble::CannotPlay));
        assert_eq!((recovery.method, recovery.trouble, recovery.may_start()), (Method::Copies, None, false));
    }

    #[test]
    fn the_short_way_gets_another_chance_after_a_while() {
        let mut recovery = Recovery::default();
        recovery.on_stumble(Duration::from_secs(600));
        assert!(!recovery.ends_detour());
        assert_eq!((recovery.method, recovery.may_start()), (Method::Copies, true));
        recovery.detour_ends = Some(Instant::now());
        assert!(recovery.ends_detour() && !recovery.ends_detour());
        assert_eq!(recovery.method, Method::Lightest);
    }

    #[test]
    fn a_computer_that_is_too_slow_is_asked_less_and_less_often() {
        let mut recovery = Recovery::default();
        let mut minutes = |run: Duration| {
            recovery.on_stumble(run);
            (recovery.detour_ends.unwrap() - Instant::now()).as_secs().div_ceil(60)
        };
        let short = Duration::from_secs(5);
        assert_eq!([short; 7].map(&mut minutes), [10, 20, 40, 80, 160, 320, 320]);
        assert_eq!(minutes(Duration::from_secs(5 * 60 * 60)), 10, "it went well for hours, so this is new");
    }

    #[test]
    fn another_method_does_not_help_against_a_missing_desktop() {
        let mut recovery = Recovery::default();
        recovery.on_fall(&fall(0, false, Trouble::NoRoom));
        assert_eq!(
            (recovery.method, recovery.trouble, recovery.may_start()),
            (Method::Lightest, Some(Trouble::NoRoom), false)
        );
    }
}
