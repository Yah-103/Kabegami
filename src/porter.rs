//! The porter role: gets one video converted without ever looking into it.
//!
//! ```text
//! Guardian -> Porter -> Converter (locked up)
//! ```
//!
//! The converter reads files from strangers, so it lives in a sandbox where it
//! can do nothing but convert. The porter stands in front of the door. It opens
//! the files that the converter needs, hands them in, passes on what it hears,
//! and clears up afterwards. It does not trust the converter: that one may have
//! been taken over by a clever video, or be busy with one that never ends.

use crate::converter::news::Inbox;
use crate::converter::{Failure, Task};
use crate::messages::{self, CONVERT_PROGRESS};
use crate::pack::PackReader;
use crate::platform::sandbox::{Guest, Sandbox};
use crate::platform::{log, paths, process, screens};
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Storage::FileSystem::*;
use windows::core::HSTRING;

/// What the guardian asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: u32,
    /// The window that hears about the progress.
    pub guardian: HWND,
    /// False if there is a copy already, and only the guardian wants a better one.
    pub is_asked_for: bool,
    pub source: PathBuf,
}

impl Job {
    pub fn to_arguments(&self) -> Vec<OsString> {
        let guardian = (self.guardian.0 as isize).to_string();
        let numbers = [self.id.to_string(), guardian, self.is_asked_for.to_string()];
        numbers.into_iter().map(OsString::from).chain([self.source.clone().into()]).collect()
    }

    pub fn from_arguments(arguments: &[OsString]) -> Option<Self> {
        let [id, guardian, is_asked_for, source] = arguments else { return None };
        let guardian: isize = guardian.to_str()?.parse().ok()?;
        Some(Self {
            id: id.to_str()?.parse().ok()?,
            guardian: HWND(guardian as *mut _),
            is_asked_for: is_asked_for.to_str()?.parse().ok()?,
            source: source.into(),
        })
    }
}

/// Why the converter has brought no pack.
#[derive(Debug, PartialEq)]
enum End {
    /// It says so itself.
    Failure(Failure),
    /// It has crashed, or it hangs.
    Accident,
}

impl From<Failure> for End {
    fn from(failure: Failure) -> Self {
        Self::Failure(failure)
    }
}

pub fn run(job: &Job) -> Result<(), Failure> {
    // The converter inherits this.
    process::let_others_go_first();
    let unfinished = paths::unfinished_pack_file(job.id);
    let mut end = convert(job, &unfinished, true);
    if end == Err(End::Accident) {
        // Most likely that was the driver of the graphics card.
        log::line("the converter has had an accident, so once more without the graphics card");
        end = convert(job, &unfinished, false);
    }
    let result = end.map_err(|end| match end {
        End::Failure(failure) => failure,
        End::Accident => Failure::Damaged,
    });
    let result = result.and_then(|()| {
        PackReader::open(&unfinished).map_err(|error| failed("the converter made no pack", error, Failure::Damaged))?;
        // A pack appears under its real name only when it is complete.
        std::fs::rename(&unfinished, paths::pack_file(job.id)).map_err(cannot_write)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&unfinished);
    }
    result
}

fn convert(job: &Job, unfinished: &Path, may_use_card: bool) -> Result<(), End> {
    let no_sandbox = |error| failed("no sandbox", error, Failure::NoSandbox);
    let video = open_video(&job.source).map_err(|error| failed("cannot open the video", error, Failure::NotHere))?;
    if !job.is_asked_for && is_in_the_cloud(&video) {
        log::line("the video is in the cloud, and nobody has asked for a download");
        return Err(Failure::NotHere.into());
    }
    let (inbox, news) = io::pipe().map_err(cannot_write)?;
    let task = Task {
        video,
        pack: File::create(unfinished).map_err(cannot_write)?,
        cover: File::create(paths::thumbnail_file(job.id)).map_err(cannot_write)?,
        news: OwnedHandle::from(news).into(),
        room: room(unfinished),
        may_use_card,
        screens: screens::sizes(),
    };
    let sandbox = Sandbox::new().map_err(no_sandbox)?;
    let converter =
        sandbox.spawn(&format!("--convert {}", task.to_arguments()), &task.handles()).map_err(no_sandbox)?;
    // The converter has its own by now.
    drop(task);
    wait_for(&converter, job, unfinished, Inbox::new(inbox))
}

