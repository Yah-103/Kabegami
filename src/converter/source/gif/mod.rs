//! Animated GIFs.
//!
//! Windows can read them, but only the pictures as they are stored: small
//! pieces that have to be drawn over each other. So we read them ourselves, and
//! that is all the more reason to do it in the sandbox.

mod blocks;
mod canvas;
mod lzw;

use super::paint::paint;
use super::resize::{Look, Resizer};
use super::{Facts, Picture, Pixel, Source};
use crate::converter::media::{bytes_of, sample, video_type};
use crate::converter::time::sane_frame_rate;
use crate::pack::LONGEST_DURATION;
use crate::platform::geometry::Size;
use blocks::{Blocks, MOST_PIXELS};
pub use blocks::{SIGNATURE_BYTES, is_gif};
use canvas::Canvas;
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::windows::fs::FileExt;
use windows::Win32::Media::MediaFoundation::{IMFMediaType, MF_E_INVALID_STREAM_DATA, MFVideoFormat_NV12};
use windows::core::{Error, Result};

const HUNDREDTH: i64 = 100_000;

pub struct Gif {
    facts: Facts,
    blocks: Blocks<BufReader<Pages>>,
    canvas: Canvas,
    /// When the next picture appears.
    time: i64,
    /// True if there is only one picture.
    is_still: bool,
    look: Look,
    resizer: Resizer,
    size: Size,
    resized: Vec<Pixel>,
}

impl Gif {
    pub fn open(file: File) -> Result<Self> {
        let blocks = || Blocks::new(BufReader::new(Pages { file: file.try_clone()?, position: 0 }));
        let mut survey = blocks()?;
        let (mut count, mut duration, (mut width, mut height)) = (0u32, 0, survey.canvas);
        while let Some(image) = survey.next(false) {
            if count == 0 {
                // Some files claim to be smaller than their own first picture.
                (width, height) = (width.max(image.left + image.width), height.max(image.top + image.height));
            }
            count = count.saturating_add(1);
            duration += length_of(image.delay);
        }
        if count == 0 || width == 0 || height == 0 || width * height > MOST_PIXELS {
            return Err(Error::new(MF_E_INVALID_STREAM_DATA, "there is no picture in this GIF"));
        }
        let is_still = count == 1;
        if is_still {
            duration = LONGEST_DURATION as i64;
        }
        let size = Size { width: width as u32, height: height as u32 };
        let milliseconds = u32::try_from(duration / 10_000).unwrap_or(u32::MAX);
        let frame_rate = sane_frame_rate(Some((count.saturating_mul(1000), milliseconds)));
        let look = look_of(blocks()?, Canvas::new(width, height));
        Ok(Self {
            facts: Facts { size, frame_rate, duration, most_scale: most_scale(size) },
            blocks: blocks()?,
            canvas: Canvas::new(width, height),
            time: 0,
            is_still,
            look,
            resizer: Resizer::new(size, size, look),
            size,
            resized: Vec::new(),
        })
    }

    fn choose_size(&mut self, size: Size) {
        self.size = size;
        self.resizer = Resizer::new(self.facts.size, size, self.look);
        self.resized = vec![Pixel::default(); size.width as usize * size.height as usize];
    }

    /// Draws the next picture into `resized`, and tells when it appears and how
    /// long it stays.
    fn draw(&mut self) -> Option<(i64, i64)> {
        let image = self.blocks.next(true)?;
        self.canvas.draw(&image);
        self.resizer.resize(&self.canvas.pixels, &mut self.resized);
        let length = if self.is_still { self.facts.duration } else { length_of(image.delay) };
        let time = self.time;
        self.time += length;
        Some((time, length))
    }
}

impl Source for Gif {
    fn facts(&self) -> &Facts {
        &self.facts
    }

    fn deliver(&mut self, size: Size) -> Result<IMFMediaType> {
        self.choose_size(size);
        unsafe { video_type(&MFVideoFormat_NV12, size, self.facts.frame_rate) }
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        let Some((time, length)) = self.draw() else { return Ok(None) };
        let frame = sample(bytes_of(self.size), |target| paint(&self.resized, self.size, target))?;
        Ok(Some(Picture { frame, time, length }))
    }
}

/// How long a picture stays, in 100 ns. All browsers agree that nobody can have
/// meant 0 or 1.
fn length_of(delay: u16) -> i64 {
    const ORDINARY: u16 = 10;
    let delay = if delay < 2 { ORDINARY } else { delay };
    (HUNDREDTH * delay as i64).min(LONGEST_DURATION as i64)
}

/// Most GIFs are small. Enlarged by us they look better than enlarged by the
/// graphics card, and they do not lose their colors: a copy only has one for
/// every four pixels.
fn most_scale(size: Size) -> f64 {
    /// More is not better any more, but it costs memory.
    const ENOUGH: Size = Size { width: 2560, height: 1440 };
    let pixels = |size: Size| size.width as f64 * size.height as f64;
    (pixels(ENOUGH) / pixels(size)).sqrt().max(1.0)
}

