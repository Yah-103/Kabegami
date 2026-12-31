//! The short way to the screens: Windows shows the pictures right where the
//! graphics card has painted them. Nothing is copied, and there is no room for
//! copies in the memory of the card.
//!
//! What Windows calls the composition swapchain came with Windows 11.

use super::decoder::{Canvas, Decoder};
use super::stage::{Piece, VIDEO_COLORS, create_surface};
use crate::pack::Header;
use crate::platform::gpu::Gpu;
use windows::Win32::Foundation::{HANDLE, PRESENTATION_ERROR_LOST, RECT, WAIT_EVENT};
use windows::Win32::Graphics::CompositionSwapchain::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Fence;
use windows::Win32::Graphics::Dxgi::Common::DXGI_ALPHA_MODE_IGNORE;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};
use windows::core::{Error, Result, s, w};

pub struct Direct {
    /// What the compositor puts on the screens, one for each part of the picture.
    pub pieces: Vec<Piece>,
    manager: IPresentationManager,
    surfaces: Vec<IPresentationSurface>,
    buffers: Vec<IPresentationBuffer>,
    /// The number of the newest picture that has left the screens.
    gone: ID3D11Fence,
    /// Rings when `gone` has reached a number that we wait for.
    has_gone: HANDLE,
    /// Rings when the compositor has given up on us.
    is_lost: HANDLE,
}

impl Direct {
    /// The canvases have to be [`Separate`](super::decoder::Layout::Separate).
    pub fn new(gpu: &Gpu, header: &Header, decoder: &Decoder) -> Result<Self> {
        unsafe {
            let manager = create_factory(gpu)?.CreatePresentationManager()?;
            let (mut pieces, mut surfaces) = (Vec::new(), Vec::new());
            for part in header.parts() {
                let handle = create_surface()?;
                let surface = manager.CreatePresentationSurface(handle)?;
                surface.SetColorSpace(VIDEO_COLORS)?;
                surface.SetAlphaMode(DXGI_ALPHA_MODE_IGNORE)?;
                let (right, bottom) = (header.width as i32, header.height.min(header.coded_height) as i32);
                surface.SetSourceRect(&RECT { left: 0, top: 0, right, bottom })?;
                pieces.push(Piece { surface: handle, part });
                surfaces.push(surface);
            }
            Ok(Self {
                pieces,
                surfaces,
                buffers: decoder
                    .canvases()
                    .iter()
                    .map(|canvas| manager.AddBufferFromResource(&canvas.texture))
                    .collect::<Result<_>>()?,
                gone: manager.GetPresentRetiringFence()?,
                has_gone: CreateEventW(None, false, false, None)?,
                is_lost: manager.GetLostEvent()?,
                manager,
            })
        }
    }

    /// All parts of the picture change at the same moment.
    pub fn show<'a>(&self, picture: impl Iterator<Item = &'a Canvas>) -> Result<()> {
        unsafe {
            for (surface, canvas) in self.surfaces.iter().zip(picture) {
                surface.SetBuffer(&self.buffers[canvas.number as usize])?;
            }
            self.manager.Present()
        }
    }

    /// Waits until the newest picture is on the screens. From then on nobody
    /// needs the canvas of the one before it. False if `bell` rings first, or
    /// if it takes more than `limit` milliseconds.
    pub fn wait_until_seen(&self, bell: HANDLE, limit: u32) -> Result<bool> {
        const HAS_GONE: WAIT_EVENT = WAIT_EVENT(1);
        const IS_LOST: WAIT_EVENT = WAIT_EVENT(2);
        unsafe {
            // The pictures are counted from one, and this is the next number.
            let before_newest = self.manager.GetNextPresentId().saturating_sub(2);
            while self.gone.GetCompletedValue() < before_newest {
                self.gone.SetEventOnCompletion(before_newest, self.has_gone)?;
                match WaitForMultipleObjects(&[bell, self.has_gone, self.is_lost], false, limit) {
                    HAS_GONE => {}
                    IS_LOST => return Err(PRESENTATION_ERROR_LOST.into()),
                    _ => return Ok(false),
                }
            }
        }
        Ok(true)
    }
}

/// True if Windows, the driver and the graphics card know the short way.
pub fn is_possible(gpu: &Gpu) -> bool {
    create_factory(gpu).is_ok()
}

fn create_factory(gpu: &Gpu) -> Result<IPresentationFactory> {
    let unsupported = || Error::from(DXGI_ERROR_UNSUPPORTED);
    unsafe {
        // Windows 10 does not have this function, and there the call would end
        // us. So we ask for its name first.
        let library = LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        GetProcAddress(library, s!("CreatePresentationFactory")).ok_or_else(unsupported)?;
        let factory: IPresentationFactory = CreatePresentationFactory(&gpu.device)?;
        if factory.IsPresentationSupported() == 0 { Err(unsupported()) } else { Ok(factory) }
    }
}
