//! File operations, done by the shell (`IFileOperation`): its Recycle Bin, its
//! progress and its dialogs, exactly as in Explorer.

use crate::{archive, unpack};
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::{E_FAIL, ERROR_CANCELLED, HWND};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_USER_CANCELLED, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOERRORUI,
    FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IShellItem, SHCreateItemFromParsingName,
};
use windows::core::{Error, HSTRING, PCWSTR};

const NOT_MOVED: &str = "An archive is read only: nothing can be moved out of it";
// shortcut: Windows says the same for every cause; an `IFileOperationProgressSink`
// hears it for each file, for when people cannot tell which one it was.
const NOT_ALL: &str = "Not everything was copied out of the archive. A file may be behind a \
                       password (Ctrl+Enter on the archive opens it with its own program), or \
                       the folder may be full or not yours to write to.";

/// The path, if it is something `recycle` may be asked to remove: an existing
/// file or folder named by a full path, and not a whole drive.
pub fn deletable(path: &str) -> Result<&Path, String> {
    // Not `exists()`: a link whose target is gone is still there to delete.
    ordinary(path)
        .filter(|target| target.parent().is_some() && target.symlink_metadata().is_ok())
        .ok_or_else(|| format!("Not a file or folder that can be deleted: {path}"))
}

/// The path, if it is a full one in a form this module acts on.
pub(crate) fn ordinary(path: &str) -> Option<&Path> {
    let target = Path::new(path);
    // `C:\Windows\..` is a drive too: refused as written, never resolved.
    let plain = !target
        .components()
        .any(|part| matches!(part, Component::ParentDir));
    // `C:\…` or `\\server\share\…`, the forms a listing gives. Device and
    // long-path forms (`\\?\…`) can name a volume in ways not checked here.
    let local = matches!(
        target.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
    );
    (plain && local && target.is_absolute()).then_some(target)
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

/// What a request to copy `paths`, or to move them if `moving`, may act on:
/// all of them, or nothing. What is in an archive can be copied only; whether
/// it is there is for the shell to find out.
pub fn sources(paths: &[String], moving: bool) -> Result<Vec<PathBuf>, String> {
    let (did, doing) = if moving {
        ("moved", "move")
    } else {
        ("copied", "copy")
    };
    if paths.is_empty() {
        return Err(format!("Nothing to {doing}"));
    }
    paths
        .iter()
        .map(|path| {
            let packed = archive::inside(Path::new(path));
            if packed && moving {
                return Err(NOT_MOVED.into());
            }
            let source = if packed {
                unpack::packed(path).map(|(entry, _)| entry)
            } else {
                deletable(path)
            };
            source
                .map(Path::to_path_buf)
                .map_err(|_| format!("Not a file or folder that can be {did}: {path}"))
        })
        .collect()
}

/// Sends `paths` to the Recycle Bin. The shell asks and reports what it would
/// in Explorer, with `owner` as the window its dialogs are for. `Ok(false)`
/// means the operation was cancelled in one of them; part of it may already
/// have happened.
pub fn recycle(owner: isize, paths: &[PathBuf]) -> Result<bool, String> {
    run(
        owner,
        Operation::Delete(paths.to_vec()),
        FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_WANTNUKEWARNING,
    )
}

/// `name`, if it can be an entry's name: one name, not a path, and nothing
/// Windows would refuse or silently alter.
pub fn named(name: &str) -> Result<&str, String> {
    let forbidden = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    if name.trim().is_empty() {
        Err("A name cannot be empty".into())
    } else if name.contains(forbidden) {
        Err(format!(
            r#"A name cannot contain \ / : * ? " < > | : {name}"#
        ))
    } else if name.ends_with(['.', ' ']) {
        // Windows would drop it without a word, and `.` and `..` are not names.
        Err(format!("A name cannot end with a dot or a space: {name:?}"))
    } else if device(name) {
        Err(format!("Windows keeps this name for a device: {name}"))
    } else {
        Ok(name)
    }
}

/// Whether `name`, up to its first dot, is one Windows reserves (`NUL`,
/// `COM1`): such a path names the device, not a file.
fn device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    let port = |prefix: &str| {
        let mut rest = stem.strip_prefix(prefix).unwrap_or("").chars();
        matches!(
            (rest.next(), rest.next()),
            (Some('1'..='9' | '¹' | '²' | '³'), None)
        )
    };
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || port("COM")
        || port("LPT")
}

