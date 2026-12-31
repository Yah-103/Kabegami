//! Writing a pack, frame by frame. Used by the converter.

use super::*;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};

pub struct PackWriter {
    file: BufWriter<File>,
    pub(super) header: Header,
    turn: Turn,
}

impl PackWriter {
    /// `file` is empty. `header.frames` and `header.longest_frame` are filled in
    /// by [`finish`](Self::finish).
    pub fn create(file: File, header: Header) -> Result<Self> {
        let mut file = BufWriter::new(file);
        file.write_all(&header.to_bytes())?;
        Ok(Self { file, header, turn: Turn::default() })
    }

    pub fn frame(&mut self, frame: &Frame, bitstream: &[u8]) -> Result<()> {
        let length = self.header.frame_head_bytes() + frame.slices.len() + bitstream.len();
        let slice_count = u16::try_from(frame.slices.len() / SLICE_BYTES);
        let is_welcome = frame.bitstream_bytes == bitstream.len()
            && frame.is_possible(&self.header)
            && self.turn.takes(frame, &self.header);
        let (Ok(slice_count), true) = (slice_count, is_welcome) else {
            return Err(damaged("the reader would not accept this frame"));
        };
        if length > MOST_FRAME_BYTES as usize {
            return Err(damaged("this frame is too big"));
        }
        self.file.write_all(&(length as u32).to_le_bytes())?;
        self.file.write_all(&[frame.surface as u8, frame.is_keyframe as u8])?;
        self.file.write_all(&slice_count.to_le_bytes())?;
        self.file.write_all(&frame.duration.to_le_bytes())?;
        self.file.write_all(frame.picture)?;
        self.file.write_all(frame.slices)?;
        self.file.write_all(bitstream)?;
        self.header.frames += 1;
        self.header.longest_frame = self.header.longest_frame.max(length as u32);
        Ok(())
    }

    pub fn finish(mut self) -> Result<Header> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&self.header.to_bytes())?;
        self.file.flush()?;
        Ok(self.header)
    }
}
