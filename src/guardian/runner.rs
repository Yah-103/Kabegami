//! Runs the player process: starts it, freezes it, puts it to sleep, replaces
//! it without a gap, and helps it up when it falls.

use super::mood::Mood;
use super::recovery::{Fall, Recovery};
use crate::messages::*;
use crate::platform::geometry::Rect;
use crate::platform::log;
use crate::platform::process::Family;
use crate::platform::screens::Screen;
use crate::platform::window;
use crate::player::{Method, Show, Trouble};
use std::ffi::OsString;
use std::process::Child;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;

/// What should be on the screens. A player only ever knows one scene. If
/// anything in here changes, a new player takes over.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// The number of a light copy, nearly always the one of the wallpaper.
    pub copy: u32,
    pub screens: Vec<Screen>,
    /// The rectangle around all screens, also those without a wallpaper.
    pub desktop: Rect,
}

struct Player {
    process: Child,
    /// Known as soon as the player listens.
    window: Option<HWND>,
    scene: Scene,
    method: Method,
    started: Instant,
    /// Since when its pictures can be seen.
    showing_since: Option<Instant>,
    /// The last thing it was told, and when.
    mood: Mood,
    told: Instant,
}

impl Player {
    fn tell(&mut self, mood: Mood) {
        self.mood = mood;
        self.told = Instant::now();
        let order = match mood {
            Mood::Play => PLAYER_PLAY,
            Mood::Freeze => PLAYER_PAUSE,
            Mood::Sleep => PLAYER_SLEEP,
        };
        post(self.window.unwrap_or_default(), order, 0, 0);
    }

    fn dismiss(mut self) {
        match self.window {
            Some(window) => post(window, WM_CLOSE, 0, 0),
            None => _ = self.process.kill(),
        }
    }

    fn is_showing(&self) -> bool {
        self.showing_since.is_some()
    }

    fn is_window(&self, window: HWND) -> bool {
        self.window == Some(window)
    }

    fn has_ended(&mut self) -> bool {
        self.process.try_wait().is_ok_and(|status| status.is_some())
    }

    /// Something hangs, most likely the driver of the graphics card.
    fn is_stuck(&self) -> bool {
        let does_not_start = !self.is_showing() && self.started.elapsed() > Duration::from_secs(30);
        let does_not_leave = self.mood == Mood::Sleep && self.told.elapsed() > Duration::from_secs(5);
        does_not_start || does_not_leave
    }
}

pub struct Runner {
    guardian: HWND,
    player: Option<Player>,
    /// The last wallpaper stays on the screens until the new one is visible.
    predecessor: Option<Player>,
    /// Which copy went to sleep, and where it continues.
    bookmark: Option<(u32, u64)>,
    recovery: Recovery,
}

impl Runner {
    pub fn new(guardian: HWND) -> Self {
        Self { guardian, player: None, predecessor: None, bookmark: None, recovery: Recovery::default() }
    }

    /// Brings the player into the wanted state, step by step. Safe to call at
    /// any time and as often as you like.
    pub fn arrange(&mut self, scene: Option<&Scene>, mood: Mood, family: &Family) {
        let Some(scene) = scene else {
            self.stop();
            self.bookmark = None;
            return;
        };
        if self.recovery.ends_detour() {
            log::line("now the pictures get another chance without copies");
        }
        let method = self.recovery.method;
        // Another method is worth a new player, but not while it would only make
        // a frozen picture jump.
        let is_right = |player: &Player| player.scene == *scene && (player.method == method || mood != Mood::Play);
        if !self.player.as_ref().is_some_and(is_right) {
            if mood == Mood::Sleep {
                // Nobody would see the change. Start when somebody looks.
                self.stop();
            } else if self.recovery.may_start() {
                self.start(scene, family);
            }
            return;
        }
        if let Some(player) = &mut self.player {
            // A sleeping player is already on its way out, and a new one has
            // to show its first picture before anything else.
            if player.is_showing() && player.mood != mood && player.mood != Mood::Sleep {
                player.tell(mood);
            }
        }
    }

