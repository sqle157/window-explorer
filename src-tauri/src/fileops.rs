//! File operations, done by the shell (`IFileOperation`): its Recycle Bin, its
//! progress and its dialogs, exactly as in Explorer.

use std::path::{Component, Path, PathBuf, Prefix};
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
    // `C:\Windows\..` is a drive too: refused as written, never resolved.
    let plain = !target
        .components()
        .any(|part| matches!(part, Component::ParentDir));
    // `C:\…` or `\\server\share\…`, the forms a listing gives. Device and
    // long-path forms (`\\?\…`) can name a volume in ways not checked here.
    let ordinary = matches!(
        target.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
    );
    if plain
        && ordinary
        && target.is_absolute()
        && target.parent().is_some()
        && target.symlink_metadata().is_ok()
    {
        Ok(target)
    } else {
        Err(format!("Not a file or folder that can be deleted: {path}"))
    }
}

/// What a request to delete `paths` may act on: all of them, or nothing.
pub fn targets(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        return Err("Nothing to delete".into());
    }
    paths
        .iter()
        .map(|path| deletable(path).map(Path::to_path_buf))
        .collect()
}

/// Sends `paths` to the Recycle Bin. The shell asks and reports what it would
/// in Explorer, with `owner` as the window its dialogs are for. `Ok(false)`
/// means the operation was cancelled in one of them; part of it may already
/// have happened.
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
    fn refuses_a_drive_root_reached_through_dot_dot() {
        assert!(deletable(r"C:\..").is_err());
        assert!(deletable(r"C:\Windows\..").is_err());
    }

    #[test]
    fn refuses_a_path_that_is_not_a_drive_or_a_share() {
        // A volume's root by its device name, and the long-path form of a
        // folder that exists: neither is a form the app's listings produce.
        let system = std::env::var("SystemDrive").unwrap_or("C:".into());
        assert!(deletable(&format!(r"\\?\GLOBALROOT\DosDevices\{system}\Windows")).is_err());
        assert!(deletable(&format!(r"\\?\{system}\Windows")).is_err());
    }

    #[test]
    fn refuses_an_empty_list_and_a_list_with_one_bad_path() {
        let dir = scratch("list");
        let good = dir.to_string_lossy().into_owned();

        assert!(targets(&[]).is_err());
        assert!(targets(&[good.clone(), "relative.txt".into()]).is_err());
        assert_eq!(targets(&[good]), Ok(vec![dir]));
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
