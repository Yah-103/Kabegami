//! The rules for playing, freezing and sleeping, all in one place.

use std::time::Duration;

/// What the wallpaper should be doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mood {
    Play,
    /// The picture stays, the work stops. Costs memory, but no power.
    Freeze,
    /// Nobody can see it. The player exits and gives everything back.
    Sleep,
}

/// Everything that the decision depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Situation {
    /// The visible part of the wallpaper on its best screen, from 0 to 1.
    pub visible: f32,
    pub has_full_screen_app: bool,
    pub is_display_on: bool,
    pub is_locked: bool,
    /// Somebody is looking at this computer through Remote Desktop.
    pub is_remote: bool,
    pub is_saving_battery: bool,
}

/// How long the wallpaper stays frozen before it goes to sleep. Long enough
/// for a quick look into another window, short enough to matter.
pub const TIME_TO_FALL_ASLEEP: Duration = Duration::from_secs(10);

/// Less than this is a crack between windows, not a view.
const WORTH_PLAYING: f32 = 0.05;
/// Rounded window corners leave a few pixels open. More than that would show
/// that the wallpaper is gone.
const COMPLETELY_HIDDEN: f32 = 0.005;

impl Situation {
    pub fn mood(&self) -> Mood {
        if self.why_nobody_sees_it().is_some() {
            Mood::Sleep
        } else if self.visible < WORTH_PLAYING || self.has_full_screen_app || self.is_saving_battery {
            Mood::Freeze
        } else {
            Mood::Play
        }
    }

    /// `None` if somebody can see the wallpaper.
    pub fn why_nobody_sees_it(&self) -> Option<&'static str> {
        if !self.is_display_on {
            Some("the display is off")
        } else if self.is_locked {
            Some("the computer is locked")
        } else if self.is_remote {
            Some("this is a remote session")
        } else if self.visible < COMPLETELY_HIDDEN {
            Some("other windows cover it")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN_DESKTOP: Situation = Situation {
        visible: 1.0,
        has_full_screen_app: false,
        is_display_on: true,
        is_locked: false,
        is_remote: false,
        is_saving_battery: false,
    };

    #[test]
    fn an_open_desktop_plays() {
        assert_eq!(OPEN_DESKTOP.mood(), Mood::Play);
        assert_eq!(Situation { visible: 0.2, ..OPEN_DESKTOP }.mood(), Mood::Play);
    }

    #[test]
    fn a_covered_desktop_sleeps() {
        assert_eq!(Situation { visible: 0.0, ..OPEN_DESKTOP }.mood(), Mood::Sleep);
        assert_eq!(Situation { visible: 0.0001, ..OPEN_DESKTOP }.mood(), Mood::Sleep, "only rounded corners");
    }

    #[test]
    fn a_crack_between_windows_keeps_the_picture_but_not_the_work() {
        assert_eq!(Situation { visible: 0.03, ..OPEN_DESKTOP }.mood(), Mood::Freeze);
    }

    #[test]
    fn a_full_screen_app_on_another_screen_gets_the_whole_graphics_card() {
        assert_eq!(Situation { has_full_screen_app: true, ..OPEN_DESKTOP }.mood(), Mood::Freeze);
    }

    #[test]
    fn saving_battery_freezes() {
        assert_eq!(Situation { is_saving_battery: true, ..OPEN_DESKTOP }.mood(), Mood::Freeze);
    }

    #[test]
    fn nobody_looks_at_a_dark_or_locked_screen() {
        assert_eq!(Situation { is_display_on: false, ..OPEN_DESKTOP }.mood(), Mood::Sleep);
        assert_eq!(Situation { is_locked: true, ..OPEN_DESKTOP }.mood(), Mood::Sleep);
        assert_eq!(Situation { is_remote: true, ..OPEN_DESKTOP }.mood(), Mood::Sleep);
    }
}
