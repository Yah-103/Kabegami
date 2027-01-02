//! The panel role: the small window with the wallpapers and the plus.
//!
//! It never changes anything itself. It shows the library, tells the guardian
//! what the user has clicked, and shows the library again when the guardian
//! says that it has changed. Hiding the window ends this process, so a panel
//! that nobody looks at costs nothing.

mod canvas;
mod drop;
mod layout;
mod menu;
mod picker;
mod settings;
mod theme;
mod tooltips;
mod view;

use crate::converter::Failure;
use crate::messages::*;
use crate::platform::controls;
use crate::platform::geometry::Rect;
use crate::platform::icon;
use crate::platform::process;
use crate::platform::screens;
use crate::platform::window::{self, Handler, Look};
use crate::player::Trouble;
use layout::Item;
use settings::Settings;
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::OsString;
use std::time::{Duration, Instant};
use tooltips::Tooltips;
use view::{Message, View};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::HDROP;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result, w};

pub fn to_arguments(guardian: HWND) -> [OsString; 2] {
    ["--panel".into(), (guardian.0 as isize).to_string().into()]
}

pub fn from_arguments(arguments: &[OsString]) -> Option<HWND> {
    let [guardian] = arguments else { return None };
    let guardian: isize = guardian.to_str()?.parse().ok()?;
    Some(HWND(guardian as *mut _))
}

/// Returns when the window has been closed.
pub fn run(guardian: HWND) -> Result<()> {
    controls::use_modern_ones();
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    canvas::start();

    let (room, dpi) = room_around_the_mouse();
    let mut view = View::new(dpi);
    view.arrange(room.size());
    let bounds = layout::middle_of(room, view.layout.window);
    let window = window::create(
        Look {
            class: w!("KabegamiPanel"),
            title: w!("Kabegami"),
            style: WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            ex_style: WS_EX_APPWINDOW | WS_EX_ACCEPTFILES,
            bounds,
            parent: None,
        },
        Panel { guardian, view: RefCell::new(view), tooltips: OnceCell::new(), growth: Cell::new(None) },
    )?;
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
    }
    post(guardian, PANEL_OPENED, window.0 as usize, 0);
    window::run_message_loop();
    Ok(())
}

/// People look where their mouse is, so this is where the window opens.
fn room_around_the_mouse() -> (Rect, u32) {
    unsafe {
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        let mut dpi = (96, 96);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1);
        (room_around(Rect::at(mouse.x, mouse.y, 1, 1)), dpi.0)
    }
}

/// The free part of the screen that shows the middle of `place`, or else of the
/// main one. Windows may have no screen at all for a moment.
fn room_around(place: Rect) -> Rect {
    let (x, y) = (place.left + place.width() / 2, place.top + place.height() / 2);
    let screens = screens::all();
    let around = screens.iter().find(|screen| screen.bounds.contains(x, y));
    let best = around.or_else(|| screens.iter().find(|screen| screen.is_primary));
    best.map_or_else(screens::whole_desktop, |screen| screen.work_area)
}

struct Panel {
    guardian: HWND,
    view: RefCell<View>,
    tooltips: OnceCell<Tooltips>,
    growth: Cell<Option<Growth>>,
}

/// The window is on its way to a new size.
#[derive(Clone, Copy)]
struct Growth {
    from: Rect,
    to: Rect,
    started: Instant,
}

/// 100 % and 500 %, more than that Windows does not offer.
const SMALLEST_DPI: u32 = 96;
const BIGGEST_DPI: u32 = 480;

const GROW_TIMER: usize = 1;
const GROW_TIME: Duration = Duration::from_millis(220);

/// Only runs while the settings are open.
const SETTINGS_TIMER: usize = 2;
const SETTINGS_PAUSE: Duration = Duration::from_secs(1);

/// Starts over with every picture, so it rings when the window has been still
/// for a moment. Then nobody needs the memory that painting takes.
const TIDY_TIMER: usize = 3;
/// Shorter than a `SETTINGS_PAUSE`, or it might never ring.
const TIDY_AFTER: Duration = Duration::from_millis(800);

