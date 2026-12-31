//! A few smooth shapes, drawn with GDI+. It has been part of every Windows for
//! twenty years and needs no graphics card, which would cost fifty megabytes.

use super::theme::Color;
use crate::picture::Picture;
use crate::platform::geometry::{Rect, Size};
use std::f32::consts::FRAC_1_SQRT_2;
use std::ptr::null_mut;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
use windows::core::PCWSTR;

/// GDI+ must be started once per process. Windows cleans up after us.
pub fn start() {
    let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
    let mut token = 0;
    unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
}

/// Draws into memory and shows the result in one go, so nothing ever flickers.
pub struct Canvas {
    window: HWND,
    paint: PAINTSTRUCT,
    size: Size,
    memory: HDC,
    bitmap: HBITMAP,
    graphics: *mut GpGraphics,
}

impl Canvas {
    /// For `WM_PAINT`. The picture appears when the canvas is dropped.
    pub fn begin(window: HWND, size: Size) -> Self {
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let screen = BeginPaint(window, &mut paint);
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, size.width as i32, size.height as i32);
            SelectObject(memory, bitmap.into());
            SetBkMode(memory, TRANSPARENT);
            let mut graphics = null_mut();
            GdipCreateFromHDC(memory, &mut graphics);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
            Self { window, paint, size, memory, bitmap, graphics }
        }
    }

    pub fn clear(&self, color: Color) {
        unsafe { GdipGraphicsClear(self.graphics, color) };
    }

    pub fn fill(&self, place: Rect, corner: f32, color: Color) {
        with_rounded(place, corner, |path| self.fill_path(path, color));
    }

    fn fill_path(&self, path: *mut GpPath, color: Color) {
        unsafe {
            let mut brush = null_mut();
            GdipCreateSolidFill(color, &mut brush);
            GdipFillPath(self.graphics, brush as *mut _, path);
            GdipDeleteBrush(brush as *mut _);
        }
    }

    /// A wheel with eight teeth and a hole in the middle.
    pub fn gear(&self, (x, y): (f32, f32), radius: f32, color: Color) {
        // The tooth at the top, for a wheel with a radius of 1.
        let mut tooth = [(-0.24, -0.74), (-0.17, -1.0), (0.17, -1.0), (0.24, -0.74)];
        let mut outline = Vec::with_capacity(8 * tooth.len());
        for _ in 0..8 {
            outline.extend(tooth.map(|(right, down)| PointF { X: x + right * radius, Y: y + down * radius }));
            // An eighth of a turn further is the next one.
            tooth = tooth.map(|(right, down)| ((right - down) * FRAC_1_SQRT_2, (right + down) * FRAC_1_SQRT_2));
        }
        let hole = 0.35 * radius;
        unsafe {
            let mut path = null_mut();
            // What lies inside of two shapes is not filled.
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathPolygon(path, outline.as_ptr(), outline.len() as i32);
            GdipAddPathEllipse(path, x - hole, y - hole, 2.0 * hole, 2.0 * hole);
            self.fill_path(path, color);
            GdipDeletePath(path);
        }
    }

    pub fn outline(&self, place: Rect, corner: f32, width: f32, color: Color) {
        with_pen(color, width, |pen| {
            with_rounded(place, corner, |path| _ = unsafe { GdipDrawPath(self.graphics, pen, path) });
        });
    }

    /// Lines with round ends, given as `[x1, y1, x2, y2]`.
    pub fn lines(&self, lines: &[[f32; 4]], width: f32, color: Color) {
        with_pen(color, width, |pen| {
            for [x1, y1, x2, y2] in lines {
                unsafe { GdipDrawLine(self.graphics, pen, *x1, *y1, *x2, *y2) };
            }
        });
    }

    /// Part of a circle, clockwise from the top. `part` goes from 0 to 1.
    pub fn arc(&self, place: Rect, part: f32, width: f32, color: Color) {
        let (x, y) = (place.left as f32, place.top as f32);
        let (w, h) = (place.width() as f32, place.height() as f32);
        with_pen(color, width, |pen| {
            unsafe { GdipDrawArc(self.graphics, pen, x, y, w, h, -90.0, part * 360.0) };
        });
    }

    /// Fills a rounded rectangle with a picture that has exactly its size.
    pub fn picture(&self, place: Rect, corner: f32, picture: &Bitmap) {
        unsafe {
            let mut brush = null_mut();
            GdipCreateTexture(picture.0 as *mut _, WrapModeClamp, &mut brush);
            GdipTranslateTextureTransform(brush, place.left as f32, place.top as f32, MatrixOrderAppend);
            with_rounded(place, corner, |path| _ = GdipFillPath(self.graphics, brush as *mut _, path));
            GdipDeleteBrush(brush as *mut _);
        }
    }

    pub fn text(&self, text: &str, place: Rect, font: &Font, color: Color, format: DRAW_TEXT_FORMAT) {
        unsafe {
            // GDI wants red first.
            let [blue, green, red, _] = color.to_le_bytes();
            SetTextColor(self.memory, COLORREF(u32::from_le_bytes([red, green, blue, 0])));
            SelectObject(self.memory, font.0.into());
            let mut text: Vec<u16> = text.encode_utf16().collect();
            let mut place: RECT = place.into();
            DrawTextW(self.memory, &mut text, &mut place, format | DT_NOPREFIX);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteGraphics(self.graphics);
            let (width, height) = (self.size.width as i32, self.size.height as i32);
            let _ = BitBlt(self.paint.hdc, 0, 0, width, height, Some(self.memory), 0, 0, SRCCOPY);
            let _ = DeleteDC(self.memory);
            let _ = DeleteObject(self.bitmap.into());
            let _ = EndPaint(self.window, &self.paint);
        }
    }
}

