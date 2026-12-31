//! The long way to the screens, which works on every computer: each picture is
//! copied into a swap chain that is exactly as big as the video.
//!
//! There are two kinds of copies. One has the colors of a video, like the
//! picture itself. The other one has those of ordinary programs. It takes more
//! memory, but there are drivers that only get along with this kind, and others
//! that only get along with the first one.

use super::Method;
use super::color::ColorConverter;
use super::decoder::Canvas;
use super::stage::{Piece, VIDEO_COLORS, create_surface};
use crate::pack::{Header, Part};
use crate::platform::gpu::Gpu;
use crate::platform::log;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

pub struct Copies {
    /// What the compositor puts on the screens.
    pub piece: Piece,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    width: u32,
    /// Only for copies with ordinary colors.
    converter: Option<ColorConverter>,
}

impl Copies {
    pub fn new(gpu: &Gpu, header: &Header, method: Method) -> Result<Self> {
        // The last hope is the opposite of what should have worked.
        let prefers_video = gpu.driver.takes_video_colors() != (method == Method::OtherCopies);
        unsafe {
            let link: IDXGIDevice1 = gpu.device.cast()?;
            // One frame in the queue is enough, more would only take memory.
            link.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactoryMedia = link.GetAdapter()?.GetParent()?;
            let create = |format| create_swap_chain(gpu, &factory, header, format);
            let video = prefers_video.then(|| create(DXGI_FORMAT_NV12));
            let ((surface, swap_chain), converter) = match video {
                Some(Ok(video)) => (video, None),
                // The compositor does not take them everywhere.
                _ => (create(DXGI_FORMAT_B8G8R8A8_UNORM)?, Some(ColorConverter::new(gpu, header)?)),
            };
            let colors = if converter.is_some() { "ordinary colors" } else { "the colors of a video" };
            log::line(&format!("every picture is copied, with {colors}"));
            let piece = Piece { surface, part: Part { start: 0, shown: 0..header.height } };
            Ok(Self { piece, context: gpu.context.clone(), swap_chain, width: header.width, converter })
        }
    }

    /// Waits if the driver is not ready for another picture yet.
    pub fn show<'a>(&self, picture: impl Iterator<Item = &'a Canvas>) -> Result<()> {
        let screen: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
        for canvas in picture {
            match &self.converter {
                None => canvas.copy_to(&screen, &self.context, self.width),
                Some(converter) => converter.convert(canvas, &screen)?,
            }
        }
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)).ok() }
    }
}

/// With `DXGI_FORMAT_NV12` it takes the colors of a video.
unsafe fn create_swap_chain(
    gpu: &Gpu,
    factory: &IDXGIFactoryMedia,
    header: &Header,
    format: DXGI_FORMAT,
) -> Result<(HANDLE, IDXGISwapChain1)> {
    let is_video = format == DXGI_FORMAT_NV12;
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: header.width,
        Height: header.height,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
        Flags: if is_video { DXGI_SWAP_CHAIN_FLAG_YUV_VIDEO.0 as u32 } else { 0 },
        ..Default::default()
    };
    unsafe {
        let surface = create_surface()?;
        let swap_chain =
            factory.CreateSwapChainForCompositionSurfaceHandle(&gpu.device, Some(surface), &description, None)?;
        if is_video {
            swap_chain.cast::<IDXGISwapChain3>()?.SetColorSpace1(VIDEO_COLORS)?;
        }
        Ok((surface, swap_chain))
    }
}
