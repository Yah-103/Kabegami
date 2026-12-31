//! The icon next to the clock.

use crate::app;
use crate::platform::icon;
use crate::words::Words;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

/// What the icon sends to the guardian. The event is in the low half of `lparam`.
pub const TRAY_EVENT: u32 = WM_APP + 210;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Open,
    ToggleStart,
    ToggleLanguage,
    Exit,
}

pub struct Tray {
    window: HWND,
    /// False only while Explorer is not ready for us.
    pub is_visible: bool,
}

impl Tray {
    pub fn new(window: HWND) -> Self {
        let mut tray = Self { window, is_visible: false };
        tray.show();
        tray
    }

    /// Does nothing if the icon is already there. Right after signing in,
    /// Explorer is sometimes too busy, so this is tried again until it works.
    pub fn show(&mut self) {
        if self.is_visible {
            return;
        }
        let mut data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        data.uCallbackMessage = TRAY_EVENT;
        data.hIcon = icon::small();
        write(&mut data.szTip, app::NAME);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            self.is_visible = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    /// A new Explorer knows nothing about our icon.
    pub fn show_again(&mut self) {
        self.is_visible = false;
        self.show();
    }

    pub fn remove(&self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data(NOTIFY_ICON_DATA_FLAGS(0))) };
    }

    /// Shows a short notification at the icon.
    pub fn say(&self, title: &str, text: &str) {
        let mut data = self.data(NIF_INFO);
        write(&mut data.szInfoTitle, title);
        write(&mut data.szInfo, text);
        data.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: flags,
            ..Default::default()
        }
    }
}

/// Opens the menu at the mouse and waits for the user's choice. Other messages
/// keep arriving in the meantime, so the caller must not hold any locks.
pub fn ask(window: HWND, words: &Words, starts_with_windows: bool) -> Option<Choice> {
    let choices = [
        (Choice::Open, words.open),
        (Choice::ToggleStart, words.start_with_windows),
        (Choice::ToggleLanguage, words.other_language),
        (Choice::Exit, words.exit),
    ];
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let title = HSTRING::from(format!("{} {}", app::NAME, app::VERSION));
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &title);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        for (index, (choice, text)) in choices.iter().enumerate() {
            let is_checked = *choice == Choice::ToggleStart && starts_with_windows;
            let flags = if is_checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, index + 1, &HSTRING::from(*text));
        }
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        // Without this the menu would stay open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let answer = TrackPopupMenu(menu, flags, mouse.x, mouse.y, None, window, None);
        let _ = DestroyMenu(menu);
        let index = (answer.0 as usize).checked_sub(1)?;
        choices.get(index).map(|(choice, _)| *choice)
    }
}

/// Copies text into one of the fixed fields of the Windows structure.
fn write(field: &mut [u16], text: &str) {
    let last = field.len() - 1;
    for (slot, unit) in field[..last].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}
