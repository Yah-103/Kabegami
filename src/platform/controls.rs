//! The modern tooltips and message boxes of Windows.
//!
//! Windows still has the old ones too, and a program gets the modern ones only
//! if it asks for them. Nearly everybody does that in the manifest of the exe.
//! But when Windows reads such a wish, it also reads files that lie next to the
//! exe, and one of them can say that the library with the controls lies there as
//! well. It would run inside of us. So we ask while we are running, with
//! a manifest that lies in the folder of Windows.

use windows::Win32::Foundation::{ERROR_PATH_NOT_FOUND, MAX_PATH};
use windows::Win32::System::ApplicationInstallationAndServicing::{ACTCTXW, ActivateActCtx, CreateActCtxW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::WindowsProgramming::ACTCTX_FLAG_RESOURCE_NAME_VALID;
use windows::core::{HSTRING, PCWSTR, Result};

/// Everything that this thread opens from now on looks modern. If Windows does
/// not want to, it looks old and works just as well, so nobody has to know.
pub fn use_modern_ones() {
    let _ = ask_for_them();
}

fn ask_for_them() -> Result<()> {
    /// The number of a manifest in `shell32.dll` that asks for the modern controls
    /// and for nothing else.
    const MANIFEST: usize = 124;
    let mut folder = [0; MAX_PATH as usize];
    let length = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
    let folder = folder.get(..length).filter(|folder| !folder.is_empty()).ok_or(ERROR_PATH_NOT_FOUND)?;
    let library = HSTRING::from(format!(r"{}\shell32.dll", String::from_utf16_lossy(folder)));
    let wish = ACTCTXW {
        cbSize: size_of::<ACTCTXW>() as u32,
        dwFlags: ACTCTX_FLAG_RESOURCE_NAME_VALID,
        lpSource: PCWSTR(library.as_ptr()),
        lpResourceName: PCWSTR(MANIFEST as *const u16),
        ..Default::default()
    };
    // Nobody takes it back. It ends with the thread.
    let mut cookie = 0;
    unsafe { ActivateActCtx(Some(CreateActCtxW(&wish)?), &mut cookie) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::window::ONE_AT_A_TIME;
    use windows::Win32::UI::Controls::{CCM_GETVERSION, TOOLTIPS_CLASSW};
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn the_exe_itself_asks_for_nothing() {
        let manifest = include_str!("../../assets/app.manifest");
        assert!(!manifest.contains("<dependency>") && !manifest.contains("<file"));
    }

    #[test]
    fn windows_gives_us_the_modern_ones() {
        let _turn = ONE_AT_A_TIME.lock();
        ask_for_them().unwrap();
        let version = unsafe {
            let style = WINDOW_EX_STYLE::default();
            let tooltip =
                CreateWindowExW(style, TOOLTIPS_CLASSW, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).unwrap();
            let version = SendMessageW(tooltip, CCM_GETVERSION, None, None);
            DestroyWindow(tooltip).unwrap();
            version
        };
        assert_eq!(version.0, 6);
    }
}
