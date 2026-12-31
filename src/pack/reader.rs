//! Reading a pack in an endless loop. Used by the player.
//!
//! The bitstream of a frame never comes into our own memory. The player lets
//! Windows read it from the file straight into the buffer of the graphics card.

use super::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Take};
use std::path::Path;

pub struct PackReader {
    file: File,
    header: Header,
    /// The newest frame without its bitstream.
    head: Vec<u8>,
    /// Where the next frame starts, and where the last one ends.
    position: u64,
    end: u64,
    last_keyframe: u64,
    turn: Turn,
}

const FIRST_FRAME: u64 = HEADER_BYTES as u64;

impl PackReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let mut bytes = [0; HEADER_BYTES];
        file.read_exact(&mut bytes)?;
        let header = Header::from_bytes(&bytes)?;
        let end = file.metadata()?.len();
        Ok(Self {
            file,
            header,
            head: Vec::new(),
            position: FIRST_FRAME,
            end,
            last_keyframe: FIRST_FRAME,
            turn: Turn::default(),
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Where the newest frame that can start the wallpaper is. Give it to
    /// [`resume_at`](Self::resume_at) to continue from there later.
    pub fn last_keyframe(&self) -> u64 {
        self.last_keyframe
    }

    /// Continues from a position that `last_keyframe` returned. Any other
    /// position starts the wallpaper from the beginning.
    pub fn resume_at(&mut self, keyframe: u64) -> Result<()> {
        if !(FIRST_FRAME..self.end).contains(&keyframe) {
            return self.go_to(FIRST_FRAME);
        }
        self.go_to(keyframe)?;
        let mut head = [0; 6];
        let is_keyframe = self.file.read_exact(&mut head).is_ok()
            && self.is_possible_length(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
            && self.header.part_of(head[4] as u32) == 0
            && head[5] == 1;
        self.go_to(if is_keyframe { keyframe } else { FIRST_FRAME })
    }

    /// The next frame, and its bitstream, which must be read before the next call.
    /// After the last frame comes the first one again. If the picture is cut, its
    /// parts come one after the other.
    pub fn next_frame(&mut self) -> Result<(Frame<'_>, Take<&File>)> {
        const LENGTH_BYTES: usize = 4;
        let is_new_picture = self.turn.part == 0;
        if is_new_picture && self.position >= self.end {
            self.go_to(FIRST_FRAME)?;
        }
        // Nearly every frame has a single slice, and then this is all of it.
        let first_slice = LENGTH_BYTES + self.header.frame_head_bytes();
        self.head.resize(first_slice + SLICE_BYTES, 0);
        self.file.read_exact(&mut self.head)?;
        let length = u32::from_le_bytes([self.head[0], self.head[1], self.head[2], self.head[3]]);
        if !self.is_possible_length(length) {
            return Err(damaged("the wallpaper pack is cut off or damaged"));
        }
        let broken = || damaged("the wallpaper pack has an impossible frame");
        let next = self.position + LENGTH_BYTES as u64 + length as u64;
        let slice_count = u16::from_le_bytes([self.head[6], self.head[7]]) as usize;
        let head_bytes = first_slice + slice_count.max(1) * SLICE_BYTES;
        let bitstream_bytes = (LENGTH_BYTES + length as usize).checked_sub(head_bytes).ok_or_else(broken)?;
        self.head.resize(head_bytes, 0);
        self.file.read_exact(&mut self.head[first_slice + SLICE_BYTES..])?;

        let (facts, rest) = self.head[LENGTH_BYTES..].split_at(FACTS_BYTES);
        let (picture, slices) = rest.split_at(self.header.codec.picture_bytes());
        let frame = Frame {
            surface: facts[0] as u32,
            is_keyframe: facts[1] == 1,
            duration: u32::from_le_bytes([facts[4], facts[5], facts[6], facts[7]]),
            picture,
            slices,
            bitstream_bytes,
        };
        if slice_count == 0 || !frame.is_possible(&self.header) || !self.turn.takes(&frame, &self.header) {
            return Err(broken());
        }
        if is_new_picture && frame.is_keyframe {
            self.last_keyframe = self.position;
        }
        self.position = next;
        Ok((frame, (&self.file).take(bitstream_bytes as u64)))
    }

    fn go_to(&mut self, position: u64) -> Result<()> {
        self.position = self.file.seek(SeekFrom::Start(position))?;
        self.turn = Turn::default();
        Ok(())
    }

    fn is_possible_length(&self, length: u32) -> bool {
        (self.header.frame_head_bytes() as u32..=self.header.longest_frame).contains(&length)
            && self.position + 4 + length as u64 <= self.end
    }
}
