//! Archives shown as folders, read by the Windows shell: the formats, and the
//! limits, Explorer has.
// shortcut: the shell reads all of a zip's names again for each folder of it,
// 0.25 s for 3,000 files and 0.75 s for 10,000; a zip library in here reads
// them in milliseconds, for when such zips are opened often.

use crate::listing::Entry;
use std::io;
use std::path::{Component, Path};
use windows::Win32::Foundation::{E_FAIL, ERROR_CANCELLED, HWND};
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_Size};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IDataObject,
};
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_EnumItems, COPYENGINE_E_USER_CANCELLED, FILEOPERATION_FLAGS, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT, FileOperation, IEnumShellItems, IFileOperation, IShellItem,
    IShellItem2, IShellItemArray, SHCreateItemFromParsingName, SHCreateItemFromRelativeName,
    SHCreateShellItemArrayFromIDLists, SHGetIDListFromObject, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::{HSTRING, Interface};

/// The names of archives end so. The page's `ARCHIVES` says the same.
const ENDINGS: [&str; 6] = [".zip", ".7z", ".rar", ".tar", ".tgz", ".tar.gz"];

/// The archive `path` is, or is in: the part of it that is a file with an
/// archive's name. The disk is asked about parts with such a name only.
pub fn holding(path: &Path) -> Option<&Path> {
    path.ancestors().find(|part| {
        let name = part
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        ENDINGS.iter().any(|ending| name.ends_with(ending)) && part.is_file()
    })
}

/// Whether `path` is in an archive, and not one itself.
pub fn inside(path: &Path) -> bool {
    holding(path).is_some_and(|archive| archive != path)
}

/// What is in `dir`, an archive or a folder in one, in no order.
pub fn list(dir: &Path) -> io::Result<Vec<Entry>> {
    on_shell(dir, read).map_err(io::Error::other)
}

/// Does `work` on `path`, in an archive, with the shell.
pub(crate) fn on_shell<T: Send + 'static>(
    path: &Path,
    work: impl FnOnce(&Path) -> windows::core::Result<T> + Send + 'static,
) -> Result<T, String> {
    let path = path.to_path_buf();
    // A thread of its own: the shell needs a single-threaded COM apartment.
    let worker = std::thread::spawn(move || {
        // SAFETY: balanced by the `CoUninitialize` below, on this thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        // In a function so every COM object is released before COM is.
        let done = work(&path);
        // SAFETY: pairs with the successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
        done.map_err(|e| {
            // The shell's "Unspecified error" for a file that is not an archive.
            let why = if e.code() == E_FAIL {
                "it is damaged, or not an archive".into()
            } else {
                e.message()
            };
            format!("{} cannot be read: {why}", path.display())
        })
    });
    worker.join().map_err(|_| "Reading the archive failed")?
}

/// The shell's items for `paths`, entries of archives. For a thread with COM.
pub(crate) fn items<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
) -> windows::core::Result<Vec<IShellItem>> {
    // By its whole path each takes 4 ms: 13 s for 3,000, not under 1 s.
    let mut open: Option<(&Path, IShellItem)> = None;
    let mut items = Vec::new();
    for path in paths {
        let folder = path.parent().unwrap_or(path);
        // SAFETY: plain calls; every name passed outlives its call.
        unsafe {
            let from = match open.take() {
                Some((at, from)) if at == folder => from,
                _ => SHCreateItemFromParsingName(&HSTRING::from(folder.as_os_str()), None)?,
            };
            let name = HSTRING::from(path.file_name().unwrap_or_default());
            items.push(SHCreateItemFromRelativeName(&from, &name, None)?);
            open = Some((folder, from));
        }
    }
    Ok(items)
}

/// `paths` as other programs take them, by the clipboard or a drag. For a
/// thread with COM.
pub(crate) fn data(paths: &[std::path::PathBuf]) -> windows::core::Result<IDataObject> {
    // SAFETY: a plain COM call.
    unsafe { array(paths)?.BindToHandler(None, &BHID_DataObject) }
}