/// Opens a file, and nothing else that can have a name on Windows.
fn open_video(path: &Path) -> io::Result<File> {
    // Behind some names there is another program. It may learn who we are, but
    // not act in our name.
    let file = File::options().read(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(path)?;
    let is_on_a_disk = unsafe { GetFileType(HANDLE(file.as_raw_handle())) } == FILE_TYPE_DISK;
    if is_on_a_disk && file.metadata()?.is_file() { Ok(file) } else { Err(io::ErrorKind::InvalidInput.into()) }
}

/// True for a file that Windows would have to download first. OneDrive has many
/// of them. They look like all others, and whoever reads one gets it fetched.
fn is_in_the_cloud(file: &File) -> bool {
    let is_elsewhere = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_OFFLINE;
    file.metadata().is_ok_and(|facts| facts.file_attributes() & is_elsewhere.0 != 0)
}

/// Passes on the news until the converter has finished, or until it is clear
/// that it never will.
fn wait_for(converter: &Guest, job: &Job, pack: &Path, mut inbox: Inbox) -> Result<(), End> {
    const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(100);
    /// Three minutes without a single new frame. Counted in looks and not with
    /// a clock, because the computer may sleep in between.
    const PATIENCE: u32 = 1800;
    /// Windows gets into trouble when a disk is full to the last byte.
    const SPACE_FOR_OTHERS: u64 = 512 << 20;

    let (mut size, mut looks_without_growth) = (0, 0);
    loop {
        let exit_code = converter.wait(TIME_BETWEEN_LOOKS);
        let news = inbox.look();
        for note in news.notes {
            log::line_from("converter", &note);
        }
        if let Some(percent) = news.percent {
            messages::post(job.guardian, CONVERT_PROGRESS, job.id as usize, percent as isize);
        }
        if let Some(code) = exit_code {
            let Some(failure) = Failure::from_exit_code(code) else { return Ok(()) };
            log::line(&format!("wallpaper {} failed: {failure:?} ({code:#x})", job.id));
            // With any other number it did not get to say anything.
            let is_its_own_word = failure as u32 == code;
            return Err(if is_its_own_word { End::Failure(failure) } else { End::Accident });
        }

        let new_size = std::fs::metadata(pack).map_or(0, |file| file.len());
        looks_without_growth = if new_size == size { looks_without_growth + 1 } else { 0 };
        size = new_size;
        if looks_without_growth == PATIENCE {
            log::line("the converter does not get any further");
            return Err(End::Accident);
        }
        if free_space(pack) < SPACE_FOR_OTHERS {
            log::line("the disk is almost full");
            return Err(Failure::DiskFull.into());
        }
    }
}

/// How many bytes an exact copy may take in the place of `file`. Even a long
/// video must not fill the disk of somebody who only wants a wallpaper.
fn room(file: &Path) -> u64 {
    const MOST: u64 = 1 << 30;
    (free_space(file) / 4).min(MOST)
}

/// On the disk of `file`, in bytes.
fn free_space(file: &Path) -> u64 {
    let folder = HSTRING::from(file.parent().unwrap_or(file));
    let mut free = u64::MAX;
    let _ = unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) };
    free
}

fn cannot_write(error: io::Error) -> Failure {
    failed("cannot write", error, Failure::DiskFull)
}

fn failed(what: &str, error: impl std::fmt::Display, failure: Failure) -> Failure {
    log::line(&format!("{what}: {error}"));
    failure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_survives_the_command_line() {
        for is_asked_for in [true, false] {
            let source = r"D:\مقاطع\بحر هادي.mp4".into();
            let job = Job { id: 7, guardian: HWND(0x1234 as *mut _), is_asked_for, source };
            assert_eq!(Job::from_arguments(&job.to_arguments()), Some(job));
        }
        assert_eq!(Job::from_arguments(&[]), None);
    }

    #[test]
    fn only_real_files_are_opened() {
        let open = |name: &str| open_video(Path::new(name)).is_ok();
        assert!(open_video(&std::env::current_exe().unwrap()).is_ok());
        assert!(!open(r"C:\Windows"), "a folder");
        assert!(!open(r"C:\no such file.mp4"));
        assert!(!open("http://127.0.0.1/video.mp4"), "a web address");
        assert!(!open("NUL") && !open(r"\\.\NUL") && !open("CON"), "a device");
        assert!(!open(r"\\.\pipe\lsass") && !open(r"\\.\pipe\srvsvc"), "another program");
    }

    #[test]
    fn nothing_is_downloaded_unasked() {
        let path = std::env::temp_dir().join(format!("kabegami-porter-test-{}.mp4", std::process::id()));
        std::fs::write(&path, "video").unwrap();
        assert!(!is_in_the_cloud(&open_video(&path).unwrap()));
        // The sign that OneDrive uses can only be set by Windows itself.
        unsafe { SetFileAttributesW(&HSTRING::from(path.as_path()), FILE_ATTRIBUTE_OFFLINE).unwrap() };
        assert!(is_in_the_cloud(&open_video(&path).unwrap()));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn there_is_space_on_the_disk() {
        assert!((1..u64::MAX).contains(&free_space(&std::env::current_exe().unwrap())));
    }
}
