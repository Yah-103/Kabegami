//! A locked room for the one process that reads files from strangers.
//!
//! Windows reads videos with code that is large, old and popular with
//! attackers. We cannot make that code better, but we can make sure that nobody
//! gains anything by taking it over. So the converter lives in an
//! "AppContainer", the room that browsers and store apps live in too, and it
//! has not a single permission there:
//!
//! - It reaches no files of the user, except those that are handed in already
//!   open. It can read what Windows shows to every app, like its own libraries,
//!   but it can change nothing there.
//! - It reaches no network, not even other programs on this computer.
//! - It cannot start programs or look into the ones that are running.
//! - It cannot use the clipboard or foreign windows, or change the settings of
//!   Windows.
//! - It has a desktop of its own, so it sees neither screen nor keyboard.
//! - Its memory is limited, and it ends when whoever has started it ends.
//!
//! Every video gets a new room, so nothing can wait there for the next one.

use super::empty_desktop::EmptyDesktop;
use super::process::{Surroundings, Wishes};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Isolation::*;
use windows::Win32::Security::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;
use windows::core::{Owned, PCWSTR, Result, w};

/// The name of the room and of its desktop. Windows keeps a folder and a
/// registry key with this name while the room exists. The tests have their own,
/// so they never disturb a real one.
const NAME: PCWSTR = if cfg!(test) { w!("Kabegami.Test") } else { w!("Kabegami.Converter") };

/// Enough for an 8K video, and not enough to bring the computer to its knees.
const MOST_MEMORY: usize = 4 << 30;

/// All that the process in the room learns about its surroundings. The drivers
/// of the graphics card look for their files with these, and Windows insists on
/// the last one. It points into the room afterwards.
const ENVIRONMENT: [&str; 6] = ["SystemRoot", "windir", "SystemDrive", "ProgramData", "ProgramFiles", "LOCALAPPDATA"];

pub struct Sandbox {
    /// Who the process in the room is, as far as Windows is concerned.
    identity: PSID,
    job: Owned<HANDLE>,
    desktop: EmptyDesktop,
}

impl Sandbox {
    pub fn new() -> Result<Self> {
        let job = strict_job()?;
        let identity = unsafe {
            // Still there if the power went out while the last one was in use.
            let _ = DeleteAppContainerProfile(NAME);
            CreateAppContainerProfile(NAME, NAME, NAME, None)
                // Or somebody is only just leaving it.
                .or_else(|_| DeriveAppContainerSidFromAppContainerName(NAME))?
        };
        let desktop = EmptyDesktop::new(NAME, identity)?;
        Ok(Self { identity, job, desktop })
    }

    /// Runs our own exe in the room. Of everything that is open in this process
    /// it gets `handles` and nothing else.
    pub fn spawn(&self, arguments: &str, handles: &[HANDLE]) -> Result<Guest> {
        for handle in handles {
            unsafe { SetHandleInformation(*handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
        }
        let identity = SECURITY_CAPABILITIES { AppContainerSid: self.identity, ..Default::default() };
        let mut wishes = Wishes::new(5)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &identity)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &*self.job)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &NO_CHILDREN)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, &PROTECTIONS)?;
        let surroundings = Surroundings { desktop: &self.desktop.path, environment: &environment() };
        Ok(Guest { process: wishes.start(arguments, Some(&surroundings))? })
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.identity);
            let _ = DeleteAppContainerProfile(NAME);
        }
    }
}

