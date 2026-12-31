//! Does the thinking of a video decoder ahead of time.
//!
//! A decoder works out the same facts about every frame, every time the
//! wallpaper loops: which older picture is it built from, where may the result
//! go, in which order is it shown. The digester answers these questions once,
//! in the exact words the graphics card understands (DXVA), and writes the
//! answers into the pack. What the words are depends on the codec, so that part
//! is in [`h264`](super::h264) and [`hevc`](super::hevc).

use super::bits::{self, Refusal};
use super::encoder::Encoded;
use super::{h264, hevc};
use crate::pack::*;
use crate::platform::geometry::Size;
use std::fmt;
use std::fs::File;
use std::io;

#[derive(Debug)]
pub enum Trouble {
    /// The encoder made something we do not support. Another encoder may help.
    Refused(Refusal),
    /// The pack could not be written.
    Disk(io::Error),
}

impl fmt::Display for Trouble {
    fn fmt(&self, text: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Refused(reason) => reason.fmt(text),
            Self::Disk(error) => error.fmt(text),
        }
    }
}

impl From<Refusal> for Trouble {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        // This is what the pack says to a frame that nobody could play.
        let is_impossible = error.kind() == io::ErrorKind::InvalidData;
        if is_impossible { Self::Refused("the encoder made an impossible frame") } else { Self::Disk(error) }
    }
}

/// Understands the frames of one codec.
pub trait Describer {
    /// `units` is one encoded frame. It holds this `part` of the picture, and
    /// `number` counts the frames from one.
    fn describe(&mut self, units: &[&[u8]], part: usize, number: u32) -> Result<Description, Refusal>;
}

/// One frame in the words of the graphics card.
pub struct Description {
    pub shape: Shape,
    /// Where the picture goes.
    pub surface: u8,
    pub is_keyframe: bool,
    /// How coarse the picture is, see [`precision`](super::precision). `None` if
    /// that is hard to find out.
    pub qp: Option<u32>,
    pub parameters: Vec<u8>,
}

/// What is the same for every frame of a stream.
#[derive(Clone, Copy, PartialEq)]
pub struct Shape {
    pub coded_width: u32,
    pub coded_height: u32,
    /// How many pictures have to exist at the same time.
    pub surfaces: u32,
}

/// Only the low bits of the display order are stored. The high ones follow from
/// an earlier picture, `known`. Both standards have the same rule for this
/// (H.264 chapter 8.2.1.1, H.265 chapter 8.3.1).
pub fn whole_order(low_bits: u32, bits: u32, known: (i32, i32)) -> (i32, i32) {
    let (known_high, known_low) = known;
    let (low, range) = (low_bits as i32, 1 << bits);
    let high = if low < known_low && known_low - low >= range / 2 {
        known_high + range
    } else if low > known_low && low - known_low > range / 2 {
        known_high - range
    } else {
        known_high
    };
    (high, low)
}

pub struct Digester {
    /// Until the writer takes it.
    file: Option<File>,
    codec: Codec,
    cut: Cut,
    visible: Size,
    source: Size,
    describer: Box<dyn Describer>,
    shape: Option<Shape>,
    writer: Option<PackWriter>,
    /// The newest picture and its time. How long it is shown is known when the
    /// next one comes.
    waiting: Option<(Vec<Digested>, i64)>,
    frames: u32,
}

/// A part of a picture, or all of it if it is not cut.
struct Digested {
    description: Description,
    slices: Vec<u8>,
    bitstream: Vec<u8>,
}

impl Digester {
    /// The pack goes into `file`. `visible` is the picture size we asked the
    /// encoder for, `source` the size of the user's video.
    pub fn new(file: File, (codec, cut): (Codec, Cut), visible: Size, source: Size) -> Self {
        let describer: Box<dyn Describer> = match codec {
            Codec::H264 => Box::new(h264::Describer::default()),
            Codec::Hevc => Box::new(hevc::Describer::new(cut)),
        };
        let (shape, writer, waiting) = (None, None, None);
        Self { file: Some(file), codec, cut, visible, source, describer, shape, writer, waiting, frames: 0 }
    }

