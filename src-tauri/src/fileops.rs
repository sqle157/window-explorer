//! File operations, done by the shell (`IFileOperation`): its Recycle Bin, its
//! progress and its dialogs, exactly as in Explorer.

use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName,
};
use windows::core::HSTRING;

/// The path, if it is something `recycle` may be asked to remove: an existing
/// file or folder named by a full path, and not a whole drive.
pub fn deletable(path: &str) -> Result<&Path, String> {
    let target = Path::new(path);
    // Not `exists()`: a link whose target is gone is still there to delete.
    if target.is_absolute() && target.parent().is_some() && target.symlink_metadata().is_ok() {
        Ok(target)
    } else {
        Err(format!("Not a file or folder that can be deleted: {path}"))
    }
}

/// Sends `paths` to the Recycle Bin. The shell asks and reports what it would
/// in Explorer, in dialogs owned by the window `owner`. `Ok(false)` means
/// nothing was removed because a dialog was cancelled.
pub fn recycle(owner: isize, paths: &[PathBuf]) -> Result<bool, String> {
    run(
        owner,
        paths,
        FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_WANTNUKEWARNING,
    )
}

/// Deletes `paths` in one shell operation. `owner` is a window handle, or 0.
fn run(owner: isize, paths: &[PathBuf], flags: FILEOPERATION_FLAGS) -> Result<bool, String> {
    let paths = paths.to_vec();
    // A thread of its own: the shell needs a single-threaded COM apartment,
    // and runs its dialogs' message loop on the thread that asks.
    let worker = std::thread::spawn(move || {
        // SAFETY: balanced by the `CoUninitialize` below, on this thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        // In a closure so every COM object is released before COM is.
        let done = (|| -> windows::core::Result<bool> {
            // SAFETY: plain COM calls on objects created and kept on this
            // thread; every pointer passed outlives its call.
            unsafe {
                let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
                operation.SetOperationFlags(flags)?;
                if owner != 0 {
                    operation.SetOwnerWindow(HWND(owner as _))?;
                }
                for path in &paths {
                    let item: IShellItem =
                        SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
                    operation.DeleteItem(&item, None)?;
                }
                let performed = operation.PerformOperations();
                // A cancelled dialog shows up here, sometimes as an error
                // from the call above as well: it is not a failure.
                if operation.GetAnyOperationsAborted()?.as_bool() {
                    return Ok(false);
                }
                performed.map(|()| true)
            }
        })();
        // SAFETY: pairs with the successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
        done.map_err(|e| e.message())
    });
    worker
        .join()
        .map_err(|_| "The delete stopped unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::UI::Shell::{FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT};

    /// A fresh folder under the temp folder, named for the test.
    fn scratch(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("explorer-fileops-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `recycle`, but with every shell dialog switched off: a test has nobody
    /// to answer one.
    fn recycle_quietly(path: &Path) -> Result<bool, String> {
        run(
            0,
            &[path.to_path_buf()],
            FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        )
    }

    #[test]
    fn refuses_a_relative_path() {
        assert!(deletable("Cargo.toml").is_err());
    }

    #[test]
    fn refuses_a_path_that_does_not_exist() {
        let missing = scratch("missing").join("nothing-here.txt");
        assert!(deletable(&missing.to_string_lossy()).is_err());
    }

    #[test]
    fn refuses_a_drive_root() {
        assert!(deletable(r"C:\").is_err());
    }

    #[test]
    fn allows_an_existing_file_or_folder() {
        let dir = scratch("allowed");
        let file = dir.join("a.txt");
        fs::write(&file, "x").unwrap();

        assert!(deletable(&file.to_string_lossy()).is_ok());
        assert!(deletable(&dir.to_string_lossy()).is_ok());
    }

    #[test]
    fn a_deleted_file_is_gone_from_its_folder() {
        let file = scratch("file").join("gone.txt");
        fs::write(&file, "x").unwrap();

        assert_eq!(recycle_quietly(&file), Ok(true));
        assert!(!file.exists());
    }

    #[test]
    fn a_deleted_folder_goes_with_its_contents() {
        let folder = scratch("folder").join("whole");
        fs::create_dir_all(folder.join("sub")).unwrap();
        fs::write(folder.join("a.txt"), "x").unwrap();
        fs::write(folder.join("sub").join("b.txt"), "x").unwrap();

        assert_eq!(recycle_quietly(&folder), Ok(true));
        assert!(!folder.exists());
    }

    #[test]
    fn a_file_another_program_holds_open_stays() {
        let file = scratch("held").join("held.txt");
        fs::write(&file, "x").unwrap();
        // No sharing at all: the delete cannot go through while this is open.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();

        let result = recycle_quietly(&file);

        assert_ne!(result, Ok(true));
        assert!(file.exists());
        drop(held);
    }
}
