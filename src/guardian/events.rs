//! Everything that can happen to the guardian.
//!
//! The window only collects events. The guardian deals with them afterwards,
//! one by one, so a message that arrives in the middle of another one can
//! never surprise it half-way.

use super::tray::TRAY_EVENT;
use crate::messages::*;
use crate::platform::window::Handler;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::System::Power::POWERBROADCAST_SETTING;
use windows::Win32::UI::Shell::{NIN_BALLOONUSERCLICK, NIN_SELECT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, w};

#[derive(Debug, PartialEq)]
pub enum Event {
    OpenPanel,
    OpenMenu,
    Quit,

    PanelOpened(HWND),
    Activate(u32),
    Remove(u32),
    StartWithWindows(bool),
    Letter(Letter),

    Progress { wallpaper: u32, percent: isize },

    PlayerOpened(HWND),
    PlayerShowing(HWND),
    PlayerAsleep { player: HWND, position: u64 },
    PlayerStumbles(HWND),

    ScreensChanged,
    ExplorerStarted,
    SessionChanged(u32),
    PowerChanged { setting: GUID, value: u8 },
}

/// Handles of the same queue: one for the window, one for the guardian.
#[derive(Clone)]
pub struct Events {
    queue: Rc<RefCell<VecDeque<Event>>>,
    /// The message Explorer sends to everybody when it has (re)started.
    taskbar_created: u32,
}

impl Events {
    pub fn new() -> Self {
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Self { queue: Rc::default(), taskbar_created }
    }

    pub fn next(&self) -> Option<Event> {
        self.queue.borrow_mut().pop_front()
    }

    fn translate(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Event> {
        let (number, window) = (wparam.0 as u32, HWND(wparam.0 as *mut _));
        Some(match message {
            OPEN_PANEL => Event::OpenPanel,
            PANEL_OPENED => Event::PanelOpened(window),
            ACTIVATE => Event::Activate(number),
            REMOVE => Event::Remove(number),
            START_WITH_WINDOWS => Event::StartWithWindows(number != 0),
            WM_COPYDATA => Event::Letter(Letter::receive(lparam)?),
            CONVERT_PROGRESS => Event::Progress { wallpaper: number, percent: lparam.0 },
            PLAYER_OPENED => Event::PlayerOpened(window),
            PLAYER_SHOWING => Event::PlayerShowing(window),
            PLAYER_ASLEEP => Event::PlayerAsleep { player: window, position: lparam.0 as u64 },
            PLAYER_STUMBLES => Event::PlayerStumbles(window),
            TRAY_EVENT => match lparam.0 as u32 & 0xFFFF {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => Event::OpenPanel,
                WM_CONTEXTMENU => Event::OpenMenu,
                _ => return None,
            },
            // `WM_CLOSE` comes from Task Manager and from installers.
            QUIT | WM_CLOSE => Event::Quit,
            WM_DISPLAYCHANGE => Event::ScreensChanged,
            WM_WTSSESSION_CHANGE => Event::SessionChanged(number),
            WM_POWERBROADCAST if number == PBT_POWERSETTINGCHANGE => {
                // SAFETY: for this message `lparam` points to such a structure.
                let change = unsafe { (lparam.0 as *const POWERBROADCAST_SETTING).as_ref()? };
                Event::PowerChanged { setting: change.PowerSetting, value: change.Data[0] }
            }
            message if message == self.taskbar_created => Event::ExplorerStarted,
            _ => return None,
        })
    }
}

/// A click on the icon with the keyboard. Missing from the `windows` crate.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

impl Handler for Events {
    fn on_message(&self, _: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let event = self.translate(message, wparam, lparam)?;
        self.queue.borrow_mut().push_back(event);
        Some(LRESULT(1))
    }
}
