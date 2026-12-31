//! Small still pictures: the one on a wallpaper's card, and the one that is
//! shown for a blink while the wallpaper wakes up.

use crate::platform::geometry::Size;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::Path;

/// Pixels are `0x00RRGGBB`, rows run from top to bottom.
pub struct Picture {
    pub size: Size,
    pub pixels: Vec<u32>,
}

/// A decoded video frame in memory: brightness for every pixel, color for
/// every 2x2 block, `pitch` bytes per row in both.
pub struct Nv12<'a> {
    luma: &'a [u8],
    chroma: &'a [u8],
    pitch: usize,
    size: Size,
}

impl<'a> Nv12<'a> {
    /// `rows` rows of brightness, then half as many of color. `None` if that
    /// does not hold a picture of this `size`.
    pub fn new(bytes: &'a [u8], pitch: usize, rows: usize, size: Size) -> Option<Self> {
        let (width, height) = (size.width as usize, size.height as usize);
        let (luma, chroma) = bytes.split_at_checked(pitch.checked_mul(rows)?)?;
        let is_whole = width >= 2 && height >= 2 && pitch >= width && rows >= height;
        (is_whole && chroma.len() >= pitch * (height / 2)).then_some(Self { luma, chroma, pitch, size })
    }

    /// True if the numbers for the color are all 0. No picture is like that, not
    /// even a gray one: there they are 128.
    pub fn has_lost_its_colors(&self) -> bool {
        let rows = self.chroma.chunks(self.pitch).take(self.size.height as usize / 2);
        rows.flat_map(|row| &row[..self.size.width as usize]).all(|&color| color == 0)
    }
}

const BMP_HEADER_BYTES: usize = 54;
/// None of our pictures comes close to this.
const MOST_BYTES: u64 = 16 << 20;
/// Pixels per side, for the same reason.
const LONGEST_SIDE: u32 = 4096;

impl Picture {
    /// Shrinks the middle of a video frame so that it fills `size`.
    pub fn from_frame(frame: &Nv12, size: Size) -> Self {
        let scale = (frame.size.width as f32 / size.width as f32).min(frame.size.height as f32 / size.height as f32);
        let left = (frame.size.width as f32 - size.width as f32 * scale) / 2.0;
        let top = (frame.size.height as f32 - size.height as f32 * scale) / 2.0;
        let mut pixels = Vec::with_capacity((size.width * size.height) as usize);
        for y in 0..size.height {
            let rows = span(top + y as f32 * scale, scale, frame.size.height);
            for x in 0..size.width {
                let columns = span(left + x as f32 * scale, scale, frame.size.width);
                pixels.push(average(frame, &columns, &rows));
            }
        }
        Self { size, pixels }
    }

    /// The average brightness, from 0 to 255.
    pub fn brightness(&self) -> f32 {
        let brightest = |pixel: &u32| pixel.to_le_bytes()[..3].iter().copied().max().unwrap_or(0) as f32;
        self.pixels.iter().map(brightest).sum::<f32>() / self.pixels.len().max(1) as f32
    }

    /// Writes an ordinary 24-bit BMP.
    pub fn save(&self, target: &mut impl Write) -> Result<()> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        let row_bytes = (width * 3).next_multiple_of(4);
        let mut file = Vec::with_capacity(BMP_HEADER_BYTES + row_bytes * height);
        file.extend(b"BM");
        for field in [(BMP_HEADER_BYTES + row_bytes * height) as u32, 0, BMP_HEADER_BYTES as u32, 40] {
            file.extend(field.to_le_bytes());
        }
        file.extend(self.size.width.to_le_bytes());
        file.extend(self.size.height.to_le_bytes());
        file.extend([1, 0, 24, 0]);
        file.resize(BMP_HEADER_BYTES, 0);
        for row in self.pixels.chunks_exact(width).rev() {
            let end = file.len() + row_bytes;
            row.iter().for_each(|pixel| file.extend(&pixel.to_le_bytes()[..3]));
            file.resize(end, 0);
        }
        target.write_all(&file)
    }

    /// Reads back what [`save`](Self::save) wrote. Anything else is refused.
    pub fn load(path: &Path) -> Result<Self> {
        let mut file = Vec::new();
        File::open(path)?.take(MOST_BYTES).read_to_end(&mut file)?;
        Self::from_bytes(&file)
    }

    fn from_bytes(file: &[u8]) -> Result<Self> {
        let broken = || Error::new(ErrorKind::InvalidData, "not one of our pictures");
        let number = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let size = Size { width: number(18).ok_or_else(broken)?, height: number(22).ok_or_else(broken)? };
        let is_ours = file.starts_with(b"BM")
            && file.get(28) == Some(&24)
            && (1..=LONGEST_SIDE).contains(&size.width)
            && (1..=LONGEST_SIDE).contains(&size.height);
        if !is_ours {
            return Err(broken());
        }
        let row_bytes = (size.width as usize * 3).next_multiple_of(4);
        let rows =
            file.get(BMP_HEADER_BYTES..BMP_HEADER_BYTES + row_bytes * size.height as usize).ok_or_else(broken)?;
        let pixels = rows
            .chunks_exact(row_bytes)
            .rev()
            .flat_map(|row| row.as_chunks().0.iter().take(size.width as usize))
            .map(|&[blue, green, red]| u32::from_le_bytes([blue, green, red, 0]))
            .collect();
        Ok(Self { size, pixels })
    }
}

