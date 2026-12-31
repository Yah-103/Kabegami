//! How much memory a process really costs, and how to give some of it back.

use std::ops::Range;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::VirtualUnlock;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::core::Owned;

/// Windows hands out memory in pages of this size.
pub const PAGE: usize = 4096;

/// The memory in bytes that only exists because of this process, the number in
/// Task Manager. `None` if there is no such process any more.
pub fn private_memory(process: u32) -> Option<usize> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of_val(&counters) as u32;
    let handle = open(process, PROCESS_QUERY_LIMITED_INFORMATION)?;
    unsafe { K32GetProcessMemoryInfo(*handle, (&raw mut counters).cast(), size) }.ok().ok()?;
    // Windows notes down how much of the structure it has filled in. The last
    // part is new since September 2023, and not every Windows 10 has it.
    if counters.cb == size { Some(counters.PrivateWorkingSetSize) } else { count_private_pages(process) }
}

/// The same for an older Windows. It has to go through all pages of the
/// process, which takes twenty times as long, but still less than a millisecond.
fn count_private_pages(process: u32) -> Option<usize> {
    let handle = open(process, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    Some(pages_in_memory(*handle)?.iter().filter(|page| is_private(**page)).count() * PAGE)
}

/// The numbers of our own pages that nobody else has in memory, in rising order.
/// The list is empty if Windows does not tell.
pub fn private_pages() -> Vec<usize> {
    let mut pages = pages_in_memory(unsafe { GetCurrentProcess() }).unwrap_or_default();
    pages.retain(|page| is_private(*page));
    for page in &mut pages {
        *page /= PAGE;
    }
    pages.sort_unstable();
    pages
}

/// Lets go of some of our own pages. Nothing gets lost, and whoever needs one of
/// them gets it back at once.
pub fn hand_back(runs: &[Range<usize>]) {
    for run in runs {
        // This is for memory that was locked. Ours never was, so it says that it
        // has failed, and lets go of the pages anyway. The documentation of
        // Windows promises that.
        let _ = unsafe { VirtualUnlock((run.start * PAGE) as *const _, run.len() * PAGE) };
    }
}

/// All pages that a process has in memory. The number of a page is followed by
/// twelve bits that say something about it.
fn pages_in_memory(process: HANDLE) -> Option<Vec<usize>> {
    let mut list = vec![0; 1];
    // The process may take more pages while it is asked. Then once again.
    for _ in 0..4 {
        let size = size_of_val(list.as_slice()) as u32;
        let is_complete = unsafe { K32QueryWorkingSet(process, list.as_mut_ptr().cast(), size) }.as_bool();
        // The first number is how many pages follow, or should have followed.
        let count = list[0];
        if is_complete {
            list.truncate(1 + count);
            list.swap_remove(0);
            return Some(list);
        }
        // Not longer than necessary: the whole list is memory in use as well,
        // and the process that is asked about may be this one.
        list = vec![0; 1 + count + 100];
    }
    None
}

fn is_private(page: usize) -> bool {
    const IS_SHARED: usize = 1 << 8;
    page & IS_SHARED == 0
}

fn open(process: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<Owned<HANDLE>> {
    unsafe { OpenProcess(rights, false, process).ok().map(|handle| Owned::new(handle)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::process::run_alone;

    const MEGABYTE: usize = 1024 * 1024;

    #[test]
    fn it_sees_what_a_process_takes_and_gives_back() {
        let own = std::process::id();
        let before = private_memory(own).unwrap();
        let block = vec![1u8; 64 * MEGABYTE];
        let with_block = private_memory(own).unwrap();
        // The other tests take and give back a little at the same time.
        assert!(with_block > before + 48 * MEGABYTE, "{before} {with_block}");
        drop(block);
        assert!(private_memory(own).unwrap() < with_block - 48 * MEGABYTE);
    }

    #[test]
    fn both_ways_come_to_the_same_result() {
        // In this process the other tests are busy.
        run_alone("platform::memory::tests::both_ways_alone");
    }

    #[test]
    #[ignore = "only makes sense when `both_ways_come_to_the_same_result` runs it"]
    fn both_ways_alone() {
        let own = std::process::id();
        let (new, old) = (private_memory(own).unwrap(), count_private_pages(own).unwrap());
        assert!(old > MEGABYTE / 4 && new.abs_diff(old) < MEGABYTE / 10, "{new} {old}");
    }

    #[test]
    fn pages_go_and_come_back_as_they_were() {
        run_alone("platform::memory::tests::pages_alone");
    }

    #[test]
    #[ignore = "only makes sense when `pages_go_and_come_back_as_they_were` runs it"]
    fn pages_alone() {
        let block = vec![7u8; 8 * MEGABYTE];
        let start = (block.as_ptr() as usize).div_ceil(PAGE);
        let pages = start..start + block.len() / PAGE - 1;
        let in_memory = || private_pages().iter().filter(|page| pages.contains(page)).count();
        assert_eq!(in_memory(), pages.len());
        hand_back(std::slice::from_ref(&pages));
        assert_eq!(in_memory(), 0);
        assert!(block.iter().all(|byte| *byte == 7));
        assert_eq!(in_memory(), pages.len());
    }

    #[test]
    fn a_process_that_does_not_exist_has_no_memory() {
        for nobody in [0, 0xFFFF_FFFC] {
            assert_eq!((private_memory(nobody), count_private_pages(nobody)), (None, None));
        }
    }
}
