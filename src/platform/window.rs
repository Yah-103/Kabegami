//! A Rust face for Win32 windows: implement [`Handler`] and messages arrive as
//! method calls.

use super::geometry::Rect;
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result};

/// What a window does with its messages.
///
/// Windows may call back into the same handler while it is still busy (a menu
/// or a resize does that), so it gets `&self` and keeps its state in cells.
pub trait Handler {
    /// Return `None` to let Windows do its usual thing.
    fn on_message(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT>;
}

/// How a new window looks and where it goes.
pub struct Look {
    pub class: PCWSTR,
    pub title: PCWSTR,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
    pub bounds: Rect,
    pub parent: Option<HWND>,
}

thread_local! {
    /// The windows of this thread and what handles their messages.
    ///
    /// The usual place for this is a pointer inside the window. But every other
    /// program can write there, and we would follow whatever it wrote.
    static HANDLERS: RefCell<Vec<(HWND, Rc<dyn Handler>)>> = const { RefCell::new(Vec::new()) };

    /// Belongs to the window that is just being created.
    static NEWCOMER: RefCell<Option<Rc<dyn Handler>>> = const { RefCell::new(None) };
}

/// Creates a window that owns its handler until it is destroyed.
pub fn create(look: Look, handler: impl Handler + 'static) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: look.class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        // Registering the same class twice fails, and that is fine.
        RegisterClassW(&class);

        NEWCOMER.set(Some(Rc::new(handler)));
        CreateWindowExW(
            look.ex_style,
            look.class,
            look.title,
            look.style,
            look.bounds.left,
            look.bounds.top,
            look.bounds.width(),
            look.bounds.height(),
            look.parent,
            None,
            Some(instance),
            None,
        )
    }
}

/// The number of the process that a window belongs to, 0 if there is no such
/// window.
pub fn owner_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Handles the messages that have already arrived, and returns.
pub fn dispatch_waiting_messages() {
    let mut message = MSG::default();
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Handles messages until somebody calls `PostQuitMessage`.
pub fn run_message_loop() {
    let mut message = MSG::default();
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_NCCREATE
        && let Some(handler) = NEWCOMER.take()
    {
        HANDLERS.with_borrow_mut(|handlers| handlers.push((window, handler)));
    }
    // A copy, so the handler stays alive while it works, even if it destroys
    // its own window in the middle of that.
    let answer = handler_of(window).and_then(|handler| handler.on_message(window, message, wparam, lparam));
    if message == WM_NCDESTROY {
        // Dropped after the list is free again, because that may cause messages.
        let index = HANDLERS.with_borrow(|handlers| handlers.iter().position(|(known, _)| *known == window));
        let _gone = index.map(|index| HANDLERS.with_borrow_mut(|handlers| handlers.swap_remove(index)));
    }
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn handler_of(window: HWND) -> Option<Rc<dyn Handler>> {
    HANDLERS
        .with_borrow(|handlers| handlers.iter().find(|(known, _)| *known == window).map(|(_, handler)| handler.clone()))
}

/// For tests that open windows. While [`EmptyDesktop`] is made, the whole
/// process is somewhere else for a moment, and a window would end up there.
///
/// [`EmptyDesktop`]: super::empty_desktop::EmptyDesktop
#[cfg(test)]
pub static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows::core::w;

    /// Destroys its own window in the middle of a message, like the panel does.
    struct SelfClosing {
        messages: Rc<Cell<u32>>,
    }

    impl Handler for SelfClosing {
        fn on_message(&self, window: HWND, message: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
            self.messages.set(self.messages.get() + 1);
            if message == WM_APP {
                let _ = unsafe { DestroyWindow(window) };
                // Still alive, or this would read freed memory.
                return Some(LRESULT(self.messages.get() as isize));
            }
            None
        }
    }

    fn open(messages: &Rc<Cell<u32>>) -> HWND {
        let look = Look {
            class: w!("KabegamiTestWindow"),
            title: w!(""),
            style: WS_POPUP,
            ex_style: WS_EX_TOOLWINDOW,
            bounds: Rect::default(),
            parent: None,
        };
        create(look, SelfClosing { messages: messages.clone() }).unwrap()
    }

    #[test]
    fn a_handler_outlives_its_window_while_it_works() {
        let _turn = ONE_AT_A_TIME.lock();
        let messages = Rc::new(Cell::new(0));
        let window = open(&messages);
        let answer = unsafe { SendMessageW(window, WM_APP, None, None) };
        assert_eq!(answer.0, messages.get() as isize);
        assert_eq!(Rc::strong_count(&messages), 1, "the handler is gone with its window");
    }

    #[test]
    fn nobody_can_change_the_handler_from_outside() {
        let _turn = ONE_AT_A_TIME.lock();
        let messages = Rc::new(Cell::new(0));
        let window = open(&messages);
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, 0x4242_4242) };
        let before = messages.get();
        unsafe { SendMessageW(window, WM_APP + 1, None, None) };
        assert_eq!(messages.get(), before + 1);
        let _ = unsafe { DestroyWindow(window) };
    }
}
