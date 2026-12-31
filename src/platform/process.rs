//! Starting our own exe in another role, and being a polite background process.

use std::ffi::{OsStr, c_void};
use std::marker::PhantomData;
use std::process::{Child, Command};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR, Result};

/// Must be the very first thing that happens. From now on libraries come from
/// the folder of Windows only. Otherwise a `version.dll` that lies next to our
/// exe, in the downloads folder for example, would run inside of us.
pub fn trust_only_windows() {
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// This process and all that it starts. The others can never outlive it: if we
/// exit, crash or get killed, Windows ends them too. No wallpaper is ever left
/// behind.
pub struct Family {
    /// Must stay open. Closing it would end us as well.
    _job: HANDLE,
}

impl Family {
    pub fn new() -> Result<Self> {
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of_val(&limits) as u32,
            )?;
            // We go in first. From then on Windows puts every new process of ours
            // in there at its birth, so none can get lost on the way.
            AssignProcessToJobObject(job, GetCurrentProcess())?;
            Ok(Self { _job: job })
        }
    }

    /// Runs this same exe with other arguments. Only somebody who is in a family
    /// can do that, and so is the new process.
    pub fn spawn<S: AsRef<OsStr>>(&self, arguments: &[S]) -> std::io::Result<Child> {
        Command::new(std::env::current_exe()?).args(arguments).spawn()
    }

    /// The numbers of all processes in the family of this one, itself and the
    /// children of children included.
    pub fn members() -> Vec<u32> {
        /// `JOBOBJECT_BASIC_PROCESS_ID_LIST`, but with room for more than one. The
        /// biggest family is a guardian, a panel, two players, a porter and a
        /// converter.
        #[repr(C)]
        #[derive(Default)]
        struct List {
            in_the_job: u32,
            in_this_list: u32,
            processes: [usize; 16],
        }
        let mut list = List::default();
        let (place, size) = ((&raw mut list).cast(), size_of::<List>() as u32);
        // If this fails, the list stays empty.
        let _ = unsafe { QueryInformationJobObject(None, JobObjectBasicProcessIdList, place, size, None) };
        list.processes.iter().take(list.in_this_list as usize).map(|process| *process as u32).collect()
    }
}

/// Starts our own exe in a special way. The standard library has no words for
/// these wishes, only `CreateProcessW` itself has.
pub struct Wishes<'a> {
    memory: Vec<usize>,
    /// True if some of our open handles go to the new process.
    passes_handles: bool,
    /// Windows only remembers where the values are, so they have to stay there.
    values: PhantomData<&'a ()>,
}

pub struct Surroundings<'a> {
    /// Where its windows would appear.
    pub desktop: &'a HSTRING,
    /// `NAME=value` with a zero after each, and another zero at the end.
    pub environment: &'a [u16],
}

impl<'a> Wishes<'a> {
    /// Room for `count` wishes.
    pub fn new(count: u32) -> Result<Self> {
        let mut bytes = 0;
        // This call fails, but it tells how much memory the list needs.
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut bytes) };
        let memory = vec![0; bytes.div_ceil(size_of::<usize>())];
        let mut wishes = Self { memory, passes_handles: false, values: PhantomData };
        unsafe { InitializeProcThreadAttributeList(Some(wishes.list()), count, None, &mut bytes)? };
        Ok(wishes)
    }

    /// `kind` is one of the `PROC_THREAD_ATTRIBUTE_...` numbers, and `value`
    /// has the type that the documentation of that number asks for.
    pub fn add<T: ?Sized>(&mut self, kind: u32, value: &'a T) -> Result<()> {
        self.passes_handles |= kind == PROC_THREAD_ATTRIBUTE_HANDLE_LIST;
        let place: *const c_void = (&raw const *value).cast();
        unsafe { UpdateProcThreadAttribute(self.list(), 0, kind as usize, Some(place), size_of_val(value), None, None) }
    }

    /// Without other `surroundings` the new process gets a copy of ours.
    pub fn start(mut self, arguments: &str, surroundings: Option<&Surroundings>) -> Result<Owned<HANDLE>> {
        let exe = HSTRING::from(std::env::current_exe()?.as_path());
        let mut command_line: Vec<u16> = format!("kabegami {arguments}\0").encode_utf16().collect();
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpDesktop: PWSTR(surroundings.map_or(std::ptr::null(), |new| new.desktop.as_ptr()).cast_mut()),
                ..Default::default()
            },
            lpAttributeList: self.list(),
        };
        let mut process = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessW(
                &exe,
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                self.passes_handles,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                surroundings.map(|new| new.environment.as_ptr().cast()),
                PCWSTR::null(),
                (&raw const startup).cast(),
                &mut process,
            )?;
            drop(Owned::new(process.hThread));
            Ok(Owned::new(process.hProcess))
        }
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.memory.as_mut_ptr().cast())
    }
}

impl Drop for Wishes<'_> {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Whatever the user is doing goes first.
pub fn let_others_go_first() {
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
}

/// Tells Windows that this process is never in a hurry: prefer the efficient
/// cores and low clock speeds, and take memory from us before anybody else.
pub fn stay_in_the_background() {
    let_others_go_first();
    unsafe {
        let throttling = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        };
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &throttling as *const _ as *const _,
            size_of_val(&throttling) as u32,
        );
        let memory = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_LOW };
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessMemoryPriority,
            &memory as *const _ as *const _,
            size_of_val(&memory) as u32,
        );
    }
}

/// Hands back the memory that nobody has needed for a while. Whatever is really
/// in use comes straight back, so doing this all the time would gain nothing.
pub fn release_unused_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// For tests that need a child: with these arguments our exe does nothing.
#[cfg(test)]
pub const SLEEPER: [&str; 3] = ["platform::sandbox::tests::stay_for_ever", "--exact", "--ignored"];

/// For tests that look at a whole process: runs a test that is ignored
/// otherwise, and nothing else, in a process of its own.
#[cfg(test)]
pub fn run_alone(test: &str) {
    let mut child = Family::new().unwrap().spawn(&[test, "--exact", "--ignored"]).unwrap();
    assert!(child.wait().unwrap().success(), "{test} has failed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows::core::BOOL;

    #[test]
    fn children_are_born_into_the_family() {
        let family = Family::new().unwrap();
        // Cargo puts its tests into a job too, so it has to be ours.
        let is_member = |process: HANDLE| {
            let mut answer = BOOL::default();
            unsafe { IsProcessInJob(process, Some(family._job), &mut answer) }.unwrap();
            answer.as_bool()
        };
        assert!(is_member(unsafe { GetCurrentProcess() }), "we are the first member");
        let mut child = family.spawn(&SLEEPER).unwrap();
        assert!(is_member(HANDLE(child.as_raw_handle())));
        let members = Family::members();
        assert!(members.contains(&std::process::id()) && members.contains(&child.id()), "{members:?}");
        child.kill().and_then(|()| child.wait()).unwrap();
    }
}
