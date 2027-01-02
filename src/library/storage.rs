//! The library as a small text file that a person can read and repair.

use super::{Library, Wallpaper};
use crate::platform::{log, paths};
use crate::words::LanguageChoice;
use std::fmt::Write as _;
use std::io::{ErrorKind, Result, Write as _};
use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};

/// No file yet means a fresh start. Everything else that goes wrong is an
/// error: taking it for a fresh start would wipe out the user's wallpapers.
pub fn load() -> Result<Library> {
    match patiently(|| std::fs::read(paths::settings_file())) {
        Ok(bytes) => Ok(from_text(&String::from_utf8_lossy(&bytes))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Library::default()),
        Err(error) => Err(error),
    }
}

pub fn save(library: &Library) {
    let text = to_text(library);
    if let Err(error) = patiently(|| replace(&paths::settings_file(), &text)) {
        log::line(&format!("cannot save the settings: {error}"));
    }
}

/// Virus scanners and backup programs hold a file for a moment now and then.
/// So do we, when the panel reads what the guardian is just replacing.
fn patiently<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    const BUSY: [u32; 3] = [ERROR_ACCESS_DENIED.0, ERROR_SHARING_VIOLATION.0, ERROR_LOCK_VIOLATION.0];
    const TRIES: u32 = 50;
    for _ in 1..TRIES {
        match attempt() {
            Err(error) if error.raw_os_error().is_some_and(|code| BUSY.contains(&(code as u32))) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
    attempt()
}

/// Writes a second file first and waits until it is really on the disk. If the
/// power goes out in the middle, the old settings are still complete.
fn replace(file: &Path, text: &str) -> Result<()> {
    let draft = file.with_extension("new");
    let mut writer = std::fs::File::create(&draft)?;
    writer.write_all(text.as_bytes())?;
    writer.sync_all()?;
    drop(writer);
    std::fs::rename(&draft, file)
}

fn to_text(library: &Library) -> String {
    let mut text = String::from("# Kabegami. Close the program before you edit this file.\n");
    let mut line = |key: &str, value: &str| _ = writeln!(text, "{key} = {value}");
    line("last id", &library.last_id.to_string());
    if let Some(active) = library.active {
        line("active", &active.to_string());
    }
    if let Some(starts) = library.starts_with_windows {
        line("starts with windows", if starts { "yes" } else { "no" });
    }
    line("language", library.language.code());
    if library.knows_tray_icon {
        line("knows tray icon", "yes");
    }
    library.screens.iter().for_each(|screen| line("screen", screen));
    for (screen, wallpaper) in &library.own {
        line("screen wallpaper", &format!("{wallpaper} {screen}"));
    }
    for Wallpaper { id, source, attempts } in &library.wallpapers {
        line("wallpaper", &format!("{id} {}", source.display()));
        if *attempts > 0 {
            line("attempts", &format!("{id} {attempts}"));
        }
    }
    text
}

/// Nobody adds this many videos, so a higher number is damage. Without the limit
/// there might be no next number left.
const HIGHEST_ID: u32 = 1_000_000_000;

fn id_from(text: &str) -> Option<u32> {
    text.parse().ok().filter(|id| *id <= HIGHEST_ID)
}

/// Lines that make no sense are skipped, so a damaged file costs one setting
/// and not all of them.
fn from_text(text: &str) -> Library {
    let mut library = Library::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "last id" => library.last_id = id_from(value).unwrap_or(0),
            "active" => library.active = id_from(value),
            "starts with windows" => library.starts_with_windows = Some(value == "yes"),
            "language" => library.language = LanguageChoice::from_code(value),
            "knows tray icon" => library.knows_tray_icon = value == "yes",
            "screen" => library.screens.push(value.into()),
            "screen wallpaper" => {
                if let Some((id, screen)) = value.split_once(' ')
                    && let Some(id) = id_from(id)
                {
                    library.set_own(screen, id);
                }
            }
            "wallpaper" => {
                if let Some((id, source)) = value.split_once(' ')
                    && let Some(id) = id_from(id)
                {
                    library.wallpapers.push(Wallpaper { id, source: source.into(), attempts: 0 });
                }
            }
            "attempts" => {
                if let Some((id, attempts)) = value.split_once(' ')
                    && let Some(wallpaper) = library.wallpapers.iter_mut().find(|known| id_from(id) == Some(known.id))
                {
                    wallpaper.attempts = attempts.parse().unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    let highest = library.wallpapers.iter().map(|wallpaper| wallpaper.id).max().unwrap_or(0);
    library.last_id = library.last_id.max(highest);
    library.active = library.active.filter(|id| library.get(*id).is_some());
    let wallpapers = &library.wallpapers;
    library.own.retain(|(_, id)| wallpapers.iter().any(|known| known.id == *id));
    library
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_saved_is_what_is_loaded() {
        let mut library = Library::default();
        library.add(Path::new(r"D:\فيديوهات\بحر = هادي #1.mp4"));
        let id = library.add(Path::new(r"C:\Users\someone\Videos\two  spaces.webm"));
        library.begin_better_copy(id).unwrap();
        library.screens = vec![r"\\?\DISPLAY#ABC1234#5&12345678&0&UID1234#{e6f07b5f}".into()];
        library.own = vec![(r"\\?\DISPLAY#XYZ0001#5&1&0&UID2#{e6f07b5f}".into(), id)];
        library.starts_with_windows = Some(false);
        library.language = LanguageChoice::Indonesian;
        library.knows_tray_icon = true;
        assert_eq!(from_text(&to_text(&library)), library);
        assert_eq!(from_text(&to_text(&Library::default())), Library::default());
    }

    #[test]
    fn a_file_that_is_in_use_is_tried_again() {
        let mut tries = 0;
        let result = patiently(|| {
            tries += 1;
            if tries < 3 { Err(std::io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION.0 as i32)) } else { Ok(tries) }
        });
        assert_eq!(result.unwrap(), 3);
        let missing = patiently(|| std::fs::read("there is no such file"));
        assert_eq!(missing.unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[test]
    fn a_damaged_file_loses_only_the_damaged_lines() {
        let library =
            from_text("active = 9\nwallpaper = 4 a.mp4\nwallpaper = x b.mp4\ngarbage\n = \nwallpaper = 7 c.mp4\n");
        assert_eq!(library.wallpapers.len(), 2);
        assert_eq!(library.active, None, "there is no wallpaper 9");
        assert_eq!(library.last_id, 7);
    }

    #[test]
    fn there_is_always_a_next_number() {
        let mut library = from_text("last id = 4294967295\nwallpaper = 4294967295 a.mp4\nwallpaper = 3 b.mp4\n");
        assert_eq!(library.wallpapers.len(), 1);
        assert_eq!(library.add(Path::new("c.mp4")), 4);
    }
}
