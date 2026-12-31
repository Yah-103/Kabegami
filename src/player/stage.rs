//! Puts decoded pictures on the screens.
//!
//! There is one picture, exactly as big as the video, no matter how many
//! screens show it. Windows' own compositor stretches it over each screen, so
//! a second or a bigger screen costs us nothing extra.

use super::Method;
use super::clock::Clock;
use super::copies::Copies;
use super::decoder::{Decoder, Layout};
use super::direct::Direct;
use crate::pack::{Header, Part};
use crate::platform::geometry::Rect;
use crate::platform::gpu::Gpu;
use crate::platform::log;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::Threading::INFINITE;
use windows::core::Result;
use windows_numerics::Matrix3x2;

/// The colors of every pack, see `Encoder::new` in the converter.
pub const VIDEO_COLORS: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;

pub struct Stage {
    way: Way,
    /// Closing these would take the picture off the screens.
    _composition: (IDCompositionDevice, IDCompositionTarget),
}

/// Something that the compositor shows: the whole picture or a part of it.
pub struct Piece {
    pub surface: HANDLE,
    pub part: Part,
}

/// How a picture gets from the decoder to the compositor.
enum Way {
    Direct(Direct),
    Copies(Copies),
}

impl Way {
    fn choose(gpu: &Gpu, header: &Header, decoder: &Decoder, method: Method) -> Result<Self> {
        if decoder.layout() == Layout::Separate {
            match Direct::new(gpu, header, decoder) {
                Ok(direct) => return Ok(Self::Direct(direct)),
                Err(error) => log::line(&format!("the short way to the screens is closed: {error}")),
            }
        }
        Ok(Self::Copies(Copies::new(gpu, header, method)?))
    }

    fn pieces(&self) -> &[Piece] {
        match self {
            Self::Direct(direct) => &direct.pieces,
            Self::Copies(copies) => std::slice::from_ref(&copies.piece),
        }
    }
}

impl Stage {
    /// `screens` are measured from the corner of `window`.
    pub fn new(
        gpu: &Gpu,
        window: HWND,
        header: &Header,
        screens: &[Rect],
        decoder: &Decoder,
        method: Method,
    ) -> Result<Self> {
        let way = Way::choose(gpu, header, decoder, method)?;
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice(None::<&IDXGIDevice>)?;
            let target = device.CreateTargetForHwnd(window, true)?;
            let root = device.CreateVisual()?;
            for Piece { surface, part } in way.pieces() {
                let content = device.CreateSurfaceFromHandle(*surface)?;
                for screen in screens {
                    let picture = device.CreateVisual()?;
                    picture.SetContent(&content)?;
                    picture.SetTransform2(&fill(header, screen, part))?;
                    picture.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                    let frame = device.CreateVisual()?;
                    frame.SetOffsetX2(screen.left as f32)?;
                    frame.SetOffsetY2(screen.top as f32)?;
                    frame.SetClip2(&clip(header, screen, part))?;
                    frame.AddVisual(&picture, false, None)?;
                    root.AddVisual(&frame, false, None)?;
                }
            }
            target.SetRoot(&root)?;
            device.Commit()?;
            Ok(Self { way, _composition: (device, target) })
        }
    }

    /// Waits until the decoder has a free canvas for the next picture. False if
    /// `bell` rings first.
    pub fn wait_for_canvas(&self, bell: HANDLE) -> Result<bool> {
        match &self.way {
            Way::Direct(direct) => direct.wait_until_seen(bell, INFINITE),
            // A copied picture is not needed any more.
            Way::Copies(_) => Ok(true),
        }
    }

    /// True if none can be left out. On the short way the decoder has only two
    /// canvases. While the screens show one of them, it cannot go on without
    /// changing them.
    pub fn needs_every_picture(&self) -> bool {
        matches!(self.way, Way::Direct(_))
    }

    /// Shows the newest picture of the decoder.
    pub fn show(&self, decoder: &Decoder, clock: &mut Clock) -> Result<()> {
        match &self.way {
            Way::Direct(direct) => direct.show(decoder.picture()),
            // Here the driver may have a brake.
            Way::Copies(copies) => clock.watch(|| copies.show(decoder.picture())),
        }
    }

    /// Returns when the first picture, which has just been shown, can really be
    /// seen. In a slide show the next one may be a minute away, so the same one
    /// is shown again.
    pub fn wait_until_lit(&self, decoder: &Decoder, bell: HANDLE) -> Result<()> {
        /// In milliseconds. The compositor may be busy with something else, for
        /// example with the question whether a program may become administrator.
        const PATIENCE: u32 = 1000;
        /// Handing over a copy waits until the one before it has arrived. So by
        /// then the first one is surely on the screens.
        const COPIES_UNTIL_LIT: u32 = 4;
        match &self.way {
            Way::Direct(direct) => {
                direct.show(decoder.picture())?;
                direct.wait_until_seen(bell, PATIENCE)?;
            }
            Way::Copies(copies) => {
                for _ in 0..COPIES_UNTIL_LIT {
                    copies.show(decoder.picture())?;
                }
            }
        }
        Ok(())
    }
}

