//! Starting with Windows: one entry in the user's own `Run` key. It is the
//! place where Task Manager shows it, so it can be switched off there too.

use super::log;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

// The unit tests must never touch the entry of whoever runs them.
#[cfg(not(test))]
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
#[cfg(test)]
const RUN_KEY: PCWSTR = w!(r"Software\Kabegami tests\Run");

/// Task Manager does not touch the entry when somebody switches it off there.
/// It writes the decision down here, under the same name.
#[cfg(not(test))]
const DECISIONS_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
#[cfg(test)]
const DECISIONS_KEY: PCWSTR = w!(r"Software\Kabegami tests\Decisions");

const ENTRY: PCWSTR = w!("Kabegami");

/// Is Windows really going to start us?
pub fn is_on() -> bool {
    let entry = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, ENTRY, RRF_RT_REG_SZ, None, None, None) };
    entry.is_ok() && !is_off_in_task_manager()
}

fn is_off_in_task_manager() -> bool {
    // A few flags and a date. The first bit means "off".
    let mut decision = [0u8; 12];
    let mut size = size_of_val(&decision) as u32;
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            DECISIONS_KEY,
            ENTRY,
            RRF_RT_REG_BINARY,
            None,
            Some(decision.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    decision[0] & 1 == 1
}

/// The user has just asked us to start with Windows. What they once decided in
/// Task Manager is out of date, and Windows would still stick to it.
pub fn forget_task_manager() {
    // Fails when there is no decision, which is what we want anyway.
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, DECISIONS_KEY, ENTRY) };
}

/// Also corrects the path, in case the exe has been moved.
pub fn set(is_wanted: bool) {
    // The entry under the name before the rename would start the old program.
    let old = windows::core::HSTRING::from(crate::app::OLD_NAME);
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &old) };
    let result = if is_wanted {
        let Ok(exe) = std::env::current_exe() else { return };
        let mut command = std::ffi::OsString::from("\"");
        command.push(exe);
        command.push("\" --background");
        let command: Vec<u16> = command.encode_wide().chain([0]).collect();
        let bytes = size_of_val(command.as_slice()) as u32;
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, ENTRY, REG_SZ.0, Some(command.as_ptr() as *const _), bytes)
        }
        .ok()
    } else {
        // Fails when there is no entry, which is what we want anyway.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, ENTRY) };
        Ok(())
    };
    if let Err(error) = result {
        log::line(&format!("cannot change the start with Windows: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Task Manager writes.
    fn decide_in_task_manager(first_byte: u8) {
        let decision = [first_byte, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        let place = Some(decision.as_ptr().cast());
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, DECISIONS_KEY, ENTRY, REG_BINARY.0, place, 12) }.ok().unwrap();
    }

    #[test]
    fn it_tells_what_windows_is_going_to_do() {
        let delete_everything = || unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, w!(r"Software\Kabegami tests")) };
        let _ = delete_everything();
        assert!(!is_on(), "nothing is there yet");
        set(true);
        assert!(is_on());

        decide_in_task_manager(3);
        assert!(!is_on(), "switched off in Task Manager");
        set(true);
        assert!(!is_on(), "every start of the program writes the entry again, and that must not change it");
        decide_in_task_manager(2);
        assert!(is_on(), "switched on again in Task Manager");

        decide_in_task_manager(3);
        forget_task_manager();
        assert!(is_on(), "the user has asked for it in our window");
        set(false);
        assert!(!is_on());
        delete_everything().ok().unwrap();
    }
}
