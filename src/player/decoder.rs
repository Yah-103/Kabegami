//! Talks to the video block of the graphics card directly (DXVA).
//!
//! The pack already contains everything the hardware wants to know, so this is
//! only a messenger. The point of doing it ourselves: Media Foundation keeps 8
//! or more spare pictures, we keep exactly as many as the video needs (two).
//!
//! If the picture is cut into halves, this decoder is as big as one of them and
//! paints them one after the other. It remembers nothing between two frames, so
//! it does not mind that they belong to different videos.

use super::bad_pack;
use crate::pack::{Codec, Frame, Header, Part};
use crate::platform::geometry::Size;
use crate::platform::gpu::Gpu;
use std::io::Read;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Error, GUID, Interface, Result};

/// The size of the full `DXVA_PicParams_H264`. The pack leaves out the end,
/// which is always zero.
const H264_PICTURE_BYTES: usize = 1040;

/// `DXVA_Qmatrix_H264` with every weight at 16, which means "no weighting".
const FLAT_MATRICES: [u8; 6 * 16 + 2 * 64] = [16; 6 * 16 + 2 * 64];

pub struct Decoder {
    context: ID3D11VideoContext,
    decoder: ID3D11VideoDecoder,
    canvases: Vec<Canvas>,
    layout: Layout,
    places: Places,
    codec: Codec,
    /// Number of 16x16 blocks in a picture. Only H.264 counts in them.
    blocks: u32,
}

/// What the graphics card paints a picture on, or a part of it.
pub struct Canvas {
    pub number: u32,
    /// The part of the picture that it is for.
    pub part: Part,
    pub texture: ID3D11Texture2D,
    /// The layer of the texture. Always 0 if it is a texture of its own.
    pub layer: u32,
    view: ID3D11VideoDecoderOutputView,
}

impl Canvas {
    /// Copies the lines that are shown to their place in the whole picture.
    pub fn copy_to(&self, picture: &ID3D11Texture2D, context: &ID3D11DeviceContext, width: u32) {
        let Part { start, shown } = &self.part;
        let lines = D3D11_BOX {
            top: shown.start - start,
            bottom: shown.end - start,
            right: width,
            back: 1,
            ..Default::default()
        };
        unsafe {
            context.CopySubresourceRegion(picture, 0, 0, shown.start, 0, &self.texture, self.layer, Some(&lines));
        }
    }
}

/// How the canvases lie in the memory of the graphics card.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    /// Every canvas is a texture of its own, and Windows can show it as it is.
    Separate,
    /// All of them are layers of one texture. Every graphics card can do that.
    Stacked,
}

impl Decoder {
    /// If the card cannot do what `layout` asks for, the pictures are stacked.
    pub fn new(gpu: &Gpu, header: &Header, layout: Layout) -> Result<Self> {
        let device: ID3D11VideoDevice = gpu.device.cast()?;
        let profile = match header.codec {
            Codec::H264 => D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
            Codec::Hevc => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        };
        let coded = Size { width: header.coded_width, height: header.coded_height };
        let (description, config) = gpu.video_decoder(profile, coded)?;
        let create = |layout| Ok((create_canvases(gpu, header, layout, profile)?, layout));
        let wants_separate = layout == Layout::Separate && gpu.takes_separate_pictures(&config);
        let separate = wants_separate.then(|| create(Layout::Separate)).and_then(Result::ok);
        let (canvases, layout) = separate.map_or_else(|| create(Layout::Stacked), Ok)?;
        Ok(Self {
            context: gpu.context.cast()?,
            decoder: unsafe { device.CreateVideoDecoder(&description, &config)? },
            places: Places::new(canvases.len(), header.cut.count() as usize),
            canvases,
            layout,
            codec: header.codec,
            blocks: header.coded_width / 16 * (header.coded_height / 16),
        })
    }

    /// Goes on with another hardware decoder that is just like this one. The next
    /// frame has to be a keyframe.
    pub fn renew(&mut self, gpu: &Gpu) -> Result<()> {
        let device: ID3D11VideoDevice = gpu.device.cast()?;
        let (mut description, mut config) = Default::default();
        unsafe {
            self.decoder.GetCreationParameters(&mut description, &mut config)?;
            self.decoder = device.CreateVideoDecoder(&description, &config)?;
        }
        Ok(())
    }

