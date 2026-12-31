//! Finding the graphics cards and opening a Direct3D device on one of them.

use super::geometry::{Rect, Size};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Error, GUID, Interface, Result};

/// A graphics card and the screens that are plugged into it.
pub struct Adapter {
    adapter: IDXGIAdapter1,
    id: LUID,
    pub name: String,
    pub driver: Driver,
    pub screens: Vec<Rect>,
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub driver: Driver,
}

/// Who has made the card, and how old its driver is.
#[derive(Clone, Copy)]
pub struct Driver {
    maker: u32,
    version: [u16; 4],
}

const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;

/// All real graphics cards, the one that needs the least power first. On a
/// computer with two, that is the one inside the processor.
pub fn adapters() -> Result<Vec<Adapter>> {
    let mut adapters: Vec<Adapter> = Vec::new();
    let mut screens = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let sorting_factory: Result<IDXGIFactory6> = factory.cast();
        let get = |number| match &sorting_factory {
            Ok(factory) => factory.EnumAdapterByGpuPreference(number, DXGI_GPU_PREFERENCE_MINIMUM_POWER),
            // The first versions of Windows 10 only know one order.
            Err(_) => factory.EnumAdapters1(number),
        };
        while let Ok(adapter) = get(adapters.len() as u32) {
            let description = adapter.GetDesc1()?;
            let length = description.Description.iter().position(|&c| c == 0).unwrap_or(0);
            let mut outputs = (0..).map_while(|number| adapter.EnumOutputs(number).ok());
            outputs.try_for_each(|output| {
                screens.push((output.GetDesc()?, adapters.len()));
                Ok::<_, Error>(())
            })?;
            adapters.push(Adapter {
                driver: Driver::of(&adapter, description.VendorId),
                adapter,
                id: description.AdapterLuid,
                name: String::from_utf16_lossy(&description.Description[..length]),
                screens: Vec::new(),
            });
        }
    }
    let owners = owners();
    for (screen, claimed) in screens {
        let owner = owners.iter().find(|(name, _)| *name == screen.DeviceName);
        let real = owner.and_then(|(_, id)| adapters.iter().position(|adapter| adapter.id == *id));
        adapters[real.unwrap_or(claimed)].screens.push(screen.DesktopCoordinates.into());
    }
    Ok(adapters)
}

/// The name of every screen, and the card that it is really plugged into.
///
/// Direct3D bends the truth here. If the user prefers one of the cards for our
/// program, it says that all screens are plugged into that one. We would believe
/// it, every picture would have to travel from there to the other card, and the
/// wallpaper would stutter. The part of Windows that turns the screens on knows
/// better.
fn owners() -> Vec<([u16; 32], LUID)> {
    let (mut path_count, mut mode_count) = (0, 0);
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).is_err() {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let (path, mode) = (paths.as_mut_ptr(), modes.as_mut_ptr());
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, path, &mut mode_count, mode, None).is_err() {
            return Vec::new();
        }
        paths.truncate(path_count as usize);
        let owner = |path: &DISPLAYCONFIG_PATH_INFO| {
            let mut screen = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            screen.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of_val(&screen) as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            // It gets the header, but fills the whole structure.
            let is_known = DisplayConfigGetDeviceInfo((&raw mut screen).cast()) == 0;
            is_known.then_some((screen.viewGdiDeviceName, path.sourceInfo.adapterId))
        };
        paths.iter().filter_map(owner).collect()
    }
}

impl Driver {
    fn of(adapter: &IDXGIAdapter1, maker: u32) -> Self {
        // Without an answer it counts as very old.
        let version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or_default();
        Self { maker, version: [48, 32, 16, 0].map(|place| (version >> place) as u16) }
    }

    pub fn is_nvidia(&self) -> bool {
        self.maker == NVIDIA
    }

    /// True if programs may hand over pictures with the colors of a video. With
    /// older drivers they can be black, or appear in a wrong place. The authors
    /// of Chromium have found that out on millions of computers. In their list
    /// of driver bugs these are the numbers 304 and 364.
    pub fn takes_video_colors(&self) -> bool {
        match self.maker {
            NVIDIA => self.version >= [27, 21, 14, 5638],
            AMD => self.version >= [31, 0, 22023, 1014],
            _ => true,
        }
    }
}

impl std::fmt::Display for Adapter {
    fn fmt(&self, text: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [a, b, c, d] = self.driver.version;
        write!(text, "{} with driver {a}.{b}.{c}.{d}", self.name)
    }
}