/// Gives the file or folder at `path` the name `name`, in the same folder,
/// and returns its new full path. `Ok(None)`: cancelled in a shell dialog.
pub fn rename(owner: isize, path: &str, name: &str) -> Result<Option<PathBuf>, String> {
    rename_with(owner, path, name, FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)
}

fn rename_with(
    owner: isize,
    path: &str,
    name: &str,
    flags: FILEOPERATION_FLAGS,
) -> Result<Option<PathBuf>, String> {
    let from =
        deletable(path).map_err(|_| format!("Not a file or folder that can be renamed: {path}"))?;
    let renamed = from.with_file_name(named(name)?);
    let old = from.file_name().unwrap_or_default().to_string_lossy();
    if old == name {
        return Ok(Some(renamed));
    }
    // Checked here so the reason shows in the app, not in a shell dialog. The
    // same name in other capitals is this entry itself, which may be renamed.
    if old.to_lowercase() != name.to_lowercase() && renamed.symlink_metadata().is_ok() {
        return Err(format!("{name} already exists in this folder"));
    }
    let done = run(
        owner,
        Operation::Rename(from.to_path_buf(), name.into()),
        flags,
    )?;
    Ok(done.then_some(renamed))
}

/// Makes a folder in `parent` under the first free of "New folder",
/// "New folder (2)", … and returns its full path.
pub fn new_folder(owner: isize, parent: &str) -> Result<Option<PathBuf>, String> {
    new_folder_with(owner, parent, FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)
}

fn new_folder_with(
    owner: isize,
    parent: &str,
    flags: FILEOPERATION_FLAGS,
) -> Result<Option<PathBuf>, String> {
    let folder = ordinary(parent)
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| format!("Not a folder a new one can be made in: {parent}"))?;
    let name = (1..)
        .map(|n| match n {
            1 => "New folder".to_string(),
            n => format!("New folder ({n})"),
        })
        .find(|name| folder.join(name).symlink_metadata().is_err())
        .expect("an endless range");
    let made = folder.join(&name);
    let done = run(
        owner,
        Operation::NewFolder(folder.to_path_buf(), name),
        flags,
    )?;
    Ok(done.then_some(made))
}

/// Copies or moves `sources` into the folder `dest` as one shell operation.
/// A copy into the folder a source is already in gets a new name; a move
/// there is left out. `Ok(false)`: cancelled in a shell dialog, or nothing
/// was left to do. Sources in an archive can be copied, not moved.
pub fn transfer(
    owner: isize,
    sources: &[PathBuf],
    dest: &str,
    moving: bool,
) -> Result<bool, String> {
    transfer_with(
        owner,
        sources,
        dest,
        moving,
        FOF_ALLOWUNDO | FOFX_ADDUNDORECORD,
    )
}

pub(crate) fn transfer_with(
    owner: isize,
    sources: &[PathBuf],
    dest: &str,
    moving: bool,
    flags: FILEOPERATION_FLAGS,
) -> Result<bool, String> {
    let folder = ordinary(dest)
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| match archive::holding(Path::new(dest)) {
            Some(_) => format!("An archive is read only: nothing can be put into {dest}"),
            None => format!("Not a folder that can be pasted into: {dest}"),
        })?;
    if sources.is_empty() {
        return Err("Nothing to paste".into());
    }
    let packed = sources.iter().any(|source| archive::inside(source));
    if packed && moving {
        return Err(NOT_MOVED.into());
    }
    // Windows names ignore capitals, and so must "the same folder".
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let here = |source: &Path| source.parent().map(lower) == Some(lower(folder));
    let mut taken = Vec::new();
    let items: Vec<(PathBuf, Option<String>)> = sources
        .iter()
        // Moved to where it is: nothing to do.
        .filter(|source| !(moving && here(source)))
        .map(|source| {
            // Copied to where it is: a name of its own, as Explorer gives.
            let name = here(source).then(|| copy_name(folder, source, &taken));
            taken.extend(name.clone());
            (source.clone(), name)
        })
        .collect();
    if items.is_empty() {
        return Ok(false);
    }
    run(
        owner,
        Operation::Transfer {
            items,
            dest: folder.to_path_buf(),
            moving,
            packed,
        },
        // Windows' own window has no words for what goes wrong in an archive.
        if packed { flags | FOF_NOERRORUI } else { flags },
    )
}

