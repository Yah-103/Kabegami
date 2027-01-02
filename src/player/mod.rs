//! The player role: shows one wallpaper until it is told to stop.
//!
//! It has two threads. The first owns the window and does nothing but answer
//! its messages: the window is a child of the desktop, and a child that does
//! not answer freezes Explorer. The second reads, decodes and shows frames, and
//! may wait for the disk or the graphics card as long as it has to.

mod brake;
mod clock;
mod color;
mod copies;
mod decoder;
mod desktop;
mod direct;
mod housekeeper;
mod rhythm;
mod stage;
mod still;

use crate::messages::*;
use crate::pack::{Header, PackReader};
use crate::platform::geometry::{Rect, Size};
use crate::platform::gpu::{self, Adapter, Gpu};
use crate::platform::screens::{self, Screen};
use crate::platform::window::{self, Handler, Look};
use crate::platform::{log, paths, process};
use clock::Clock;
use decoder::{Decoder, Layout};
use desktop::Layer;
use housekeeper::Housekeeper;
use stage::Stage;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, Result, w};

/// What the guardian asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Show {
    pub guardian: HWND,
    pub wallpaper: u32,
    /// Where to continue, from an earlier `PLAYER_ASLEEP`. 0 is the beginning.
    pub position: u64,
    pub method: Method,
    /// The ids of the screens to cover.
    pub screens: Vec<String>,
}

impl Show {
    pub fn to_arguments(&self) -> Vec<OsString> {
        let guardian = (self.guardian.0 as isize).to_string();
        let method = (self.method as u8).to_string();
        let numbers = [guardian, self.wallpaper.to_string(), self.position.to_string(), method];
        numbers.iter().chain(&self.screens).map(OsString::from).collect()
    }

    pub fn from_arguments(arguments: &[OsString]) -> Option<Self> {
        let [guardian, wallpaper, position, method, screens @ ..] = arguments else { return None };
        let guardian: isize = guardian.to_str()?.parse().ok()?;
        Some(Self {
            guardian: HWND(guardian as *mut _),
            wallpaper: wallpaper.to_str()?.parse().ok()?,
            position: position.to_str()?.parse().ok()?,
            method: match method.to_str()? {
                "0" => Method::Lightest,
                "1" => Method::Copies,
                _ => Method::OtherCopies,
            },
            screens: screens.iter().map(|id| id.to_string_lossy().into_owned()).collect(),
        })
    }
}

/// How the pictures get to the screens. After a player that has fallen comes one
/// with another method.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Method {
    /// The one that costs the least on this computer.
    #[default]
    Lightest,
    /// Every picture is copied, and the driver may work as it likes to.
    Copies,
    /// The same, but the copies are of the other kind, see `copies.rs`.
    OtherCopies,
}

impl Method {
    /// After the last one comes the first one again.
    pub fn next(self) -> Self {
        match self {
            Self::Lightest => Self::Copies,
            Self::Copies => Self::OtherCopies,
            Self::OtherCopies => Self::Lightest,
        }
    }
}

/// Why there is no wallpaper. The number is the exit code of the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    /// The desktop has no place for one.
    NoRoom = 21,
    /// The graphics card or its driver cannot do it.
    CannotPlay = 22,
}

impl Trouble {
    /// `None` means that the player has left in good order.
    pub fn from_exit_code(code: u32) -> Option<Self> {
        match code {
            0 => None,
            21 => Some(Self::NoRoom),
            // Also after a crash, because those happen inside of drivers.
            _ => Some(Self::CannotPlay),
        }
    }
}

