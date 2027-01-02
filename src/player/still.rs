//! The picture that bridges the moment between waking up and the first frame.
//!
//! Opening a graphics card takes up to a quarter of a second. Without the
//! still, the user's normal wallpaper would flash up in that time.

use super::decoder::Canvas;
use super::desktop::{self, Layer};
use crate::pack::Header;
use crate::picture::{Nv12, Picture};
use crate::platform::geometry::{Rect, Size};
use crate::platform::gpu::Gpu;
use crate::platform::paths;
use crate::platform::window::{self, Handler, Look};
use std::fs::File;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, Result, w};

/// Wide enough to look right for a blink, small enough to load in no time.
const WIDTH: u32 = 1280;

/// Keeps this picture for the next wake-up.
pub fn save<'a>(gpu: &Gpu, picture: impl Iterator<Item = &'a Canvas>, header: &Header, wallpaper: u32) -> Result<()> {
    let size = Size { width: header.width, height: header.height };
    let description = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    unsafe {
        let mut copy = None;
        gpu.device.CreateTexture2D(&description, None, Some(&mut copy))?;
        let copy = copy.ok_or_else(Error::empty)?;
        for canvas in picture {
            canvas.copy_to(&copy, &gpu.context, size.width);
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let (pitch, rows) = (mapped.RowPitch as usize, size.height as usize);
        // Brightness first, then color with half as many rows.
        let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * rows * 3 / 2);
        let frame = Nv12::new(bytes, pitch, rows, size);
        let picture = frame.map(|frame| Picture::from_frame(&frame, still_size(header)));
        gpu.context.Unmap(&copy, 0);
        picture.ok_or_else(Error::empty)?.save(&mut File::create(paths::still_file(wallpaper))?)?;
    }
    Ok(())
}

fn still_size(header: &Header) -> Size {
    let width = header.width.min(WIDTH);
    Size { width, height: (header.height * width / header.width).max(1) }
}

struct StillWindow;

impl Handler for StillWindow {
    fn on_message(&self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        None
    }
}

/// Shows the kept picture on all `screens`. Destroy the window when the real
/// wallpaper is there.
pub fn show(layer: &Layer, screens: &[Rect], wallpaper: u32) -> Result<HWND> {
    let picture = Picture::load(&paths::still_file(wallpaper))?;
    let still = window::create(
        Look {
            class: w!("KabegamiStill"),
            title: w!(""),
            style: WS_CHILD,
            ex_style: WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            bounds: Rect::default(),
            parent: Some(layer.parent),
        },
        StillWindow,
    )?;
    unsafe {
        // Invisible until it is painted, or it would start with a black flash.
        SetLayeredWindowAttributes(still, COLORREF(0), 0, LWA_ALPHA)?;
        layer.place(still)?;
        keep_to(still, screens);
        paint(still, &picture, screens);
        SetLayeredWindowAttributes(still, COLORREF(0), 255, LWA_ALPHA)?;
    }
    Ok(still)
}

/// Other screens may show another wallpaper, so the window must not lie over
/// them.
unsafe fn keep_to(window: HWND, screens: &[Rect]) {
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        for screen in screens {
            let part = CreateRectRgn(screen.left, screen.top, screen.right, screen.bottom);
            CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        // From here on the region belongs to Windows.
        SetWindowRgn(window, Some(region), false);
    }
}

unsafe fn paint(window: HWND, picture: &Picture, screens: &[Rect]) {
    let (width, height) = (picture.size.width as i32, picture.size.height as i32);
    let format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative: the first row is the top one
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let canvas = GetDC(Some(window));
        // The smooth mode takes 31 ms per screen instead of 2, and for a blink
        // nobody sees the difference.
        SetStretchBltMode(canvas, COLORONCOLOR);
        for screen in screens {
            let area = desktop::covering_part(width, height, screen);
            StretchDIBits(
                canvas,
                screen.left,
                screen.top,
                screen.width(),
                screen.height(),
                area.left,
                area.top,
                area.width(),
                area.height(),
                Some(picture.pixels.as_ptr() as *const _),
                &format,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        ReleaseDC(Some(window), canvas);
    }
}
