//! The `.kwp` file: a wallpaper that is already chewed for the graphics card.
//!
//! Playing an ordinary video needs a demuxer, a parser and a decoder that keeps
//! many spare pictures around "just in case". All of that thinking gives the
//! same answers every time the wallpaper loops, so the converter does it once
//! and writes the answers down. For every frame the file holds exactly what the
//! video block of the graphics card wants to be told. The player only reads the
//! next chunk and hands it over.
//!
//! A big picture is cut into two halves, one above the other. To the graphics
//! card each of them is a video of its own, and their frames take turns: top,
//! bottom, top, bottom. So one decoder in the size of a half can play both.
//!
//! Layout, little endian:
//!
//! ```text
//! Header              64 bytes, the first four tell the codec and the cut
//! frame, frame, ...   u32 length of the rest, then
//!                       u8  surface to decode into
//!                       u8  1 if the wallpaper can start here
//!                       u16 number of slices
//!                       u32 how long the frame stays on screen, in 100 ns
//!                       DXVA picture parameters: H.264 230 bytes, HEVC 232
//!                       10 bytes per slice, DXVA short slice control
//!                       the bitstream, padded for the driver
//! ```
//!
//! The player hands all of this to the driver of the graphics card, deep inside
//! Windows, and the converter that wrote it has read a file from a stranger. So
//! the reader believes nothing. What our own converter could not have written is
//! refused, see `Header::from_bytes` and `Frame::is_possible`.

pub mod h264;
pub mod hevc;
mod reader;
mod writer;

pub use reader::PackReader;
pub use writer::PackWriter;

use crate::platform::geometry::Size;
use std::io::{Error, ErrorKind, Result};
use std::ops::Range;

/// The biggest picture. More than this no video block promises to decode.
pub const LARGEST: Size = Size { width: 4096, height: 2304 };

/// How long a single frame may stay on the screen, in 100 ns. One minute.
pub const LONGEST_DURATION: u32 = 600_000_000;

/// The least it has to stay, a little less than a 60th of a second. The player
/// decodes every frame, so a video with a single frame that is over after a
/// millisecond would keep the graphics card busy all day.
pub const SHORTEST_DURATION: u32 = 150_000;

/// How the converter makes a pack today. This grows by one whenever new packs
/// become clearly better. Then the guardian has the old ones made again.
pub const RECIPE: u32 = 1;

/// `DXVA_Slice_H264_Short` and its twin for HEVC: where a slice starts, how long
/// it is, one flag.
pub const SLICE_BYTES: usize = 10;

const HEADER_BYTES: usize = 64;
/// What stands in front of the picture parameters of a frame.
const FACTS_BYTES: usize = 8;
/// More than the biggest picture has without any compression.
const MOST_FRAME_BYTES: u32 = 16 << 20;

/// The language in which the pictures are written down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Codec {
    /// Every graphics card knows this one.
    #[default]
    H264,
    /// The video block of newer NVIDIA cards needs little more than half the
    /// time for the same picture. Cards from before 2016 often do not know it.
    Hevc,
}

/// How the picture is cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cut {
    #[default]
    Whole,
    /// Into two parts, one above the other. The driver of an NVIDIA card keeps
    /// room for HEVC that grows with the height of what it decodes, so it needs
    /// only half of it.
    Halves,
}

impl Cut {
    /// Into how many parts.
    pub fn count(self) -> u32 {
        match self {
            Self::Whole => 1,
            Self::Halves => 2,
        }
    }

    /// The parts of a picture with this height, from top to bottom.
    pub fn parts(self, height: u32) -> Vec<Part> {
        // Two lines share their color, so nobody can cut between them.
        let middle = height / 4 * 2;
        match self {
            Self::Whole => vec![Part { start: 0, shown: 0..height }],
            Self::Halves => {
                let bottom = height.saturating_sub(self.lines(height));
                vec![Part { start: 0, shown: 0..middle }, Part { start: bottom, shown: middle..height }]
            }
        }
    }

