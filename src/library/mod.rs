//! The wallpapers the user has chosen, and the few choices around them.
//!
//! The guardian is the only one who changes or saves the library. The panel
//! reads the same file and asks the guardian for changes.

mod storage;

use crate::platform::paths;
use crate::platform::screens::Screen;
use crate::words::LanguageChoice;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Wallpaper {
    /// Never used twice, so files of different wallpapers cannot mix.
    pub id: u32,
    /// The user's own video. We only ever read it.
    pub source: PathBuf,
    /// How often a better copy was begun that never got finished.
    pub attempts: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub wallpapers: Vec<Wallpaper>,
    /// The wallpaper the user wants to see. `None` means their normal one.
    pub active: Option<u32>,
    /// The ids of the screens that show it. Empty means the main screen.
    screens: Vec<String>,
    /// `None` until the user decides, in the settings or in the tray menu.
    pub starts_with_windows: Option<bool>,
    pub language: LanguageChoice,
    /// The user has been told once that the program stays next to the clock.
    pub knows_tray_icon: bool,
    last_id: u32,
}

impl Wallpaper {
    /// False while the converter is still working on it.
    pub fn is_ready(&self) -> bool {
        paths::pack_file(self.id).exists()
    }

    /// The file name without its ending.
    pub fn name(&self) -> String {
        self.source.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// Deletes everything we have made for a wallpaper. That is never the user's own
/// video. The still may show another wallpaper, but it is only ever missed for a
/// blink.
pub fn delete_files(id: u32) {
    let files = [paths::pack_file(id), paths::unfinished_pack_file(id), paths::thumbnail_file(id), paths::still_file()];
    for file in files {
        let _ = std::fs::remove_file(file);
    }
}

impl Library {
    pub fn load() -> std::io::Result<Self> {
        storage::load()
    }

    pub fn save(&self) {
        storage::save(self);
    }

    pub fn get(&self, id: u32) -> Option<&Wallpaper> {
        self.wallpapers.iter().find(|wallpaper| wallpaper.id == id)
    }

    /// Adds a video and makes it the active wallpaper. A video that is already
    /// there is not added again.
    pub fn add(&mut self, source: &Path) -> u32 {
        let known = self.wallpapers.iter().find(|wallpaper| wallpaper.source == source).map(|known| known.id);
        let id = known.unwrap_or_else(|| {
            let id = self.next_id();
            self.wallpapers.push(Wallpaper { id, source: source.into(), attempts: 0 });
            id
        });
        self.active = Some(id);
        id
    }

    fn next_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// A number for a better copy of a wallpaper. `None` if that has gone wrong
    /// too often.
    pub fn begin_better_copy(&mut self, id: u32) -> Option<u32> {
        /// The power may go out in the middle, or the graphics card may take the
        /// whole computer down. It must not do that every morning.
        const MOST_ATTEMPTS: u32 = 3;
        let wallpaper = self.wallpapers.iter_mut().find(|wallpaper| wallpaper.id == id)?;
        if wallpaper.attempts >= MOST_ATTEMPTS {
            return None;
        }
        wallpaper.attempts += 1;
        Some(self.next_id())
    }

    /// The attempt was not its fault.
    pub fn forget_attempt(&mut self, id: u32) {
        if let Some(wallpaper) = self.wallpapers.iter_mut().find(|wallpaper| wallpaper.id == id) {
            wallpaper.attempts = wallpaper.attempts.saturating_sub(1);
        }
    }

    /// The wallpaper goes on with the files that have the number `new`.
    pub fn take_better_copy(&mut self, id: u32, new: u32) {
        let Some(wallpaper) = self.wallpapers.iter_mut().find(|wallpaper| wallpaper.id == id) else { return };
        (wallpaper.id, wallpaper.attempts) = (new, 0);
        if self.active == Some(id) {
            self.active = Some(new);
        }
        delete_files(id);
    }

    pub fn activate(&mut self, id: u32) {
        if self.get(id).is_some() {
            self.active = Some(id);
        }
    }

    /// Removes a wallpaper and its files. Removing the active one brings the
    /// user's normal wallpaper back, on purpose: nobody asked for another one.
    pub fn remove(&mut self, id: u32) {
        if let Some(index) = self.wallpapers.iter().position(|wallpaper| wallpaper.id == id) {
            self.wallpapers.remove(index);
            delete_files(id);
        }
        if self.active == Some(id) {
            self.active = None;
        }
    }

    /// Deletes files of wallpapers that are gone, for example because the power
    /// went out in the middle of something.
    pub fn delete_leftovers(&self) {
        let Ok(files) = std::fs::read_dir(paths::data_folder()) else { return };
        for path in files.flatten().map(|file| file.path()) {
            let id = path.file_stem().and_then(|name| name.to_str()).and_then(|name| name.parse().ok());
            let is_ours = path.extension().is_some_and(|ending| ending == "kwp" || ending == "part" || ending == "bmp");
            if is_ours && id.is_some_and(|id| self.get(id).is_none()) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// A wallpaper should still be there after a restart, so this is on as long
    /// as there is one, unless the user has decided for themselves.
    pub fn wants_to_start_with_windows(&self) -> bool {
        self.starts_with_windows.unwrap_or(self.active.is_some())
    }

    /// Which of the connected screens show the wallpaper. Always at least one.
    pub fn chosen_screens(&self, connected: &[Screen]) -> Vec<Screen> {
        let chosen: Vec<Screen> = connected.iter().filter(|s| self.screens.contains(&s.id)).cloned().collect();
        if chosen.is_empty() { connected.iter().filter(|s| s.is_primary).cloned().collect() } else { chosen }
    }

    /// Switches one screen on or off. The last one cannot be switched off:
    /// that is what removing the wallpaper is for.
    pub fn toggle_screen(&mut self, id: &str, connected: &[Screen]) {
        let mut chosen: Vec<String> = self.chosen_screens(connected).into_iter().map(|screen| screen.id).collect();
        if !chosen.iter().any(|known| known == id) {
            chosen.push(id.into());
        } else if chosen.len() > 1 {
            chosen.retain(|known| known != id);
        }
        // Screens that are unplugged right now keep their choice.
        let is_connected = |id: &String| connected.iter().any(|screen| screen.id == *id);
        chosen.extend(self.screens.iter().filter(|id| !is_connected(id)).cloned());
        self.screens = chosen;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: &str, is_primary: bool) -> Screen {
        Screen { id: id.into(), bounds: Default::default(), work_area: Default::default(), is_primary, frequency: 60 }
    }

    fn ids(screens: Vec<Screen>) -> Vec<String> {
        screens.into_iter().map(|screen| screen.id).collect()
    }

    #[test]
    fn a_new_wallpaper_becomes_the_active_one() {
        let mut library = Library::default();
        let sea = library.add(Path::new("sea.mp4"));
        let forest = library.add(Path::new("forest.mp4"));
        assert_ne!(sea, forest);
        assert_eq!(library.active, Some(forest));
        assert_eq!(library.add(Path::new("sea.mp4")), sea, "the same video is not added twice");
        assert_eq!((library.wallpapers.len(), library.active), (2, Some(sea)));
    }

    #[test]
    fn removing_the_active_wallpaper_brings_the_normal_one_back() {
        let mut library = Library::default();
        let sea = library.add(Path::new("sea.mp4"));
        let forest = library.add(Path::new("forest.mp4"));
        library.remove(sea);
        assert_eq!(library.active, Some(forest));
        assert!(library.wants_to_start_with_windows());
        library.remove(forest);
        assert_eq!((library.active, library.wallpapers.len()), (None, 0));
        assert!(!library.wants_to_start_with_windows(), "nothing is left to start for");
        assert!(library.add(Path::new("sky.mp4")) > forest, "ids are never used twice");
    }

    #[test]
    fn a_better_copy_takes_the_place_of_the_old_one() {
        let mut library = Library::default();
        let sea = library.add(Path::new("sea.mp4"));
        let forest = library.add(Path::new("forest.mp4"));
        let better = library.begin_better_copy(sea).unwrap();
        assert!(better > forest);
        assert_eq!((library.wallpapers.len(), library.get(sea).unwrap().attempts), (2, 1), "nothing else yet");
        library.take_better_copy(sea, better);
        assert_eq!(library.wallpapers[0], Wallpaper { id: better, source: "sea.mp4".into(), attempts: 0 });
        assert_eq!((library.wallpapers.len(), library.active), (2, Some(forest)));
        let better = library.begin_better_copy(forest).unwrap();
        library.take_better_copy(forest, better);
        assert_eq!(library.active, Some(better), "it stays on the screens");
        library.take_better_copy(1000, 1001);
        assert!(library.get(1001).is_none() && library.begin_better_copy(1000).is_none());
    }

    #[test]
    fn nobody_tries_for_ever() {
        let mut library = Library::default();
        let sea = library.add(Path::new("sea.mp4"));
        assert!((0..10).all(|_| {
            let has_begun = library.begin_better_copy(sea).is_some();
            library.forget_attempt(sea);
            has_begun
        }));
        assert_eq!((0..10).filter(|_| library.begin_better_copy(sea).is_some()).count(), 3);
    }

    #[test]
    fn one_click_adds_the_second_screen() {
        let connected = [screen("left", false), screen("main", true)];
        let mut library = Library::default();
        assert_eq!(ids(library.chosen_screens(&connected)), ["main"]);
        library.toggle_screen("left", &connected);
        assert_eq!(ids(library.chosen_screens(&connected)), ["left", "main"]);
        library.toggle_screen("main", &connected);
        assert_eq!(ids(library.chosen_screens(&connected)), ["left"]);
        library.toggle_screen("left", &connected);
        assert_eq!(ids(library.chosen_screens(&connected)), ["left"], "the last screen stays");
    }

    #[test]
    fn an_unplugged_screen_is_remembered() {
        let both = [screen("left", false), screen("main", true)];
        let mut library = Library::default();
        library.toggle_screen("left", &both);
        library.toggle_screen("main", &both);
        // Without the left screen the wallpaper moves to the main one ...
        assert_eq!(ids(library.chosen_screens(&both[1..])), ["main"]);
        library.toggle_screen("main", &both[1..]);
        // ... and returns when the screen does.
        assert!(ids(library.chosen_screens(&both)).contains(&"left".to_string()));
    }
}
