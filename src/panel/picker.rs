//! The file dialog of Windows, set up for videos and GIFs.

use crate::platform::log;
use crate::words::Words;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

/// What people usually have and the converter can open. "All files" is there for
/// the rest.
const VIDEO_FILES: PCWSTR = w!("*.mp4;*.gif;*.mkv;*.webm;*.mov;*.avi;*.wmv;*.m4v;*.ts;*.m2ts;*.3gp;*.asf");

/// Returns when the user has chosen a video or closed the dialog.
pub fn choose_video(owner: HWND, words: &Words) -> Option<OsString> {
    match ask(owner, words) {
        Ok(video) => Some(video),
        // Windows calls it an error when the user changes their mind.
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => None,
        Err(error) => {
            log::line(&format!("the file dialog did not work: {error}"));
            None
        }
    }
}

fn ask(owner: HWND, words: &Words) -> Result<OsString> {
    let (videos, all_files) = (HSTRING::from(words.videos), HSTRING::from(words.all_files));
    let types = [
        COMDLG_FILTERSPEC { pszName: PCWSTR(videos.as_ptr()), pszSpec: VIDEO_FILES },
        COMDLG_FILTERSPEC { pszName: PCWSTR(all_files.as_ptr()), pszSpec: w!("*.*") },
    ];
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(&HSTRING::from(words.add))?;
        dialog.SetFileTypes(&types)?;
        // Only used the first time. After that Windows remembers the folder.
        if let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let _ = dialog.SetDefaultFolder(&folder);
        }
        dialog.Show(Some(owner))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let video = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(video)
    }
}
