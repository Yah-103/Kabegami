//! Gives a picture the colors of ordinary programs, for the second kind of
//! [`Copies`](super::copies::Copies). The video processor of the graphics card
//! does the work.

use super::decoder::Canvas;
use super::stage::VIDEO_COLORS;
use crate::pack::{Header, Part};
use crate::platform::gpu::Gpu;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, Result};

pub struct ColorConverter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    width: u32,
}

impl ColorConverter {
    pub fn new(gpu: &Gpu, header: &Header) -> Result<Self> {
        let any_rate = DXGI_RATIONAL { Numerator: 30, Denominator: 1 };
        let input = header.surface_size();
        let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: any_rate,
            InputWidth: input.width,
            InputHeight: input.height,
            OutputFrameRate: any_rate,
            OutputWidth: header.width,
            OutputHeight: header.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let device: ID3D11VideoDevice = gpu.device.cast()?;
        let context: ID3D11VideoContext1 = gpu.context.cast()?;
        unsafe {
            let enumerator = device.CreateVideoProcessorEnumerator(&description)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, VIDEO_COLORS);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            Ok(Self { device, context: context.cast()?, enumerator, processor, width: header.width })
        }
    }

    pub fn convert(&self, canvas: &Canvas, target: &ID3D11Texture2D) -> Result<()> {
        let mut input = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        input.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: canvas.layer };
        let output = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let lines =
            |top: u32, bottom: u32| RECT { left: 0, top: top as i32, right: self.width as i32, bottom: bottom as i32 };
        let Part { start, shown } = &canvas.part;
        let (source, place) = (lines(shown.start - start, shown.end - start), lines(shown.start, shown.end));
        let (mut from, mut to) = (None, None);
        unsafe {
            self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&source));
            self.context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&place));
            // Everything else in here would become black.
            self.context.VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&place));
            self.device.CreateVideoProcessorInputView(&canvas.texture, &self.enumerator, &input, Some(&mut from))?;
            self.device.CreateVideoProcessorOutputView(target, &self.enumerator, &output, Some(&mut to))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(from),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(&self.processor, to.as_ref(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}
