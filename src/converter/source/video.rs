//! Any video that Windows can read.

use super::paint::paint;
use super::{Facts, Picture, Source, stream};
use crate::converter::media::{Worker, attributes, bytes_of, pair, pixels, sample, video_type};
use crate::converter::time::{length_of_a_frame, sane_frame_rate};
use crate::picture::Nv12;
use crate::platform::geometry::Size;
use crate::platform::log;
use std::fs::File;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{Error, GUID, Interface, Result};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const EVERYTHING: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const THE_FILE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

/// One decoded and resized frame, and when it appears.
type Frame = (IMFSample, i64);

pub struct Video {
    facts: Facts,
    reader: IMFSourceReader,
    size: Size,
    /// The file once more, if the processor does the work and has not begun.
    second_chance: Option<File>,
    /// The first frame, if somebody has already looked at it.
    first: Option<Frame>,
    /// The frames come in red, green and blue.
    needs_paint: bool,
}

impl Video {
    pub fn open(file: File, worker: &Worker) -> Result<Self> {
        let second_chance = if let Worker::Cpu = worker { Some(file.try_clone()?) } else { None };
        let reader = read_with(file, worker)?;
        unsafe {
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            let size = upright_size(&native).ok_or_else(Error::empty)?;
            let frame_rate = sane_frame_rate(pair(&native, &MF_MT_FRAME_RATE));
            let duration = reader
                .GetPresentationAttribute(THE_FILE, &MF_PD_DURATION)
                .ok()
                .and_then(|value| u64::try_from(&value).ok())
                .unwrap_or(0) as i64;
            // Extra pixels would only cost memory.
            let facts = Facts { size, frame_rate, duration, most_scale: 1.0 };
            Ok(Self { facts, reader, size, second_chance, first: None, needs_paint: false })
        }
    }

    fn ask_for(&self, format: &GUID) -> Result<IMFMediaType> {
        unsafe {
            let frames = video_type(format, self.size, self.facts.frame_rate)?;
            if *format == MFVideoFormat_RGB32 {
                frames.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
                // From top to bottom. Windows also knows it the other way round.
                frames.SetUINT32(&MF_MT_DEFAULT_STRIDE, self.size.width * 4)?;
            }
            self.reader.SetCurrentMediaType(VIDEO, None, &frames)?;
            self.leave_gaps_alone()?;
            self.reader.GetCurrentMediaType(VIDEO)
        }
    }

    /// Where two frames are far apart, the video processor of Windows fills the
    /// gap with copies. A single wrong time in a file can be years away, and
    /// then it would never finish and fill the whole disk.
    unsafe fn leave_gaps_alone(&self) -> Result<()> {
        unsafe {
            let reader: IMFSourceReaderEx = self.reader.cast()?;
            for index in 0.. {
                let (mut category, mut transform) = (GUID::default(), None);
                let is_last = reader.GetTransformForStream(VIDEO, index, Some(&mut category), &mut transform).is_err();
                let Some(transform) = transform.filter(|_| !is_last) else { break };
                if category == MFT_CATEGORY_VIDEO_PROCESSOR {
                    transform.GetAttributes()?.SetUINT32(&MF_XVP_DISABLE_FRC, 1)?;
                }
            }
        }
        Ok(())
    }

    fn read(&self) -> Result<Option<Frame>> {
        const FAILED: u32 = MF_SOURCE_READERF_ERROR.0 as u32;
        const FINISHED: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;
        let bytes = if self.needs_paint { bytes_of_rgb(self.size) } else { bytes_of(self.size) };
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
            if flags & FAILED != 0 {
                return Err(MF_E_INVALID_STREAM_DATA.into());
            }
            if let Some(sample) = sample {
                // The encoder of a graphics card would simply read on.
                let is_whole = unsafe { sample.GetTotalLength()? } as usize >= bytes;
                return if is_whole { Ok(Some((sample, time))) } else { Err(MF_E_BUFFERTOOSMALL.into()) };
            }
            if flags & FINISHED != 0 {
                return Ok(None);
            }
        }
    }
}

