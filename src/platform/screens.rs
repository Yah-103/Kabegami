//! The monitors connected to this computer.

use super::geometry::{Rect, Size};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// The monitor's device path. It names the same physical monitor after a
    /// restart, which `\\.\DISPLAY1` does not.
    pub id: String,
    pub bounds: Rect,
    /// The bounds without the taskbar.
    pub work_area: Rect,
    pub is_primary: bool,
    /// How many pictures it shows per second.
    pub frequency: u32,
}

/// Every monitor of the desktop, from left to right.
pub fn all() -> Vec<Screen> {
    let mut screens: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(remember), LPARAM(&mut screens as *mut _ as isize));
    }
    screens
}

/// Only their sizes.
pub fn sizes() -> Vec<Size> {
    let size = |screen: &Screen| Size { width: screen.bounds.width() as u32, height: screen.bounds.height() as u32 };
    all().iter().map(size).collect()
}

/// The rectangle around all monitors. Windows places the desktop window over it.
pub fn whole_desktop() -> Rect {
    unsafe {
        Rect::at(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

unsafe extern "system" fn remember(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    unsafe {
        let screens = &mut *(list.0 as *mut Vec<Screen>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
            let screen = Screen {
                id: device_path(&info.szDevice),
                bounds: info.monitorInfo.rcMonitor.into(),
                work_area: info.monitorInfo.rcWork.into(),
                is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                frequency: frequency(&info.szDevice),
            };
            screens.insert(place_for(&screen, screens), screen);
        }
    }
    true.into()
}

/// Behind all that are further left, or on the same line further up.
fn place_for(screen: &Screen, others: &[Screen]) -> usize {
    let corner = |screen: &Screen| (screen.bounds.left, screen.bounds.top);
    others.partition_point(|other| corner(other) <= corner(screen))
}

/// 0 or 1 if the driver does not tell.
fn frequency(display: &[u16; 32]) -> u32 {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    let _ = unsafe { EnumDisplaySettingsW(PCWSTR(display.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
    mode.dmDisplayFrequency
}

/// The lasting name of the monitor behind a `\\.\DISPLAYn` name.
fn device_path(display: &[u16; 32]) -> String {
    // Windows can list several monitors for one output, among them ones that
    // are not in use. Take the active one, or the first if none says so.
    let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    let mut ask = |index| unsafe {
        EnumDisplayDevicesW(PCWSTR(display.as_ptr()), index, &mut device, EDD_GET_DEVICE_INTERFACE_NAME).as_bool()
            && device.StateFlags.0 & DISPLAY_DEVICE_ACTIVE.0 != 0
    };
    let found = (0..16).any(&mut ask) || {
        ask(0);
        device.DeviceID[0] != 0
    };
    let name: &[u16] = if found && device.DeviceID[0] != 0 { &device.DeviceID } else { display };
    let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..length])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_are_counted_from_left_to_right() {
        let screen = |left, top| Screen {
            id: format!("{left} {top}"),
            bounds: Rect::at(left, top, 1920, 1080),
            work_area: Rect::at(left, top, 1920, 1040),
            is_primary: left == 0,
            frequency: 60,
        };
        let mut screens = Vec::new();
        for (left, top) in [(0, 0), (2560, 0), (-1920, 300), (0, -1080), (-1920, 0)] {
            let screen = screen(left, top);
            screens.insert(place_for(&screen, &screens), screen);
        }
        let order: Vec<&str> = screens.iter().map(|screen| screen.id.as_str()).collect();
        assert_eq!(order, ["-1920 0", "-1920 300", "0 -1080", "0 0", "2560 0"]);
    }
}
