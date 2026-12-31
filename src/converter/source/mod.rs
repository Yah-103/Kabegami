//! Where the pictures of a light copy come from.
//!
//! ```text
//! a video -> Video (Media Foundation reads and resizes) --------------------\
//!                                                                             > Encoder
//! a GIF   -> Gif (blocks -> LZW -> canvas) -> Resizer (resize) -> paint ----/
//! ```

mod gif;
mod paint;
mod resize;
mod stream;
mod video;

use super::media::Worker;
use crate::platform::geometry::Size;
use gif::Gif;
use std::fs::File;
use std::os::windows::fs::FileExt;
use video::Video;
use windows::Win32::Media::MediaFoundation::{IMFMediaType, IMFSample};
use windows::core::Result;

/// A file that gives us one picture after the other.
pub trait Source {
    fn facts(&self) -> &Facts;

    /// Chooses how big the pictures will be, and says what type they have. Must
    /// be called once before the first of them.
    fn deliver(&mut self, size: Size) -> Result<IMFMediaType>;

    /// `None` at the end of the file.
    fn next(&mut self) -> Result<Option<Picture>>;
}

/// Blue, green, red, and one byte that means nothing. Windows likes it like that.
type Pixel = [u8; 4];

/// What a file says about itself.
pub struct Facts {
    /// Width and height as a person sees it.
    pub size: Size,
    /// Pictures per second as a fraction.
    pub frame_rate: (u32, u32),
    /// In 100 ns, 0 if the file does not say.
    pub duration: i64,
    /// How many times as wide and high as in the file the pictures may become.
    pub most_scale: f64,
}

/// One picture, the way an encoder takes it.
pub struct Picture {
    pub frame: IMFSample,
    /// When it appears, in 100 ns.
    pub time: i64,
    /// How long it stays if nothing comes after it.
    pub length: i64,
}

/// How many threads a picture with so many `pixels` is worth.
fn threads_for(pixels: usize) -> usize {
    /// For less work than this it takes longer to start one.
    const WORTH_A_THREAD: usize = 1 << 17;
    let processors = std::thread::available_parallelism().map_or(1, |count| count.get());
    processors.min(pixels / WORTH_A_THREAD).max(1)
}

/// The name of a file may say anything, so only its first bytes count.
pub fn open(file: File, worker: &Worker) -> Result<Box<dyn Source>> {
    let mut signature = [0; gif::SIGNATURE_BYTES];
    let is_whole = file.seek_read(&mut signature, 0)? == signature.len();
    if is_whole && gif::is_gif(&signature) {
        Ok(Box::new(Gif::open(file)?))
    } else {
        Ok(Box::new(Video::open(file, worker)?))
    }
}
