//! The small menu that opens with the right mouse button.

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

/// Opens at the mouse. Each entry is a text and whether it has a check mark.
/// Returns the number of the chosen one.
pub fn ask(window: HWND, entries: &[(String, bool)]) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (number, (text, is_checked)) in entries.iter().enumerate() {
            let flags = if *is_checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            // 0 means that nothing was chosen, so the numbers begin at 1.
            let _ = AppendMenuW(menu, flags, number + 1, &HSTRING::from(text.as_str()));
        }
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let choice = TrackPopupMenu(menu, flags, mouse.x, mouse.y, None, window, None).0;
        let _ = DestroyMenu(menu);
        usize::try_from(choice).ok()?.checked_sub(1)
    }
}