/// The shell's items for `paths` as one. For a thread with COM.
pub(crate) fn array(paths: &[std::path::PathBuf]) -> windows::core::Result<IShellItemArray> {
    let mut ids = Vec::new();
    // SAFETY: plain COM calls; every pointer passed outlives its call, and
    // each id list is freed once.
    unsafe {
        let parsed = items(paths.iter().map(|path| path.as_path()))?
            .iter()
            .try_for_each(|item| {
                ids.push(SHGetIDListFromObject(item)? as *const _);
                Ok(())
            });
        let made = parsed.and_then(|()| SHCreateShellItemArrayFromIDLists(&ids));
        for id in ids {
            CoTaskMemFree(Some(id as *const _));
        }
        made
    }
}

/// Copies `file`, in an archive, into the folder `to`. With a `limit` on the
/// bytes to unpack for it, the shell shows nothing; without one it may show
/// its progress and ask for a password, for the window `owner`. `Ok(false)`:
/// cancelled there.
pub fn copy_out(file: &Path, to: &Path, limit: Option<u64>, owner: isize) -> Result<bool, String> {
    // The other formats are unpacked from the start up to the file.
    let whole = holding(file)
        .filter(|archive| {
            !archive
                .extension()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("zip"))
        })
        .and_then(|archive| archive.metadata().ok())
        .map_or(0, |archive| archive.len());
    let to = to.to_path_buf();
    let copied = on_shell(file, move |file| {
        // SAFETY: plain COM calls on objects created and kept on this thread;
        // every pointer passed outlives its call.
        unsafe {
            let item: IShellItem2 =
                SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None)?;
            let kind = item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM)?;
            if kind.contains(SFGAO_FOLDER) && !kind.contains(SFGAO_STREAM) {
                return Ok(Err("Not a file"));
            }
            // And a small archive can hold a huge file.
            let size = item.GetUInt64(&PKEY_Size).unwrap_or(u64::MAX).max(whole);
            if limit.is_some_and(|limit| size > limit) {
                return Ok(Err(
                    "This file is too large to be shown from an archive. Open it to see it.",
                ));
            }
            let shell: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Errors are said here: Windows' own window has no words for them.
            let quiet = limit.map_or(FILEOPERATION_FLAGS(0), |_| FOF_SILENT);
            shell.SetOperationFlags(FOF_NOCONFIRMATION | FOF_NOERRORUI | quiet)?;
            if owner != 0 {
                shell.SetOwnerWindow(HWND(owner as _))?;
            }
            let to: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(to.as_os_str()), None)?;
            shell.CopyItem(&item, &to, None, None)?;
            let performed = shell.PerformOperations();
            let aborted = shell.GetAnyOperationsAborted()?.as_bool();
            let cancelled = [COPYENGINE_E_USER_CANCELLED, ERROR_CANCELLED.to_hresult()];
            match performed {
                Err(e) if cancelled.contains(&e.code()) => return Ok(Ok(false)),
                _ if aborted => {
                    return Ok(Err(
                        "This file cannot be read from the archive. It may be behind a \
                         password: Ctrl+Enter on the archive opens it with its own program.",
                    ));
                }
                _ => {}
            }
            performed.map(|()| Ok(true))
        }
    })?;
    copied.map_err(String::from)
}

fn read(dir: &Path) -> windows::core::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    // SAFETY: plain COM calls on objects created and kept on this thread;
    // every pointer passed outlives its call, and the name is freed once.
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(dir.as_os_str()), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            items.Next(&mut next, None)?;
            let Some(item) = next[0].take() else { break };
            let text = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)?;
            let name = String::from_utf16_lossy(text.as_wide());
            CoTaskMemFree(Some(text.0 as *const _));
            if !plain(&name) {
                continue;
            }
            let item: IShellItem2 = item.cast()?;
            // An archive in this one is both: a file, here.
            let kind = item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM)?;
            entries.push(Entry {
                path: dir.join(&name).to_string_lossy().into_owned(),
                name,
                is_dir: kind.contains(SFGAO_FOLDER) && !kind.contains(SFGAO_STREAM),
                // A folder has none, and not every folder has a date.
                size: item.GetUInt64(&PKEY_Size).unwrap_or(0),
                modified_ms: item.GetFileTime(&PKEY_DateModified).map_or(0, |time| {
                    // 100 ns steps since 1601.
                    let steps = (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
                    (steps / 10_000).saturating_sub(11_644_473_600_000)
                }),
                hidden: false,
                online: false,
                packed: true,
            });
        }
    }
    Ok(entries)
}