    /// Takes one encoded picture with all of its parts, from top to bottom. The
    /// time is when it appears, in 100 ns. Returns how coarse the parts are.
    pub fn picture(&mut self, parts: &[Encoded]) -> Result<Vec<u32>, Trouble> {
        let time = parts.first().map_or(0, |(_, time)| *time);
        if parts.len() != self.cut.count() as usize || parts.iter().any(|(_, other)| *other != time) {
            return Err("the parts of a picture do not belong together".into());
        }
        let digested = parts.iter().enumerate().map(|(part, (encoded, _))| self.digest(part, encoded));
        let digested = digested.collect::<Result<Vec<Digested>, _>>()?;
        let qps = digested.iter().filter_map(|part| part.description.qp).collect();
        if let Some((previous, start)) = self.waiting.replace((digested, time)) {
            self.write(&previous, time - start)?;
        }
        Ok(qps)
    }

    /// Closes the pack. `end` is the time at which the wallpaper starts over.
    pub fn finish(mut self, end: i64) -> Result<Header, Trouble> {
        let (last, start) = self.waiting.take().ok_or("the encoder returned no frames")?;
        self.write(&last, end - start)?;
        let writer = self.writer.ok_or("the encoder returned no frames")?;
        Ok(writer.finish()?)
    }

    fn digest(&mut self, part: usize, encoded: &[u8]) -> Result<Digested, Trouble> {
        let units = bits::units(encoded);
        self.frames += 1;
        let description = self.describer.describe(&units, part, self.frames)?;
        if self.shape.is_none() {
            self.start(description.shape)?;
        }
        if self.shape != Some(description.shape) {
            return Err("the encoder changed its mind midway".into());
        }
        if self.frames == 1 && !description.is_keyframe {
            return Err("the first frame is not a keyframe".into());
        }
        let is_slice = match self.codec {
            Codec::H264 => h264::is_slice,
            Codec::Hevc => hevc::is_slice,
        };
        let slices: Vec<&[u8]> = units.into_iter().filter(|unit| is_slice(unit)).collect();
        let (slices, bitstream) = join(&slices);
        Ok(Digested { description, slices, bitstream })
    }

    fn start(&mut self, shape: Shape) -> Result<(), Trouble> {
        let header = Header {
            codec: self.codec,
            cut: self.cut,
            width: self.visible.width,
            height: self.visible.height,
            coded_width: shape.coded_width,
            coded_height: shape.coded_height,
            surfaces: shape.surfaces,
            source_width: self.source.width,
            source_height: self.source.height,
            recipe: RECIPE,
            ..Default::default()
        };
        if !header.has_possible_size() {
            return Err("the encoder chose another size".into());
        }
        let file = self.file.take().ok_or("a second start")?;
        self.writer = Some(PackWriter::create(file, header)?);
        self.shape = Some(shape);
        Ok(())
    }

    fn write(&mut self, picture: &[Digested], duration: i64) -> Result<(), Trouble> {
        let writer = self.writer.as_mut().ok_or("frames before the sequence parameters")?;
        for Digested { description, slices, bitstream } in picture {
            let frame = Frame {
                surface: description.surface as u32,
                is_keyframe: description.is_keyframe,
                duration: duration.clamp(SHORTEST_DURATION as i64, LONGEST_DURATION as i64) as u32,
                picture: &description.parameters,
                slices,
                bitstream_bytes: bitstream.len(),
            };
            writer.frame(&frame, bitstream)?;
        }
        Ok(())
    }
}