    /// How many lines of a picture a part of it holds.
    pub fn lines(self, height: u32) -> u32 {
        /// When the compositor resizes the picture or its colors, it mixes lines
        /// that lie next to each other. So each half goes on for a bit.
        const BEYOND_THE_MIDDLE: u32 = 8;
        /// NVIDIA's encoder rounds up to this anyway. Real lines cost no more.
        const BLOCK: u32 = 32;
        match self {
            Self::Whole => height,
            Self::Halves => (height / 2 + BEYOND_THE_MIDDLE).next_multiple_of(BLOCK),
        }
    }
}

/// A part of the picture, measured in lines from the top of the whole one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// The first line that it holds.
    pub start: u32,
    /// The lines that are shown of it.
    pub shown: Range<u32>,
}

/// The first bytes of the file. The number is not a version: all of these are in
/// use.
const KINDS: [([u8; 4], Codec, Cut); 3] =
    [(*b"KWP1", Codec::H264, Cut::Whole), (*b"KWP2", Codec::Hevc, Cut::Whole), (*b"KWP3", Codec::Hevc, Cut::Halves)];

impl Codec {
    /// How many bytes describe a picture to the graphics card.
    fn picture_bytes(self) -> usize {
        match self {
            Self::H264 => h264::PICTURE_BYTES,
            Self::Hevc => hevc::PICTURE_BYTES,
        }
    }

    /// Where the parameters of a picture have its number, and where the numbers
    /// of those that it is built from.
    fn picture_numbers(self) -> [Range<usize>; 2] {
        match self {
            Self::H264 => h264::PICTURE_NUMBERS,
            Self::Hevc => hevc::PICTURE_NUMBERS,
        }
    }

    /// Writes `places[n]` into the parameters of a picture wherever they say n.
    pub fn renumber(self, parameters: &mut [u8], places: &[u8]) {
        for numbers in self.picture_numbers() {
            for number in &mut parameters[numbers] {
                // Where no picture is, the number is bigger than any place.
                if let Some(place) = places.get(*number as usize) {
                    *number = *place;
                }
            }
        }
    }

    /// The size of the smallest and of the biggest block that a picture is made
    /// of. Encoders round the picture up to one of the two, or to one between.
    fn blocks(self) -> (u32, u32) {
        match self {
            Self::H264 => (16, 16),
            Self::Hevc => (8, 64),
        }
    }

    /// True if a picture of `visible` pixels may be stored as `coded` pixels.
    pub fn may_round_up(self, visible: u32, coded: u32) -> bool {
        let (smallest, biggest) = self.blocks();
        coded.is_multiple_of(smallest) && coded.checked_sub(visible).is_some_and(|added| added < biggest)
    }
}

/// Everything the player must know before the first frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub codec: Codec,
    pub cut: Cut,
    /// The visible picture.
    pub width: u32,
    pub height: u32,
    /// What is coded in one piece, rounded up to whole blocks: the picture, or a
    /// part of it.
    pub coded_width: u32,
    pub coded_height: u32,
    /// How many of these pieces must exist at the same time, for all parts of the
    /// picture together. This is the number that decides the memory of the
    /// player.
    pub surfaces: u32,
    /// A picture that is cut has one for each part.
    pub frames: u32,
    /// Size of the biggest frame chunk, so one buffer fits them all.
    pub longest_frame: u32,
    /// The size of the user's video before it was made light.
    pub source_width: u32,
    pub source_height: u32,
    /// The [`RECIPE`] of the converter that has made it. Those from before there
    /// was one say 0.
    pub recipe: u32,
}

impl Header {
    fn to_bytes(self) -> [u8; HEADER_BYTES] {
        let mut bytes = [0; HEADER_BYTES];
        let kind = KINDS.iter().find(|(_, codec, cut)| (*codec, *cut) == (self.codec, self.cut));
        bytes[..4].copy_from_slice(&kind.map_or([0; 4], |(magic, ..)| *magic));
        let fields = [
            self.width,
            self.height,
            self.coded_width,
            self.coded_height,
            self.surfaces,
            self.frames,
            self.longest_frame,
            self.source_width,
            self.source_height,
            self.recipe,
        ];
        let (slots, _) = bytes[4..].as_chunks_mut();
        for (slot, field) in slots.iter_mut().zip(fields) {
            *slot = field.to_le_bytes();
        }
        bytes
    }

