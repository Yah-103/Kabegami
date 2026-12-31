//! A small text log for bug reports: `log.txt` in the data folder.
//!
//! The file is opened, written and closed for every line, so all of our
//! processes can share it and nothing is kept in memory. Only rare events are
//! logged, never anything per frame.

use super::paths;
use std::io::Write;
use std::sync::OnceLock;
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 256 * 1024;

static ROLE: OnceLock<&'static str> = OnceLock::new();
/// Takes the lines in a process that cannot reach the file.
static MESSENGER: OnceLock<fn(&str)> = OnceLock::new();

/// Names this process in the log and makes panics land there too.
pub fn start(role: &'static str) {
    let _ = ROLE.set(role);
    write_down_panics();
}

/// The same for a process that cannot reach the file. `messenger` brings its
/// lines to somebody who can.
pub fn start_with(messenger: fn(&str)) {
    let _ = MESSENGER.set(messenger);
    write_down_panics();
}

fn write_down_panics() {
    std::panic::set_hook(Box::new(|panic| line(&format!("PANIC {panic}"))));
}

/// Starts a fresh file once the old one has grown too big.
pub fn trim_old_lines() {
    let path = paths::log_file();
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > MAX_BYTES) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn line(text: &str) {
    match MESSENGER.get() {
        Some(send) => send(text),
        None => line_from(ROLE.get().copied().unwrap_or("?"), text),
    }
}

/// Writes a line in the name of another role.
pub fn line_from(role: &str, text: &str) {
    let now = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    );
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(paths::log_file()) {
        // In one piece, or the lines of two processes could get mixed.
        let _ = file.write_all(format!("{stamp} {role:<9} {text}\r\n").as_bytes());
    }
}
