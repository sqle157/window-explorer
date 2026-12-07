//! Tells when a folder's contents change: an entry made, renamed, removed,
//! resized or written. Only that something changed, not what; the caller
//! lists the folder again.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// How long to let a burst of changes run before reporting it, in
/// milliseconds: thousands of files arriving are a few reports, not thousands.
const PAUSE: u32 = 300;

/// A folder being watched, until dropped.
pub struct Watch {
    stop: isize,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: `stop` is the event made in `watch`, closed only here,
        // after the thread that waits on it has ended.
        unsafe {
            SetEvent(self.stop as HANDLE);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            CloseHandle(self.stop as HANDLE);
        }
    }
}

/// A handle that is signalled when something matching `filter` changes
/// directly in `folder`.
fn notice(folder: &Path, filter: u32) -> io::Result<HANDLE> {
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is a zero-terminated string that outlives the call.
    let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, filter) };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(handle)
    }
}

/// Calls `changed(false)` after the contents of `folder` change, and
/// `changed(true)` once if the folder itself is removed or renamed: the watch
/// has then ended, even if a folder of that name is made again. `changed` runs on the watch's own
/// thread and must not drop the watch.
pub fn watch(folder: &Path, changed: impl Fn(bool) + Send + 'static) -> io::Result<Watch> {
    let inside = notice(
        folder,
        FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE,
    )?;
    // A folder is renamed in its parent, which says nothing inside it. A
    // drive has no parent, and cannot be renamed.
    let around = folder
        .parent()
        .and_then(|parent| notice(parent, FILE_NOTIFY_CHANGE_DIR_NAME).ok());
    // SAFETY: plain calls; the handles closed are the ones just opened.
    let stop = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if stop.is_null() {
        let failed = io::Error::last_os_error();
        unsafe {
            FindCloseChangeNotification(inside);
            if let Some(around) = around {
                FindCloseChangeNotification(around);
            }
        }
        return Err(failed);
    }
    // Handles are pointers, which do not cross threads; numbers do.
    let (stop, inside, around) = (stop as isize, inside as isize, around.map(|a| a as isize));
    let folder = folder.to_path_buf();
    let thread = std::thread::spawn(move || follow(stop, inside, around, folder, changed));
    Ok(Watch {
        stop,
        thread: Some(thread),
    })
}

/// Waits for changes until `stop` is signalled or the folder is gone, then
/// closes both change handles.
fn follow(
    stop: isize,
    inside: isize,
    around: Option<isize>,
    folder: PathBuf,
    changed: impl Fn(bool),
) {
    let (stop, inside) = (stop as HANDLE, inside as HANDLE);
    let around = around.map(|around| around as HANDLE);
    let handles: Vec<HANDLE> = [stop, inside].into_iter().chain(around).collect();
    let mut gone = false;
    // SAFETY: the handles are open for the whole loop and closed after it;
    // `stop` belongs to the `Watch`, which closes it after this returns.
    unsafe {
        'watching: loop {
            let woke = WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE);
            match woke.wrapping_sub(WAIT_OBJECT_0) {
                // Asking for the next change fails once the folder is removed.
                1 => gone = FindNextChangeNotification(inside) == 0,
                2 => {
                    FindNextChangeNotification(handles[2]);
                    if folder.is_dir() {
                        continue;
                    }
                    gone = true;
                }
                _ => break,
            }
            if gone || WaitForSingleObject(stop, PAUSE) == WAIT_OBJECT_0 {
                break;
            }
            // What changed during the pause is part of this report.
            while WaitForSingleObject(inside, 0) == WAIT_OBJECT_0 {
                if FindNextChangeNotification(inside) == 0 {
                    gone = true;
                    break 'watching;
                }
            }
            changed(false);
        }
        // Before the last report: a removed folder stays until nothing has
        // it open, and the caller should find it gone.
        for handle in &handles[1..] {
            FindCloseChangeNotification(*handle);
        }
    }
    if gone {
        changed(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("explorer-watch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A watch, how often it reported, and whether it said it had ended.
    fn counted(folder: &Path) -> (Watch, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let count = Arc::new(AtomicUsize::new(0));
        let ended = Arc::new(AtomicBool::new(false));
        let (seen, over) = (count.clone(), ended.clone());
        let watch = watch(folder, move |last| {
            over.fetch_or(last, Ordering::SeqCst);
            seen.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        (watch, count, ended)
    }

    /// Whether the count passes `over` within two seconds.
    fn passes(count: &AtomicUsize, over: usize) -> bool {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if count.load(Ordering::SeqCst) > over {
                return true;
            }
            sleep(Duration::from_millis(20));
        }
        false
    }

    /// The count once reports of what was done so far have stopped coming.
    fn settled(count: &AtomicUsize) -> usize {
        sleep(Duration::from_millis(700));
        count.load(Ordering::SeqCst)
    }

    #[test]
    fn a_file_created_in_the_folder_is_reported() {
        let dir = scratch("created");
        let (_watch, count, ended) = counted(&dir);

        fs::write(dir.join("new.txt"), "x").unwrap();

        assert!(passes(&count, 0));
        assert!(!ended.load(Ordering::SeqCst));
    }

    #[test]
    fn a_rename_and_a_delete_are_reported() {
        let dir = scratch("renamed");
        fs::write(dir.join("a.txt"), "x").unwrap();
        let (_watch, count, _ended) = counted(&dir);

        fs::rename(dir.join("a.txt"), dir.join("b.txt")).unwrap();
        assert!(passes(&count, 0));

        let before = settled(&count);
        fs::remove_file(dir.join("b.txt")).unwrap();
        assert!(passes(&count, before));
    }

    #[test]
    fn many_changes_at_once_are_reported_a_few_times() {
        let dir = scratch("burst");
        let (_watch, count, _ended) = counted(&dir);

        for n in 0..300 {
            fs::write(dir.join(format!("{n}.txt")), "x").unwrap();
        }

        assert!(passes(&count, 0));
        let reports = settled(&count);
        assert!(reports <= 5, "{reports} reports");
    }

    #[test]
    fn nothing_is_reported_after_the_watch_is_dropped() {
        let dir = scratch("dropped");
        let (watch, count, _ended) = counted(&dir);

        let started = Instant::now();
        drop(watch);
        assert!(started.elapsed() < Duration::from_secs(1));

        fs::write(dir.join("new.txt"), "x").unwrap();
        assert_eq!(settled(&count), 0);
    }

    #[test]
    fn the_watched_folder_being_removed_is_reported_and_ends_the_watch() {
        let dir = scratch("removed");
        let (watch, count, ended) = counted(&dir);

        fs::remove_dir(&dir).unwrap();

        assert!(passes(&count, 0));
        assert!(ended.load(Ordering::SeqCst));
        // The watch has let go of it: it is gone, not waiting to be.
        assert!(!dir.exists());
        let started = Instant::now();
        drop(watch);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_watched_folder_being_renamed_is_reported() {
        let dir = scratch("moved");
        let away = dir.with_extension("away");
        let _ = fs::remove_dir_all(&away);
        let (_watch, count, ended) = counted(&dir);

        fs::rename(&dir, &away).unwrap();

        assert!(passes(&count, 0));
        assert!(ended.load(Ordering::SeqCst));
    }

    #[test]
    fn refuses_a_folder_that_is_not_there() {
        let dir = scratch("missing").join("nothing here");

        assert!(watch(&dir, |_| {}).is_err());
    }
}