    fn from_bytes(bytes: &[u8; HEADER_BYTES]) -> Result<Self> {
        let kind = KINDS.into_iter().find(|(magic, ..)| bytes[..4] == *magic);
        let (_, codec, cut) = kind.ok_or_else(|| damaged("this is not a wallpaper pack"))?;
        let (fields, _) = bytes[4..].as_chunks();
        let mut fields = fields.iter().map(|field| u32::from_le_bytes(*field));
        let mut next = || fields.next().unwrap_or_default();
        let header = Self {
            codec,
            cut,
            width: next(),
            height: next(),
            coded_width: next(),
            coded_height: next(),
            surfaces: next(),
            frames: next(),
            longest_frame: next(),
            source_width: next(),
            source_height: next(),
            recipe: next(),
        };
        let has_possible_surfaces = match cut {
            Cut::Whole => (1..=16).contains(&header.surfaces),
            // One to paint on and one to build from, for each half.
            Cut::Halves => header.surfaces == 2 * cut.count(),
        };
        let sane = header.frames > 0
            && has_possible_surfaces
            && header.has_possible_size()
            && (header.frame_head_bytes() as u32..=MOST_FRAME_BYTES).contains(&header.longest_frame);
        if sane { Ok(header) } else { Err(damaged("the wallpaper pack has an impossible header")) }
    }

    /// True if what is coded is as big as it has to be for the visible picture.
    pub fn has_possible_size(&self) -> bool {
        let fits = |visible: u32, coded: u32, most: u32| {
            visible >= 2 && (16..=most).contains(&coded) && self.codec.may_round_up(visible, coded)
        };
        let has_possible_height = match self.cut {
            Cut::Whole => fits(self.height, self.coded_height, LARGEST.height),
            Cut::Halves => {
                self.height.is_multiple_of(2)
                    && self.height <= LARGEST.height
                    && self.coded_height < self.height
                    && self.coded_height == self.cut.lines(self.height)
            }
        };
        has_possible_height && fits(self.width, self.coded_width, LARGEST.width)
    }

    /// How many pictures the wallpaper has. One that is cut counts once.
    pub fn pictures(&self) -> u32 {
        self.frames / self.cut.count()
    }

    /// The parts of the picture, from top to bottom.
    pub fn parts(&self) -> Vec<Part> {
        self.cut.parts(self.height)
    }

    /// The part of the picture that belongs on this surface. The surfaces of a
    /// part follow each other.
    pub fn part_of(&self, surface: u32) -> u32 {
        surface / (self.surfaces / self.cut.count())
    }

    /// The size of a picture in the memory of the graphics card. For HEVC,
    /// Microsoft asks for more room at the edges.
    pub fn surface_size(&self) -> Size {
        let alignment = if self.codec == Codec::Hevc { 128 } else { 16 };
        Size {
            width: self.coded_width.next_multiple_of(alignment),
            height: self.coded_height.next_multiple_of(alignment),
        }
    }

    /// What comes before the slices of a frame.
    fn frame_head_bytes(&self) -> usize {
        FACTS_BYTES + self.codec.picture_bytes()
    }
}

/// What is known about a frame, borrowed from whoever has just read or made it.
/// The bitstream itself is much bigger than all of this, so it stays where it is.
pub struct Frame<'a> {
    /// Where the graphics card puts the picture.
    pub surface: u32,
    /// True if the wallpaper can start here.
    pub is_keyframe: bool,
    /// How long it stays on the screen, in units of 100 nanoseconds.
    pub duration: u32,
    /// The picture parameters of the codec, as bytes.
    pub picture: &'a [u8],
    pub slices: &'a [u8],
    /// How long the bitstream is.
    pub bitstream_bytes: usize,
}

/// Whose turn it is: the parts of a picture follow each other from top to
/// bottom, and they agree about everything that is not in the picture itself.
#[derive(Default)]
struct Turn {
    part: u32,
    is_keyframe: bool,
    duration: u32,
}

impl Turn {
    /// True if it is the turn of this frame. Then the next part follows.
    fn takes(&mut self, frame: &Frame, header: &Header) -> bool {
        if self.part == 0 {
            (self.is_keyframe, self.duration) = (frame.is_keyframe, frame.duration);
        }
        let is_next = header.part_of(frame.surface) == self.part
            && (frame.is_keyframe, frame.duration) == (self.is_keyframe, self.duration);
        self.part = (self.part + 1) % header.cut.count();
        is_next
    }
}

