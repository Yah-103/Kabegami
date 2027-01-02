//! Where the program keeps its things: `%LOCALAPPDATA%\Kabegami`.

use crate::app;
use std::path::PathBuf;

/// The private folder of the program. It is created on first use.
pub fn data_folder() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let base = match local {
        // The unit tests must never touch the wallpapers of whoever runs them.
        Some(local) if !cfg!(test) => local,
        _ => std::env::temp_dir().join("kabegami-tests"),
    };
    let folder = base.join(app::NAME);
    let old = base.join(app::OLD_NAME);
    if !folder.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &folder);
    }
    let _ = std::fs::create_dir_all(&folder);
    folder
}

pub fn settings_file() -> PathBuf {
    data_folder().join("settings.txt")
}

pub fn log_file() -> PathBuf {
    data_folder().join("log.txt")
}

/// The light copy of a wallpaper that the player reads.
pub fn pack_file(id: u32) -> PathBuf {
    data_folder().join(format!("{id}.kwp"))
}

/// The same, while the converter is still writing it.
pub fn unfinished_pack_file(id: u32) -> PathBuf {
    data_folder().join(format!("{id}.part"))
}

/// The small picture on the wallpaper's card.
pub fn thumbnail_file(id: u32) -> PathBuf {
    data_folder().join(format!("{id}.bmp"))
}

/// The picture the wallpaper went to sleep on.
pub fn still_file(id: u32) -> PathBuf {
    data_folder().join(format!("{id}-still.bmp"))
}
