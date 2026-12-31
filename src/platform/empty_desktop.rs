//! A desktop with nothing on it, where nobody types.
//!
//! On the desktop of the user, a process can take pictures of the screen, or
//! open a window that asks for a password. A process that we lock up has no
//! business there. Another desktop alone would not keep it away, because the
//! way back is open to everybody. So this one is in a "window station" of its
//! own, and from there the one of the user cannot be found. Browsers do the
//! same with the processes that read web pages.

use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::WindowsAndMessaging::{WINSTA_CREATEDESKTOP, WINSTA_READATTRIBUTES};
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR, Result};

pub struct EmptyDesktop {
    /// The way to it, for `CreateProcessW`.
    pub path: HSTRING,
    // Windows keeps them for as long as somebody has them open.
    _desktop: Owned<HDESK>,
    _station: Owned<HWINSTA>,
}

impl EmptyDesktop {
    /// Only the user and `guest` may use it.
    pub fn new(name: PCWSTR, guest: PSID) -> Result<Self> {
        unsafe {
            let ours = GetProcessWindowStation()?;
            // Windows chooses the name, and everybody who asks gets the same
            // station. So it needs the usual rights, or we would lock out a
            // browser that starts at this moment.
            let rights = rights_of(HANDLE(ours.0))?;
            let access = (WINSTA_CREATEDESKTOP | WINSTA_READATTRIBUTES) as u32;
            let station = CreateWindowStationW(None, 0, access, Some(&attributes(rights.as_ptr().cast())))?;
            let station = Owned::new(station);

            let rights = rights_for(guest)?;
            // Desktops can only be made in the station where we are.
            SetProcessWindowStation(*station)?;
            let desktop =
                CreateDesktopW(name, None, None, Default::default(), GENERIC_ALL.0, Some(&attributes(rights.0)));
            SetProcessWindowStation(ours)?;

            let path = HSTRING::from(format!("{}\\{}", name_of(*station)?, name.display()));
            Ok(Self { path, _desktop: Owned::new(desktop?), _station: station })
        }
    }
}

/// Everything is allowed to the owner, which is the user, and to `guest`.
unsafe fn rights_for(guest: PSID) -> Result<Owned<HLOCAL>> {
    let (mut guest_in_words, mut rights) = (PWSTR::null(), PSECURITY_DESCRIPTOR::default());
    unsafe {
        ConvertSidToStringSidW(guest, &mut guest_in_words)?;
        let words = HSTRING::from(format!("D:(A;;GA;;;OW)(A;;GA;;;{})", guest_in_words.display()));
        drop(Owned::new(HLOCAL(guest_in_words.0.cast())));
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&words, SDDL_REVISION_1, &mut rights, None)?;
        Ok(Owned::new(HLOCAL(rights.0)))
    }
}

/// Who may do what with a window station or a desktop.
unsafe fn rights_of(object: HANDLE) -> Result<Vec<usize>> {
    let mut length = 0;
    unsafe {
        // This call fails, but it tells how much memory the answer needs.
        let _ = GetUserObjectSecurity(object, &DACL_SECURITY_INFORMATION.0, None, 0, &mut length);
        let mut rights = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let target = PSECURITY_DESCRIPTOR(rights.as_mut_ptr().cast());
        GetUserObjectSecurity(object, &DACL_SECURITY_INFORMATION.0, Some(target), length, &mut length)?;
        Ok(rights)
    }
}

fn attributes(rights: *const c_void) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rights.cast_mut(),
        bInheritHandle: false.into(),
    }
}

unsafe fn name_of(station: HWINSTA) -> Result<String> {
    let mut name = [0u16; 64];
    let target = name.as_mut_ptr().cast();
    unsafe {
        GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, Some(target), size_of_val(&name) as u32, None)?;
        Ok(PCWSTR(name.as_ptr()).display().to_string())
    }
}
