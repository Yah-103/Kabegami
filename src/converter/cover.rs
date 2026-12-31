//! Picks the picture for the wallpaper's card.
//!
//! Many videos fade in from black, and a black card tells the user nothing. So
//! we look at a few frames until one is bright enough.

use super::media::pixels;
use crate::picture::{Nv12, Picture};
use crate::platform::geometry::Size;
use std::fs::File;
use std::io::Seek;
use windows::Win32::Media::MediaFoundation::IMFSample;

/// The card is square, and large enough for 200% display scaling.
const COVER: Size = Size { width: 384, height: 384 };
/// Average brightness, 0 to 255.
const BRIGHT_ENOUGH: f32 = 40.0;
const TIME_BETWEEN_LOOKS: i64 = 5_000_000; // half a second
const LOOKS: u32 = 20;

pub struct CoverPicker<'a> {
    file: &'a File,
    looks: u32,
    next_look: i64,
    /// How bright the picture in the file is.
    best: Option<f32>,
}

impl<'a> CoverPicker<'a> {
    pub fn new(file: &'a File) -> Self {
        Self { file, looks: 0, next_look: 0, best: None }
    }

    /// Shows a frame to the picker. It ignores most of them.
    pub fn look(&mut self, frame: &IMFSample, size: Size, time: i64) {
        if self.looks == LOOKS || time < self.next_look {
            return;
        }
        self.looks += 1;
        self.next_look = time + TIME_BETWEEN_LOOKS;
        let small = pixels(frame, size, |frame: &Nv12| Picture::from_frame(frame, COVER));
        let Ok(small) = small else { return };
        let brightness = small.brightness();
        if self.best.is_none_or(|best| brightness > best) {
            // Saved right away, so the card shows it while we are still busy.
            // All of them are equally long, so the new one covers the old one.
            let _ = self.file.rewind().and_then(|()| small.save(&mut self.file));
            self.best = Some(brightness);
        }
        if brightness > BRIGHT_ENOUGH {
            self.looks = LOOKS;
        }
    }
}
