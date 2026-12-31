//! Which Windows this is. Only for the log.

use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};

/// Windows 11 calls itself 10.0 as well. Its builds begin with 22000.
pub fn version() -> String {
    let mut windows = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // It says the truth to those who mention Windows 10 in their manifest.
    let _ = unsafe { GetVersionExW(&mut windows) };
    format!("Windows {}.{}.{}", windows.dwMajorVersion, windows.dwMinorVersion, windows.dwBuildNumber)
}
