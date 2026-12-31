//! The icon of the program, see `assets/app.rc`.

use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// The number of the icon in `app.rc`.
const APP_ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(1));

/// For the place next to the clock.
pub fn small() -> HICON {
    load(SM_CXSMICON, SM_CYSMICON)
}

/// For the taskbar and for Alt+Tab.
pub fn big() -> HICON {
    load(SM_CXICON, SM_CYICON)
}

fn load(width: SYSTEM_METRICS_INDEX, height: SYSTEM_METRICS_INDEX) -> HICON {
    unsafe {
        let (width, height) = (GetSystemMetrics(width), GetSystemMetrics(height));
        let module = GetModuleHandleW(None).unwrap_or_default();
        let icon = LoadImageW(Some(module.into()), APP_ICON, IMAGE_ICON, width, height, LR_SHARED);
        icon.map(|icon| HICON(icon.0)).unwrap_or_default()
    }
}