    fn start(&mut self, scene: &Scene, family: &Family) {
        // Good for one wake-up. If a playing wallpaper is replaced later, an
        // old position and its still would only confuse.
        let position = match self.bookmark.take() {
            Some((copy, position)) if copy == scene.copy => position,
            _ => 0,
        };
        let show = Show {
            guardian: self.guardian,
            wallpaper: scene.copy,
            position,
            method: self.recovery.method,
            screens: scene.screens.iter().map(|screen| screen.id.clone()).collect(),
        };
        // Every player writes some lines, and a computer can run for months.
        log::trim_old_lines();
        let mut arguments = vec![OsString::from("--play")];
        arguments.extend(show.to_arguments());
        match family.spawn(&arguments) {
            Ok(process) => {
                let player = Player {
                    process,
                    window: None,
                    scene: scene.clone(),
                    method: self.recovery.method,
                    started: Instant::now(),
                    showing_since: None,
                    mood: Mood::Play,
                    told: Instant::now(),
                };
                if let Some(last) = self.player.replace(player) {
                    // If it never got to show anything, the one before it is
                    // still what the user sees.
                    if last.is_showing() { self.retire(last) } else { last.dismiss() }
                }
            }
            Err(error) => {
                log::line(&format!("cannot start the player: {error}"));
                self.recovery.rest();
            }
        }
    }

    fn retire(&mut self, player: Player) {
        if let Some(older) = self.predecessor.replace(player) {
            older.dismiss();
        }
    }

    /// Takes the wallpaper off the screens at once.
    pub fn stop(&mut self) {
        self.player.take().into_iter().chain(self.predecessor.take()).for_each(Player::dismiss);
    }

    /// Starts the same wallpaper again, for example because the screens have
    /// moved. The old one stays until the new one is visible.
    pub fn start_over(&mut self) {
        self.forgive();
        if let Some(player) = self.player.take() {
            if player.is_showing() { self.retire(player) } else { player.dismiss() }
        }
    }

    /// Something has changed, so earlier falls no longer count.
    pub fn forgive(&mut self) {
        self.recovery = Recovery::default();
    }

    /// Why there is no wallpaper although there should be one.
    pub fn trouble(&self) -> Option<Trouble> {
        self.recovery.trouble
    }

    pub fn has_given_up(&self) -> bool {
        self.recovery.has_given_up()
    }

    /// The newest thing that this runner was asked to show.
    pub fn scene(&self) -> Option<&Scene> {
        self.player.as_ref().map(|player| &player.scene)
    }

    /// True if nothing more is coming: the newest player can be seen.
    pub fn is_settled(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_showing)
    }

    /// Since when this copy can be seen, if it is the newest one.
    pub fn shows(&self, copy: u32) -> Option<Instant> {
        self.player.as_ref().filter(|player| player.scene.copy == copy).and_then(|player| player.showing_since)
    }

    pub fn processes(&self) -> impl Iterator<Item = &Child> {
        self.player.iter().chain(&self.predecessor).map(|player| &player.process)
    }

    pub fn is_busy(&self) -> bool {
        self.player.is_some() || self.predecessor.is_some()
    }

    pub fn on_opened(&mut self, window: HWND) {
        if let Some(player) = &mut self.player
            && player.process.id() == window::owner_of(window)
        {
            player.window = Some(window);
        }
    }

    pub fn on_showing(&mut self, window: HWND) {
        if let Some(player) = &mut self.player
            && player.is_window(window)
        {
            player.showing_since.get_or_insert_with(Instant::now);
            self.recovery.trouble = None;
            if let Some(predecessor) = self.predecessor.take() {
                predecessor.dismiss();
            }
        }
    }

    pub fn on_asleep(&mut self, window: HWND, position: u64) {
        if let Some(player) = &self.player
            && player.is_window(window)
        {
            self.bookmark = Some((player.scene.copy, position));
        }
    }

    /// The pictures come too late. The player says it every second, until another
    /// one takes over.
    pub fn on_stumbling(&mut self, window: HWND) {
        if let Some(player) = &self.player
            && player.is_window(window)
            && self.recovery.method == Method::Lightest
        {
            log::line("too many pictures come too late, so for some time they are copied");
            self.recovery.on_stumble(player.started.elapsed());
        }
    }

    /// Notices players that have ended, and ends those that hang. True if one has
    /// fallen.
    pub fn check_processes(&mut self) -> bool {
        self.predecessor.take_if(Player::has_ended);
        if let Some(player) = &mut self.player
            && player.is_stuck()
        {
            log::line("the player does not answer any more");
            let _ = player.process.kill();
        }
        let Some(mut player) = self.player.take_if(Player::has_ended) else { return false };
        if player.mood == Mood::Sleep {
            return false;
        }
        let (run, status) = (player.started.elapsed(), player.process.try_wait().ok().flatten());
        let method = player.method;
        log::line(&format!("the player ended by itself after {run:.1?} with method {method:?}: {status:?}"));
        let code = status.and_then(|status| status.code()).unwrap_or_default();
        let trouble = Trouble::from_exit_code(code as u32);
        self.recovery.on_fall(&Fall { run, was_showing: player.is_showing(), trouble });
        true
    }
}
