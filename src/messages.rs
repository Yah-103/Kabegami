//! The small vocabulary our processes use to talk to each other. Everything is
//! an ordinary window message, so no sockets or shared memory are needed.
//!
//! ```text
//! Panel <-> Guardian <-> Player
//!               ^------- Porter <- Converter
//! ```
//!
//! The converter is the exception. It is locked up and cannot send messages, so
//! it speaks through a pipe, see `converter/news.rs`.
//!
//! Every program of the same user can send these messages too. That gives it no
//! rights it does not have anyway, but what arrives here is checked and never
//! simply believed.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The class name of the guardian's window. This is how the others find it.
pub const GUARDIAN_CLASS: windows::core::PCWSTR = windows::core::w!("KabegamiGuardian");

// Anybody to Guardian.
pub const OPEN_PANEL: u32 = WM_APP + 1;

// Panel to Guardian. See also `Letter`.
/// The panel is open. `wparam` is its window.
pub const PANEL_OPENED: u32 = WM_APP + 10;
/// Show wallpaper `wparam`.
pub const ACTIVATE: u32 = WM_APP + 11;
/// Forget wallpaper `wparam`.
pub const REMOVE: u32 = WM_APP + 12;
/// Stop everything and bring the normal wallpaper back.
pub const QUIT: u32 = WM_APP + 13;
/// Start together with Windows from now on. Not any more if `wparam` is 0.
pub const START_WITH_WINDOWS: u32 = WM_APP + 14;

// Guardian to Panel.
/// Read the library again.
pub const LIBRARY_CHANGED: u32 = WM_APP + 20;
/// Video `wparam` did not work out. `lparam` is a `Failure`.
pub const CONVERT_FAILED: u32 = WM_APP + 21;
/// How the player is doing. `lparam` is a `Trouble`, or 0 if there is none.
pub const PLAYER_HEALTH: u32 = WM_APP + 22;

// Porter to Guardian, and passed on to the Panel.
/// The light copy of wallpaper `wparam` is `lparam` percent done.
pub const CONVERT_PROGRESS: u32 = WM_APP + 30;

// Guardian to Player. `WM_CLOSE` takes the wallpaper down at once.
pub const PLAYER_PLAY: u32 = WM_APP + 40;
/// Keep the picture, stop working.
pub const PLAYER_PAUSE: u32 = WM_APP + 41;
/// Remember where we are and exit, to give all memory back.
pub const PLAYER_SLEEP: u32 = WM_APP + 42;

// Player to Guardian. `wparam` is always the window of the player.
/// The player listens now.
pub const PLAYER_OPENED: u32 = WM_APP + 50;
/// The wallpaper is on the screen.
pub const PLAYER_SHOWING: u32 = WM_APP + 51;
/// The player is about to exit. `lparam` is where to continue later.
pub const PLAYER_ASLEEP: u32 = WM_APP + 52;
/// Too many pictures come too late, although the player has done its best.
pub const PLAYER_STUMBLES: u32 = WM_APP + 53;

/// Sends a message without waiting for an answer. If the other side is gone,
/// there is nobody left who would miss it.
pub fn post(to: HWND, message: u32, wparam: usize, lparam: isize) {
    if !to.is_invalid() {
        let _ = unsafe { PostMessageW(Some(to), message, WPARAM(wparam), LPARAM(lparam)) };
    }
}

/// Requests from the panel that contain text.
#[derive(Clone, Debug, PartialEq)]
pub enum Letter {
    /// Turn this video into a wallpaper.
    Add(OsString),
    /// Switch the wallpaper on this screen on or off.
    ToggleScreen(OsString),
    /// Give one screen this wallpaper.
    ShowOn { wallpaper: u32, screen: OsString },
}

impl Letter {
    pub fn send(&self, to: HWND) {
        let (kind, text) = match self {
            Self::Add(path) => (1, path.clone()),
            Self::ToggleScreen(id) => (2, id.clone()),
            Self::ShowOn { wallpaper, screen } => {
                let mut text = OsString::from(format!("{wallpaper} "));
                text.push(screen);
                (3, text)
            }
        };
        let mut text: Vec<u16> = text.encode_wide().collect();
        let envelope = COPYDATASTRUCT {
            dwData: kind,
            cbData: size_of_val(text.as_slice()) as u32,
            lpData: text.as_mut_ptr() as *mut _,
        };
        let envelope = LPARAM(&envelope as *const _ as isize);
        // Text has to be handed over in person. Do not wait forever.
        unsafe { SendMessageTimeoutW(to, WM_COPYDATA, WPARAM(0), envelope, SMTO_ABORTIFHUNG, 2000, None) };
    }

    /// Opens the `lparam` of a `WM_COPYDATA` message.
    pub fn receive(lparam: LPARAM) -> Option<Self> {
        /// The longest path that Windows knows.
        const MOST_BYTES: u32 = 0x7FFF * 2;
        // SAFETY: Windows has copied the envelope and the text into our memory
        // for the time of this message.
        let envelope = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref()? };
        if envelope.lpData.is_null() || !(1..=MOST_BYTES).contains(&envelope.cbData) {
            return None;
        }
        // As bytes, because nobody promises that the text starts at an even address.
        let bytes = unsafe { std::slice::from_raw_parts(envelope.lpData as *const u8, envelope.cbData as usize) };
        let (pairs, _) = bytes.as_chunks();
        let text: Vec<u16> = pairs.iter().map(|pair| u16::from_ne_bytes(*pair)).collect();
        // No file and no screen is called like that, and in the settings a new
        // line would begin.
        if text.iter().any(|unit| *unit < b' ' as u16) {
            return None;
        }
        let text = OsString::from_wide(&text);
        match envelope.dwData {
            1 => Some(Self::Add(text)),
            2 => Some(Self::ToggleScreen(text)),
            3 => {
                let (wallpaper, screen) = text.to_str()?.split_once(' ')?;
                Some(Self::ShowOn { wallpaper: wallpaper.parse().ok()?, screen: screen.into() })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(kind: usize, bytes: &[u8]) -> Option<Letter> {
        let envelope = COPYDATASTRUCT { dwData: kind, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
        Letter::receive(LPARAM(&envelope as *const _ as isize))
    }

    fn bytes_of(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_ne_bytes).collect()
    }

    #[test]
    fn letters_arrive() {
        let path = r"D:\مقاطع\بحر هادي.mp4";
        assert_eq!(receive(1, &bytes_of(path)), Some(Letter::Add(path.into())));
        assert_eq!(receive(2, &bytes_of("screen")), Some(Letter::ToggleScreen("screen".into())));
        let show = Letter::ShowOn { wallpaper: 7, screen: "screen".into() };
        assert_eq!(receive(3, &bytes_of("7 screen")), Some(show));
        // At an odd address, and with half a letter at the end.
        let odd = [&[0][..], &bytes_of("sea"), &[7]].concat();
        assert_eq!(receive(1, &odd[1..]), Some(Letter::Add("sea".into())));
    }

    #[test]
    fn strange_letters_are_thrown_away() {
        assert_eq!(receive(1, &[]), None);
        assert_eq!(receive(3, &bytes_of("sea")), None);
        assert_eq!(receive(4, &bytes_of("sea")), None);
        assert_eq!(receive(1, &vec![b'a'; 70_000]), None);
        assert_eq!(receive(1, &bytes_of("sea.mp4\nstarts with windows = yes")), None);
        assert_eq!(Letter::receive(LPARAM(0)), None);
    }
}
