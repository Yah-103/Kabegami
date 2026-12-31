//! Cuts a picture into parts, because each of them has an encoder of its own.
//!
//! The graphics card copies the lines from one texture to another. They never
//! travel through the memory of the computer.

use super::media::{attributes, bytes_of};
use crate::pack::Part;
use crate::platform::geometry::Size;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{Error, Interface, Result};

pub struct Scissors {
    /// Textures in the size of a part. They come back by themselves when an
    /// encoder has finished with them.
    paper: IMFVideoSampleAllocatorEx,
    size: Size,
}

impl Scissors {
    /// `kind` describes a part of the picture, and `size` is how big it is.
    pub fn new(manager: &IMFDXGIDeviceManager, kind: &IMFMediaType, size: Size) -> Result<Self> {
        const MOST_AT_A_TIME: u32 = 32;
        let mut paper: Option<IMFVideoSampleAllocatorEx> = None;
        unsafe {
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, (&raw mut paper).cast())?;
            let paper = paper.ok_or_else(Error::empty)?;
            let wishes = attributes(1)?;
            let usage = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
            wishes.SetUINT32(&MF_SA_D3D11_BINDFLAGS, usage.0 as u32)?;
            paper.SetDirectXManager(manager)?;
            paper.InitializeSampleAllocatorEx(1, MOST_AT_A_TIME, &wishes, kind)?;
            Ok(Self { paper, size })
        }
    }

    pub fn cut(&self, picture: &IMFSample, part: &Part) -> Result<IMFSample> {
        let piece = self.fresh_paper()?;
        let ((from, from_layer), (to, to_layer)) = (texture(picture)?, texture(&piece)?);
        let lines = D3D11_BOX {
            top: part.start,
            bottom: part.start + self.size.height,
            right: self.size.width,
            back: 1,
            ..Default::default()
        };
        unsafe {
            let context = from.GetDevice()?.GetImmediateContext()?;
            context.CopySubresourceRegion(&to, to_layer, 0, 0, 0, &from, from_layer, Some(&lines));
            // The encoder takes nothing that calls itself empty.
            piece.GetBufferByIndex(0)?.SetCurrentLength(bytes_of(self.size) as u32)?;
        }
        Ok(piece)
    }

    /// We cut faster than the encoders work, so all of it may be in use.
    fn fresh_paper(&self) -> Result<IMFSample> {
        const PATIENCE: u32 = 5000;
        for _ in 0..PATIENCE {
            match unsafe { self.paper.AllocateSample() } {
                Err(error) if error.code() == MF_E_SAMPLEALLOCATOR_EMPTY => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                result => return result,
            }
        }
        Err(MF_E_SAMPLEALLOCATOR_EMPTY.into())
    }
}

/// Where a frame lies in the memory of the graphics card, and in which layer.
fn texture(frame: &IMFSample) -> Result<(ID3D11Texture2D, u32)> {
    let mut texture: Option<ID3D11Texture2D> = None;
    unsafe {
        let buffer: IMFDXGIBuffer = frame.GetBufferByIndex(0)?.cast()?;
        buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
        Ok((texture.ok_or_else(Error::empty)?, buffer.GetSubresourceIndex()?))
    }
}