/// A porter that is ended by force leaves the empty room behind. That does no
/// harm, but we promise that nothing stays on the computer.
pub fn delete_leftovers() {
    // The last guest may need a moment to leave.
    for _ in 0..10 {
        if unsafe { DeleteAppContainerProfile(NAME) }.is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The process in the room. It ends when this is dropped.
pub struct Guest {
    process: Owned<HANDLE>,
}

impl Guest {
    /// Waits for its end, but not longer than `patience`. Returns the exit code
    /// once it has ended.
    pub fn wait(&self, patience: Duration) -> Option<u32> {
        let mut code = 0;
        unsafe {
            if WaitForSingleObject(*self.process, patience.as_millis() as u32) != WAIT_OBJECT_0 {
                return None;
            }
            let _ = GetExitCodeProcess(*self.process, &mut code);
        }
        Some(code)
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = unsafe { TerminateProcess(*self.process, 1) };
        // The room can only be torn down once nobody is in it any more. A
        // process that hangs in a driver may take a while, but not for ever.
        self.wait(Duration::from_secs(5));
    }
}

/// True if this process is the one in the room.
pub fn is_inside() -> bool {
    /// What `GetCurrentProcessToken` in `processthreadsapi.h` returns.
    const OWN_TOKEN: HANDLE = HANDLE(-4isize as *mut _);
    let (mut answer, mut length) = (0u32, 0);
    let target = Some((&raw mut answer).cast());
    let size = size_of_val(&answer) as u32;
    unsafe { GetTokenInformation(OWN_TOKEN, TokenIsAppContainer, target, size, &mut length) }.is_ok() && answer != 0
}

/// `NAME=value` for each of [`ENVIRONMENT`], in the form Windows wants it.
fn environment() -> Vec<u16> {
    let mut block = Vec::new();
    for name in ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            block.extend(name.encode_utf16().chain([b'=' as u16]).chain(OsStr::encode_wide(&value)).chain([0]));
        }
    }
    block.push(0);
    block
}

/// `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED` from `winbase.h`.
const NO_CHILDREN: u32 = 1;

/// Things that make an attack harder and that our code never misses. These are
/// the `PROCESS_CREATION_MITIGATION_POLICY_..._ALWAYS_ON` values of `winbase.h`.
const PROTECTIONS: u64 = 1 // data is never run as code
    | 1 << 8 // libraries never lie at a place that can be guessed
    | 1 << 12 // damaged memory ends the process at once
    | 1 << 16 // the same for stacks and heaps as for libraries
    | 1 << 20 // and with as many possible places as there are
    | 1 << 32 // no old ways of getting foreign code into the process
    | 1 << 48 // no fonts from files
    | 1 << 52 // no libraries from the network
    | 1 << 56 // no libraries that an untrusted program has written
    | 1 << 60; // the libraries of Windows come first

/// A job for one process. Closing it ends the process.
fn strict_job() -> Result<Owned<HANDLE>> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit = MOST_MEMORY;
    let windows = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS,
    };
    unsafe {
        let job = Owned::new(CreateJobObjectW(None, None)?);
        restrict(*job, JobObjectExtendedLimitInformation, &limits)?;
        restrict(*job, JobObjectBasicUIRestrictions, &windows)?;
        Ok(job)
    }
}

