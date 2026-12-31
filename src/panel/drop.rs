//! Files that are dropped on the window.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};

/// The names that come with a `WM_DROPFILES` message.
pub fn files(drop: HDROP) -> Vec<OsString> {
    unsafe {
        let count = if is_whole(drop) { DragQueryFileW(drop, u32::MAX, None) } else { 0 };
        let path = |index| {
            let mut path = vec![0; DragQueryFileW(drop, index, None) as usize + 1];
            let length = DragQueryFileW(drop, index, Some(&mut path)) as usize;
            OsString::from_wide(&path[..length])
        };
        let files = (0..count).map(path).collect();
        DragFinish(drop);
        files
    }
}

/// `DragQueryFileW` reads one name after the other and never looks where the
/// memory ends. Every program can send us a message that looks like a drop, so
/// somebody has to look before.
unsafe fn is_whole(drop: HDROP) -> bool {
    let memory = HGLOBAL(drop.0);
    unsafe {
        let start = GlobalLock(memory) as *const u8;
        if start.is_null() {
            return false;
        }
        let answer = ends_inside(std::slice::from_raw_parts(start, GlobalSize(memory)));
        let _ = GlobalUnlock(memory);
        answer
    }
}

/// True if the list of names begins and ends in this memory. It is laid out like
/// `DROPFILES` in `shlobj_core.h`: the place of the first name, a point, a flag,
/// and one more flag that says whether a letter has one byte or two. There is a
/// zero after every name, and another zero after the last one.
fn ends_inside(memory: &[u8]) -> bool {
    let Some((&[a, b, c, d, .., e, f, g, h], _)) = memory.split_first_chunk::<20>() else { return false };
    let names = memory.get(u32::from_le_bytes([a, b, c, d]) as usize..).unwrap_or_default();
    let letter_bytes = if [e, f, g, h] == [0; 4] { 1 } else { 2 };
    let mut zeros = 0;
    names.chunks_exact(letter_bytes).any(|letter| {
        zeros = if letter.iter().all(|byte| *byte == 0) { zeros + 1 } else { 0 };
        zeros == 2
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};

    fn drop_of(first_name: u32, is_wide: bool, names: &str) -> Vec<u8> {
        let mut memory = [first_name, 0, 0, 0, is_wide as u32].map(u32::to_le_bytes).concat();
        match is_wide {
            true => memory.extend(names.encode_utf16().flat_map(u16::to_le_bytes)),
            false => memory.extend(names.as_bytes()),
        }
        memory
    }

    #[test]
    fn a_real_drop_arrives() {
        let content = drop_of(20, true, "D:\\بحر هادي.mp4\0C:\\sea.mkv\0\0");
        let files = unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, content.len()).unwrap();
            std::ptr::copy_nonoverlapping(content.as_ptr(), GlobalLock(memory) as *mut u8, content.len());
            let _ = GlobalUnlock(memory);
            files(HDROP(memory.0))
        };
        assert_eq!(files, ["D:\\بحر هادي.mp4", "C:\\sea.mkv"]);
    }

    #[test]
    fn a_list_must_begin_and_end_in_its_memory() {
        let names = "a.mp4\0b.mp4\0\0";
        assert!(ends_inside(&drop_of(20, true, names)) && ends_inside(&drop_of(20, false, names)));
        assert!(!ends_inside(&drop_of(20, true, "a.mp4\0b.mp4")), "it never ends");
        assert!(!ends_inside(&drop_of(20, false, "a.mp4\0b.mp4\0")));
        for far_away in [47, 48, 1000, 0x7FFF_FFF0, u32::MAX] {
            assert!(!ends_inside(&drop_of(far_away, true, names)), "the names begin behind the end");
        }
        assert!(!ends_inside(&drop_of(20, true, names)[..19]) && !ends_inside(&[]), "not even a header");
    }
}