/// Returns when the wallpaper has been taken down.
pub fn run(show: Show) -> std::result::Result<(), Trouble> {
    process::stay_in_the_background();
    let screens = chosen_screens(&show.screens);
    let areas: Vec<Rect> = screens.iter().map(|screen| desktop::relative_to_desktop(&screen.bounds)).collect();
    let (window, remote) = open_window(&show, &areas).map_err(|error| {
        log::line(&format!("there is no room for a wallpaper: {error}"));
        Trouble::NoRoom
    })?;
    // Before the pictures start, or the guardian could hear about them first.
    post(show.guardian, PLAYER_OPENED, window.0 as usize, 0);

    let guardian = show.guardian.0 as isize;
    let window = window.0 as isize;
    let ears = remote.clone();
    std::thread::spawn(move || {
        // Windows handles may cross threads, Rust just cannot know that.
        let (guardian, window) = (HWND(guardian as *mut _), HWND(window as *mut _));
        let Show { wallpaper, position, method, .. } = show;
        let performance = Performance { guardian, window, wallpaper, position, method, areas };
        if let Err(error) = performance.perform(&screens, &ears) {
            log::line(&format!("the wallpaper stopped: {error}"));
            ears.has_failed.store(true, Ordering::Release);
        }
        // Whatever the reason, without frames the window has no purpose.
        post(window, WM_CLOSE, 0, 0);
    });
    window::run_message_loop();
    if remote.has_failed.load(Ordering::Acquire) { Err(Trouble::CannotPlay) } else { Ok(()) }
}

/// The window behind the icons, and how it controls the render thread.
fn open_window(show: &Show, areas: &[Rect]) -> Result<(HWND, Arc<Remote>)> {
    let layer = Layer::find()?;
    let remote = Arc::new(Remote::new()?);
    let still = if show.position == 0 { None } else { still::show(&layer, areas, show.wallpaper).ok() };
    let window = window::create(
        Look {
            class: w!("KabegamiStage"),
            title: w!("Kabegami"),
            style: WS_CHILD,
            // No bitmap of its own: DirectComposition draws straight into it.
            ex_style: WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            bounds: Rect::default(),
            parent: Some(layer.parent),
        },
        StageWindow { remote: remote.clone(), layer: Layer::find()?, still },
    )?;
    layer.place(window)?;
    let Size { width, height } = layer.size();
    log::line(&format!("there is room for {width}x{height} behind the icons"));
    unsafe { SetTimer(Some(window), CHECK_PLACE, 2000, None) };
    Ok((window, remote))
}

/// Keeps the words of the reader for the log. An ordinary `?` loses them.
fn bad_pack(error: std::io::Error) -> Error {
    Error::new(ERROR_INVALID_DATA.into(), error.to_string())
}

/// The wanted screens that are really connected, or else the main one.
fn chosen_screens(ids: &[String]) -> Vec<Screen> {
    let (chosen, others): (Vec<Screen>, Vec<Screen>) = screens::all().into_iter().partition(|s| ids.contains(&s.id));
    if chosen.is_empty() { others.into_iter().filter(|screen| screen.is_primary).collect() } else { chosen }
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Play,
    Pause,
    Sleep,
    Stop,
}

/// How the window's thread controls the render thread.
struct Remote {
    order: AtomicU32,
    /// Rings when there is a new order.
    bell: HANDLE,
    /// The answer, if the render thread could not go on.
    has_failed: AtomicBool,
}

// SAFETY: an event handle may be used from any thread.
unsafe impl Send for Remote {}
unsafe impl Sync for Remote {}

impl Remote {
    fn new() -> Result<Self> {
        let bell = unsafe { CreateEventW(None, false, false, None)? };
        Ok(Self { order: AtomicU32::new(Order::Play as u32), bell, has_failed: AtomicBool::new(false) })
    }

    fn send(&self, order: Order) {
        self.order.store(order as u32, Ordering::Release);
        let _ = unsafe { SetEvent(self.bell) };
    }

    fn order(&self) -> Order {
        match self.order.load(Ordering::Acquire) {
            0 => Order::Play,
            1 => Order::Pause,
            2 => Order::Sleep,
            _ => Order::Stop,
        }
    }

    fn wait_for_order(&self) {
        unsafe { WaitForSingleObject(self.bell, INFINITE) };
    }
}

const CHECK_PLACE: usize = 1;
/// From the render thread: the wallpaper is visible, the still can go.
const STAGE_IS_LIT: u32 = WM_APP + 100;

struct StageWindow {
    remote: Arc<Remote>,
    layer: Layer,
    still: Option<HWND>,
}

