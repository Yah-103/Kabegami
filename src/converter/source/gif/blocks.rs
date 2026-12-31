//! The structure of a GIF: a header, and then one block after the other.
//!
//! A file from the internet may be cut off, or wrong in the middle. Browsers
//! show what comes before that, and so do we.

use super::lzw;
use crate::converter::source::Pixel;
use std::io::{ErrorKind, Read, Result};

/// The largest canvas, in pixels. One of these fills a quarter of a gigabyte.
pub const MOST_PIXELS: usize = 1 << 26;

/// Everything that a GIF can begin with has this length.
pub const SIGNATURE_BYTES: usize = 6;

pub fn is_gif(signature: &[u8; SIGNATURE_BYTES]) -> bool {
    signature == b"GIF87a" || signature == b"GIF89a"
}

/// What happens to a picture before the next one is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Disposal {
    #[default]
    Stay,
    /// Its place becomes empty.
    Clear,
    /// What was there before comes back.
    Restore,
}

/// Most often this is only the part of the canvas that has changed.
#[derive(Debug, Default, PartialEq)]
pub struct Image {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    pub is_interlaced: bool,
    /// Up to 256 colors.
    pub palette: Vec<Pixel>,
    /// The number of the color that is no color.
    pub transparent: Option<u8>,
    pub disposal: Disposal,
    /// How long it is shown, in hundredths of a second.
    pub delay: u16,
    /// The number of a color for every pixel. Fewer than that if the file is
    /// damaged.
    pub pixels: Vec<u8>,
}

/// Reads a file from its beginning to its end.
pub struct Blocks<R> {
    input: R,
    /// Width and height as the file says. Some say 0.
    pub canvas: (usize, usize),
    palette: Vec<Pixel>,
    is_at_the_end: bool,
}

impl<R: Read> Blocks<R> {
    pub fn new(mut input: R) -> Result<Self> {
        if !is_gif(&bytes(&mut input)?) {
            return Err(ErrorKind::InvalidData.into());
        }
        let [a, b, c, d, flags, _background, _aspect] = bytes(&mut input)?;
        let canvas = (number(a, b), number(c, d));
        let palette = palette(&mut input, flags)?;
        Ok(Self { input, canvas, palette, is_at_the_end: false })
    }

    /// The next picture, or `None` at the end. Without its pixels if nobody
    /// `wants_pixels`, because that is much faster.
    pub fn next(&mut self, wants_pixels: bool) -> Option<Image> {
        if self.is_at_the_end {
            return None;
        }
        let image = self.read(wants_pixels).unwrap_or_default();
        self.is_at_the_end |= image.is_none();
        image
    }

    fn read(&mut self, wants_pixels: bool) -> Result<Option<Image>> {
        const EXTENSION: u8 = 0x21;
        const IMAGE: u8 = 0x2C;
        const GRAPHIC_CONTROL: u8 = 0xF9;
        const NOTHING: u8 = 0;

        let mut image = Image::default();
        loop {
            match bytes(&mut self.input)? {
                [NOTHING] => {}
                [EXTENSION] => {
                    let [kind] = bytes(&mut self.input)?;
                    let mut parts = Parts::of(&mut self.input);
                    if kind == GRAPHIC_CONTROL
                        && let (Some(flags), Some(low), Some(high), Some(color)) =
                            (parts.next(), parts.next(), parts.next(), parts.next())
                    {
                        image.delay = number(low, high) as u16;
                        image.transparent = (flags & 1 != 0).then_some(color);
                        image.disposal = match flags >> 2 & 7 {
                            2 => Disposal::Clear,
                            // Some programs write 4, and mean the same.
                            3 | 4 => Disposal::Restore,
                            _ => Disposal::Stay,
                        };
                    }
                    parts.skip_the_rest()?;
                }
                [IMAGE] => break,
                // Most often this is the end. Anything else would be nonsense.
                _ => return Ok(None),
            }
        }

        let [a, b, c, d, e, f, g, h, flags] = bytes(&mut self.input)?;
        (image.left, image.top) = (number(a, b), number(c, d));
        (image.width, image.height) = (number(e, f), number(g, h));
        image.is_interlaced = flags & 0x40 != 0;
        image.palette = palette(&mut self.input, flags)?;
        if image.palette.is_empty() {
            image.palette.clone_from(&self.palette);
        }
        let [bits] = bytes(&mut self.input)?;
        let count = image.width * image.height;
        if count > MOST_PIXELS {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut parts = Parts::of(&mut self.input);
        if wants_pixels {
            lzw::unpack(bits, &mut parts, count, &mut image.pixels);
        }
        // If the file ends here, this picture is the last one.
        self.is_at_the_end = parts.skip_the_rest().is_err();
        Ok(Some(image))
    }
}

/// The data of a block. It comes in parts of up to 255 bytes, and each of them
/// begins with its length. An empty one is the end.
struct Parts<'a, R> {
    input: &'a mut R,
    part: [u8; 255],
    length: usize,
    position: usize,
    /// Set when there is nothing more, and whether that was meant to be.
    end: Option<Result<()>>,
}

