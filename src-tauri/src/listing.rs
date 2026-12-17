use crate::archive;
use serde::Serialize;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Globalization::{LCMAP_SORTKEY, LCMapStringEx, NORM_IGNORECASE, SORT_DIGITSASNUMBERS};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch; 0 when unknown.
    pub modified_ms: u64,
    /// Windows marks it hidden.
    pub hidden: bool,
    /// Its content is not on this machine: reading it would download it.
    pub online: bool,
    /// It is in an archive, not on the disk as such.
    pub packed: bool,
}

/// Whether Windows marks what `meta` describes hidden. The system's own
/// files are hidden as well as system. System alone is not it: Windows puts
/// that on any folder with its own icon, and Explorer shows those.
pub(crate) fn hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_HIDDEN
    meta.file_attributes() & 0x2 != 0
}

/// Whether what `meta` describes is kept online only, as OneDrive does.
pub(crate) fn online(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_OFFLINE, _RECALL_ON_OPEN and _RECALL_ON_DATA_ACCESS
    meta.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0
}

impl Entry {
    pub(crate) fn read(item: &std::fs::DirEntry) -> std::io::Result<Entry> {
        // On Windows this metadata comes with the directory read: no extra syscall.
        let meta = item.metadata()?;
        Ok(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            path: item.path().to_string_lossy().into_owned(),
            // A junction or folder symlink reports as a link, not a folder,
            // until it is followed.
            is_dir: meta.is_dir()
                || (meta.is_symlink() && std::fs::metadata(item.path()).is_ok_and(|m| m.is_dir())),
            size: meta.len(),
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64),
            hidden: hidden(&meta),
            online: online(&meta),
            packed: false,
        })
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    /// An archive, or a folder in one: nothing in it can be changed.
    pub packed: bool,
    pub entries: Vec<Entry>,
}

/// A typed path made absolute. A file manager has no meaningful current
/// folder, so anything relative is refused rather than resolved against
/// wherever the app was started; a bare `X:` means that drive's root.
pub(crate) fn resolve(typed: &Path) -> std::io::Result<PathBuf> {
    if typed.is_absolute() {
        // `absolute` resolves `..` without the `\\?\` prefix `canonicalize` adds.
        return std::path::absolute(typed);
    }
    match typed.components().collect::<Vec<_>>()[..] {
        [Component::Prefix(drive)] => Ok(PathBuf::from(drive.as_os_str()).join("\\")),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Enter a full path, such as C:\\Users",
        )),
    }
}

