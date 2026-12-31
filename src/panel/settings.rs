//! What the settings say. Nobody keeps this up to date in the background: it
//! is asked from Windows while the settings are open, and only then.

use crate::platform::autostart;
use crate::platform::memory::private_memory;
use crate::platform::process::Family;

#[derive(Debug, PartialEq)]
pub struct Settings {
    pub starts_with_windows: bool,
    /// The whole program with this window, in megabytes: "9.2".
    pub memory: String,
}

impl Settings {
    pub fn read() -> Self {
        let memory = Family::members().into_iter().filter_map(private_memory).sum();
        Self { starts_with_windows: autostart::is_on(), memory: in_megabytes(memory) }
    }
}

/// With one digit after the point, like in Task Manager.
fn in_megabytes(bytes: usize) -> String {
    const MEGABYTE: usize = 1024 * 1024;
    let tenths = (bytes * 10 + MEGABYTE / 2) / MEGABYTE;
    format!("{}.{}", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_written_like_in_task_manager() {
        assert_eq!(in_megabytes(0), "0.0");
        assert_eq!(in_megabytes(1_339_392), "1.3");
        assert_eq!(in_megabytes(4_928_307), "4.7");
        assert_eq!(in_megabytes(10 * 1024 * 1024 - 1), "10.0");
        assert_eq!(in_megabytes(1024 * 1024 * 1024), "1024.0");
    }

    #[test]
    fn the_window_itself_counts_as_well() {
        let _family = Family::new().unwrap();
        let settings = Settings::read();
        assert!(settings.memory.parse::<f32>().unwrap() > 0.1, "{settings:?}");
    }
}