    pub fn canvases(&self) -> &[Canvas] {
        &self.canvases
    }

    /// The canvases with the newest picture, from top to bottom.
    pub fn picture(&self) -> impl Iterator<Item = &Canvas> {
        self.places.newest.iter().flatten().map(|place| &self.canvases[*place as usize])
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Paints the next picture, or the next part of it. The one before it stays
    /// as it is.
    pub fn decode(&mut self, frame: &Frame, bitstream: impl Read) -> Result<()> {
        let place = self.places.next(frame.surface, frame.is_keyframe);
        let canvas = &self.canvases[place as usize];
        let mut picture = [0; H264_PICTURE_BYTES];
        picture[..frame.picture.len()].copy_from_slice(frame.picture);
        self.codec.renumber(&mut picture, &self.places.canvases);

        self.begin(canvas)?;
        let bitstream = self.hand_over(D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, frame.bitstream_bytes, bitstream)?;
        let slices = self.copy(D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, frame.slices)?;
        match self.codec {
            Codec::H264 => {
                let picture = self.copy(D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, &picture)?;
                let matrices = self.copy(D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, &FLAT_MATRICES)?;
                self.submit(&[picture, matrices, bitstream, slices])
            }
            Codec::Hevc => {
                let picture = &picture[..frame.picture.len()];
                let picture = self.copy(D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, picture)?;
                self.submit(&[picture, bitstream, slices])
            }
        }
    }

    fn submit(&self, buffers: &[D3D11_VIDEO_DECODER_BUFFER_DESC]) -> Result<()> {
        unsafe {
            self.context.SubmitDecoderBuffers(&self.decoder, buffers)?;
            self.context.DecoderEndFrame(&self.decoder)
        }
    }

    /// The hardware may still be busy with the last picture.
    fn begin(&self, canvas: &Canvas) -> Result<()> {
        const TRIES: u32 = 200;
        for _ in 0..TRIES {
            if unsafe { self.context.DecoderBeginFrame(&self.decoder, &canvas.view, 0, None) }.is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        unsafe { self.context.DecoderBeginFrame(&self.decoder, &canvas.view, 0, None) }
    }

    fn copy(&self, kind: D3D11_VIDEO_DECODER_BUFFER_TYPE, bytes: &[u8]) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
        self.hand_over(kind, bytes.len(), bytes)
    }

    /// Fills a buffer of the driver with the next `length` bytes from `source`.
    fn hand_over(
        &self,
        kind: D3D11_VIDEO_DECODER_BUFFER_TYPE,
        length: usize,
        mut source: impl Read,
    ) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
        let (mut capacity, mut target) = (0, std::ptr::null_mut());
        unsafe {
            self.context.GetDecoderBuffer(&self.decoder, kind, &mut capacity, &mut target)?;
            let result = if length <= capacity as usize && !target.is_null() {
                // SAFETY: the buffer is ours until it is given back below.
                source.read_exact(std::slice::from_raw_parts_mut(target as *mut u8, length)).map_err(bad_pack)
            } else {
                Err(Error::empty())
            };
            self.context.ReleaseDecoderBuffer(&self.decoder, kind)?;
            result?;
        }
        let holds_blocks = self.codec == Codec::H264
            && matches!(kind, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM | D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL);
        Ok(D3D11_VIDEO_DECODER_BUFFER_DESC {
            BufferType: kind,
            DataSize: length as u32,
            NumMBsInBuffer: if holds_blocks { self.blocks } else { 0 },
            ..Default::default()
        })
    }
}

/// Which canvas belongs to which number in the pack.
///
/// At first canvas 0 belongs to number 0, and so on. But when the wallpaper
/// starts over, the first picture often has the number of the last one, and
/// that is still on the screens. Then two numbers change their canvases. This
/// can only happen at a keyframe, because nothing after it is built from
/// anything before it.
///
/// The parts of a picture have nothing to do with each other here. The canvases
/// of a part follow each other, and none of them ever changes to another part.
struct Places {
    canvases: Vec<u8>,
    /// For each part of the picture, the canvas that was painted last.
    newest: Vec<Option<u8>>,
}