/// The first of "name - Copy.ext", "name - Copy (2).ext", … that is neither
/// in `folder` nor in `taken`.
fn copy_name(folder: &Path, source: &Path, taken: &[String]) -> String {
    let stem = |path: &Path| {
        path.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    // A folder's name is taken whole: `v1.2` has no extension to keep.
    let (stem, extension) = match source.extension() {
        Some(extension) if !source.is_dir() => {
            (stem(source), format!(".{}", extension.to_string_lossy()))
        }
        _ => (
            source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            String::new(),
        ),
    };
    (1..)
        .map(|n| match n {
            1 => format!("{stem} - Copy{extension}"),
            n => format!("{stem} - Copy ({n}){extension}"),
        })
        .find(|name| !taken.contains(name) && folder.join(name).symlink_metadata().is_err())
        .expect("an endless range")
}

/// One thing to ask of the shell.
enum Operation {
    Delete(Vec<PathBuf>),
    /// An entry, and its new name in the same folder.
    Rename(PathBuf, String),
    /// A folder, and the name of the folder to make in it.
    NewFolder(PathBuf, String),
    /// Entries to copy or move into `dest`, each under a new name if it has one.
    Transfer {
        items: Vec<(PathBuf, Option<String>)>,
        dest: PathBuf,
        moving: bool,
        /// Some of them are in an archive.
        packed: bool,
    },
}

/// Does `operation` as one shell operation. `owner` is a window handle, or 0.
/// `Ok(false)`: cancelled in a shell dialog.
fn run(owner: isize, operation: Operation, flags: FILEOPERATION_FLAGS) -> Result<bool, String> {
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
                let shell: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
                shell.SetOperationFlags(flags)?;
                if owner != 0 {
                    shell.SetOwnerWindow(HWND(owner as _))?;
                }
                let item = |path: &Path| -> windows::core::Result<IShellItem> {
                    SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)
                };
                match &operation {
                    Operation::Delete(paths) => {
                        for path in paths {
                            shell.DeleteItem(&item(path)?, None)?;
                        }
                    }
                    Operation::Rename(path, name) => {
                        shell.RenameItem(&item(path)?, &HSTRING::from(name), None)?;
                    }
                    Operation::NewFolder(parent, name) => shell.NewItem(
                        &item(parent)?,
                        FILE_ATTRIBUTE_DIRECTORY.0,
                        &HSTRING::from(name),
                        PCWSTR::null(),
                        None,
                    )?,
                    Operation::Transfer {
                        items,
                        dest,
                        moving,
                        packed,
                    } => {
                        let dest = item(dest)?;
                        let paths = items.iter().map(|(source, _)| source.as_path());
                        let sources = if *packed {
                            archive::items(paths)?
                        } else {
                            paths.map(item).collect::<Result<_, _>>()?
                        };
                        for (source, (_, name)) in sources.iter().zip(items) {
                            // Null: the name it has.
                            let name = name.as_ref().map(HSTRING::from);
                            let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
                            if *moving {
                                shell.MoveItem(source, &dest, name, None)?;
                            } else {
                                shell.CopyItem(source, &dest, name, None)?;
                            }
                        }
                    }
                }
                let performed = shell.PerformOperations();
                // A cancelled dialog shows up here, sometimes as an error
                // from the call above as well: it is not a failure.
                if shell.GetAnyOperationsAborted()?.as_bool() {
                    let cancelled = [COPYENGINE_E_USER_CANCELLED, ERROR_CANCELLED.to_hresult()];
                    let packed = matches!(operation, Operation::Transfer { packed: true, .. });
                    // Out of an archive, a file that could not be read as well.
                    if packed && !matches!(&performed, Err(e) if cancelled.contains(&e.code())) {
                        return Err(Error::new(E_FAIL, NOT_ALL));
                    }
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
        .map_err(|_| "The operation stopped unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{locked, sample, tar};
    use crate::listing::tests::temp;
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
            Operation::Delete(vec![path.to_path_buf()]),
            FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        )
    }

    /// Every shell dialog off, undo kept.
    fn quiet() -> FILEOPERATION_FLAGS {
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
    }

    fn rename_quietly(path: &Path, name: &str) -> Result<Option<PathBuf>, String> {
        rename_with(0, &path.to_string_lossy(), name, quiet())
    }

    /// The names in `dir`, as the disk spells them, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_renamed_file_has_the_new_name_only() {
        let dir = scratch("rename-file");
        fs::write(dir.join("a.txt"), "content").unwrap();

        let renamed = rename_quietly(&dir.join("a.txt"), "b.txt");

        assert_eq!(renamed, Ok(Some(dir.join("b.txt"))));
        assert_eq!(names(&dir), ["b.txt"]);
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "content");
    }

    #[test]
    fn a_renamed_folder_keeps_its_contents() {
        let dir = scratch("rename-folder");
        fs::create_dir(dir.join("old")).unwrap();
        fs::write(dir.join("old").join("in.txt"), "x").unwrap();

        let renamed = rename_quietly(&dir.join("old"), "new");

        assert_eq!(renamed, Ok(Some(dir.join("new"))));
        assert_eq!(names(&dir), ["new"]);
        assert!(dir.join("new").join("in.txt").exists());
    }

    #[test]
    fn a_rename_that_only_changes_capitals_is_allowed() {
        let dir = scratch("rename-case");
        fs::write(dir.join("a.txt"), "x").unwrap();

        let renamed = rename_quietly(&dir.join("a.txt"), "A.txt");

        assert_eq!(renamed, Ok(Some(dir.join("A.txt"))));
        assert_eq!(names(&dir), ["A.txt"]);
    }

    #[test]
    fn refuses_a_name_that_is_taken() {
        let dir = scratch("rename-taken");
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "b").unwrap();

        for taken in ["b.txt", "B.TXT"] {
            let refused = rename_quietly(&dir.join("a.txt"), taken).unwrap_err();
            assert!(refused.contains("already exists"), "{refused}");
        }
        assert_eq!(names(&dir), ["a.txt", "b.txt"]);
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "b");
    }

    #[test]
    fn refuses_a_name_windows_does_not_allow() {
        let dir = scratch("rename-bad");
        fs::write(dir.join("a.txt"), "x").unwrap();

        for bad in [
            "", "   ", "a/b", r"a\b", "a:b", "a*", "a?", "\"a\"", "a<b", "a>b", "a|b", ".", "..",
            "a.", "a ",
        ] {
            assert!(named(bad).is_err(), "{bad:?}");
            assert!(rename_quietly(&dir.join("a.txt"), bad).is_err(), "{bad:?}");
        }
        assert_eq!(named("Báo cáo (2).txt"), Ok("Báo cáo (2).txt"));
        assert_eq!(names(&dir), ["a.txt"]);
    }

    #[test]
    fn refuses_a_device_name() {
        for bad in [
            "CON",
            "nul",
            "Aux",
            "PRN",
            "COM1",
            "lpt9",
            "NUL.txt",
            "con.tar.gz",
            "NUL .txt",
            "conin$",
            "CONOUT$",
            "COM¹",
            "lpt³",
        ] {
            assert!(named(bad).is_err(), "{bad:?}");
        }
        for fine in ["console.txt", "com", "COM0", "null", "a.con"] {
            assert_eq!(named(fine), Ok(fine));
        }
    }

    #[test]
    fn refuses_to_rename_what_is_not_there() {
        let dir = scratch("rename-missing");
        assert!(rename_quietly(&dir.join("nothing.txt"), "b.txt").is_err());
        assert!(rename_with(0, "relative.txt", "b.txt", quiet()).is_err());
    }

    #[test]
    fn a_new_folder_gets_the_first_free_name() {
        let dir = scratch("new-folder");
        let parent = dir.to_string_lossy();

        let first = new_folder_with(0, &parent, quiet());
        let second = new_folder_with(0, &parent, quiet());

        assert_eq!(first, Ok(Some(dir.join("New folder"))));
        assert_eq!(second, Ok(Some(dir.join("New folder (2)"))));
        assert!(dir.join("New folder").is_dir() && dir.join("New folder (2)").is_dir());
    }

    #[test]
    fn refuses_a_new_folder_where_there_is_no_folder() {
        let dir = scratch("new-folder-bad");
        fs::write(dir.join("file.txt"), "x").unwrap();

        for parent in [
            dir.join("missing"),
            dir.join("file.txt"),
            PathBuf::from("relative"),
        ] {
            let refused = new_folder_with(0, &parent.to_string_lossy(), quiet());
            assert!(refused.is_err(), "{parent:?}");
        }
        assert_eq!(names(&dir), ["file.txt"]);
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

    /// A folder `a` holding `a.txt` and `sub\b.txt`, beside an empty folder `b`.
    fn two_folders(test: &str) -> (PathBuf, PathBuf) {
        let dir = scratch(test);
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("a.txt"), "one").unwrap();
        fs::write(a.join("sub").join("b.txt"), "two").unwrap();
        (a, b)
    }

    fn transfer_quietly(sources: &[PathBuf], dest: &Path, moving: bool) -> Result<bool, String> {
        transfer_with(0, sources, &dest.to_string_lossy(), moving, quiet())
    }

    #[test]
    fn copied_files_exist_in_both_folders() {
        let (a, b) = two_folders("copy");

        let done = transfer_quietly(&[a.join("a.txt"), a.join("sub")], &b, false);

        assert_eq!(done, Ok(true));
        assert_eq!(names(&a), ["a.txt", "sub"]);
        assert_eq!(names(&b), ["a.txt", "sub"]);
        assert_eq!(fs::read_to_string(b.join("a.txt")).unwrap(), "one");
        assert_eq!(
            fs::read_to_string(b.join("sub").join("b.txt")).unwrap(),
            "two"
        );
    }

    #[test]
    fn moved_files_exist_only_in_the_target() {
        let (a, b) = two_folders("move");

        let done = transfer_quietly(&[a.join("a.txt"), a.join("sub")], &b, true);

        assert_eq!(done, Ok(true));
        assert!(names(&a).is_empty());
        assert_eq!(names(&b), ["a.txt", "sub"]);
        assert_eq!(
            fs::read_to_string(b.join("sub").join("b.txt")).unwrap(),
            "two"
        );
    }

    #[test]
    fn a_copy_into_its_own_folder_gets_a_new_name() {
        let (a, _) = two_folders("copy-here");

        // Twice: the second copy must not land on the first.
        for _ in 0..2 {
            let done = transfer_quietly(&[a.join("a.txt"), a.join("sub")], &a, false);
            assert_eq!(done, Ok(true));
        }

        assert_eq!(
            names(&a),
            [
                "a - Copy (2).txt",
                "a - Copy.txt",
                "a.txt",
                "sub",
                "sub - Copy",
                "sub - Copy (2)"
            ]
        );
        assert_eq!(
            fs::read_to_string(a.join("a - Copy (2).txt")).unwrap(),
            "one"
        );
        assert_eq!(
            fs::read_to_string(a.join("sub - Copy").join("b.txt")).unwrap(),
            "two"
        );
    }

    #[test]
    fn a_move_into_its_own_folder_does_nothing() {
        let (a, _) = two_folders("move-here");
        // The folder spelled in other capitals is the same folder.
        let shouted = a.to_string_lossy().to_uppercase();

        let done = transfer_with(0, &[a.join("a.txt")], &shouted, true, quiet());

        // Not "done": the caller must not take the cut as pasted and forget it.
        assert_eq!(done, Ok(false));
        assert_eq!(names(&a), ["a.txt", "sub"]);
        assert_eq!(fs::read_to_string(a.join("a.txt")).unwrap(), "one");
    }

    #[test]
    fn refuses_a_target_that_is_not_a_folder() {
        let (a, b) = two_folders("bad-target");
        let source = [a.join("a.txt")];
        let long = format!(r"\\?\{}", b.display());

        for bad in [
            b.join("missing").to_string_lossy().as_ref(),
            a.join("a.txt").to_string_lossy().as_ref(),
            "relative",
            long.as_str(),
            "",
        ] {
            assert!(
                transfer_with(0, &source, bad, false, quiet()).is_err(),
                "{bad:?}"
            );
        }
        assert!(names(&b).is_empty());
    }

    #[test]
    fn refuses_an_empty_list_of_sources() {
        let (_, b) = two_folders("nothing");
        assert!(transfer_quietly(&[], &b, false).is_err());
        assert!(names(&b).is_empty());
    }

    #[test]
    fn a_folder_copied_into_itself_is_refused() {
        let (a, _) = two_folders("into-itself");

        let done = transfer_quietly(&[a.clone()], &a.join("sub"), false);

        assert_ne!(done, Ok(true));
        assert_eq!(names(&a.join("sub")), ["b.txt"]);
    }

    #[test]
    fn several_entries_go_in_one_operation() {
        let dir = scratch("several");
        fs::write(dir.join("a.txt"), "x").unwrap();
        fs::write(dir.join("b.txt"), "x").unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub").join("c.txt"), "x").unwrap();
        fs::write(dir.join("kept.txt"), "x").unwrap();

        let all = vec![dir.join("a.txt"), dir.join("b.txt"), dir.join("sub")];
        let flags =
            FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
        assert_eq!(run(0, Operation::Delete(all), flags), Ok(true));
        assert_eq!(names(&dir), ["kept.txt"]);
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

    /// An empty folder beside `archive`.
    fn beside(archive: &Path) -> PathBuf {
        let out = archive.with_file_name("out");
        fs::create_dir(&out).unwrap();
        out
    }

    #[test]
    fn files_and_folders_are_copied_out_of_a_zip() {
        let file = sample("copy-out", "a.zip");
        let before = fs::read(&file).unwrap();
        let out = beside(&file);

        let done = transfer_quietly(&[file.join("b.txt"), file.join("Phim ảnh")], &out, false);

        assert_eq!(done, Ok(true));
        assert_eq!(names(&out), ["Phim ảnh", "b.txt"]);
        assert_eq!(fs::read_to_string(out.join("b.txt")).unwrap(), "hello");
        let folder = out.join("Phim ảnh");
        assert_eq!(
            fs::read_to_string(folder.join("ghi chú.txt")).unwrap(),
            "abc"
        );
        assert!(folder.join("deep").join("c.txt").is_file());
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_folder_is_copied_out_of_a_7z_or_a_tar() {
        let dir = temp("copy-out-formats");
        fs::create_dir(dir.join("in")).unwrap();
        fs::write(dir.join("in").join("one.txt"), "1").unwrap();
        for name in ["a.7z", "a.tar", "a.tgz"] {
            let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
                .args(["-a", "-c", "-f", name, "in"])
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");
            let out = beside(&dir.join(name));

            let done = transfer_quietly(&[dir.join(name).join("in")], &out, false);

            assert_eq!(done, Ok(true), "{name}");
            let copy = out.join("in").join("one.txt");
            assert_eq!(fs::read_to_string(copy).unwrap(), "1", "{name}");
            fs::remove_dir_all(&out).unwrap();
        }
    }

    #[test]
    fn a_copy_out_that_a_password_stops_says_so_and_leaves_no_empty_file() {
        let dir = temp("copy-out-locked");
        let file = dir.join("a.zip");
        fs::write(
            &file,
            locked(&[("in/secret.txt", &[7; 40]), ("in/open.txt", b"x")]),
        )
        .unwrap();
        let out = beside(&file);

        let refused = transfer_quietly(&[file.join("in")], &out, false).unwrap_err();

        assert!(refused.contains("password"), "{refused}");
        assert_eq!(names(&out.join("in")), ["open.txt"]);
    }

    #[test]
    fn a_copy_out_into_a_folder_that_takes_nothing_says_it_may_be_the_folder() {
        let file = sample("copy-out-denied", "a.zip");
        let out = beside(&file);
        let rule = |change: [&str; 2]| {
            let done = std::process::Command::new(r"C:\Windows\System32\icacls.exe")
                .arg(&out)
                .args(change)
                .output()
                .unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        // Everyone: no new files, no new folders.
        rule(["/deny", "*S-1-1-0:(WD,AD)"]);

        let done = transfer_quietly(&[file.join("b.txt")], &out, false);

        rule(["/remove:d", "*S-1-1-0"]);
        assert!(names(&out).is_empty());
        let refused = done.unwrap_err();
        assert!(refused.contains("not yours to write to"), "{refused}");
    }

    #[test]
    fn nothing_is_moved_out_of_an_archive() {
        let file = sample("move-out", "a.zip");
        let out = beside(&file);
        let plain = file.with_file_name("plain.txt");
        fs::write(&plain, "x").unwrap();

        let refused =
            transfer_quietly(&[plain.clone(), file.join("b.txt")], &out, true).unwrap_err();

        assert!(refused.contains("read only"), "{refused}");
        assert!(names(&out).is_empty());
        assert!(plain.exists());
        // The archive itself is a file like any other.
        assert_eq!(transfer_quietly(&[file.clone()], &out, true), Ok(true));
        assert!(!file.exists());
    }

    #[test]
    fn what_may_be_copied_is_on_the_disk_or_in_an_archive() {
        let file = sample("sources", "a.zip");
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        let (entry, folder) = (text(file.join("b.txt")), text(file.join("Phim ảnh")));
        let whole = text(file.clone());
        let good = [whole.clone(), entry.clone(), folder];

        let found = sources(&good, false).unwrap();

        assert_eq!(found, good.map(PathBuf::from));
        assert!(sources(&[whole], true).is_ok());
        let refused = sources(&[entry.clone()], true).unwrap_err();
        assert!(refused.contains("read only"), "{refused}");
        for bad in [
            text(file.join("..").join("b.txt")),
            text(file.join("NUL")),
            text(file.with_file_name("gone.txt")),
            r"a.zip\b.txt".into(),
            format!(r"\\?\{entry}"),
        ] {
            let refused = sources(&[entry.clone(), bad.clone()], false).unwrap_err();
            assert!(refused.contains("copied"), "{bad}: {refused}");
        }
        assert!(sources(&[], false).is_err());
    }

    #[test]
    fn a_link_copied_out_of_a_tar_brings_nothing_from_elsewhere() {
        let dir = temp("copy-out-link");
        let secret = dir.join("secret.txt");
        fs::write(&secret, "secret").unwrap();
        let target = secret.to_string_lossy().replace('\\', "/");
        let file = dir.join("a.tar");
        fs::write(
            &file,
            tar(&[("in/ok.txt", None), ("in/link.txt", Some(&target))]),
        )
        .unwrap();
        let out = beside(&file);

        let done = transfer_quietly(&[file.join("in")], &out, false);

        assert!(done.is_err(), "{done:?}");
        assert_eq!(names(&out.join("in")), ["ok.txt"]);
        assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
    }
}
