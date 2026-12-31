//! Lets Media Foundation read a file that is already open.
//!
//! It would rather have a path or a web address and open that by itself. But a
//! process in the sandbox cannot open anything. This also means that a file can
//! never talk Windows into loading a second one, from the internet for example.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::{IMFByteStream, MFCreateMFByteStreamOnStream};
use windows::Win32::System::Com::*;
use windows::core::{HRESULT, Ref, Result, implement};

/// `file` keeps its own position to itself, so the same one can be read by
/// several streams.
pub fn open(file: File) -> Result<IMFByteStream> {
    let length = file.metadata()?.len();
    let stream: IStream = FileStream { file, length, position: Mutex::new(0) }.into();
    unsafe { MFCreateMFByteStreamOnStream(&stream) }
}

#[implement(IStream)]
struct FileStream {
    file: File,
    length: u64,
    position: Mutex<u64>,
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, target: *mut c_void, length: u32, read: *mut u32) -> HRESULT {
        if target.is_null() {
            return STG_E_INVALIDPOINTER;
        }
        // SAFETY: the caller promises room for `length` bytes.
        let target = unsafe { std::slice::from_raw_parts_mut(target as *mut u8, length as usize) };
        let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
        let mut done = 0;
        while done < target.len() {
            match self.file.seek_read(&mut target[done..], *position) {
                Ok(0) => break,
                Ok(count) => {
                    done += count;
                    *position += count as u64;
                }
                Err(_) => return STG_E_READFAULT,
            }
        }
        if !read.is_null() {
            unsafe { *read = done as u32 };
        }
        if done == target.len() { S_OK } else { S_FALSE }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for FileStream_Impl {
    fn Seek(&self, distance: i64, origin: STREAM_SEEK, new_position: *mut u64) -> Result<()> {
        let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
        let start = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *position,
            _ => self.length,
        };
        *position = start.checked_add_signed(distance).ok_or(STG_E_INVALIDFUNCTION)?;
        if !new_position.is_null() {
            unsafe { *new_position = *position };
        }
        Ok(())
    }

    fn Stat(&self, facts: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if facts.is_null() {
            return Err(STG_E_INVALIDPOINTER.into());
        }
        unsafe { facts.write(STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: self.length, ..Default::default() }) };
        Ok(())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    // Nobody needs these to read a file.

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_reads_like_the_file() {
        let path = std::env::temp_dir().join(format!("kabegami-stream-test-{}.bin", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let file = File::open(&path).unwrap();
        let stream: IStream = FileStream { file, length: 10, position: Mutex::new(0) }.into();
        let read = |count: u32| {
            let (mut bytes, mut length) = (vec![0; count as usize], 0);
            let result = unsafe { stream.Read(bytes.as_mut_ptr().cast(), count, Some(&mut length)) };
            bytes.truncate(length as usize);
            (result, bytes)
        };
        let seek = |distance, origin| {
            let mut position = 0;
            unsafe { stream.Seek(distance, origin, Some(&mut position)) }.map(|()| position)
        };
        assert_eq!(read(4), (S_OK, b"0123".to_vec()));
        assert_eq!(seek(2, STREAM_SEEK_CUR).unwrap(), 6);
        assert_eq!(read(9), (S_FALSE, b"6789".to_vec()), "less than asked for at the end");
        assert_eq!(seek(-3, STREAM_SEEK_END).unwrap(), 7);
        assert_eq!(seek(i64::MAX, STREAM_SEEK_SET).unwrap(), i64::MAX as u64);
        assert_eq!(read(4).1, b"", "nothing behind the end");
        assert!(seek(-1, STREAM_SEEK_SET).is_err(), "nothing in front of the start");
        drop(stream);
        std::fs::remove_file(path).unwrap();
    }
}