impl Frame<'_> {
    /// True if our own converter could have made this for a wallpaper with this
    /// `header`.
    fn is_possible(&self, header: &Header) -> bool {
        self.surface < header.surfaces
            && (SHORTEST_DURATION..=LONGEST_DURATION).contains(&self.duration)
            && self.has_whole_slices()
            && self.has_plausible_parameters(header)
    }

    fn has_plausible_parameters(&self, header: &Header) -> bool {
        match header.codec {
            Codec::H264 => self
                .picture
                .try_into()
                .is_ok_and(|bytes| h264::PictureParameters::from_bytes(bytes).is_plausible(header, self.surface)),
            Codec::Hevc => self
                .picture
                .try_into()
                .is_ok_and(|bytes| hevc::PictureParameters::from_bytes(bytes).is_plausible(header, self.surface)),
        }
    }

    /// The converter glues slices together without gaps. So each one has to
    /// start where the last one ends, and the last one ends with the data.
    fn has_whole_slices(&self) -> bool {
        let mut end = 0u32;
        for slice in self.slices.chunks(SLICE_BYTES) {
            let Ok([a, b, c, d, e, f, g, h, 0, 0]) = <[u8; SLICE_BYTES]>::try_from(slice) else { return false };
            let (start, length) = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]));
            if start != end || length == 0 {
                return false;
            }
            end = end.saturating_add(length);
        }
        end > 0 && end as usize == self.bitstream_bytes
    }
}