/// The whole source pixels that one result pixel is made of, at least one.
fn span(start: f32, length: f32, limit: u32) -> std::ops::Range<usize> {
    let first = (start as usize).min(limit as usize - 1);
    let end = ((start + length) as usize).clamp(first + 1, limit as usize);
    first..end
}

fn average(frame: &Nv12, columns: &std::ops::Range<usize>, rows: &std::ops::Range<usize>) -> u32 {
    let mut luma = 0;
    for y in rows.clone() {
        let row = &frame.luma[y * frame.pitch..];
        luma += row[columns.clone()].iter().map(|&value| value as u32).sum::<u32>();
    }
    let luma = luma as f32 / (columns.len() * rows.len()) as f32;
    // Color is coarse anyway, one sample from the middle is enough.
    let (x, y) = ((columns.start + columns.end) / 4, (rows.start + rows.end) / 4);
    let (last_x, last_y) = (frame.size.width as usize / 2 - 1, frame.size.height as usize / 2 - 1);
    let chroma = &frame.chroma[y.min(last_y) * frame.pitch + x.min(last_x) * 2..];
    to_rgb(luma, chroma[0] as f32, chroma[1] as f32)
}

/// BT.709, limited range: the color format of HD video.
fn to_rgb(y: f32, cb: f32, cr: f32) -> u32 {
    let (y, cb, cr) = ((y - 16.0) * 1.164_384, cb - 128.0, cr - 128.0);
    let channel = |value: f32| value.round().clamp(0.0, 255.0) as u32;
    let red = channel(y + 1.792_741 * cr);
    let green = channel(y - 0.213_249 * cb - 0.532_909 * cr);
    let blue = channel(y + 2.112_402 * cb);
    red << 16 | green << 8 | blue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_colors_become_screen_colors() {
        assert_eq!(to_rgb(16.0, 128.0, 128.0), 0x000000);
        assert_eq!(to_rgb(235.0, 128.0, 128.0), 0xFFFFFF);
        assert_eq!(to_rgb(63.0, 102.0, 240.0), 0xFF0100);
    }

    #[test]
    fn saving_and_loading_changes_nothing() {
        let size = Size { width: 3, height: 2 };
        let picture = Picture { size, pixels: vec![1, 2, 3, 0xFF0000, 0x00FF00, 0x0000FF] };
        let path = std::env::temp_dir().join(format!("kabegami-picture-test-{}.bmp", std::process::id()));
        picture.save(&mut File::create(&path).unwrap()).unwrap();
        let loaded = Picture::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((loaded.size, loaded.pixels), (size, picture.pixels));
    }

    #[test]
    fn damaged_pictures_are_refused() {
        let size = Size { width: 3, height: 2 };
        let mut file = Vec::new();
        Picture { size, pixels: vec![0; 6] }.save(&mut file).unwrap();
        assert!(Picture::from_bytes(&file).is_ok());
        for length in 0..file.len() {
            assert!(Picture::from_bytes(&file[..length]).is_err(), "cut off after {length} bytes");
        }
        // Every byte of the header, with the worst values one can think of.
        for (at, value) in (0..BMP_HEADER_BYTES).flat_map(|at| [0, 1, 0x7F, 0xFF].map(|value| (at, value))) {
            let mut file = file.clone();
            file[at] = value;
            if let Ok(picture) = Picture::from_bytes(&file) {
                assert_eq!(picture.pixels.len(), (picture.size.width * picture.size.height) as usize);
            }
        }
    }

    #[test]
    fn a_frame_must_hold_what_it_promises() {
        let size = Size { width: 16, height: 8 };
        let bytes = vec![0; 16 * 12];
        assert!(Nv12::new(&bytes, 16, 8, size).is_some());
        assert!(Nv12::new(&bytes[1..], 16, 8, size).is_none(), "one byte is missing");
        assert!(Nv12::new(&bytes, 15, 8, size).is_none(), "the rows are too short");
        assert!(Nv12::new(&bytes, usize::MAX, 8, size).is_none());
        assert!(Nv12::new(&bytes, 16, 8, Size { width: 1, height: 8 }).is_none());
    }

    #[test]
    fn the_middle_of_a_wide_frame_fills_a_square() {
        // Left and right quarters black, the middle white.
        let row: Vec<u8> = (0..16).map(|x| if (4..12).contains(&x) { 235 } else { 16 }).collect();
        let bytes = [row.repeat(8), vec![128; 16 * 4]].concat();
        let frame = Nv12::new(&bytes, 16, 8, Size { width: 16, height: 8 }).unwrap();
        let picture = Picture::from_frame(&frame, Size { width: 4, height: 4 });
        assert_eq!(picture.pixels, [0xFFFFFF; 16]);
    }
}