impl<'a, R: Read> Parts<'a, R> {
    fn of(input: &'a mut R) -> Self {
        Self { input, part: [0; 255], length: 0, position: 0, end: None }
    }

    fn read_part(&mut self) -> Result<usize> {
        let [length] = bytes(self.input)?;
        let length = length as usize;
        self.input.read_exact(&mut self.part[..length])?;
        Ok(length)
    }

    fn skip_the_rest(mut self) -> Result<()> {
        loop {
            if let Some(end) = self.end {
                return end;
            }
            self.position = self.length;
            self.next();
        }
    }
}

impl<R: Read> Iterator for Parts<'_, R> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        if self.position == self.length && self.end.is_none() {
            (self.position, self.length) = (0, 0);
            match self.read_part() {
                Ok(0) => self.end = Some(Ok(())),
                Ok(length) => self.length = length,
                Err(error) => self.end = Some(Err(error)),
            }
        }
        let byte = self.part[..self.length].get(self.position).copied();
        self.position += byte.is_some() as usize;
        byte
    }
}

fn bytes<const COUNT: usize>(input: &mut impl Read) -> Result<[u8; COUNT]> {
    let mut bytes = [0; COUNT];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn number(low: u8, high: u8) -> usize {
    u16::from_le_bytes([low, high]) as usize
}

/// The palette that follows, or an empty one if there is none.
fn palette(input: &mut impl Read, flags: u8) -> Result<Vec<Pixel>> {
    let has_palette = flags & 0x80 != 0;
    let count = if has_palette { 2 << (flags & 7) } else { 0 };
    (0..count).map(|_| bytes(input).map(|[red, green, blue]| [blue, green, red, 0])).collect()
}

#[cfg(test)]
pub mod tests {
    use super::super::lzw::tests::{noise, pack};
    use super::*;

    pub const HEADER: &[u8] = b"GIF89a\x04\0\x03\0\x81\0\0";
    /// Black, white, red and blue.
    const PALETTE: [u8; 12] = [0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 255];

    pub fn control(disposal: u8, delay: u16, transparent: Option<u8>) -> Vec<u8> {
        let [low, high] = delay.to_le_bytes();
        let flags = disposal << 2 | transparent.is_some() as u8;
        vec![0x21, 0xF9, 4, flags, low, high, transparent.unwrap_or(0), 0]
    }

    pub fn image([left, top, width, height]: [u16; 4], pixels: &[u8]) -> Vec<u8> {
        let place = [left, top, width, height].map(u16::to_le_bytes).concat();
        let parts = pack(2, pixels).chunks(255).map(|part| [&[part.len() as u8], part].concat()).collect::<Vec<_>>();
        [&[0x2C][..], &place, &[0, 2], &parts.concat(), &[0]].concat()
    }

    /// A canvas of 4x3 with four colors.
    pub fn gif(blocks: &[Vec<u8>]) -> Vec<u8> {
        [HEADER, &PALETTE, &blocks.concat(), &[0x3B]].concat()
    }

    fn read(file: &[u8], wants_pixels: bool) -> Vec<Image> {
        let Ok(mut blocks) = Blocks::new(file) else { return Vec::new() };
        std::iter::from_fn(|| blocks.next(wants_pixels)).collect()
    }

    #[test]
    fn a_file_is_read_to_its_end() {
        let comment = b"\x21\xFE\x05hello\x03you\0".to_vec();
        let second = [1, 1, 2, 2];
        let file = gif(&[
            control(1, 7, None),
            image([0, 0, 4, 3], &[3; 12]),
            comment,
            vec![0],
            control(2, 300, Some(1)),
            image(second, &[0, 1, 2, 3]),
            image(second, &[2; 4]),
        ]);
        let images = read(&file, true);
        let facts = |image: &Image| (image.disposal, image.delay, image.transparent, image.pixels.clone());
        assert_eq!(facts(&images[0]), (Disposal::Stay, 7, None, vec![3; 12]));
        assert_eq!(facts(&images[1]), (Disposal::Clear, 300, Some(1), vec![0, 1, 2, 3]));
        assert_eq!(facts(&images[2]), (Disposal::Stay, 0, None, vec![2; 4]), "it says nothing about itself");
        assert_eq!((images.len(), images[1].left, images[1].width), (3, 1, 2));
        assert_eq!(images[0].palette, [[0, 0, 0, 0], [255, 255, 255, 0], [0, 0, 255, 0], [255, 0, 0, 0]]);
        let in_a_hurry = read(&file, false);
        assert!(in_a_hurry.iter().all(|image| image.pixels.is_empty()));
        assert_eq!(in_a_hurry.iter().map(|image| image.delay).collect::<Vec<_>>(), [7, 300, 0]);
    }

    #[test]
    fn a_picture_can_bring_its_own_colors() {
        let mut own = image([0, 0, 1, 1], &[1]);
        own[9] = 0x80;
        own.splice(10..10, [1, 2, 3, 4, 5, 6]);
        let images = read(&gif(&[own, image([0, 0, 1, 1], &[0])]), true);
        assert_eq!((&images[0].palette[..], images[1].palette.len()), (&[[3, 2, 1, 0], [6, 5, 4, 0]][..], 4));
    }

    #[test]
    fn a_file_that_is_cut_off_still_has_a_beginning() {
        let file = gif(&[image([0, 0, 4, 3], &[1; 12]), image([0, 0, 4, 3], &[2; 12])]);
        let first = file.len() / 2 + 13;
        for length in 0..file.len() {
            let images = read(&file[..length], true);
            assert!(images.len() <= 2 && (length < first || !images.is_empty()), "after {length} bytes");
        }
        assert_eq!(read(&file[..file.len() - 1], true).len(), 2, "without the mark for the end");
        assert_eq!(read(&file[..file.len() - 2], true).len(), 2, "without the end of the last picture");
    }

    #[test]
    fn strangers_cannot_order_too_much() {
        let huge = image([0, 0, 65_535, 65_535], &[0; 100]);
        assert!(read(&gif(&[image([0, 0, 1, 1], &[0]), huge]), true).len() == 1);
        assert!(read(b"GIF88a", true).is_empty() && read(b"", true).is_empty());
    }

    #[test]
    fn a_damaged_file_does_no_harm() {
        let pixels: Vec<u8> = noise(600).map(|byte| byte & 3).collect();
        let picture = [0, 0, 30, 20];
        let good =
            gif(&[control(3, 2, Some(1)), image(picture, &pixels), control(2, 2, None), image(picture, &pixels)]);
        for (place, change) in (0..good.len()).zip(noise(good.len())) {
            let mut bad = good.clone();
            bad[place] ^= change | 1;
            let images = read(&bad, true);
            assert!(images.iter().all(|image| image.pixels.len() <= image.width * image.height), "byte {place}");
            assert_eq!(images.len(), read(&bad, false).len(), "both ways count the same");
        }
    }
}