impl Places {
    fn new(count: usize, parts: usize) -> Self {
        Self { canvases: (0..count as u8).collect(), newest: vec![None; parts] }
    }

    /// The canvas for the next picture, or for the next part of it.
    fn next(&mut self, number: u32, is_keyframe: bool) -> u8 {
        let number = number as usize;
        let count = self.canvases.len() / self.newest.len();
        let part = number / count;
        if is_keyframe && self.newest[part] == Some(self.canvases[number]) {
            let other = part * count + (number + 1) % count;
            self.canvases.swap(number, other);
        }
        *self.newest[part].insert(self.canvases[number])
    }
}

fn create_canvases(gpu: &Gpu, header: &Header, layout: Layout, profile: GUID) -> Result<Vec<Canvas>> {
    let device: ID3D11VideoDevice = gpu.device.cast()?;
    // While one of them is on the screens, the next picture needs another one.
    let count = header.surfaces.max(2 * header.cut.count());
    let parts = header.parts();
    let stack = if layout == Layout::Stacked { Some(create_texture(gpu, header, count)?) } else { None };
    let create = |number| {
        let (texture, layer) = match &stack {
            Some(texture) => (texture.clone(), number),
            None => (create_texture(gpu, header, 1)?, 0),
        };
        let mut description = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
            DecodeProfile: profile,
            ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        description.Anonymous.Texture2D.ArraySlice = layer;
        let mut view = None;
        unsafe { device.CreateVideoDecoderOutputView(&texture, &description, Some(&mut view))? };
        let part = parts[number as usize * parts.len() / count as usize].clone();
        Ok(Canvas { number, part, texture, layer, view: view.ok_or_else(Error::empty)? })
    };
    (0..count).map(create).collect()
}

fn create_texture(gpu: &Gpu, header: &Header, layers: u32) -> Result<ID3D11Texture2D> {
    let size = header.surface_size();
    // A texture with a single layer goes to the compositor, which is another
    // process.
    let is_shared = layers == 1;
    let sharing = D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE;
    let description = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: layers,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_DECODER.0 as u32,
        MiscFlags: if is_shared { sharing.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut texture = None;
    unsafe { gpu.device.CreateTexture2D(&description, None, Some(&mut texture))? };
    texture.ok_or_else(Error::empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays a pack three times. Every picture is built from the one before it,
    /// and only the first one is a keyframe. `numbers` are those of the top, and
    /// all other parts do the same with canvases of their own.
    fn play(numbers: &[u32]) {
        for parts in 1..=2 {
            let mut places = Places::new(2 * parts, parts);
            let mut before: Option<(Vec<u8>, usize)> = None;
            for index in (0..numbers.len()).cycle().take(3 * numbers.len()) {
                let painted: Vec<u8> =
                    (0..parts).map(|part| places.next(2 * part as u32 + numbers[index], index == 0)).collect();
                for part in 0..parts {
                    assert_eq!(painted[part] as usize / 2, part, "a canvas has moved to another part");
                    let Some((shown, number)) = &before else { continue };
                    let is_free = painted[part] != shown[part];
                    assert!(is_free, "picture {index} of {numbers:?} is painted over the one on the screens");
                    let stays = places.canvases[2 * part + number] == shown[part];
                    assert!(index == 0 || stays, "the picture before it has moved");
                }
                before = Some((painted, numbers[index] as usize));
            }
        }
    }

    #[test]
    fn the_picture_on_the_screens_is_never_painted_over() {
        play(&[0, 1, 0, 1]);
        play(&[0, 1, 0, 1, 0]);
        play(&[0]);
        play(&[1, 0, 1]);
    }

    #[test]
    fn without_a_keyframe_everything_stays_where_it_is() {
        let mut places = Places::new(3, 1);
        assert_eq!([2, 2, 0, 1, 1].map(|number| places.next(number, false)), [2, 2, 0, 1, 1]);
        assert_eq!([1, 2, 0].map(|number| places.next(number, number == 1)), [2, 1, 0]);
    }
}