impl Handler for Panel {
    fn on_message(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match message {
            WM_CREATE => self.dress(window),
            WM_PAINT => {
                self.view.borrow().paint(window);
                unsafe { SetTimer(Some(window), TIDY_TIMER, TIDY_AFTER.as_millis() as u32, None) };
            }
            // Everything is painted at once, nothing has to be erased before.
            WM_ERASEBKGND => return Some(LRESULT(1)),

            // From the guardian.
            OPEN_PANEL => _ = unsafe { SetForegroundWindow(window) },
            LIBRARY_CHANGED => {
                self.view.borrow_mut().reload();
                self.refresh_settings(window);
                self.rearrange(window);
            }
            CONVERT_PROGRESS => {
                self.view.borrow_mut().set_progress(wparam.0 as u32, lparam.0);
                repaint(window);
            }
            CONVERT_FAILED => {
                let failure = Failure::from_exit_code(lparam.0 as u32).unwrap_or(Failure::Damaged);
                self.show_message(window, Some(Message::Video(failure)));
            }
            PLAYER_HEALTH => {
                let trouble = Trouble::from_exit_code(lparam.0 as u32).map(Message::Wallpaper);
                // Good news only end the bad ones about the same thing.
                if trouble.is_some() || matches!(self.view.borrow().message, Some(Message::Wallpaper(_))) {
                    self.show_message(window, trouble);
                }
            }

            // The mouse. Everything that is not an item moves the window.
            WM_NCHITTEST => {
                let is_item = self.item_at_screen_point(window, lparam).is_some();
                return Some(LRESULT(if is_item { HTCLIENT } else { HTCAPTION } as isize));
            }
            WM_MOUSEMOVE => {
                let item = self.item_at(lparam);
                self.set_hot(window, item);
            }
            WM_MOUSELEAVE => self.set_hot(window, None),
            WM_LBUTTONUP => {
                if let Some(item) = self.item_at(lparam) {
                    self.click(window, item);
                }
            }
            WM_RBUTTONUP => {
                if let Some(item) = self.item_at(lparam) {
                    self.choose_screen(window, item);
                }
            }
            WM_DROPFILES => {
                for video in drop::files(HDROP(wparam.0 as *mut _)) {
                    Letter::Add(video).send(self.guardian);
                }
            }

            WM_KEYDOWN => return self.press_key(window, VIRTUAL_KEY(wparam.0 as u16)),

            // The buttons of the taskbar, and Alt+F4.
            WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_MINIMIZE => self.click(window, Item::Hide),
            // "Show desktop" minimizes windows without asking them first.
            WM_SIZE if wparam.0 as u32 == SIZE_MINIMIZED => post(window, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0),
            WM_CLOSE => self.click(window, Item::Exit),

            WM_TIMER if wparam.0 == GROW_TIMER => self.keep_growing(window),
            WM_TIMER if wparam.0 == SETTINGS_TIMER => self.refresh_settings(window),
            WM_TIMER if wparam.0 == TIDY_TIMER => {
                let _ = unsafe { KillTimer(Some(window), TIDY_TIMER) };
                process::release_unused_memory();
            }
            WM_DPICHANGED => {
                self.view.borrow_mut().set_dpi((wparam.0 as u32 & 0xFFFF).clamp(SMALLEST_DPI, BIGGEST_DPI));
                self.rearrange(window);
            }
            WM_DISPLAYCHANGE => {
                self.view.borrow_mut().screens = screens::all();
                self.rearrange(window);
            }
            WM_SETTINGCHANGE => {
                self.view.borrow_mut().follow_windows_theme();
                self.follow_theme(window);
                repaint(window);
            }
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Panel {
    /// The first thing a new window does.
    fn dress(&self, window: HWND) {
        set_attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
        for (kind, icon) in [(ICON_SMALL, icon::small()), (ICON_BIG, icon::big())] {
            unsafe { SendMessageW(window, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize))) };
        }
        let _ = self.tooltips.set(Tooltips::new(window));
        self.follow_theme(window);
        self.explain_items();
    }

    fn follow_theme(&self, window: HWND) {
        let is_dark = self.view.borrow().is_dark();
        set_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, BOOL::from(is_dark).0);
        if let Some(tooltips) = self.tooltips.get() {
            tooltips.use_dark_colors(is_dark);
        }
    }

