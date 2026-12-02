use serde::Serialize;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch; 0 when unknown.
    pub modified_ms: u64,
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
        })
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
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

/// Contents of `dir` (the home folder when `None`), folders first, then by name.
// ponytail: one Vec per folder, no streaming. Fine while a 100k-entry folder
// lists fast enough (see docs/architecture.md, assumption 8); stream in chunks
// over a Tauri channel if it stops being.
pub fn list_dir(dir: Option<&Path>) -> std::io::Result<Listing> {
    let dir = match dir {
        Some(d) => resolve(d)?,
        None => std::env::home_dir().ok_or(std::io::ErrorKind::NotFound)?,
    };
    let mut entries = Vec::new();
    for item in std::fs::read_dir(&dir)? {
        entries.push(Entry::read(&item?)?);
    }
    // ponytail: case-insensitive, not Explorer's natural order ("file2" before
    // "file10"). Swap the key for StrCmpLogicalW when that starts to grate.
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(Listing {
        path: dir.to_string_lossy().into_owned(),
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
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

    #[test]
    fn lists_folders_first_then_files() {
        let dir = temp("folders-first");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "bb").unwrap();

        let listing = list_dir(Some(&dir));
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

        let listing = list_dir(Some(&dir));
        fs::remove_dir_all(&dir).unwrap();

        let names: Vec<String> = listing.unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt", "B.txt"]);
    }

    #[test]
    fn reports_resolved_path_and_parent() {
        let dir = temp("parent");
        fs::create_dir(dir.join("sub")).unwrap();

        // A relative-looking detour must come back resolved.
        let listing = list_dir(Some(&dir.join("sub").join("..").join("sub")));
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

        let listing = list_dir(Some(Path::new(&drive))).unwrap();

        assert_eq!(listing.path, format!("{drive}\\"));
        assert_eq!(listing.parent, None);
    }

    #[test]
    fn a_relative_path_is_an_error() {
        // Would otherwise resolve against wherever the app happened to start.
        assert!(list_dir(Some(Path::new("src"))).is_err());
        assert!(list_dir(Some(Path::new("C:src"))).is_err());
    }

    #[test]
    fn missing_folder_is_an_error() {
        let dir = temp("missing");
        fs::remove_dir_all(&dir).unwrap();

        assert!(list_dir(Some(&dir)).is_err());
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

        let listing = list_dir(Some(&dir));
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