/// Finds out whether somebody has drawn the pixels one by one. Where one color
/// ends and another one begins, a photo or a smooth drawing has something in
/// between. Pixel art has not.
fn look_of(mut blocks: Blocks<impl Read>, mut canvas: Canvas) -> Look {
    /// After so many edges, or so many pictures, there is nothing new to learn.
    const ENOUGH_EDGES: u64 = 20_000;
    const ENOUGH_PICTURES: usize = 20;
    /// Even pixel art has a few colors that look like something in between.
    const HARD_FOR_EVERY_SOFT: u64 = 12;

    let (mut hard, mut soft) = (0, 0);
    for image in std::iter::from_fn(|| blocks.next(true)).take(ENOUGH_PICTURES) {
        canvas.draw(&image);
        for row in canvas.pixels.chunks_exact(canvas.width) {
            for neighbors in row.windows(3) {
                let &[before, here, after] = neighbors else { continue };
                if !is_edge(before, after) {
                    continue;
                }
                if here == before || here == after {
                    hard += 1;
                } else if is_between(here, before, after) {
                    soft += 1;
                }
            }
        }
        if hard + soft >= ENOUGH_EDGES {
            break;
        }
    }
    if hard > soft * HARD_FOR_EVERY_SOFT { Look::Pixels } else { Look::Smooth }
}

/// True if everybody can see the difference. Many GIFs have dots in two similar
/// colors where there is no edge at all.
fn is_edge(one: Pixel, other: Pixel) -> bool {
    const CLEARLY: u32 = 120;
    one.into_iter().zip(other).map(|(one, other)| one.abs_diff(other) as u32).sum::<u32>() > CLEARLY
}

fn is_between(color: Pixel, one: Pixel, other: Pixel) -> bool {
    let mut channels = color.into_iter().zip(one.into_iter().zip(other));
    channels.all(|(channel, (one, other))| (one.min(other)..=one.max(other)).contains(&channel))
}

/// Reads a file, but keeps the position to itself. Others may read it too.
struct Pages {
    file: File,
    position: u64,
}

impl Read for Pages {
    fn read(&mut self, target: &mut [u8]) -> std::io::Result<usize> {
        let count = self.file.seek_read(target, self.position)?;
        self.position += count as u64;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    //! None of them needs Media Foundation, because a server may not have it.

    use super::blocks::tests::{control, gif, image};
    use super::*;

    /// Writes a file, and lets `use_it` have it.
    fn with_file<T>(name: &str, content: &[u8], use_it: impl FnOnce(File) -> T) -> T {
        let path = std::env::temp_dir().join(format!("kabegami-gif-{name}-{}.gif", std::process::id()));
        std::fs::write(&path, content).unwrap();
        let result = use_it(File::open(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        result
    }

    const EVERYTHING: [u16; 4] = [0, 0, 4, 3];

    #[test]
    fn every_picture_stays_as_long_as_it_wants() {
        let picture = |delay| [control(0, delay, None), image(EVERYTHING, &[1; 12])].concat();
        let file = gif(&[0, 1, 2, 50, u16::MAX].map(picture));
        with_file("times", &file, |file| {
            let mut gif = Gif::open(file).unwrap();
            gif.choose_size(Size { width: 8, height: 6 });
            let times: Vec<_> = std::iter::from_fn(|| gif.draw()).collect();
            let hundredths = [(0, 10), (10, 10), (20, 2), (22, 50), (72, 6000)];
            assert_eq!(times, hundredths.map(|(time, length)| (time * HUNDREDTH, length * HUNDREDTH)));
            assert_eq!(gif.facts().duration, 6072 * HUNDREDTH);
            assert_eq!(gif.facts().size, Size { width: 4, height: 3 });
        });
    }

    #[test]
    fn the_pictures_have_the_size_that_was_ordered() {
        let file = gif(&[image(EVERYTHING, &[1; 12])]);
        with_file("sizes", &file, |file| {
            let mut gif = Gif::open(file).unwrap();
            gif.choose_size(Size { width: 16, height: 12 });
            assert_eq!(gif.draw(), Some((0, LONGEST_DURATION as i64)), "it need not be drawn again");
            assert_eq!(gif.resized, [[255, 255, 255, 0]; 16 * 12], "all of it is white");
            assert_eq!(gif.draw(), None);
        });
    }

    #[test]
    fn a_file_without_pictures_is_refused() {
        with_file("empty", &gif(&[]), |file| assert!(Gif::open(file).is_err()));
        with_file("flat", &gif(&[image([0, 0, 0, 0], &[])]), |file| assert!(Gif::open(file).is_ok(), "just black"));
    }

    #[test]
    fn small_pictures_may_grow() {
        let scale = |width, height| most_scale(Size { width, height });
        assert_eq!((scale(2560, 1440), scale(1280, 720), scale(640, 360)), (1.0, 2.0, 4.0));
        assert_eq!(scale(3840, 2160), 1.0, "but never have to shrink");
        assert_eq!(scale(1, 1), 1920.0);
    }

    fn look(row: impl Fn(usize) -> u8) -> Look {
        let mut canvas = Canvas::new(400, 300);
        canvas.pixels = (0..400 * 300).map(|n| [row(n % 400); 4]).collect();
        let nothing = gif(&[image([0, 0, 0, 0], &[])]);
        look_of(Blocks::new(&nothing[..]).unwrap(), canvas)
    }

    #[test]
    fn pixel_art_has_hard_edges() {
        assert_eq!(look(|x| if x % 20 < 10 { 0 } else { 255 }), Look::Pixels);
        assert_eq!(look(|x| [0, 0, 0, 0, 90, 180, 255, 255, 255, 170, 80][x % 11]), Look::Smooth);
        assert_eq!(look(|x| (x % 200) as u8), Look::Smooth, "no edges at all");
        assert_eq!(look(|x| 100 + (x * 7 % 3) as u8 * 9), Look::Smooth, "dots in similar colors");
        // One pixel between two others is often a line, and that is drawn as well.
        assert_eq!(look(|x| [50, 50, 255, 200, 200, 200, 255, 50][x % 8]), Look::Pixels);
    }
}