    fn explain_items(&self) {
        let view = self.view.borrow();
        let explain = |&(item, place): &(Item, Rect)| (place, view.explanation(item));
        // On top of each other, the upper one has to come first.
        let texts: Vec<(Rect, String)> = view.layout.items.iter().rev().map(explain).collect();
        if let Some(tooltips) = self.tooltips.get() {
            tooltips.replace(&texts, view.library.language.is_right_to_left(), 320);
        }
    }

    /// Gives everything its place again and lets the window grow or shrink.
    fn rearrange(&self, window: HWND) {
        let now = bounds_of(window);
        let room = room_around(now);
        let size = {
            let mut view = self.view.borrow_mut();
            view.arrange(room.size());
            view.layout.window
        };
        self.explain_items();
        let target = self.growth.get().map_or(now, |growth| growth.to);
        if target.size() != size {
            self.growth.set(Some(Growth { from: now, to: layout::grow(target, size, room), started: Instant::now() }));
            unsafe { SetTimer(Some(window), GROW_TIMER, USER_TIMER_MINIMUM, None) };
        }
        repaint(window);
    }

    fn keep_growing(&self, window: HWND) {
        let Some(growth) = self.growth.get() else { return };
        let time = growth.started.elapsed().as_secs_f32() / GROW_TIME.as_secs_f32();
        let place = if time < 1.0 && wants_animations() {
            // Fast at first, then gently into place.
            let way = 1.0 - (1.0 - time).powi(3);
            let between = |from: i32, to: i32| from + ((to - from) as f32 * way).round() as i32;
            let (from, to) = (growth.from, growth.to);
            Rect::new(
                between(from.left, to.left),
                between(from.top, to.top),
                between(from.right, to.right),
                between(from.bottom, to.bottom),
            )
        } else {
            let _ = unsafe { KillTimer(Some(window), GROW_TIMER) };
            self.growth.set(None);
            growth.to
        };
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
        unsafe {
            let _ = SetWindowPos(window, None, place.left, place.top, place.width(), place.height(), flags);
            let _ = UpdateWindow(window);
        }
    }

    fn show_message(&self, window: HWND, message: Option<Message>) {
        let old = std::mem::replace(&mut self.view.borrow_mut().message, message);
        if old != message {
            self.rearrange(window);
        }
    }

    /// The click on the gear.
    fn open_or_close_settings(&self, window: HWND) {
        let is_open = self.view.borrow().settings.is_some();
        if is_open {
            let _ = unsafe { KillTimer(Some(window), SETTINGS_TIMER) };
            self.view.borrow_mut().settings = None;
        } else {
            self.view.borrow_mut().settings = Some(Settings::read());
            unsafe { SetTimer(Some(window), SETTINGS_TIMER, SETTINGS_PAUSE.as_millis() as u32, None) };
        }
        self.rearrange(window);
    }

    fn refresh_settings(&self, window: HWND) {
        let mut view = self.view.borrow_mut();
        if view.settings.is_none() {
            return;
        }
        let settings = Some(Settings::read());
        if view.settings != settings {
            view.settings = settings;
            repaint(window);
        }
    }

    fn click(&self, window: HWND, item: Item) {
        let guardian = self.guardian;
        self.show_message(window, None);
        match item {
            Item::Hide => _ = unsafe { DestroyWindow(window) },
            Item::Exit => {
                post(guardian, QUIT, 0, 0);
                let _ = unsafe { DestroyWindow(window) };
            }
            Item::Wallpaper(id) => post(guardian, ACTIVATE, id as usize, 0),
            Item::Delete(id) => post(guardian, REMOVE, id as usize, 0),
            Item::Add => {
                let words = self.view.borrow().words();
                if let Some(video) = picker::choose_video(window, words) {
                    Letter::Add(video).send(guardian);
                }
            }
            Item::Screen(number) => {
                let id = self.view.borrow().screens.get(number).map(|screen| screen.id.clone());
                if let Some(id) = id {
                    Letter::ToggleScreen(id.into()).send(guardian);
                }
            }
            Item::Settings => self.open_or_close_settings(window),
            Item::StartWithWindows => {
                let starts = self.view.borrow().settings.as_ref().map(|settings| settings.starts_with_windows);
                if let Some(starts) = starts {
                    post(guardian, START_WITH_WINDOWS, !starts as usize, 0);
                }
            }
        }
    }