impl Source for Video {
    fn facts(&self) -> &Facts {
        &self.facts
    }

    fn deliver(&mut self, size: Size) -> Result<IMFMediaType> {
        self.size = size;
        let frames = self.ask_for(&MFVideoFormat_NV12)?;
        // Without a graphics card, Windows loses all colors when it turns HDR
        // into ordinary light. The same in red, green and blue comes out right.
        if let Some(file) = self.second_chance.take() {
            self.first = self.read().unwrap_or_default();
            if self.first.take_if(|(frame, _)| has_lost_its_colors(frame, size)).is_some() {
                log::line("Windows has lost the colors of this video, so they are made here");
                self.reader = read_with(file, &Worker::Cpu)?;
                self.ask_for(&MFVideoFormat_RGB32)?;
                self.needs_paint = true;
            }
        }
        Ok(frames)
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        let frame = if self.first.is_some() { self.first.take() } else { self.read()? };
        let Some((mut frame, time)) = frame else { return Ok(None) };
        if self.needs_paint {
            frame = painted(&frame, self.size)?;
        }
        Ok(Some(Picture { frame, time, length: length_of_a_frame(self.facts.frame_rate) }))
    }
}

fn read_with(file: File, worker: &Worker) -> Result<IMFSourceReader> {
    unsafe {
        let wishes = attributes(4)?;
        wishes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        wishes.SetUINT32(&MF_SOURCE_READER_DISABLE_CAMERA_PLUGINS, 1)?;
        if let Worker::Gpu(manager) = worker {
            wishes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
            wishes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        }
        let reader = MFCreateSourceReaderFromByteStream(&stream::open(file)?, &wishes)?;
        // The sound is never even read.
        reader.SetStreamSelection(EVERYTHING, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        Ok(reader)
    }
}

fn has_lost_its_colors(frame: &IMFSample, size: Size) -> bool {
    pixels(frame, size, |frame: &Nv12| frame.has_lost_its_colors()).unwrap_or(false)
}

fn bytes_of_rgb(size: Size) -> usize {
    size.width as usize * size.height as usize * 4
}

/// The same frame, with brightness and color instead of red, green and blue.
fn painted(frame: &IMFSample, size: Size) -> Result<IMFSample> {
    unsafe {
        let buffer = frame.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let bytes = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, length as usize) };
        let result = match bytes.get(..bytes_of_rgb(size)) {
            Some(bytes) => sample(bytes_of(size), |target| paint(bytes.as_chunks().0, size, target)),
            None => Err(MF_E_BUFFERTOOSMALL.into()),
        };
        buffer.Unlock()?;
        result
    }
}

/// The size of the picture as a person sees it. Phones store portrait videos
/// lying on their side, and old formats have pixels that are not square.
fn upright_size(native: &IMFMediaType) -> Option<Size> {
    /// Pixels up to twice as wide as high do exist, for example on DVDs.
    fn is_sane((width, height): &(u32, u32)) -> bool {
        let (width, height) = (*width as u64, *height as u64);
        width > 0 && height > 0 && width <= height * 4 && height <= width * 4
    }
    let (width, height) = pair(native, &MF_MT_FRAME_SIZE).filter(|(w, h)| *w >= 16 && *h >= 16)?;
    let (pixel_width, pixel_height) = pair(native, &MF_MT_PIXEL_ASPECT_RATIO).filter(is_sane).unwrap_or((1, 1));
    let width = u32::try_from(width as u64 * pixel_width as u64 / pixel_height as u64).ok()?;
    let is_on_its_side = unsafe { native.GetUINT32(&MF_MT_VIDEO_ROTATION) }.is_ok_and(|angle| angle % 180 == 90);
    Some(if is_on_its_side { Size { width: height, height: width } } else { Size { width, height } })
}