fn with_pen(color: Color, width: f32, draw: impl FnOnce(*mut GpPen)) {
    unsafe {
        let mut pen = null_mut();
        GdipCreatePen1(color, width, UnitPixel, &mut pen);
        GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
        draw(pen);
        GdipDeletePen(pen);
    }
}

fn with_rounded(place: Rect, corner: f32, draw: impl FnOnce(*mut GpPath)) {
    let (left, top) = (place.left as f32, place.top as f32);
    let (right, bottom) = (place.right as f32, place.bottom as f32);
    let round = (corner * 2.0).min(right - left).min(bottom - top).max(0.1);
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipAddPathArc(path, left, top, round, round, 180.0, 90.0);
        GdipAddPathArc(path, right - round, top, round, round, 270.0, 90.0);
        GdipAddPathArc(path, right - round, bottom - round, round, round, 0.0, 90.0);
        GdipAddPathArc(path, left, bottom - round, round, round, 90.0, 90.0);
        GdipClosePathFigure(path);
        draw(path);
        GdipDeletePath(path);
    }
}

/// A picture that GDI+ can draw.
pub struct Bitmap(*mut GpBitmap);

impl Bitmap {
    /// A smoothly resized copy, `side` pixels wide and high.
    pub fn resized(picture: &Picture, side: i32) -> Self {
        const RGB_32_BIT: i32 = 0x0002_2009;
        unsafe {
            let (width, height) = (picture.size.width as i32, picture.size.height as i32);
            let pixels = picture.pixels.as_ptr() as *const u8;
            let (mut original, mut copy, mut graphics) = (null_mut(), null_mut(), null_mut());
            GdipCreateBitmapFromScan0(width, height, width * 4, RGB_32_BIT, Some(pixels), &mut original);
            GdipCreateBitmapFromScan0(side, side, 0, RGB_32_BIT, None, &mut copy);
            GdipGetImageGraphicsContext(copy as *mut _, &mut graphics);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
            GdipDrawImageRectI(graphics, original as *mut _, 0, 0, side, side);
            GdipDeleteGraphics(graphics);
            GdipDisposeImage(original as *mut _);
            Self(copy)
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe { GdipDisposeImage(self.0 as *mut _) };
    }
}

pub struct Font(HFONT);

impl Font {
    pub fn new(name: PCWSTR, height: i32) -> Self {
        Self(unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                name,
            )
        })
    }

    /// The height of a text that is wrapped at `width`.
    pub fn height_of(&self, text: &str, width: i32, format: DRAW_TEXT_FORMAT) -> i32 {
        unsafe {
            let screen = GetDC(None);
            let before = SelectObject(screen, self.0.into());
            let mut text: Vec<u16> = text.encode_utf16().collect();
            let mut place = RECT { right: width, ..Default::default() };
            let height = DrawTextW(screen, &mut text, &mut place, format | DT_NOPREFIX | DT_CALCRECT);
            SelectObject(screen, before);
            ReleaseDC(None, screen);
            height
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}