/// Glues the slices of a frame together the way the driver wants them: a start
/// code before each, zeros up to a multiple of 128 bytes at the end.
fn join(units: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
    const START_CODE: [u8; 3] = [0, 0, 1];
    const ALIGNMENT: usize = 128;
    let mut bitstream = Vec::new();
    let mut slices = Vec::with_capacity(units.len() * SLICE_BYTES);
    for (index, unit) in units.iter().enumerate() {
        let start = bitstream.len() as u32;
        bitstream.extend(START_CODE);
        bitstream.extend(*unit);
        if index + 1 == units.len() {
            bitstream.resize(bitstream.len().next_multiple_of(ALIGNMENT), 0);
        }
        slices.extend(start.to_le_bytes());
        slices.extend((bitstream.len() as u32 - start).to_le_bytes());
        slices.extend(0u16.to_le_bytes());
    }
    (slices, bitstream)
}

#[cfg(test)]
mod tests {
    use super::super::hevc::tests::{KEYFRAME, PICTURE, SECOND, SEQUENCE};
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn slices_are_joined_and_padded() {
        let (slices, bitstream) = join(&[&[0x65, 1, 2], &[0x65, 3]]);
        assert_eq!(bitstream.len(), 128);
        assert_eq!(bitstream[..11], [0, 0, 1, 0x65, 1, 2, 0, 0, 1, 0x65, 3]);
        assert_eq!(slices[..10], [0, 0, 0, 0, 6, 0, 0, 0, 0, 0]);
        // The last slice owns the padding, as the DXVA specification asks for.
        assert_eq!(slices[10..], [6, 0, 0, 0, 122, 0, 0, 0, 0, 0]);
    }

    /// One frame of a real wallpaper with 2560x1440 pixels.
    fn frame(units: &[&[u8]], time: i64) -> Encoded {
        (units.iter().flat_map(|unit| [&[0, 0, 0, 1], *unit].concat()).collect(), time)
    }

    fn digester(name: &str, cut: Cut) -> (Digester, PathBuf) {
        let path = std::env::temp_dir().join(format!("kabegami-digest-{name}-{}.kwp", std::process::id()));
        let size = Size { width: 2560, height: 1440 };
        (Digester::new(File::create(&path).unwrap(), (Codec::Hevc, cut), size, size), path)
    }

    #[test]
    fn a_picture_stays_until_the_next_one_comes() {
        let (mut digester, path) = digester("times", Cut::Whole);
        assert_eq!(digester.picture(&[frame(&[SEQUENCE, PICTURE, KEYFRAME], 0)]).unwrap(), [22]);
        assert_eq!(digester.picture(&[frame(&[SECOND], 400_000)]).unwrap(), [22]);
        let header = digester.finish(1_000_000).unwrap();
        assert_eq!((header.frames, header.surfaces, header.coded_height), (2, 2, 1440));
        assert_eq!(header.recipe, RECIPE);
        let mut pack = PackReader::open(&path).unwrap();
        let mut next = || {
            let (frame, mut bitstream) = pack.next_frame().unwrap();
            let bytes = std::io::copy(&mut bitstream, &mut std::io::sink()).unwrap();
            (frame.duration, bytes)
        };
        assert_eq!((next(), next()), ((400_000, 128), (600_000, 128)));
        drop(pack);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_halves_of_different_pictures_are_refused() {
        let start = |time| frame(&[SEQUENCE, PICTURE, KEYFRAME], time);
        for parts in [vec![], vec![start(0)], vec![start(0), start(166_667)], vec![start(0), start(0), start(0)]] {
            let (mut digester, path) = digester("halves", Cut::Halves);
            let refusal = digester.picture(&parts).unwrap_err().to_string();
            assert_eq!(refusal, "the parts of a picture do not belong together");
            drop(digester);
            std::fs::remove_file(path).unwrap();
        }
        let (mut digester, path) = digester("size", Cut::Halves);
        let refusal = digester.picture(&[start(0), start(0)]).unwrap_err().to_string();
        assert_eq!(refusal, "the encoder chose another size", "each of these is as big as the whole picture");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_order_keeps_growing_when_the_low_bits_wrap() {
        let mut known = (0, 0);
        for order in 0..100 {
            known = whole_order(order * 2 % 16, 4, known);
            assert_eq!(known.0 + known.1, order as i32 * 2);
        }
    }
}
