//! Finds the place between the desktop icons and the normal wallpaper.
//!
//! Windows has no official way to put a window there. All wallpaper programs
//! rely on the same undocumented message, which has worked since Windows 8.

use crate::platform::geometry::{Rect, Size};
use crate::platform::screens;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, Result, w};

/// Asks the desktop to prepare the layer behind the icons.
const SPAWN_LAYER: u32 = 0x052C;
/// What the message carries. The desktop of today wants the first two numbers,
/// the one of the first years the others.
const WAYS_TO_ASK: [(usize, isize); 2] = [(0xD, 1), (0, 0)];

/// Where a wallpaper window belongs.
pub struct Layer {
    pub parent: HWND,
    /// The window with the icons, when it is a sibling that must stay above us.
    icons: Option<HWND>,
}

impl Layer {
    pub fn find() -> Result<Self> {
        let desktop = unsafe { FindWindowW(w!("Progman"), None) }.map_err(|_| no_room("Explorer is not running"))?;
        let ask = |(wparam, lparam)| {
            let (wparam, lparam) = (WPARAM(wparam), LPARAM(lparam));
            unsafe { SendMessageTimeoutW(desktop, SPAWN_LAYER, wparam, lparam, SMTO_NORMAL, 1000, None) };
            Self::inside_of(desktop).or_else(Self::behind_the_icons)
        };
        let layer = WAYS_TO_ASK.into_iter().find_map(ask);
        layer.ok_or_else(|| no_room("the desktop did not make room for a wallpaper"))
    }

    /// Windows 11 24H2 and later: the icons, the wallpaper and we are all
    /// children of the desktop window.
    fn inside_of(desktop: HWND) -> Option<Self> {
        let style = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(desktop, GWL_EXSTYLE) } as u32);
        if !style.contains(WS_EX_NOREDIRECTIONBITMAP) {
            return None;
        }
        let icons = unsafe { FindWindowExW(Some(desktop), None, w!("SHELLDLL_DefView"), None) }.ok()?;
        Some(Self { parent: desktop, icons: Some(icons) })
    }

    /// Before that: a separate window right behind the one with the icons.
    fn behind_the_icons() -> Option<Self> {
        let mut layer = HWND::default();
        let _ = unsafe { EnumWindows(Some(find_window_behind_icons), LPARAM(&mut layer as *mut _ as isize)) };
        (!layer.is_invalid()).then_some(Self { parent: layer, icons: None })
    }

    /// Moves `window` over the whole desktop, right behind the icons.
    pub fn place(&self, window: HWND) -> Result<()> {
        let desktop = screens::whole_desktop();
        let above = self.icons.unwrap_or(HWND_TOP);
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        unsafe { SetWindowPos(window, Some(above), 0, 0, desktop.width(), desktop.height(), flags) }
    }

    /// As big as all screens together, if everything is fine.
    pub fn size(&self) -> Size {
        let mut room = RECT::default();
        let _ = unsafe { GetClientRect(self.parent, &mut room) };
        Rect::from(room).size()
    }

    /// Explorer sometimes shuffles its windows. True if `window` is still
    /// behind the icons and in front of the normal wallpaper.
    pub fn is_in_place(&self, window: HWND) -> bool {
        let Some(icons) = self.icons else { return true };
        let mut above = window;
        while let Ok(next) = unsafe { GetWindow(above, GW_HWNDPREV) } {
            if next == icons {
                return true;
            }
            // Only our own windows may be in between.
            if unsafe { GetWindowThreadProcessId(next, None) == GetWindowThreadProcessId(icons, None) } {
                return false;
            }
            above = next;
        }
        false
    }
}

fn no_room(reason: &str) -> Error {
    Error::new(E_FAIL, reason)
}

/// Screen coordinates as seen from the corner of the desktop window.
pub fn relative_to_desktop(screen: &Rect) -> Rect {
    let desktop = screens::whole_desktop();
    Rect::at(screen.left - desktop.left, screen.top - desktop.top, screen.width(), screen.height())
}

/// The part of a `width` x `height` picture that fills `screen` without
/// distortion: all of it, or the middle if the shapes differ.
pub fn covering_part(width: i32, height: i32, screen: &Rect) -> Rect {
    let scale = (screen.width() as f32 / width as f32).max(screen.height() as f32 / height as f32);
    let part_width = ((screen.width() as f32 / scale).round() as i32).clamp(1, width);
    let part_height = ((screen.height() as f32 / scale).round() as i32).clamp(1, height);
    Rect::at((width - part_width) / 2, (height - part_height) / 2, part_width, part_height)
}

unsafe extern "system" fn find_window_behind_icons(window: HWND, result: LPARAM) -> BOOL {
    unsafe {
        if FindWindowExW(Some(window), None, w!("SHELLDLL_DefView"), None).is_err() {
            return true.into();
        }
        let mut behind = window;
        while let Ok(next) = FindWindowExW(None, Some(behind), w!("WorkerW"), None) {
            behind = next;
            // Explorer has more windows with that name, but they are invisible.
            if IsWindowVisible(behind).as_bool() {
                *(result.0 as *mut HWND) = behind;
                break;
            }
        }
        false.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_the_same_shape_is_used_whole() {
        assert_eq!(covering_part(1280, 720, &Rect::at(0, 0, 2560, 1440)), Rect::at(0, 0, 1280, 720));
    }

    #[test]
    fn a_tall_screen_gets_the_middle() {
        assert_eq!(covering_part(1280, 720, &Rect::at(0, 0, 1080, 1920)), Rect::at(437, 0, 405, 720));
    }
}
