//! The little texts that explain a button when the mouse rests on it. The
//! panel itself has hardly any words, so it stays simple.

use crate::platform::geometry::Rect;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PWSTR, w};

pub struct Tooltips {
    window: HWND,
    owner: HWND,
}

impl Tooltips {
    pub fn new(owner: HWND) -> Self {
        let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
        let window = unsafe {
            CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, style, 0, 0, 0, 0, Some(owner), None, None, None)
        };
        Self { window: window.unwrap_or_default(), owner }
    }

    pub fn use_dark_colors(&self, is_dark: bool) {
        let theme = if is_dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        let _ = unsafe { SetWindowTheme(self.window, theme, None) };
    }

    /// Forgets the old texts and learns new ones.
    pub fn replace(&self, texts: &[(Rect, String)], is_right_to_left: bool, widest: i32) {
        // Every tool is known by its number, and there are never gaps.
        for number in (0..self.send(TTM_GETTOOLCOUNT, 0, 0) as usize).rev() {
            self.send(TTM_DELTOOLW, 0, &self.tool(number) as *const _ as isize);
        }
        // Without a width, a long text would become one endless line.
        self.send(TTM_SETMAXTIPWIDTH, 0, widest as isize);
        for (number, (place, text)) in texts.iter().enumerate() {
            let mut text: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let mut tool = self.tool(number);
            tool.uFlags = if is_right_to_left { TTF_SUBCLASS | TTF_RTLREADING } else { TTF_SUBCLASS };
            tool.rect = (*place).into();
            tool.lpszText = PWSTR(text.as_mut_ptr());
            self.send(TTM_ADDTOOLW, 0, &tool as *const _ as isize);
        }
    }

    fn tool(&self, number: usize) -> TTTOOLINFOW {
        TTTOOLINFOW { cbSize: size_of::<TTTOOLINFOW>() as u32, hwnd: self.owner, uId: number, ..Default::default() }
    }

    fn send(&self, message: u32, wparam: usize, lparam: isize) -> isize {
        unsafe { SendMessageW(self.window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
    }
}
