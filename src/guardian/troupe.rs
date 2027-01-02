//! One runner for every wallpaper that is on the screens. Screens that show the
//! same one share a player, so it is decoded only once.

use super::mood::Mood;
use super::runner::{Runner, Scene};
use crate::platform::process::Family;
use crate::player::Trouble;
use std::process::Child;
use std::time::Instant;
use windows::Win32::Foundation::HWND;

pub struct Troupe {
    guardian: HWND,
    /// In the order of the scenes.
    runners: Vec<Runner>,
    /// No longer needed, but they stay until the others can be seen, so that no
    /// screen goes bare in between.
    leaving: Vec<Runner>,
}

impl Troupe {
    pub fn new(guardian: HWND) -> Self {
        Self { guardian, runners: Vec::new(), leaving: Vec::new() }
    }

    /// Safe to call at any time and as often as you like.
    pub fn arrange(&mut self, scenes: &[Scene], mood: Mood, family: &Family) {
        if scenes.is_empty() {
            self.stop();
            return;
        }
        self.cast(scenes);
        for (runner, scene) in self.runners.iter_mut().zip(scenes) {
            runner.arrange(Some(scene), mood, family);
        }
        if mood == Mood::Sleep || self.runners.iter().all(Runner::is_settled) {
            self.leaving.drain(..).for_each(|mut runner| runner.stop());
        }
    }

    /// Gives every scene the runner that fits best: the one with the same
    /// wallpaper, or else one on the same screen.
    fn cast(&mut self, scenes: &[Scene]) {
        let mut free: Vec<Option<Runner>> = std::mem::take(&mut self.runners).into_iter().map(Some).collect();
        let mut cast: Vec<Option<Runner>> = scenes.iter().map(|_| None).collect();
        let same_wallpaper = |old: &Scene, new: &Scene| old.copy == new.copy;
        let same_screen =
            |old: &Scene, new: &Scene| old.screens.iter().any(|a| new.screens.iter().any(|b| a.id == b.id));
        let fits: [&dyn Fn(&Scene, &Scene) -> bool; 2] = [&same_wallpaper, &same_screen];
        for fit in fits {
            for (place, scene) in cast.iter_mut().zip(scenes) {
                if place.is_none() {
                    let found = free
                        .iter_mut()
                        .find(|runner| runner.as_ref().and_then(Runner::scene).is_some_and(|old| fit(old, scene)));
                    *place = found.and_then(Option::take);
                }
            }
        }
        // Runners without a player still know about earlier falls.
        for place in cast.iter_mut().filter(|place| place.is_none()) {
            let idle = free.iter_mut().find(|runner| runner.as_ref().is_some_and(|runner| !runner.is_busy()));
            *place = idle.and_then(Option::take);
        }
        let new = || Runner::new(self.guardian);
        self.runners = cast.into_iter().map(|runner| runner.unwrap_or_else(new)).collect();
        self.leaving.extend(free.into_iter().flatten().filter(Runner::is_busy));
    }

    fn all(&mut self) -> impl Iterator<Item = &mut Runner> {
        self.runners.iter_mut().chain(&mut self.leaving)
    }

    pub fn stop(&mut self) {
        self.all().for_each(Runner::stop);
        self.runners.clear();
        self.leaving.clear();
    }

    pub fn start_over(&mut self) {
        self.leaving.drain(..).for_each(|mut runner| runner.stop());
        self.runners.iter_mut().for_each(Runner::start_over);
    }

    pub fn forgive(&mut self) {
        self.runners.iter_mut().for_each(Runner::forgive);
    }

    pub fn trouble(&self) -> Option<Trouble> {
        self.runners.iter().find_map(Runner::trouble)
    }

    pub fn has_given_up(&self) -> bool {
        self.runners.iter().any(Runner::has_given_up)
    }

    /// Since when this copy can be seen.
    pub fn shows(&self, copy: u32) -> Option<Instant> {
        self.runners.iter().find_map(|runner| runner.shows(copy))
    }

    pub fn processes(&self) -> impl Iterator<Item = &Child> {
        self.runners.iter().chain(&self.leaving).flat_map(Runner::processes)
    }

    pub fn is_busy(&self) -> bool {
        self.runners.iter().chain(&self.leaving).any(Runner::is_busy)
    }

    // Each runner only listens to its own players.
    pub fn on_opened(&mut self, window: HWND) {
        self.all().for_each(|runner| runner.on_opened(window));
    }

    pub fn on_showing(&mut self, window: HWND) {
        self.all().for_each(|runner| runner.on_showing(window));
    }

    pub fn on_asleep(&mut self, window: HWND, position: u64) {
        self.all().for_each(|runner| runner.on_asleep(window, position));
    }

    pub fn on_stumbling(&mut self, window: HWND) {
        self.all().for_each(|runner| runner.on_stumbling(window));
    }

    /// True if a player has fallen.
    pub fn check_processes(&mut self) -> bool {
        self.all().fold(false, |fallen, runner| runner.check_processes() | fallen)
    }
}