impl Adapter {
    pub fn open(&self) -> Result<Gpu> {
        self.open_with(D3D11_CREATE_DEVICE_FLAG(0))
    }

    /// For somebody who wants a few pictures per second and nothing else. The
    /// driver does its work in our own thread instead of starting others. For
    /// so little work the others cost more than they help.
    pub fn open_quietly(&self) -> Result<Gpu> {
        self.open_with(D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS)
    }

    fn open_with(&self, wishes: D3D11_CREATE_DEVICE_FLAG) -> Result<Gpu> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &self.adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT | wishes,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let (Some(device), Some(context)) = (device, context) else { return Err(Error::empty()) };
        Ok(Gpu { device, context, driver: self.driver })
    }
}

impl Gpu {
    /// Media Foundation uses the device from several threads.
    pub fn allow_many_threads(&self) -> Result<()> {
        let lock: ID3D11Multithread = self.device.cast()?;
        unsafe { _ = lock.SetMultithreadProtected(true) };
        Ok(())
    }

    /// True if the card says that it plays such videos. `profile` is one of
    /// `D3D11_DECODER_PROFILE_*`.
    pub fn has_profile(&self, profile: GUID) -> bool {
        let device: Result<ID3D11VideoDevice> = self.device.cast();
        device.is_ok_and(|device| unsafe {
            let mut profiles = 0..device.GetVideoDecoderProfileCount();
            profiles.any(|index| device.GetVideoDecoderProfile(index).is_ok_and(|known| known == profile))
        })
    }

    /// How the video block of the card wants to be spoken to for pictures of
    /// this size.
    pub fn video_decoder(
        &self,
        profile: GUID,
        coded: Size,
    ) -> Result<(D3D11_VIDEO_DECODER_DESC, D3D11_VIDEO_DECODER_CONFIG)> {
        // Cards offer several ways of describing slices. The pack uses the short
        // one, where the hardware reads the slice headers itself. It has another
        // number in every codec.
        let short_slices = if profile == D3D11_DECODER_PROFILE_H264_VLD_NOFGT { 2 } else { 1 };
        let device: ID3D11VideoDevice = self.device.cast()?;
        let description = D3D11_VIDEO_DECODER_DESC {
            Guid: profile,
            SampleWidth: coded.width,
            SampleHeight: coded.height,
            OutputFormat: DXGI_FORMAT_NV12,
        };
        unsafe {
            for index in 0..device.GetVideoDecoderConfigCount(&description)? {
                let mut config = D3D11_VIDEO_DECODER_CONFIG::default();
                device.GetVideoDecoderConfig(&description, index, &mut config)?;
                if config.ConfigBitstreamRaw == short_slices {
                    return Ok((description, config));
                }
            }
        }
        Err(Error::new(DXGI_ERROR_UNSUPPORTED, "no video decoder with short slices"))
    }

    /// True if every picture may be a texture of its own that the compositor
    /// shows. Otherwise they have to lie in one texture, on top of each other.
    pub fn takes_separate_pictures(&self, config: &D3D11_VIDEO_DECODER_CONFIG) -> bool {
        /// What the bit means is in the DXVA specification.
        const SEPARATE_PICTURES: u16 = 1 << 14;
        match self.driver.maker {
            // The driver only says it for HEVC, but it is just as true for H.264:
            // the pictures are the same, bit by bit.
            NVIDIA => true,
            // Here the driver paints wrong colors into the upper lines as soon as
            // somebody else may see the textures (number 507 of Chromium's list).
            AMD => false,
            _ => config.ConfigDecoderSpecific & SEPARATE_PICTURES != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_drivers_get_ordinary_colors() {
        let takes = |maker, version| Driver { maker, version }.takes_video_colors();
        assert!(takes(NVIDIA, [32, 0, 16, 2147]) && takes(NVIDIA, [27, 21, 14, 5638]));
        assert!(!takes(NVIDIA, [27, 21, 14, 5206]) && !takes(NVIDIA, [21, 21, 13, 7892]) && !takes(NVIDIA, [0; 4]));
        assert!(
            takes(AMD, [32, 0, 11027, 1003]) && !takes(AMD, [31, 0, 21925, 1001]) && !takes(AMD, [27, 20, 1034, 6])
        );
        assert!(takes(0x8086, [20, 19, 15, 5171]));
    }
}