/// Something that we may fill with pictures and the compositor may show.
pub fn create_surface() -> Result<HANDLE> {
    /// `COMPOSITIONOBJECT_READ | COMPOSITIONOBJECT_WRITE`
    const COMPOSITIONOBJECT_ALL_ACCESS: u32 = 3;
    unsafe { DCompositionCreateSurfaceHandle(COMPOSITIONOBJECT_ALL_ACCESS, None) }
}

/// Enlarges the picture until the screen is full, and centers it. Returns how
/// much, and where the corner at the top left lies then.
fn cover(header: &Header, screen: &Rect) -> (f32, f32, f32) {
    let (width, height) = (header.width as f32, header.height as f32);
    let (screen_width, screen_height) = (screen.width() as f32, screen.height() as f32);
    let scale = (screen_width / width).max(screen_height / height);
    (scale, (screen_width - width * scale) / 2.0, (screen_height - height * scale) / 2.0)
}

/// How a part of the picture lies on the screen.
fn fill(header: &Header, screen: &Rect, part: &Part) -> Matrix3x2 {
    let (scale, left, top) = cover(header, screen);
    Matrix3x2 { m11: scale, m22: scale, m31: left, m32: top + part.start as f32 * scale, ..Default::default() }
}

/// Where the screen shows this part. What sticks out of it must not reach the
/// neighbour screen. And two parts meet between two lines of the screen, or both
/// would shine through each other in the line between them.
fn clip(header: &Header, screen: &Rect, part: &Part) -> D2D_RECT_F {
    let (scale, _, top) = cover(header, screen);
    let (width, height) = (screen.width() as f32, screen.height() as f32);
    // `clamp` can complain about its limits, and the code that writes them down
    // would make the exe 13 KB bigger.
    let edge = |line: u32| (top + line as f32 * scale).round().max(0.0).min(height);
    D2D_RECT_F { left: 0.0, top: edge(part.shown.start), right: width, bottom: edge(part.shown.end) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Cut;

    #[test]
    fn a_wide_video_is_cut_at_the_sides_of_a_tall_screen() {
        let header = Header { width: 1920, height: 1080, ..Default::default() };
        let matrix = fill(&header, &Rect::at(500, 0, 1080, 1920), &header.parts()[0]);
        let scale = 1920.0 / 1080.0;
        assert_eq!((matrix.m11, matrix.m22), (scale, scale));
        assert_eq!(matrix.m32, 0.0);
        assert!((matrix.m31 - (1080.0 - 1920.0 * scale) / 2.0).abs() < 0.01);
    }

    #[test]
    fn a_video_of_the_same_shape_fits_exactly() {
        let header = Header { width: 1920, height: 1080, ..Default::default() };
        let matrix = fill(&header, &Rect::at(0, 0, 2560, 1440), &header.parts()[0]);
        assert_eq!((matrix.m31, matrix.m32), (0.0, 0.0));
    }

    #[test]
    fn the_halves_meet_between_two_lines_of_every_screen() {
        for (width, height) in [(2560, 1440), (3840, 2160), (2560, 1080), (1440, 2304), (3840, 1598)] {
            let coded_height = Cut::Halves.lines(height);
            let header = Header { width, height, cut: Cut::Halves, coded_height, ..Default::default() };
            let [top, bottom] = &header.parts()[..] else { panic!("two halves are more than two") };
            for (width, height) in [(2560, 1440), (1920, 1080), (1366, 768), (1080, 1920), (3440, 1440), (801, 601)] {
                let screen = Rect::at(-1920, 40, width, height);
                let (above, below) = (clip(&header, &screen, top), clip(&header, &screen, bottom));
                assert_eq!((above.top, below.bottom), (0.0, height as f32));
                assert_eq!((above.left, above.right), (0.0, width as f32));
                assert_eq!((above.bottom, above.bottom.fract()), (below.top, 0.0), "no gap and nothing twice");
                assert!((above.bottom - height as f32 / 2.0).abs() <= 2.5, "in the middle");
                let (scale, _, corner) = cover(&header, &screen);
                let end = fill(&header, &screen, top).m32 + coded_height as f32 * scale;
                let start = fill(&header, &screen, bottom).m32;
                assert!(end > above.bottom + 4.0 * scale && start < below.top - 4.0 * scale, "enough lines to mix");
                assert!((start - corner - bottom.start as f32 * scale).abs() < 0.01);
            }
        }
    }
}