/// Whether `name` is one name, and cannot lead anywhere else.
fn plain(name: &str) -> bool {
    !name.contains(['\\', '/', ':'])
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fileops;
    use crate::listing::{list_dir, tests::temp};
    use std::fs;
    use std::path::PathBuf;

    /// A zip of `files`, by name and content, each from 14 November 2023.
    pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut out, mut index) = (Vec::new(), Vec::new());
        for (name, content) in files {
            let crc = content.iter().fold(!0u32, |crc, byte| {
                (0..8).fold(crc ^ *byte as u32, |c, _| {
                    (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
                })
            });
            let mut about = Vec::new();
            // Needs version 2.0, names in UTF-8, stored, noon, the day.
            for short in [20u16, 0x800, 0, 12 << 11, (43 << 9) | (11 << 5) | 14] {
                about.extend(short.to_le_bytes());
            }
            for long in [!crc, content.len() as u32, content.len() as u32] {
                about.extend(long.to_le_bytes());
            }
            about.extend((name.len() as u16).to_le_bytes());
            about.extend([0; 2]);
            let at = out.len() as u32;
            out.extend(b"PK\x03\x04");
            out.extend(&about);
            out.extend(name.as_bytes());
            out.extend(*content);
            index.extend(b"PK\x01\x02\x14\x00");
            index.extend(&about);
            index.extend([0; 10]);
            index.extend(at.to_le_bytes());
            index.extend(name.as_bytes());
        }
        let (at, count) = (out.len() as u32, files.len() as u16);
        out.extend(&index);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend((index.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0; 2]);
        out
    }

    /// `zip`, with the first file marked as behind a password.
    pub(crate) fn locked(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut locked = zip(files);
        // The flag for it, where the file is and in the index.
        let index = locked
            .windows(4)
            .position(|four| four == b"PK\x01\x02")
            .unwrap();
        locked[6] |= 1;
        locked[index + 8] |= 1;
        locked
    }

    /// A tar of these, each a file holding `x`, or a link to what it names.
    pub(crate) fn tar(entries: &[(&str, Option<&str>)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, link) in entries {
            let mut head = [0u8; 512];
            head[..name.len()].copy_from_slice(name.as_bytes());
            head[100..107].copy_from_slice(b"0000644");
            head[124..135].copy_from_slice(if link.is_some() {
                b"00000000000"
            } else {
                b"00000000001"
            });
            head[136..147].copy_from_slice(b"14524663400");
            head[148..156].fill(b' ');
            head[156] = if link.is_some() { b'2' } else { b'0' };
            let target = link.unwrap_or_default();
            head[157..157 + target.len()].copy_from_slice(target.as_bytes());
            head[257..265].copy_from_slice(b"ustar\x0000");
            let sum: u32 = head.iter().map(|byte| *byte as u32).sum();
            head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            tar.extend(head);
            if link.is_none() {
                tar.push(b'x');
                tar.extend([0; 511]);
            }
        }
        tar.extend([0; 1024]);
        tar
    }

    /// `name` in a fresh folder, a zip of two files and a folder.
    pub(crate) fn sample(test: &str, name: &str) -> PathBuf {
        let file = temp(test).join(name);
        let files: [(&str, &[u8]); 4] = [
            ("b.txt", b"hello"),
            ("a.txt", b"x"),
            ("Phim ảnh/ghi chú.txt", b"abc"),
            ("Phim ảnh/deep/c.txt", b""),
        ];
        fs::write(&file, zip(&files)).unwrap();
        file
    }

    fn names(dir: &Path) -> Vec<String> {
        list_dir(Some(dir), false)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.name)
            .collect()
    }

    #[test]
    fn a_zip_lists_like_a_folder() {
        let file = sample("zip", "a.zip");

        let listing = list_dir(Some(&file), false).unwrap();

        assert_eq!(listing.path, file.to_string_lossy());
        assert_eq!(listing.parent.as_deref(), file.parent().unwrap().to_str());
        assert!(listing.packed);
        let [folder, a, b] = &listing.entries[..] else {
            panic!("{:?}", listing.entries)
        };
        assert_eq!(
            (folder.name.as_str(), folder.is_dir, folder.size),
            ("Phim ảnh", true, 0)
        );
        assert_eq!((a.name.as_str(), a.is_dir, a.size), ("a.txt", false, 1));
        assert_eq!(
            (b.name.as_str(), b.path.as_str(), b.size),
            ("b.txt", file.join("b.txt").to_str().unwrap(), 5)
        );
        // Noon of the day in this machine's time zone.
        assert!(
            b.modified_ms.abs_diff(1_699_963_200_000) <= 14 * 3_600_000,
            "{}",
            b.modified_ms
        );
        assert!(listing.entries.iter().all(|entry| entry.packed));
        assert!(!list_dir(file.parent(), false).unwrap().entries[0].packed);
    }

    #[test]
    fn a_folder_in_a_zip_lists_and_leads_back_up() {
        let file = sample("inside", "a.zip");

        let listing = list_dir(Some(&file.join("Phim ảnh")), false).unwrap();

        let found: Vec<_> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir))
            .collect();
        assert_eq!(found, [("deep", true), ("ghi chú.txt", false)]);
        assert_eq!(listing.parent.as_deref(), file.to_str());
        assert_eq!(names(&file.join("Phim ảnh").join("deep")), ["c.txt"]);
    }

    #[test]
    fn a_7z_and_a_tar_list_too() {
        let dir = temp("formats");
        fs::create_dir_all(dir.join("in").join("sub")).unwrap();
        fs::write(dir.join("in").join("one.txt"), "1").unwrap();
        fs::write(dir.join("in").join("sub").join("two.txt"), "2").unwrap();
        for name in ["a.7z", "a.tar", "a.tar.gz", "a.tgz"] {
            // Windows' own, which makes what the name says.
            let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
                .args(["-a", "-c", "-f", name, "in"])
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");

            assert_eq!(names(&dir.join(name)), ["in"], "{name}");
            assert_eq!(
                names(&dir.join(name).join("in")),
                ["sub", "one.txt"],
                "{name}"
            );
        }
    }

    #[test]
    fn the_archive_in_a_path_is_found() {
        let file = sample("found", "A.Zip");
        let dir = file.parent().unwrap();
        let lower = PathBuf::from(file.to_str().unwrap().to_lowercase());
        assert_eq!(holding(&file), Some(file.as_path()));
        assert_eq!(
            holding(&file.join("Phim ảnh").join("x")),
            Some(file.as_path())
        );
        assert_eq!(holding(&lower.join("b.txt")), Some(lower.as_path()));
        assert_eq!(names(&lower).len(), 3);
        // Typed with the separator a folder may end in.
        let typed = list_dir(Some(Path::new(&format!("{}\\", file.display()))), false).unwrap();
        assert_eq!(
            (typed.path.as_str(), typed.entries.len()),
            (file.to_str().unwrap(), 3)
        );

        // A folder with an archive's name is a folder.
        fs::create_dir(dir.join("b.zip")).unwrap();
        fs::write(dir.join("b.zip").join("c.txt"), "").unwrap();
        assert_eq!(holding(&dir.join("b.zip").join("c.txt")), None);
        assert_eq!(names(&dir.join("b.zip")), ["c.txt"]);

        // Archives underneath, but not used as such.
        for name in ["d.docx", "d.jar", "d.gz", "zip", "tar.gz"] {
            fs::copy(&file, dir.join(name)).unwrap();
            assert_eq!(holding(&dir.join(name)), None, "{name}");
            assert!(list_dir(Some(&dir.join(name)), false).is_err(), "{name}");
        }
        assert_eq!(holding(dir), None);
    }

    #[test]
    fn an_archive_in_an_archive_is_a_file() {
        let dir = temp("nested");
        let inner = zip(&[("x.txt", b"x")]);
        fs::write(dir.join("a.zip"), zip(&[("inner.zip", &inner)])).unwrap();

        let listing = list_dir(Some(&dir.join("a.zip")), false).unwrap();

        assert_eq!(
            listing
                .entries
                .iter()
                .map(|e| (e.name.as_str(), e.is_dir))
                .collect::<Vec<_>>(),
            [("inner.zip", false)]
        );
    }

    #[test]
    fn one_that_cannot_be_read_says_so() {
        let dir = temp("unreadable");
        fs::write(dir.join("fake.zip"), "hello").unwrap();

        let failure = list_dir(Some(&dir.join("fake.zip")), false)
            .unwrap_err()
            .to_string();
        assert!(
            failure.contains("cannot be read") && failure.contains("fake.zip"),
            "{failure}"
        );

        assert!(list_dir(Some(&dir.join("gone.zip")), false).is_err());
        let file = sample("unreadable-folder", "a.zip");
        assert!(list_dir(Some(&file.join("gone")), false).is_err());
    }

    #[test]
    fn many_entries_are_found_without_opening_the_archive_for_each() {
        let file = temp("many").join("a.zip");
        let names: Vec<String> = (0..2000).map(|n| format!("in/{n}.txt")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|name| (&name[..], &b"x"[..])).collect();
        fs::write(&file, zip(&files)).unwrap();
        let paths: Vec<PathBuf> = names
            .iter()
            .map(|name| file.join(name.replace('/', "\\")))
            .collect();
        let start = std::time::Instant::now();

        let found = on_shell(&file, move |_| {
            items(paths.iter().map(PathBuf::as_path)).map(|items| items.len())
        });

        assert_eq!(found, Ok(2000));
        // Each by its whole path: about 8 s.
        assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    }

    #[test]
    fn names_that_lead_out_of_the_archive_are_not_listed() {
        let dir = temp("slip");
        let files =
            ["ok.txt", "../up.txt", "C:/Windows/abs.txt", "x:y.txt"].map(|name| (name, &b"x"[..]));
        fs::write(dir.join("a.zip"), zip(&files)).unwrap();
        assert_eq!(names(&dir.join("a.zip")), ["ok.txt"]);

        // The shell leaves them out of a tar as well: `plain` stands behind it.
        let tar =
            tar(&["ok.txt", "../up.txt", "x:y.txt", "a/../../up.txt"].map(|name| (name, None)));
        fs::write(dir.join("a.tar"), tar).unwrap();
        let listed = names(&dir.join("a.tar"));
        assert!(
            listed.contains(&"ok.txt".into()) && listed.iter().all(|name| plain(name)),
            "{listed:?}"
        );

        // And whatever it makes of other formats.
        for name in [
            "", ".", "..", r"..\x", r"a\b", "a/b", "C:", "C:x", "x:y", r"\x",
        ] {
            assert!(!plain(name), "{name:?}");
        }
        assert!(plain("a b.txt") && plain(".gitignore") && plain("ảnh"));
    }

    #[test]
    fn nothing_in_an_archive_can_be_changed() {
        let file = sample("read-only", "a.zip");
        let before = fs::read(&file).unwrap();
        let (entry, folder) = (file.join("b.txt"), file.join("Phim ảnh"));
        let (entry, folder) = (entry.to_str().unwrap(), folder.to_str().unwrap());
        let other = file.with_file_name("other.txt");
        fs::write(&other, "x").unwrap();

        // Delete, copy, cut and send go through `targets`; paste through `transfer`.
        assert!(fileops::targets(&[entry.into()]).is_err());
        assert!(fileops::targets(&[folder.into()]).is_err());
        assert!(fileops::rename(0, entry, "c.txt").is_err());
        for dest in [file.to_str().unwrap(), folder] {
            assert!(fileops::new_folder(0, dest).is_err(), "{dest}");
            let refused = fileops::transfer(0, &[other.clone()], dest, false).unwrap_err();
            assert!(refused.contains("read only"), "{refused}");
            assert!(
                fileops::transfer(0, &[other.clone()], dest, true).is_err(),
                "{dest}"
            );
        }

        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(other.exists());
    }
}