/// What to sort a name by: Explorer's order, where "file2" comes before
/// "file10". A key rather than `StrCmpLogicalW`, which gives the same order:
/// sorting panics on a comparison that contradicts itself, and keys cannot.
/// Then the name itself, for those Windows holds to be the same.
fn by_name(name: &str) -> (Vec<u8>, String) {
    let wide: Vec<u16> = name.encode_utf16().collect();
    let how = LCMAP_SORTKEY | NORM_IGNORECASE | SORT_DIGITSASNUMBERS;
    let key = |to: &mut [u8]| {
        // SAFETY: both lengths are those of the buffers passed; asked for a
        // sort key, the size of `to` counts bytes. A null locale is the user's.
        unsafe {
            LCMapStringEx(
                std::ptr::null(),
                how,
                wide.as_ptr(),
                wide.len() as i32,
                to.as_mut_ptr().cast(),
                to.len() as i32,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        }
    };
    // With no room given it answers how much it needs; 0 if it fails, and
    // the name alone decides.
    let mut bytes = vec![0; key(&mut []).max(0) as usize];
    key(&mut bytes);
    (bytes, name.to_string())
}

/// Contents of `dir` (the home folder when `None`), a folder, an archive or a
/// folder in one: folders first, then by
/// name; hidden entries only if `show_hidden`.
// ponytail: one Vec per folder, no streaming. Fine while a 100k-entry folder
// lists fast enough (see docs/architecture.md, assumption 8); stream in chunks
// over a Tauri channel if it stops being.
pub fn list_dir(dir: Option<&Path>, show_hidden: bool) -> std::io::Result<Listing> {
    let dir = match dir {
        // Without the separator it may end in: `a.zip\` names no file.
        Some(d) => resolve(d)?.components().collect(),
        None => std::env::home_dir().ok_or(std::io::ErrorKind::NotFound)?,
    };
    let packed = archive::holding(&dir).is_some();
    let mut entries = Vec::new();
    if packed {
        entries = archive::list(&dir)?;
    } else {
        for item in std::fs::read_dir(&dir)? {
            let entry = Entry::read(&item?)?;
            if show_hidden || !entry.hidden {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_cached_key(|e| (!e.is_dir, by_name(&e.name)));
    Ok(Listing {
        path: dir.to_string_lossy().into_owned(),
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        packed,
        entries,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    /// A fresh, empty folder unique to one test.
    pub(crate) fn temp(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("explorer-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Gives `path` an attribute as `attrib` names it: `+h` hidden, `+s` system.
    pub(crate) fn mark(path: &Path, how: &str) {
        let done = std::process::Command::new("attrib").arg(how).arg(path).output().unwrap();
        assert!(done.status.success() && done.stdout.is_empty(), "attrib failed: {done:?}");
    }

    /// A folder with a plain file, a hidden one, a hidden folder, one of the
    /// system's own (hidden and system), and one marked system alone, as
    /// Windows marks a folder that has its own icon.
    fn with_hidden(test: &str) -> PathBuf {
        let dir = temp(test);
        fs::write(dir.join("plain.txt"), "").unwrap();
        fs::write(dir.join("hidden.txt"), "").unwrap();
        fs::write(dir.join("system.sys"), "").unwrap();
        fs::write(dir.join("own-icon"), "").unwrap();
        fs::create_dir(dir.join("kept-out")).unwrap();
        mark(&dir.join("hidden.txt"), "+h");
        // Both at once: `attrib` refuses to change one while the other is set.
        let both = std::process::Command::new("attrib").args(["+s", "+h"]).arg(dir.join("system.sys")).output().unwrap();
        assert!(both.status.success() && both.stdout.is_empty(), "attrib failed: {both:?}");
        mark(&dir.join("own-icon"), "+s");
        mark(&dir.join("kept-out"), "+h");
        dir
    }

    #[test]
    fn hidden_entries_are_left_out() {
        let dir = with_hidden("hidden-out");

        let listing = list_dir(Some(&dir), false);
        fs::remove_dir_all(&dir).unwrap();

        let got: Vec<(String, bool)> = listing.unwrap().entries.into_iter().map(|e| (e.name, e.hidden)).collect();
        assert_eq!(got, [("own-icon".to_string(), false), ("plain.txt".to_string(), false)]);
    }

    #[test]
    fn asked_for_they_are_listed_and_flagged() {
        let dir = with_hidden("hidden-shown");

        let listing = list_dir(Some(&dir), true);
        fs::remove_dir_all(&dir).unwrap();

        let got: Vec<(String, bool)> = listing.unwrap().entries.into_iter().map(|e| (e.name, e.hidden)).collect();
        assert_eq!(
            got,
            [
                ("kept-out".to_string(), true),
                ("hidden.txt".to_string(), true),
                ("own-icon".to_string(), false),
                ("plain.txt".to_string(), false),
                ("system.sys".to_string(), true),
            ]
        );
    }

    #[test]
    fn a_file_kept_online_only_says_so() {
        let dir = temp("online");
        fs::write(dir.join("cloud.txt"), "").unwrap();
        fs::write(dir.join("here.txt"), "").unwrap();
        // What such a file is marked, without a cloud drive to make one.
        mark(&dir.join("cloud.txt"), "+o");

        let listing = list_dir(Some(&dir), false);
        fs::remove_dir_all(&dir).unwrap();

        let got: Vec<(String, bool)> = listing.unwrap().entries.into_iter().map(|e| (e.name, e.online)).collect();
        assert_eq!(got, [("cloud.txt".to_string(), true), ("here.txt".to_string(), false)]);
    }

    #[test]
    fn lists_folders_first_then_files() {
        let dir = temp("folders-first");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "bb").unwrap();

        let listing = list_dir(Some(&dir), false);
        fs::remove_dir_all(&dir).unwrap();

        let got: Vec<(String, String, bool, u64)> = listing
            .unwrap()
            .entries
            .into_iter()
            .map(|e| (e.name, e.path, e.is_dir, e.size))
            .collect();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        assert_eq!(
            got,
            [
                ("sub".to_string(), path("sub"), true, 0),
                ("a.txt".to_string(), path("a.txt"), false, 1),
                ("b.txt".to_string(), path("b.txt"), false, 2),
            ]
        );
    }

    #[test]
    fn sorts_names_case_insensitively() {
        let dir = temp("case");
        fs::write(dir.join("B.txt"), "").unwrap();
        fs::write(dir.join("a.txt"), "").unwrap();

        let listing = list_dir(Some(&dir), false);
        fs::remove_dir_all(&dir).unwrap();

        let names: Vec<String> = listing.unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt", "B.txt"]);
    }

    #[test]
    fn sorts_numbers_in_names_by_their_value() {
        let dir = temp("numbers");
        fs::create_dir(dir.join("zoo")).unwrap();
        fs::write(dir.join("file10"), "").unwrap();
        fs::write(dir.join("file2"), "").unwrap();

        let listing = list_dir(Some(&dir), false);
        fs::remove_dir_all(&dir).unwrap();

        let names: Vec<String> = listing.unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["zoo", "file2", "file10"]);
    }

    #[test]
    fn names_alike_to_windows_still_have_one_order() {
        // An archive can hold both.
        let (upper, lower) = (by_name("FILE2"), by_name("file2"));

        assert_eq!(upper.0, lower.0);
        assert!(upper < lower);
    }

    #[test]
    fn reports_resolved_path_and_parent() {
        let dir = temp("parent");
        fs::create_dir(dir.join("sub")).unwrap();

        // A relative-looking detour must come back resolved.
        let listing = list_dir(Some(&dir.join("sub").join("..").join("sub")), false);
        fs::remove_dir_all(&dir).unwrap();

        let listing = listing.unwrap();
        assert_eq!(listing.path, dir.join("sub").to_string_lossy());
        assert_eq!(listing.parent.as_deref(), Some(&*dir.to_string_lossy()));
    }

    #[test]
    fn a_bare_drive_letter_means_the_drive_root() {
        // The drive the tests run on: there `X:` alone means the current
        // folder to Windows, which is the case that must not leak through.
        let cwd = std::env::current_dir().unwrap();
        let drive = cwd.to_string_lossy()[..2].to_string();

        let listing = list_dir(Some(Path::new(&drive)), false).unwrap();

        assert_eq!(listing.path, format!("{drive}\\"));
        assert_eq!(listing.parent, None);
    }

    #[test]
    fn a_relative_path_is_an_error() {
        // Would otherwise resolve against wherever the app happened to start.
        assert!(list_dir(Some(Path::new("src")), false).is_err());
        assert!(list_dir(Some(Path::new("C:src")), false).is_err());
    }

    #[test]
    fn missing_folder_is_an_error() {
        let dir = temp("missing");
        fs::remove_dir_all(&dir).unwrap();

        assert!(list_dir(Some(&dir), false).is_err());
    }

    #[test]
    fn treats_a_junction_to_a_folder_as_a_folder() {
        let dir = temp("junction");
        fs::create_dir(dir.join("real")).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.join("link"))
            .arg(dir.join("real"))
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink failed: {made:?}");

        let listing = list_dir(Some(&dir), false);
        // remove_dir on the junction removes the link, not the target's contents.
        fs::remove_dir(dir.join("link")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let dirs: Vec<(String, bool)> = listing
            .unwrap()
            .entries
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        assert_eq!(dirs, [("link".to_string(), true), ("real".to_string(), true)]);
    }
}
