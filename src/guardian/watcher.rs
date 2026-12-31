//! Notices when something about the visible desktop may have changed.
//!
//! Windows tells us about the interesting moments, so there is no need to look
//! many times per second. The guardian's slow timer catches the rest.

use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Set by the hooks. They run on our own thread, while it fetches messages.
static HAS_CHANGED: AtomicBool = AtomicBool::new(false);

pub struct Watcher {
    /// Follows the window in front while its size changes.
    front: HWINEVENTHOOK,
    front_thread: u32,
}

impl Watcher {
    /// The hooks live as long as the guardian, nobody ever removes them.
    pub fn start() -> Self {
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            hook(first, last, 0);
        }
        Self { front: HWINEVENTHOOK::default(), front_thread: 0 }
    }

    /// Maximizing and leaving full screen are only visible as "the window has
    /// a new place". Listening to that for all programs would wake us for every
    /// move of every window, so we listen to the program in front only.
    pub fn follow_front_window(&mut self) {
        let thread = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), None) };
        if thread != self.front_thread {
            if !self.front.is_invalid() {
                let _ = unsafe { UnhookWinEvent(self.front) };
            }
            self.front_thread = thread;
            self.front = if thread == 0 {
                HWINEVENTHOOK::default()
            } else {
                hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, thread)
            };
        }
    }

    /// Has anything happened since the last time we asked?
    pub fn has_seen_change(&self) -> bool {
        HAS_CHANGED.swap(false, Ordering::Relaxed)
    }
}

fn hook(first: u32, last: u32, thread: u32) -> HWINEVENTHOOK {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, thread, flags) }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, _: HWND, object: i32, child: i32, _: u32, _: u32) {
    // Carets, scroll bars and buttons move too, but they cover nothing.
    if object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 {
        HAS_CHANGED.store(true, Ordering::Relaxed);
    }
}