fn damaged(reason: &str) -> Error {
    Error::new(ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Read;
    use std::path::PathBuf;

    fn header() -> Header {
        Header {
            width: 1920,
            height: 1080,
            coded_width: 1920,
            coded_height: 1088,
            surfaces: 2,
            source_width: 3840,
            source_height: 2160,
            recipe: RECIPE,
            ..Default::default()
        }
    }

    /// The same wallpaper in every kind of pack.
    fn headers() -> [Header; 3] {
        let hevc = Header { codec: Codec::Hevc, ..header() };
        [header(), hevc, Header { cut: Cut::Halves, coded_height: 576, surfaces: 4, ..hevc }]
    }

    fn file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kabegami-{name}-test-{}.kwp", std::process::id()))
    }

    /// The parameters of a frame that is nothing special.
    fn ordinary(header: &Header, surface: u8) -> Vec<u8> {
        match header.codec {
            Codec::H264 => h264::tests::ordinary(header, surface).to_bytes().into(),
            Codec::Hevc => hevc::tests::ordinary(header, surface).to_bytes().into(),
        }
    }

    /// One slice that covers the whole bitstream.
    fn slice(length: usize) -> Vec<u8> {
        [&0u32.to_le_bytes()[..], &(length as u32).to_le_bytes(), &[0, 0]].concat()
    }

    /// Writes a frame that is nothing special.
    fn write(writer: &mut PackWriter, surface: u32, is_keyframe: bool, duration: u32, bitstream: &[u8]) -> Result<()> {
        let picture = &ordinary(&writer.header, surface as u8);
        let slices = &slice(bitstream.len());
        let bitstream_bytes = bitstream.len();
        writer.frame(&Frame { surface, is_keyframe, duration, picture, slices, bitstream_bytes }, bitstream)
    }

    /// Reads the next frame with all of its bitstream.
    fn read(reader: &mut PackReader) -> Result<(u32, bool, u32, Vec<u8>)> {
        let (frame, mut source) = reader.next_frame()?;
        let mut bitstream = vec![0; frame.bitstream_bytes];
        source.read_exact(&mut bitstream)?;
        Ok((frame.surface, frame.is_keyframe, frame.duration, bitstream))
    }

    #[test]
    fn what_is_written_is_what_is_read_and_it_loops() {
        let path = file("pack");
        for header in headers() {
            let parts = header.cut.count();
            let mut writer = PackWriter::create(File::create(&path).unwrap(), header).unwrap();
            for part in 0..parts {
                write(&mut writer, 2 * part, true, 333_333, &[0xAA; 300]).unwrap();
            }
            for part in 0..parts {
                write(&mut writer, 2 * part + 1, false, 166_667, &[0xBB; 50]).unwrap();
            }
            let written = writer.finish().unwrap();
            assert_eq!((written.codec, written.cut, written.frames), (header.codec, header.cut, 2 * parts));
            assert_eq!(written.pictures(), 2);

            let mut reader = PackReader::open(&path).unwrap();
            assert_eq!(*reader.header(), written);
            for _ in 0..3 {
                for part in 0..parts {
                    assert_eq!(read(&mut reader).unwrap(), (2 * part, true, 333_333, vec![0xAA; 300]));
                }
                for part in 0..parts {
                    assert_eq!(read(&mut reader).unwrap(), (2 * part + 1, false, 166_667, vec![0xBB; 50]));
                }
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_halves_take_turns() {
        let path = file("turns");
        let header = headers()[2];
        // Surfaces 0 and 1 belong to the top, 2 and 3 to the bottom.
        let is_welcome = |frames: &[(u32, bool, u32)]| {
            let mut writer = PackWriter::create(File::create(&path).unwrap(), header).unwrap();
            let mut frames = frames.iter();
            frames.all(|&(surface, is_key, duration)| write(&mut writer, surface, is_key, duration, &[1; 9]).is_ok())
        };
        assert!(is_welcome(&[(0, true, 333_333), (2, true, 333_333), (1, false, 200_000), (3, false, 200_000)]));
        assert!(!is_welcome(&[(2, true, 333_333)]), "the bottom without a top");
        assert!(!is_welcome(&[(0, true, 333_333), (1, false, 333_333)]), "twice the top");
        assert!(!is_welcome(&[(0, true, 333_333), (2, false, 333_333)]), "only half a keyframe");
        assert!(!is_welcome(&[(0, true, 333_333), (2, true, 200_000)]), "the halves part after a while");

        // The reader does not take that for granted either.
        let mut writer = PackWriter::create(File::create(&path).unwrap(), header).unwrap();
        write(&mut writer, 0, true, 333_333, &[1; 9]).unwrap();
        writer.finish().unwrap();
        let mut reader = PackReader::open(&path).unwrap();
        assert!(read(&mut reader).is_ok() && read(&mut reader).is_err(), "the pack ends after the top");
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_halves_are_the_whole_picture() {
        for height in (562..=LARGEST.height).step_by(2) {
            let lines = Cut::Halves.lines(height);
            let parts = Cut::Halves.parts(height);
            let [top, bottom] = &parts[..] else { panic!("two halves have {} parts", parts.len()) };
            assert_eq!((top.shown.start, top.shown.end, bottom.shown.end), (0, bottom.shown.start, height));
            assert_eq!((top.start, bottom.start + lines), (0, height), "each of them ends at the edge");
            assert!(top.shown.end + 8 <= lines && bottom.start + 8 <= bottom.shown.start, "and goes on in the middle");
            assert!(top.shown.end % 2 == 0 && bottom.start % 2 == 0, "two lines share their color");
            let header = Header { height, coded_height: lines, ..headers()[2] };
            assert!(header.has_possible_size(), "{height} lines");
        }
    }

    #[test]
    fn a_wallpaper_continues_where_it_went_to_sleep() {
        let path = file("resume");
        for header in headers() {
            let parts = header.cut.count();
            let mut writer = PackWriter::create(File::create(&path).unwrap(), header).unwrap();
            for number in 0..6 {
                for part in 0..parts {
                    write(&mut writer, 2 * part, number % 3 == 0, 333_333, &[number; 40]).unwrap();
                }
            }
            writer.finish().unwrap();

            let mut reader = PackReader::open(&path).unwrap();
            let next = |reader: &mut PackReader| {
                let number = read(reader).unwrap().3[0];
                assert!((1..parts).all(|_| read(reader).unwrap().3[0] == number), "all parts of the same picture");
                number
            };
            assert_eq!([0; 5].map(|_| next(&mut reader)), [0, 1, 2, 3, 4]);
            let keyframe = reader.last_keyframe();

            let mut reader = PackReader::open(&path).unwrap();
            reader.resume_at(keyframe).unwrap();
            assert_eq!([0; 5].map(|_| next(&mut reader)), [3, 4, 5, 0, 1]);
            let bottom = keyframe + 4 + header.frame_head_bytes() as u64 + SLICE_BYTES as u64 + 40;
            for nonsense in [0, 1, keyframe + 1, bottom, u64::MAX / 4, u64::MAX] {
                reader.resume_at(nonsense).unwrap();
                assert_eq!(next(&mut reader), 0, "a wrong position starts from the beginning");
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn other_files_are_refused() {
        assert!(Header::from_bytes(&[0; HEADER_BYTES]).is_err());
        let empty = header().to_bytes();
        assert!(Header::from_bytes(&empty).is_err(), "a pack without frames cannot play");
    }

    #[test]
    fn the_first_packs_do_not_know_about_recipes() {
        let header = Header { frames: 1, longest_frame: 5000, ..header() };
        let mut bytes = header.to_bytes();
        // They end after the size of the user's video. The rest was always zero.
        bytes[40..].fill(0);
        assert_eq!(Header::from_bytes(&bytes).unwrap(), Header { recipe: 0, ..header });
        assert_ne!(header.recipe, 0);
    }

    #[test]
    fn a_header_must_be_possible() {
        let good = Header { frames: 1, longest_frame: 5000, ..header() };
        let is_refused = |change: fn(&mut Header)| {
            let mut bad = good;
            change(&mut bad);
            Header::from_bytes(&bad.to_bytes()).is_err()
        };
        assert!(!is_refused(|_| {}));
        assert!(is_refused(|h| h.surfaces = 0) && is_refused(|h| h.surfaces = 17));
        assert!(is_refused(|h| h.longest_frame = u32::MAX), "one frame would take 4 GB of memory");
        assert!(is_refused(|h| h.longest_frame = 1));
        assert!(is_refused(|h| (h.width, h.coded_width) = (8192, 8192)), "no video block can do that");
        assert!(is_refused(|h| (h.width, h.coded_width) = (1912, 1912)), "blocks are 16 pixels wide");
        assert!(is_refused(|h| h.width = 1900) && is_refused(|h| h.width = 1921));
        assert!(is_refused(|h| (h.height, h.coded_height) = (1080, 1080)), "blocks are 16 pixels high");
        assert!(!is_refused(|h| (h.codec, h.height, h.coded_height) = (Codec::Hevc, 1080, 1080)), "or only 8");
        assert!(is_refused(|h| (h.height, h.coded_height) = (720, 736)), "one block too many");
        assert!(!is_refused(|h| (h.codec, h.height, h.coded_height) = (Codec::Hevc, 720, 736)), "but not if it is 32");
        assert!(is_refused(|h| (h.codec, h.height, h.coded_height) = (Codec::Hevc, 720, 784)), "64 is too much");
        assert!(is_refused(|h| (h.height, h.coded_height) = (0, 0)));
        let halves: fn(&mut Header) =
            |h| (h.codec, h.cut, h.coded_height, h.surfaces) = (Codec::Hevc, Cut::Halves, 576, 4);
        let is_refused = |change: fn(&mut Header)| {
            let mut bad = good;
            halves(&mut bad);
            change(&mut bad);
            Header::from_bytes(&bad.to_bytes()).is_err()
        };
        assert!(!is_refused(|_| {}));
        assert!(is_refused(|h| h.codec = Codec::H264), "nobody cuts H.264");
        assert!(is_refused(|h| h.surfaces = 3), "a surface that belongs to both halves");
        assert!(is_refused(|h| h.surfaces = 2), "a half with a single surface");
        assert!(is_refused(|h| h.surfaces = 6), "more than our converter ever asks for");
        assert!(is_refused(|h| h.coded_height = 544) && is_refused(|h| h.coded_height = 608));
        assert!(is_refused(|h| (h.height, h.coded_height) = (1079, 576)), "half a line of color");
        assert!(is_refused(|h| (h.height, h.coded_height) = (16, 32)), "a half that is more than the whole");
        assert!(is_refused(|h| (h.height, h.coded_height) = (4320, 2176)), "no video block promises that");
        assert!(is_refused(|h| h.width = 1856));
    }

    /// Writes a pack with one frame, damages it, and tells whether the reader
    /// still takes the frame.
    fn survives(header: Header, damage: impl FnOnce(&mut Vec<u8>)) -> bool {
        let path = file("damage");
        let mut writer = PackWriter::create(File::create(&path).unwrap(), header).unwrap();
        let slices = &[slice(100), [&100u32.to_le_bytes()[..], &28u32.to_le_bytes(), &[0, 0]].concat()].concat();
        let picture = &ordinary(&header, 0);
        let frame = Frame { surface: 0, is_keyframe: true, duration: 333_333, picture, slices, bitstream_bytes: 128 };
        assert!(writer.frame(&frame, &[0xAA; 127]).is_err(), "a byte is missing");
        writer.frame(&frame, &[0xAA; 128]).unwrap();
        writer.finish().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        damage(&mut bytes);
        std::fs::write(&path, bytes).unwrap();
        let is_taken = PackReader::open(&path).is_ok_and(|mut reader| read(&mut reader).is_ok());
        std::fs::remove_file(path).unwrap();
        is_taken
    }

    #[test]
    fn an_impossible_frame_is_not_even_written() {
        let path = file("writer");
        let mut writer = PackWriter::create(File::create(&path).unwrap(), header()).unwrap();
        assert!(write(&mut writer, 0, true, u32::MAX, &[0xAA; 128]).is_err(), "it would stay for seven minutes");
        assert!(write(&mut writer, 0, true, 10_000, &[0xAA; 128]).is_err(), "a thousand frames per second");
        assert!(write(&mut writer, 0, true, 333_333, &[]).is_err(), "no data");
        assert!(write(&mut writer, 0, true, 333_333, &vec![0; MOST_FRAME_BYTES as usize]).is_err(), "too much data");
        assert!(write(&mut writer, 0, true, 333_333, &[0xAA; 128]).is_ok(), "nothing wrong with this one");
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_frame_must_be_possible() {
        const FRAME: usize = HEADER_BYTES + 4;
        for header in headers() {
            let slices = HEADER_BYTES + 4 + header.frame_head_bytes();
            let survives = |damage: &dyn Fn(&mut Vec<u8>)| survives(header, damage);
            assert!(survives(&|_| {}));
            assert!(!survives(&|pack| pack.truncate(300)), "cut off");
            assert!(!survives(&|pack| pack[FRAME] = 2), "a surface that does not exist");
            assert!(!survives(&|pack| pack[FRAME + 2] = 0), "no slices");
            assert!(!survives(&|pack| pack[FRAME + 2..FRAME + 4].fill(0xFF)), "more slices than data");
            assert!(!survives(&|pack| pack[FRAME + 7] = 0xFF), "a frame that stays for seven minutes");
            assert!(!survives(&|pack| pack[FRAME + 4..FRAME + 8].fill(0)), "a frame that is over at once");
            assert!(!survives(&|pack| pack[FRAME + 8] = 0xFF), "parameters for a bigger picture");
            assert!(!survives(&|pack| pack[slices + 3] = 0x80), "a slice that starts 2 GB behind the data");
            assert!(!survives(&|pack| pack[slices + 6] = 0x10), "a slice that is 1 MB too long");
            assert!(!survives(&|pack| pack[slices + SLICE_BYTES] = 99), "slices on top of each other");
            assert!(!survives(&|pack| pack[slices + 8] = 1), "a slice that is not complete");
            let codec = if header.codec == Codec::H264 { b'2' } else { b'1' };
            assert!(!survives(&|pack| pack[3] = codec), "the parameters of the other codec");
        }
    }

    #[test]
    fn two_pictures_can_change_places() {
        for header in headers() {
            let mut parameters = ordinary(&header, 0);
            header.codec.renumber(&mut parameters, &[0, 1, 2, 3]);
            assert!(parameters == ordinary(&header, 0), "everything stays where it is");
            header.codec.renumber(&mut parameters, &[1, 0, 3, 2]);
            assert!(parameters == ordinary(&header, 1), "and nothing but the numbers has changed");
        }
    }

    #[test]
    fn pictures_get_the_room_that_microsoft_asks_for() {
        let sizes = headers().map(|header| header.surface_size());
        assert_eq!(sizes.map(|size| (size.width, size.height)), [(1920, 1088), (1920, 1152), (1920, 640)]);
    }
}
