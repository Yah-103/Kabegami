//! Handing back the rights of an administrator.
//!
//! Some people start every program "as administrator". This one has no use for
//! such rights, and they would be dangerous: our data folder belongs to the
//! user, so any other program of the user could put a link there and make us
//! write where only an administrator may write. Windows also keeps files from
//! being dropped on the window of such a program.

use super::process::Wishes;
use super::window;
use windows::Win32::Foundation::{ERROR_ELEVATION_REQUIRED, HANDLE, STILL_ACTIVE};
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;
use windows::core::{HRESULT, Owned, Result};

/// True if the program has been started once more with `arguments`, but without
/// the rights. Then this process has nothing left to do. If that fails, it must
/// not do anything either: another program could have made it fail on purpose.
pub fn hand_back(arguments: &str) -> Result<bool> {
    let is_administrator = unsafe { elevation_of(GetCurrentProcess())? } == TokenElevationTypeFull;
    if is_administrator {
        start_as_child_of_the_desktop(arguments)?;
    }
    Ok(is_administrator)
}

/// A process has the rights of its parent, and the desktop of an ordinary user
/// has none of the dangerous ones.
fn start_as_child_of_the_desktop(arguments: &str) -> Result<()> {
    unsafe {
        let desktop = window::owner_of(GetShellWindow());
        let desktop =
            Owned::new(OpenProcess(PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION, false, desktop)?);
        // Otherwise the new process would do the same again, and so on.
        if elevation_of(*desktop)? != TokenElevationTypeLimited {
            return Err(ERROR_ELEVATION_REQUIRED.into());
        }
        let mut wishes = Wishes::new(1)?;
        wishes.add(PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, &*desktop)?;
        let successor = wishes.start(arguments, None)?;
        // If something on this computer does not like that, it is over at once.
        // Then the user has to know, or the program would seem to do nothing.
        let mut code = 0;
        WaitForSingleObject(*successor, 1000);
        GetExitCodeProcess(*successor, &mut code)?;
        let is_well = code == 0 || code == STILL_ACTIVE.0 as u32;
        if is_well { Ok(()) } else { Err(HRESULT(code as i32).into()) }
    }
}

/// "Full" is a process that somebody has started as administrator, "limited"
/// is an ordinary one. Without the question that Windows asks before it hands
/// out such rights, there is neither.
unsafe fn elevation_of(process: HANDLE) -> Result<TOKEN_ELEVATION_TYPE> {
    let (mut token, mut elevation, mut length) = (HANDLE::default(), TOKEN_ELEVATION_TYPE::default(), 0);
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        let target = Some((&raw mut elevation).cast());
        let size = size_of_val(&elevation) as u32;
        GetTokenInformation(*token, TokenElevationType, target, size, &mut length)?;
    }
    Ok(elevation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tells_the_rights_of_a_process() {
        assert_ne!(unsafe { elevation_of(GetCurrentProcess()) }.unwrap(), TOKEN_ELEVATION_TYPE::default());
    }

    #[test]
    fn an_ordinary_process_has_nothing_to_hand_back() {
        if unsafe { elevation_of(GetCurrentProcess()) } != Ok(TokenElevationTypeFull) {
            assert_eq!(hand_back("--unknown-role"), Ok(false));
        }
    }

    #[test]
    fn a_successor_that_ends_at_once_does_not_count() {
        // The program of the tests does not know this role either.
        assert!(start_as_child_of_the_desktop("--unknown-role").is_err());
    }
}
