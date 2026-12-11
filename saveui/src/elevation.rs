//! Whether processes run as administrator. Windows hides key presses meant
//! for an administrator's window from every program that isn't one, so when
//! only the game is elevated, no kind of hotkey reaches the app.

/// The app itself runs as administrator. Always false outside Windows.
pub fn app_is_admin() -> bool {
    #[cfg(windows)]
    return windows::is_admin(std::process::id());
    #[cfg(not(windows))]
    false
}

/// Windows keeps key presses meant for process `pid` from the app.
pub fn hides_keys(pid: u32) -> bool {
    #[cfg(windows)]
    return !app_is_admin() && windows::is_admin(pid);
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

#[cfg(windows)]
mod windows {
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened below and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// False when it can't be told, such as for a process that just exited.
    pub fn is_admin(pid: u32) -> bool {
        // SAFETY: plain queries with valid out-pointers; `Handle` closes
        // what was opened.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let process = Handle(process);
            let mut token = null_mut();
            if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
                // The process can be opened but its token can't: it belongs
                // to an administrator and the app doesn't.
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let token = Handle(token);
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut length = 0;
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut length,
            ) != 0
                && elevation.TokenIsElevated != 0
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn processes_that_cannot_be_opened_are_not_called_admin() {
            // 0 is the idle process, which can never be opened.
            assert!(!super::is_admin(0));
        }
    }
}