    /// The menu of a wallpaper: which screen should show it?
    fn choose_screen(&self, window: HWND, item: Item) {
        let (Item::Wallpaper(wallpaper) | Item::Delete(wallpaper)) = item else { return };
        // Nothing may stay borrowed while the menu is open, it lets messages in.
        let (entries, ids) = {
            let view = self.view.borrow();
            let chosen = view.library.chosen_screens(&view.screens);
            let shows_it = |screen| chosen.contains(screen) && view.library.wallpaper_on(&screen.id) == Some(wallpaper);
            let text = view.words().show_on;
            let entries: Vec<(String, bool)> = view
                .screens
                .iter()
                .enumerate()
                .map(|(number, screen)| (text.replace("{}", &(number + 1).to_string()), shows_it(screen)))
                .collect();
            let ids: Vec<String> = view.screens.iter().map(|screen| screen.id.clone()).collect();
            (entries, ids)
        };
        // With a single screen there is nothing to choose.
        if ids.len() < 2 {
            return;
        }
        if let Some(id) = menu::ask(window, &entries).and_then(|number| ids.get(number)) {
            Letter::ShowOn { wallpaper, screen: id.into() }.send(self.guardian);
        }
    }

    fn press_key(&self, window: HWND, key: VIRTUAL_KEY) -> Option<LRESULT> {
        let focus = self.view.borrow().focus;
        match (key, focus) {
            (VK_ESCAPE, _) => self.click(window, Item::Hide),
            (VK_RETURN | VK_SPACE, Some(item)) => self.click(window, item),
            (VK_DELETE, Some(Item::Wallpaper(id))) => self.click(window, Item::Delete(id)),
            (VK_APPS, Some(item)) => self.choose_screen(window, item),
            (VK_RIGHT | VK_DOWN, _) => self.move_focus(window, 1),
            (VK_LEFT | VK_UP, _) => self.move_focus(window, -1),
            (VK_TAB, _) => {
                let is_backwards = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                self.move_focus(window, if is_backwards { -1 } else { 1 });
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn move_focus(&self, window: HWND, step: isize) {
        let mut view = self.view.borrow_mut();
        let items: Vec<Item> = view.layout.items.iter().map(|(item, _)| *item).collect();
        let current = view.focus.and_then(|focus| items.iter().position(|item| *item == focus));
        let next = match current {
            Some(index) => (index as isize + step).rem_euclid(items.len() as isize) as usize,
            None => 0,
        };
        view.focus = items.get(next).copied();
        repaint(window);
    }

    fn item_at(&self, lparam: LPARAM) -> Option<Item> {
        let (x, y) = point_of(lparam);
        self.view.borrow().layout.item_at(x, y)
    }

    fn item_at_screen_point(&self, window: HWND, lparam: LPARAM) -> Option<Item> {
        let (x, y) = point_of(lparam);
        let window = bounds_of(window);
        self.view.borrow().layout.item_at(x - window.left, y - window.top)
    }

    fn set_hot(&self, window: HWND, item: Option<Item>) {
        let old = std::mem::replace(&mut self.view.borrow_mut().hot, item);
        if old == item {
            return;
        }
        repaint(window);
        if item.is_some() {
            // Ask to hear about it when the mouse goes away.
            let mut request = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut request) };
        }
    }
}

fn repaint(window: HWND) {
    let _ = unsafe { InvalidateRect(Some(window), None, false) };
}

fn bounds_of(window: HWND) -> Rect {
    let mut bounds = RECT::default();
    let _ = unsafe { GetWindowRect(window, &mut bounds) };
    bounds.into()
}

/// Mouse messages carry two signed 16-bit numbers.
fn point_of(lparam: LPARAM) -> (i32, i32) {
    (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32)
}

fn set_attribute(window: HWND, attribute: DWMWINDOWATTRIBUTE, value: i32) {
    // Windows 10 does not know all of them, and looks fine without.
    let _ = unsafe { DwmSetWindowAttribute(window, attribute, &value as *const _ as *const _, 4) };
}

/// Some people have switched animations off in the settings of Windows.
fn wants_animations() -> bool {
    let mut wants = BOOL(1);
    let target = Some(&mut wants as *mut _ as *mut _);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, target, Default::default()) };
    wants.as_bool()
}
