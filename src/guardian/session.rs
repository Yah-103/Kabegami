//! Is anybody sitting in front of this computer, and is its battery low?

use windows::Win32::Foundation::*;
use windows::Win32::System::Power::RegisterPowerSettingNotification;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::SystemServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::GUID;

pub struct Session {
    pub is_display_on: bool,
    pub is_locked: bool,
    pub is_saving_battery: bool,
}

impl Session {
    /// Asks Windows to report changes to `guardian`. For the power settings it
    /// also reports how things are right now.
    pub fn watch(guardian: HWND) -> Self {
        unsafe {
            let _ = WTSRegisterSessionNotification(guardian, NOTIFY_FOR_THIS_SESSION);
            for setting in [GUID_SESSION_DISPLAY_STATUS, GUID_POWER_SAVING_STATUS] {
                let _ = RegisterPowerSettingNotification(HANDLE(guardian.0), &setting, DEVICE_NOTIFY_WINDOW_HANDLE);
            }
        }
        Self { is_display_on: true, is_locked: false, is_saving_battery: false }
    }

    /// Somebody uses this computer through Remote Desktop. Video over the
    /// network would only slow them down.
    pub fn is_remote(&self) -> bool {
        unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
    }

    /// For `WM_WTSSESSION_CHANGE`.
    pub fn on_session_change(&mut self, event: u32) {
        match event {
            // Switching to another user hides us just like locking does.
            WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT => self.is_locked = true,
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT => self.is_locked = false,
            _ => {}
        }
    }

    pub fn on_power_change(&mut self, setting: GUID, value: u8) {
        match setting {
            GUID_SESSION_DISPLAY_STATUS => self.is_display_on = value != 0,
            GUID_POWER_SAVING_STATUS => self.is_saving_battery = value != 0,
            _ => {}
        }
    }
}
