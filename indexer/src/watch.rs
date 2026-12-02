//! Lets the indexer end with the app that started it. The app runs at normal
//! rights and cannot end an elevated process, so the indexer watches the app.

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// Returns when process `pid` has ended, or at once if there is no such
/// process. The process is opened with the right to wait on it and no other.
pub fn until_gone(pid: u32) {
    // SAFETY: plain calls; the handle is checked before use, used for one
    // wait and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, INFINITE);
            CloseHandle(process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    /// Watches `pid` on another thread; `Ok` once the watch has returned.
    fn returned_within(pid: u32, wait: Duration) -> Result<(), RecvTimeoutError> {
        let (done, returned) = channel();
        std::thread::spawn(move || {
            until_gone(pid);
            let _ = done.send(());
        });
        returned.recv_timeout(wait)
    }

    #[test]
    fn returns_when_the_watched_process_ends() {
        // Held until the end of the test, so the id stays this process's.
        let child = std::process::Command::new("cmd")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();

        assert_eq!(returned_within(child.id(), Duration::from_secs(5)), Ok(()));
    }

    #[test]
    fn returns_at_once_for_a_process_that_is_not_there() {
        assert_eq!(returned_within(0xFFFF_FFFC, Duration::from_secs(2)), Ok(()));
    }

    #[test]
    fn keeps_waiting_while_the_process_lives() {
        assert_eq!(
            returned_within(std::process::id(), Duration::from_millis(200)),
            Err(RecvTimeoutError::Timeout)
        );
    }
}
