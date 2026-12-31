//! How much of the wallpaper can the user see right now?
//!
//! Other programs look at the window in front and guess. We take every window
//! that lies over the desktop and compute what is left, screen by screen. Two
//! windows side by side hide the wallpaper just as well as a maximized one,
//! and a full screen on the left does not stop the wallpaper on the right.

use crate::platform::geometry::{self, Rect};
use crate::platform::screens::Screen;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

pub struct View {
    /// The visible part of the wallpaper on its best screen, from 0 to 1.
    pub visible: f32,
    /// A game, a film or a presentation fills some screen.
    pub has_full_screen_app: bool,
}

/// `chosen` are the screens with the wallpaper, `all` are all of them.
pub fn look(chosen: &[Screen], all: &[Screen]) -> View {
    let mut windows: Vec<Rect> = Vec::new();
    let _ = unsafe { EnumWindows(Some(collect_covering_window), LPARAM(&mut windows as *mut _ as isize)) };
    let visible = chosen.iter().map(|screen| geometry::visible_fraction(&screen.bounds, &windows)).fold(0.0, f32::max);
    View { visible, has_full_screen_app: has_full_screen_app(all) }
}

/// Called for each window from the top one downwards, until the desktop.
unsafe extern "system" fn collect_covering_window(window: HWND, list: LPARAM) -> BOOL {
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            return true.into();
        }
        if is_desktop(window) {
            return false.into();
        }
        if !IsIconic(window).as_bool() && !is_cloaked(window) && !is_system_panel(window) && !is_see_through(window) {
            let windows = &mut *(list.0 as *mut Vec<Rect>);
            windows.extend(frame_of(window).filter(|frame| !frame.is_empty()));
        }
    }
    true.into()
}

/// "Show desktop" lifts the desktop above all windows, so its position in the
/// stack is the honest answer to what covers it.
fn is_desktop(window: HWND) -> bool {
    matches!(class_of(window).as_str(), "Progman" | "WorkerW")
}

/// The Start menu, the clipboard history and similar parts of Windows. Their
/// windows are as big as the screen, but mostly empty. Store apps have windows
/// of the same class, only that those lie inside another window.
fn is_system_panel(window: HWND) -> bool {
    class_of(window) == "Windows.UI.Core.CoreWindow"
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length])
}

/// The taskbar, the task view and Alt+Tab. None of them is a game or a film.
fn belongs_to_explorer(window: HWND) -> bool {
    let process_of = |window| {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        process
    };
    process_of(window) == process_of(unsafe { GetShellWindow() })
}

/// Windows on other virtual desktops and sleeping apps are "visible", but
/// cloaked.
fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    let size = size_of_val(&cloaked) as u32;
    let result = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, size) };
    result.is_ok() && cloaked != 0
}

/// Overlays such as frame counters and screen recorders lie over everything
/// without hiding it.
fn is_see_through(window: HWND) -> bool {
    let style = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32);
    if style.contains(WS_EX_TRANSPARENT) {
        return true;
    }
    if !style.contains(WS_EX_LAYERED) {
        return false;
    }
    let (mut alpha, mut flags) = (255, LAYERED_WINDOW_ATTRIBUTES_FLAGS::default());
    let known = unsafe { GetLayeredWindowAttributes(window, None, Some(&mut alpha), Some(&mut flags)) }.is_ok();
    // Windows does not tell for windows with transparency in every pixel.
    !known || flags.contains(LWA_COLORKEY) || (flags.contains(LWA_ALPHA) && alpha < 255)
}

/// The visible frame of a window, without its invisible resize border.
fn frame_of(window: HWND) -> Option<Rect> {
    let mut frame = RECT::default();
    let size = size_of_val(&frame) as u32;
    let target = &mut frame as *mut _ as *mut _;
    unsafe { DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, target, size) }.ok().map(|()| frame.into())
}

fn has_full_screen_app(screens: &[Screen]) -> bool {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || is_desktop(window) || belongs_to_explorer(window) || is_system_panel(window) {
            return false;
        }
        if !IsWindowVisible(window).as_bool() || is_cloaked(window) {
            return false;
        }
        // With a hidden taskbar, a maximized window is as big as the screen
        // too. It still has its title bar.
        let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
        let is_only_maximized = IsZoomed(window).as_bool() && style.contains(WS_CAPTION);
        let fills_a_screen = |frame: Rect| screens.iter().any(|screen| frame.covers(&screen.bounds));
        !is_only_maximized && frame_of(window).is_some_and(fills_a_screen)
    }
}