impl Handler for StageWindow {
    fn on_message(&self, window: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match message {
            PLAYER_PLAY => self.remote.send(Order::Play),
            PLAYER_PAUSE => self.remote.send(Order::Pause),
            PLAYER_SLEEP => self.remote.send(Order::Sleep),
            STAGE_IS_LIT => {
                if let Some(still) = self.still {
                    let _ = unsafe { DestroyWindow(still) };
                }
            }
            WM_TIMER if wparam.0 == CHECK_PLACE => {
                if !self.layer.is_in_place(window) {
                    log::line("Explorer moved the wallpaper, putting it back");
                    let _ = self.layer.place(window);
                }
            }
            // The last message of every window. If Explorer crashes and takes the
            // desktop with it, `WM_DESTROY` does not come before it.
            WM_NCDESTROY => {
                self.remote.send(Order::Stop);
                unsafe { PostQuitMessage(0) };
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

/// The work of the render thread.
struct Performance {
    guardian: HWND,
    window: HWND,
    wallpaper: u32,
    position: u64,
    method: Method,
    areas: Vec<Rect>,
}

impl Performance {
    fn perform(&self, screens: &[Screen], remote: &Remote) -> Result<()> {
        const CHECK_CLOCK_EVERY: Duration = Duration::from_secs(1);

        let mut pack = PackReader::open(&paths::pack_file(self.wallpaper)).map_err(bad_pack)?;
        pack.resume_at(self.position).map_err(bad_pack)?;
        let header = *pack.header();
        let (gpu, mut decoder) = open_gpu(screens, &header, self.method)?;
        if header.cut.count() > 1 {
            leave_a_buffer_behind(&mut pack, &gpu, &mut decoder)?;
            pack.resume_at(self.position).map_err(bad_pack)?;
        }
        let stage = Stage::new(&gpu, self.window, &header, &self.areas, &decoder, self.method)?;
        let mut clock = Clock::new(screens.iter().map(|screen| screen.frequency).max().unwrap_or(0))?;
        let mut is_lit = false;
        let mut housekeeper = Housekeeper::new();
        let mut next_check = Instant::now() + CHECK_CLOCK_EVERY;
        loop {
            match remote.order() {
                Order::Play => {}
                Order::Pause => {
                    process::release_unused_memory();
                    remote.wait_for_order();
                    clock.resume();
                    continue;
                }
                Order::Sleep => return self.fall_asleep(&mut pack, &gpu, &mut decoder),
                Order::Stop => return Ok(()),
            }
            if !stage.wait_for_canvas(remote.bell)? {
                continue;
            }
            clock.canvas_is_free();
            // Later frames are built from this one, so it is always decoded, but
            // not always shown.
            let duration = paint_next(&mut pack, &mut decoder)?;
            if stage.needs_every_picture() || clock.has_room_for(duration) {
                clock.wait(remote.bell);
                stage.show(&decoder, &mut clock)?;
            }
            clock.advance(duration);

            if !is_lit {
                stage.wait_until_lit(&decoder, remote.bell)?;
                is_lit = true;
                post(self.window, STAGE_IS_LIT, 0, 0);
                post(self.guardian, PLAYER_SHOWING, self.window.0 as usize, 0);
            }
            housekeeper.tidy();
            if Instant::now() >= next_check {
                next_check = Instant::now() + CHECK_CLOCK_EVERY;
                if stage.needs_every_picture() && clock.stumbles() {
                    post(self.guardian, PLAYER_STUMBLES, self.window.0 as usize, 0);
                }
            }
        }
    }

    /// The next player starts with a keyframe. Its picture is kept, so that
    /// waking up looks as if nothing had happened.
    fn fall_asleep(&self, pack: &mut PackReader, gpu: &Gpu, decoder: &mut Decoder) -> Result<()> {
        let header = *pack.header();
        let position = pack.last_keyframe();
        pack.resume_at(position).map_err(bad_pack)?;
        paint_next(pack, decoder)?;
        still::save(gpu, decoder.picture(), &header, self.wallpaper)?;
        post(self.guardian, PLAYER_ASLEEP, self.window.0 as usize, position as isize);
        Ok(())
    }
}

/// Paints the next picture, all parts of it, and returns how long it stays on
/// the screens.
fn paint_next(pack: &mut PackReader, decoder: &mut Decoder) -> Result<u32> {
    let mut duration = 0;
    for _ in 0..pack.header().cut.count() {
        let (frame, bitstream) = pack.next_frame().map_err(bad_pack)?;
        decoder.decode(&frame, bitstream)?;
        duration = frame.duration;
    }
    Ok(duration)
}

/// Saves 0.2 MB for wallpapers in halves, and costs a few milliseconds at the
/// start.
///
/// The second half comes before the card has got the first one, so the driver
/// needs two buffers. NVIDIA's driver seems to look for a free one in a list of
/// everything it has, from the beginning. The second buffer used to lie at the
/// end, behind all that comes with the first frame, and so the whole list was
/// read again and again. When a decoder goes, its buffer stays in its place and
/// is used again. So the first decoder gets a single frame, and then another
/// one takes over.
fn leave_a_buffer_behind(pack: &mut PackReader, gpu: &Gpu, decoder: &mut Decoder) -> Result<()> {
    let (frame, bitstream) = pack.next_frame().map_err(bad_pack)?;
    decoder.decode(&frame, bitstream)?;
    // Without a new one, the old one does the same work.
    let _ = decoder.renew(gpu);
    Ok(())
}

/// Opens a graphics card that can decode this wallpaper.
///
/// First choice is the card a chosen screen is plugged into, because then the
/// pictures never have to travel to another card. If several qualify, the one
/// that needs the least power wins (`adapters` returns them in that order).
fn open_gpu(screens: &[Screen], header: &Header, method: Method) -> Result<(Gpu, Decoder)> {
    let adapters = gpu::adapters()?;
    for Screen { bounds, frequency, .. } in screens {
        let owner = adapters.iter().find(|adapter| adapter.screens.contains(bounds));
        let name = owner.map_or("no card that we know", |adapter| &adapter.name);
        log::line(&format!("a screen with {}x{} and {frequency} Hz on {name}", bounds.width(), bounds.height()));
    }
    let drives_a_screen = |adapter: &Adapter| screens.iter().any(|screen| adapter.screens.contains(&screen.bounds));
    let (first, others): (Vec<_>, Vec<_>) = adapters.into_iter().partition(drives_a_screen);

    let mut last_error = Error::empty();
    for adapter in first.into_iter().chain(others) {
        let result = match method {
            Method::Lightest => open(&adapter, screens, header),
            Method::Copies | Method::OtherCopies => open_carefully(&adapter, header),
        };
        match result {
            Ok(result) => {
                log::line(&format!("playing {}x{} on {adapter}", header.width, header.height));
                return Ok(result);
            }
            Err(error) => {
                log::line(&format!("{adapter} cannot play this: {error}"));
                last_error = error;
            }
        }
    }
    Err(last_error)
}

/// The short way to the screens is only for those that are plugged into this
/// card and show every picture.
fn open(adapter: &Adapter, screens: &[Screen], header: &Header) -> Result<(Gpu, Decoder)> {
    let gpu = adapter.open_quietly()?;
    let is_simple = |screen: &Screen| adapter.screens.contains(&screen.bounds) && shows_everything(screen);
    let is_short = screens.iter().all(is_simple) && direct::is_possible(&gpu);
    let decoder = Decoder::new(&gpu, header, if is_short { Layout::Separate } else { Layout::Stacked })?;
    Ok((gpu, decoder))
}

/// Asks for nothing that only some drivers can do.
fn open_carefully(adapter: &Adapter, header: &Header) -> Result<(Gpu, Decoder)> {
    let gpu = adapter.open()?;
    let decoder = Decoder::new(&gpu, header, Layout::Stacked)?;
    Ok((gpu, decoder))
}

/// No pack has more than 60 pictures per second. A screen with 59.94 is one with
/// 59 for Windows.
fn shows_everything(screen: &Screen) -> bool {
    screen.frequency >= 59
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_show_survives_the_command_line() {
        let show = Show {
            guardian: HWND(0x77 as *mut _),
            wallpaper: 3,
            position: 123_456_789_012,
            method: Method::OtherCopies,
            screens: vec![r"\\?\DISPLAY#ABC1234#5&12345678&0&UID1234#{e6f07b5f}".into()],
        };
        assert_eq!(Show::from_arguments(&show.to_arguments()), Some(show));
        assert_eq!(Show::from_arguments(&["1".into()]), None);
    }
}
