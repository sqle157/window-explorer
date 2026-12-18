//! The places the sidebar offers: the home folder, the folders Windows keeps
//! for the desktop, documents and downloads, and the fixed drives.

use serde::Serialize;
use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

#[derive(Debug, PartialEq, Serialize)]
pub struct Place {
    pub name: String,
    pub path: String,
    /// `home`, `folder` or `drive`: which sign the page draws.
    pub kind: &'static str,
}

/// Where Windows keeps one of the user's folders now: it may have been moved,
/// as OneDrive does with the desktop.
fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    // SAFETY: `id` outlives the call; the text is ours to free, and is copied
    // before it is freed.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        path.map(PathBuf::from)
    }
}

/// The letters of the drives that are fixed disks, as the indexer's
/// `fixed_drives` finds them: the two crates share no code.
fn fixed_drives() -> Vec<char> {
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: no arguments; the result is a bit per drive letter, A first.
    let present = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|&(bit, letter)| {
            let root = [letter as u16, ':' as u16, '\\' as u16, 0];
            // SAFETY: `root` is a NUL-terminated string that outlives the call.
            present >> bit & 1 == 1 && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED
        })
        .map(|(_, letter)| letter)
        .collect()
}

/// The list, from what was found: a folder that is not there is left out.
fn listed(home: Option<PathBuf>, folders: Vec<Option<PathBuf>>, drives: Vec<char>) -> Vec<Place> {
    let folder = |path: PathBuf, name: Option<&str>, kind| {
        path.is_dir().then(|| Place {
            name: name.map(str::to_owned).unwrap_or_else(|| {
                path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
            }),
            path: path.to_string_lossy().into_owned(),
            kind,
        })
    };
    // A folder moved onto another place is that place: a drive's root is
    // listed with the drives, and the same folder is not listed twice.
    let mut seen = Vec::new();
    let mut once = move |place: &Place| {
        let key = place.path.to_lowercase();
        let fresh = !seen.contains(&key);
        seen.push(key);
        fresh
    };
    // shortcut: a folder moved to a share that does not answer holds the whole
    // list back for as long as Windows waits; ask for the folders apart from
    // the drives when that is met.
    home.and_then(|path| folder(path, Some("Home"), "home"))
        .into_iter()
        .chain(folders.into_iter().flatten().filter(|path| path.file_name().is_some()).filter_map(|path| folder(path, None, "folder")))
        .filter(move |place| once(place))
        .chain(drives.into_iter().map(|letter| Place {
            name: format!("{letter}:"),
            path: format!("{letter}:\\"),
            kind: "drive",
        }))
        .collect()
}

pub fn places() -> Vec<Place> {
    listed(
        std::env::home_dir(),
        [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads].iter().map(known).collect(),
        fixed_drives(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("explorer-places-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn home_comes_first_then_the_folders_then_the_drives() {
        let dir = scratch("order");
        let docs = dir.join("Documents");
        std::fs::create_dir(&docs).unwrap();

        let found = listed(Some(dir.clone()), vec![Some(docs.clone())], vec!['C', 'D']);

        let names: Vec<_> = found.iter().map(|place| (place.name.as_str(), place.kind)).collect();
        assert_eq!(names, [("Home", "home"), ("Documents", "folder"), ("C:", "drive"), ("D:", "drive")]);
        assert_eq!(found[1].path, docs.to_string_lossy());
        assert_eq!(found[2].path, r"C:\");
    }

    #[test]
    fn a_folder_that_is_not_there_is_left_out() {
        let dir = scratch("missing");

        let found = listed(Some(dir.join("nobody")), vec![None, Some(dir.join("gone"))], vec!['C']);

        assert_eq!(found.iter().map(|place| place.name.as_str()).collect::<Vec<_>>(), ["C:"]);
    }

    #[test]
    fn a_folder_that_is_a_place_already_is_listed_once() {
        let dir = scratch("twice");

        // The desktop moved to the home folder, the documents to a drive.
        let found = listed(Some(dir.clone()), vec![Some(dir.clone()), Some(PathBuf::from(r"c:\"))], vec!['C']);

        assert_eq!(found.iter().map(|place| place.name.as_str()).collect::<Vec<_>>(), ["Home", "C:"]);
    }

    #[test]
    fn this_machine_has_a_home_folder_and_its_system_drive() {
        let found = places();
        let system = std::env::var("SystemDrive").unwrap();

        assert_eq!(found[0].kind, "home");
        assert!(found.iter().any(|place| place.kind == "drive" && place.name.eq_ignore_ascii_case(&system)));
    }
}
