//! What both ends of the converter need from Media Foundation, the part of
//! Windows that reads and writes videos.

use crate::picture::Nv12;
use crate::platform::geometry::Size;
use crate::platform::gpu;
use std::fmt;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::{Error, GUID, Result};

/// Who does the work of decoding, resizing and encoding.
pub enum Worker {
    /// The graphics card, many times faster.
    Gpu(IMFDXGIDeviceManager),
    /// The processor, with the codecs that come with Windows. Slower, but the
    /// same on every computer.
    Cpu,
}

impl fmt::Debug for Worker {
    fn fmt(&self, text: &mut fmt::Formatter) -> fmt::Result {
        text.write_str(if let Self::Gpu(_) = self { "the graphics card" } else { "the processor" })
    }
}

/// Must be called once before anything else in this file.
pub fn start() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)
    }
}

impl Worker {
    pub fn gpu() -> Result<Self> {
        let adapters = gpu::adapters()?;
        // The last one is the strongest. Converting is short, so speed wins.
        let gpu = adapters.iter().rev().find_map(|adapter| adapter.open().ok()).ok_or_else(Error::empty)?;
        gpu.allow_many_threads()?;
        let (mut token, mut manager) = (0, None);
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager)? };
        let manager = manager.ok_or_else(Error::empty)?;
        unsafe { manager.ResetDevice(&gpu.device, token)? };
        Ok(Self::Gpu(manager))
    }
}

/// One byte of brightness per pixel, and half as much for the color.
pub fn bytes_of(size: Size) -> usize {
    size.width as usize * size.height as usize * 3 / 2
}

/// Progressive HD video with square pixels.
pub unsafe fn video_type(format: &GUID, size: Size, frame_rate: (u32, u32)) -> Result<IMFMediaType> {
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetGUID(&MF_MT_SUBTYPE, format)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, both(size.width, size.height))?;
        media.SetUINT64(&MF_MT_FRAME_RATE, both(frame_rate.0, frame_rate.1))?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(media)
    }
}

pub unsafe fn attributes(count: u32) -> Result<IMFAttributes> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, count)? };
    attributes.ok_or_else(Error::empty)
}

/// A new frame in ordinary memory. `fill` writes the pixels.
pub fn sample(bytes: usize, fill: impl FnOnce(&mut [u8])) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes as u32)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        // SAFETY: that much was ordered, and nobody else knows this memory yet.
        // Nobody has written into it either, so this comes first.
        data.write_bytes(0, bytes);
        fill(std::slice::from_raw_parts_mut(data, bytes));
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}

/// Lets `use_them` look at the pixels of a frame, wherever they are stored.
pub fn pixels<T>(frame: &IMFSample, size: Size, use_them: impl FnOnce(&Nv12) -> T) -> Result<T> {
    let height = size.height as usize;
    unsafe {
        let buffer = frame.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        // Brightness takes `height` rows, color half as many.
        let pitch = length as usize / (height + height / 2);
        let bytes = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, length as usize) };
        let result = Nv12::new(bytes, pitch, height, size).map(|frame| use_them(&frame));
        buffer.Unlock()?;
        result.ok_or_else(Error::empty)
    }
}

/// Media Foundation stores two numbers in one.
pub fn both(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

pub fn pair(media: &IMFMediaType, key: &GUID) -> Option<(u32, u32)> {
    let value = unsafe { media.GetUINT64(key) }.ok()?;
    Some(((value >> 32) as u32, value as u32))
}