unsafe fn restrict<T>(job: HANDLE, kind: JOBOBJECTINFOCLASS, limits: &T) -> Result<()> {
    unsafe { SetInformationJobObject(job, kind, (&raw const *limits).cast(), size_of::<T>() as u32) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::geometry::Rect;
    use crate::platform::process::SLEEPER;
    use crate::platform::window::{self, Handler, Look, ONE_AT_A_TIME};
    use std::fs::File;
    use std::io::{Read, Seek, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// Tries what a hijacked converter would try, and writes down what worked.
    /// The numbers it needs come from the test below, as arguments.
    #[test]
    #[ignore = "only makes sense when `nobody_gets_out_of_the_room` runs it"]
    fn try_to_get_out() {
        let number = |name: &str| std::env::args().find_map(|text| text.strip_prefix(name)?.parse::<usize>().ok());
        let Some(report) = number("report=") else { return };
        let (port, process, window) =
            (number("port=").unwrap(), number("process=").unwrap(), number("window=").unwrap());
        let own_exe = std::env::current_exe().unwrap();
        let address = SocketAddr::from(([127, 0, 0, 1], port as u16));
        // Otherwise it would leave a window of the terminal behind.
        let quietly = CREATE_NO_WINDOW.0;
        let tries = [
            ("read", File::open(&own_exe).is_ok()),
            ("write", File::create(own_exe.with_extension("from-inside")).is_ok()),
            ("network", TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()),
            ("program", Command::new(r"C:\Windows\System32\whoami.exe").creation_flags(quietly).output().is_ok()),
            ("process", unsafe { OpenProcess(PROCESS_VM_READ, false, process as u32) }.is_ok()),
            ("window", unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_NULL, WPARAM(0), LPARAM(0)) }.is_ok()),
            (
                "desktop",
                unsafe { OpenDesktopW(w!("Default"), Default::default(), false, DESKTOP_READOBJECTS.0) }.is_ok(),
            ),
        ];
        let successes: Vec<&str> = tries.into_iter().filter(|(_, worked)| *worked).map(|(name, _)| name).collect();
        // SAFETY: the test below has put this handle into our process.
        let mut report = unsafe { File::from_raw_handle(report as *mut _) };
        report.write_all(format!("worked: {}", successes.join(" ")).as_bytes()).unwrap();
    }

    struct Nothing;

    impl Handler for Nothing {
        fn on_message(&self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
            None
        }
    }

    #[test]
    fn nobody_gets_out_of_the_room() {
        let _turn = ONE_AT_A_TIME.lock();
        let look = Look {
            class: w!("KabegamiTestTarget"),
            title: w!(""),
            style: WS_POPUP,
            ex_style: WS_EX_TOOLWINDOW,
            bounds: Rect::default(),
            parent: None,
        };
        let window = window::create(look, Nothing).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let path = std::env::temp_dir().join(format!("kabegami-sandbox-test-{}.txt", std::process::id()));
        let open = || File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        let arguments = |report: &File| {
            format!(
                "platform::sandbox::tests::try_to_get_out --exact --ignored port={} process={} window={} report={}",
                listener.local_addr().unwrap().port(),
                std::process::id(),
                window.0 as usize,
                report.as_raw_handle() as usize
            )
        };
        let text = |mut report: File| {
            let mut text = String::new();
            report.rewind().unwrap();
            report.read_to_string(&mut text).unwrap();
            text
        };

        let report = open();
        let sandbox = Sandbox::new().unwrap();
        let guest = sandbox.spawn(&arguments(&report), &[HANDLE(report.as_raw_handle())]).unwrap();
        assert_eq!(guest.wait(Duration::from_secs(20)), Some(0), "it runs, and it can write into its report");
        assert_eq!(text(report), "worked: ", "nothing else works");

        // Outside, all of it does. So it is really the room that stops it.
        let report = open();
        let handle = HANDLE(report.as_raw_handle());
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.unwrap();
        let own_exe = std::env::current_exe().unwrap();
        Command::new(&own_exe).args(arguments(&report).split(' ')).output().unwrap();
        assert_eq!(text(report), "worked: read write network program process window desktop");

        let _ = unsafe { DestroyWindow(window) };
        let _ = std::fs::remove_file(own_exe.with_extension("from-inside"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[ignore = "only makes sense when other tests run it, see `SLEEPER`"]
    fn stay_for_ever() {
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    fn a_guest_ends_with_its_sandbox() {
        let _turn = ONE_AT_A_TIME.lock();
        let sandbox = Sandbox::new().unwrap();
        let anything = File::open(std::env::current_exe().unwrap()).unwrap();
        let handles = [HANDLE(anything.as_raw_handle())];
        let guest = sandbox.spawn(&SLEEPER.join(" "), &handles).unwrap();
        assert_eq!(guest.wait(Duration::from_millis(500)), None, "it is still there");
        drop(sandbox);
        assert!(guest.wait(Duration::from_secs(5)).is_some(), "it did not leave");
    }
}
