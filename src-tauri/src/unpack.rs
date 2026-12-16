//! Files in archives, copied out to a folder of the app's own to be shown or
//! opened from there.

use crate::{archive, fileops};
use std::collections::VecDeque;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// How much may be unpacked for a preview: up to 1 s of a zip, 3 s of a 7z.
const LIMIT: u64 = 50 * 1024 * 1024;
/// The previews whose copies are kept.
const KEPT: usize = 8;

/// What a copy was made from: the path, and the archive as it was then.
type Source = (PathBuf, u64, Option<SystemTime>);

pub struct Unpacked {
    /// Holds a folder for each copy, numbered, and nothing else.
    root: PathBuf,
    limit: u64,
    made: AtomicU64,
    /// The file a preview was asked for last.
    newest: Mutex<PathBuf>,
    /// The latest previews, the newest last. Held while one is made.
    kept: Mutex<VecDeque<(Source, PathBuf)>>,
}

impl Unpacked {
    /// Copies go into `root`, a folder nothing else uses.
    pub fn new(root: PathBuf) -> Self {
        Unpacked {
            root,
            limit: LIMIT,
            made: AtomicU64::new(0),
            newest: Default::default(),
            kept: Default::default(),
        }
    }

    /// Removes every copy there is, those of an app that was ended too. One
    /// that a program still holds stays until the next time.
    pub fn clear(&self) {
        for copy in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            discard(&copy.path());
        }
        let _ = fs::remove_dir(&self.root);
    }

    /// A copy of the file at `path`, in an archive, for a preview. Refused if
    /// it would take long, or once a later one is asked for. Windows shows
    /// nothing meanwhile. The copies of the latest few serve again.
    pub fn preview(&self, path: &str) -> Result<PathBuf, String> {
        let (file, archive) = packed(path)?;
        let newest = || {
            self.newest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        *newest() = file.to_path_buf();
        let mut kept = self
            .kept
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *newest() != file {
            return Err("Another preview was asked for".into());
        }
        let now = archive.metadata().map_err(|e| e.to_string())?;
        let source = (file.to_path_buf(), now.len(), now.modified().ok());
        if let Some((_, copy)) = kept
            .iter()
            .find(|(from, copy)| *from == source && copy.is_file())
        {
            return Ok(copy.clone());
        }
        let copy = self
            .copy(file, |to| archive::copy_out(file, to, Some(self.limit), 0))?
            .ok_or("Cancelled")?;
        kept.push_back((source, copy.clone()));
        if kept.len() > KEPT
            && let Some((_, oldest)) = kept.pop_front()
        {
            discard(oldest.parent().unwrap_or(&oldest));
        }
        Ok(copy)
    }

    /// A copy of the file at `path`, in an archive, to be opened. Windows may
    /// show its progress, and ask for a password where it can (a zip's classic
    /// kind), for the window `owner`. None: cancelled there.
    pub fn open(&self, owner: isize, path: &str) -> Result<Option<PathBuf>, String> {
        let (file, _) = packed(path)?;
        self.copy(file, |to| archive::copy_out(file, to, None, owner))
    }

    /// Has `fill` put `file` into a new folder, and write-protects it there.
    fn copy(
        &self,
        file: &Path,
        fill: impl FnOnce(&Path) -> Result<bool, String>,
    ) -> Result<Option<PathBuf>, String> {
        fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        let folder = loop {
            let number = self.made.fetch_add(1, Ordering::SeqCst);
            let folder = self.root.join(number.to_string());
            match fs::create_dir(&folder) {
                // Left from before, still held by a program.
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                made => break made.map(|()| folder).map_err(|e| e.to_string())?,
            }
        };
        let copy = folder.join(file.file_name().unwrap_or_default());
        let filled = fill(&folder).and_then(|done| {
            if done {
                // An archive can hold a link, to any file there is.
                if !copy.symlink_metadata().is_ok_and(|copy| copy.is_file()) {
                    return Err("Only a plain file can be taken out of an archive".into());
                }
                // What a program saved into it would go with it.
                protect(&copy, true).map_err(|e| e.to_string())?;
            }
            Ok(done.then_some(copy))
        });
        if !matches!(filled, Ok(Some(_))) {
            discard(&folder);
        }
        filled
    }
}

/// The file `path` names in an archive, and the archive.
fn packed(path: &str) -> Result<(&Path, &Path), String> {
    fileops::ordinary(path)
        .and_then(|file| {
            Some((
                file,
                archive::holding(file).filter(|archive| *archive != file)?,
            ))
        })
        .filter(|(file, _)| {
            file.file_name()
                .is_some_and(|name| fileops::named(&name.to_string_lossy()).is_ok())
        })
        .ok_or_else(|| format!("Not a file in an archive: {path}"))
}

fn protect(file: &Path, on: bool) -> std::io::Result<()> {
    let mut permissions = fs::metadata(file)?.permissions();
    permissions.set_readonly(on);
    fs::set_permissions(file, permissions)
}

/// Write-protects the copy in `folder`, or ends that.
fn guard(folder: &Path, on: bool) {
    for copy in fs::read_dir(folder).into_iter().flatten().flatten() {
        // Not through a link, to a file that is not ours.
        if copy.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = protect(&copy.path(), on);
        }
    }
}

/// Removes a copy with its folder, if no program holds it.
fn discard(folder: &Path) {
    guard(folder, false);
    if fs::remove_dir_all(folder).is_err() {
        // Held: still not to be saved into, as it goes the next time.
        guard(folder, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{sample, tar, zip};
    use crate::listing::tests::temp;
    use std::os::windows::fs::OpenOptionsExt;

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// The app's folder of copies, under `file`'s folder.
    fn beside(file: &Path) -> Unpacked {
        Unpacked::new(file.with_file_name("unpacked"))
    }

    /// The copies there are, by name.
    fn copies(unpacked: &Unpacked) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&unpacked.root)
            .into_iter()
            .flatten()
            .flat_map(|made| fs::read_dir(made.unwrap().path()).unwrap())
            .map(|copy| copy.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_in_a_zip_is_copied_out() {
        let file = sample("unpack-zip", "a.zip");
        let before = fs::read(&file).unwrap();
        let unpacked = beside(&file);

        let shown = unpacked.preview(&text(&file.join("b.txt"))).unwrap();
        let opened = unpacked.open(0, &text(&file.join("Phim ảnh").join("ghi chú.txt")));

        assert!(
            shown.starts_with(&unpacked.root) && shown.ends_with("b.txt"),
            "{shown:?}"
        );
        assert_eq!(fs::read_to_string(&shown).unwrap(), "hello");
        let opened = opened.unwrap().unwrap();
        assert!(
            opened.starts_with(&unpacked.root) && opened.ends_with("ghi chú.txt"),
            "{opened:?}"
        );
        assert_eq!(fs::read_to_string(&opened).unwrap(), "abc");
        // So that a program does not save into what is about to go.
        assert!(fs::metadata(&shown).unwrap().permissions().readonly());
        assert!(fs::metadata(&opened).unwrap().permissions().readonly());
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_file_in_a_7z_or_a_tar_is_copied_out() {
        let dir = temp("unpack-formats");
        fs::create_dir(dir.join("in")).unwrap();
        fs::write(dir.join("in").join("one.txt"), "1").unwrap();
        let unpacked = beside(&dir.join("x"));
        for name in ["a.7z", "a.tar", "a.tgz"] {
            let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
                .args(["-a", "-c", "-f", name, "in"])
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");

            let copy = unpacked.preview(&text(&dir.join(name).join("in").join("one.txt")));

            assert_eq!(fs::read_to_string(copy.unwrap()).unwrap(), "1", "{name}");
        }
    }

    #[test]
    fn the_mark_of_a_download_goes_with_the_copy() {
        let file = sample("unpack-mark", "a.zip");
        let mark = |path: &Path| PathBuf::from(format!("{}:Zone.Identifier", path.display()));
        fs::write(mark(&file), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        let unpacked = beside(&file);

        let shown = unpacked.preview(&text(&file.join("b.txt"))).unwrap();
        let opened = unpacked
            .open(0, &text(&file.join("a.txt")))
            .unwrap()
            .unwrap();

        for copy in [shown, opened] {
            assert!(
                fs::read_to_string(mark(&copy))
                    .unwrap()
                    .contains("ZoneId=3"),
                "{copy:?}"
            );
        }
    }

    #[test]
    fn a_copy_serves_again_until_the_archive_changes() {
        let file = sample("unpack-again", "a.zip");
        let unpacked = beside(&file);
        let path = text(&file.join("b.txt"));

        let first = unpacked.preview(&path).unwrap();
        assert_eq!(unpacked.preview(&path).unwrap(), first);

        fs::write(&file, zip(&[("b.txt", b"changed")])).unwrap();
        let second = unpacked.preview(&path).unwrap();
        assert_eq!(fs::read_to_string(second).unwrap(), "changed");
    }

    #[test]
    fn only_the_latest_previews_are_kept_and_what_was_opened_stays() {
        let dir = temp("unpack-kept");
        let names: Vec<String> = (0..12).map(|n| format!("{n:02}.txt")).collect();
        let files: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (name.as_str(), &b"x"[..]))
            .collect();
        fs::write(dir.join("a.zip"), zip(&files)).unwrap();
        let unpacked = beside(&dir.join("x"));
        unpacked
            .open(0, &text(&dir.join("a.zip").join("11.txt")))
            .unwrap()
            .unwrap();

        for name in &names[..10] {
            unpacked
                .preview(&text(&dir.join("a.zip").join(name)))
                .unwrap();
        }

        let mut left = names[2..10].to_vec();
        left.push("11.txt".into());
        assert_eq!(copies(&unpacked), left);
    }

    #[test]
    fn a_preview_that_would_take_long_is_refused_and_opening_is_not() {
        let file = sample("unpack-limit", "a.zip");
        let mut unpacked = beside(&file);

        // Of a zip the file counts, of other formats the archive.
        unpacked.limit = 4;
        let refused = unpacked.preview(&text(&file.join("b.txt"))).unwrap_err();
        assert!(refused.contains("too large"), "{refused}");
        assert!(unpacked.preview(&text(&file.join("a.txt"))).is_ok());
        assert_eq!(copies(&unpacked), ["a.txt"]);
        assert!(
            unpacked
                .open(0, &text(&file.join("b.txt")))
                .unwrap()
                .is_some()
        );

        let tar = file.with_file_name("a.tar");
        fs::write(file.with_file_name("one.txt"), "1").unwrap();
        let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
            .args(["-c", "-f", "a.tar", "one.txt"])
            .current_dir(file.parent().unwrap())
            .status()
            .unwrap();
        assert!(made.success());
        assert!(
            unpacked
                .preview(&text(&tar.join("one.txt")))
                .unwrap_err()
                .contains("too large")
        );
    }

    #[test]
    fn a_small_archive_with_a_huge_file_in_it_is_refused() {
        let dir = temp("unpack-bomb");
        let zeros = fs::File::create(dir.join("a.txt")).unwrap();
        zeros.set_len(4 * 1024 * 1024).unwrap();
        drop(zeros);
        let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
            .args(["-a", "-c", "-f", "a.tgz", "a.txt"])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(made.success());
        let mut unpacked = beside(&dir.join("x"));
        unpacked.limit = 1024 * 1024;
        assert!(fs::metadata(dir.join("a.tgz")).unwrap().len() < unpacked.limit);

        let refused = unpacked
            .preview(&text(&dir.join("a.tgz").join("a.txt")))
            .unwrap_err();

        assert!(refused.contains("too large"), "{refused}");
        assert_eq!(copies(&unpacked), [""; 0]);
    }

    #[test]
    fn an_empty_file_is_not_too_large() {
        let file = sample("unpack-empty", "a.zip");
        let dir = file.parent().unwrap();
        let unpacked = beside(&file);
        fs::write(dir.join("c.txt"), "").unwrap();
        for name in ["a.7z", "a.tar", "a.tgz"] {
            let made = std::process::Command::new(r"C:\Windows\System32\tar.exe")
                .args(["-a", "-c", "-f", name, "c.txt"])
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");
            let copy = unpacked
                .preview(&text(&dir.join(name).join("c.txt")))
                .unwrap();
            assert_eq!(fs::read(copy).unwrap(), b"", "{name}");
        }
        let packed = file.join("Phim ảnh").join("deep").join("c.txt");
        assert_eq!(
            fs::read(unpacked.preview(&text(&packed)).unwrap()).unwrap(),
            b""
        );
    }

    #[test]
    fn of_previews_that_wait_only_the_newest_is_made() {
        let file = sample("unpack-turns", "a.zip");
        let unpacked = beside(&file);
        let held = unpacked.kept.lock().unwrap();

        std::thread::scope(|scope| {
            let ask = |name: &str| {
                let path = text(&file.join(name));
                let unpacked = &unpacked;
                let waiting = scope.spawn(move || unpacked.preview(&path));
                // Until it stands in line: it is noted before the lock.
                while *unpacked.newest.lock().unwrap() != file.join(name) {
                    std::thread::yield_now();
                }
                waiting
            };
            let newer = ask("b.txt");
            let older = ask("a.txt");
            // Back to the first: it is wanted after all.
            let again = ask("b.txt");
            drop(held);

            assert!(older.join().unwrap().is_err());
            assert_eq!(
                newer.join().unwrap().unwrap(),
                again.join().unwrap().unwrap()
            );
        });
        assert_eq!(copies(&unpacked), ["b.txt"]);
    }

    #[test]
    fn what_is_no_file_in_an_archive_is_refused_and_leaves_nothing() {
        let file = sample("unpack-refused", "a.zip");
        let outside = file.with_file_name("out.txt");
        fs::write(&outside, "x").unwrap();
        let unpacked = beside(&file);
        for path in [
            text(&file),
            text(&outside),
            text(&file.join("Phim ảnh")),
            text(&file.join("gone.txt")),
            text(&file.join("..").join("out.txt")),
            text(&file.join("NUL")),
            "a.zip\\b.txt".into(),
            format!(r"\\?\{}", text(&file.join("b.txt"))),
        ] {
            assert!(unpacked.preview(&path).is_err(), "{path}");
            assert!(unpacked.open(0, &path).is_err(), "{path}");
        }
        assert_eq!(copies(&unpacked), [""; 0]);
        assert!(fs::read_dir(&unpacked.root).map_or(0, |made| made.count()) == 0);
    }

    #[test]
    fn a_file_behind_a_password_says_so_in_a_preview() {
        let dir = temp("unpack-locked");
        let mut locked = zip(&[("a.txt", &[7; 40])]);
        // The flag for it, where the file is and in the index.
        let index = locked
            .windows(4)
            .position(|four| four == b"PK\x01\x02")
            .unwrap();
        locked[6] |= 1;
        locked[index + 8] |= 1;
        fs::write(dir.join("a.zip"), locked).unwrap();
        let unpacked = beside(&dir.join("x"));
        let path = text(&dir.join("a.zip").join("a.txt"));

        let shown = unpacked.preview(&path).unwrap_err();
        // Not `open`: Windows would ask for the password, on the screen.

        assert!(shown.contains("password"), "{shown}");
        assert_eq!(copies(&unpacked), [""; 0]);
    }

    #[test]
    fn a_link_in_an_archive_leads_nowhere() {
        let dir = temp("unpack-link");
        fs::write(dir.join("secret.txt"), "secret").unwrap();
        let target = text(&dir.join("secret.txt")).replace('\\', "/");
        let entries = [
            ("ok.txt", None),
            ("link.txt", Some(&target[..])),
            ("up.txt", Some("../../secret.txt")),
        ];
        fs::write(dir.join("a.tar"), tar(&entries)).unwrap();
        let unpacked = beside(&dir.join("x"));
        assert!(
            unpacked
                .preview(&text(&dir.join("a.tar").join("ok.txt")))
                .is_ok()
        );

        for name in ["link.txt", "up.txt"] {
            let path = text(&dir.join("a.tar").join(name));
            assert!(unpacked.preview(&path).is_err(), "{name}");
            assert!(unpacked.open(0, &path).is_err(), "{name}");
        }

        assert_eq!(copies(&unpacked), ["ok.txt"]);
        // Neither shown nor touched.
        assert_eq!(
            fs::read_to_string(dir.join("secret.txt")).unwrap(),
            "secret"
        );
        fs::write(dir.join("secret.txt"), "still mine").unwrap();
    }

    #[test]
    fn clearing_removes_the_copies_and_nothing_else() {
        let file = sample("unpack-clear", "a.zip");
        let unpacked = beside(&file);
        // Nothing there yet.
        unpacked.clear();
        unpacked.preview(&text(&file.join("b.txt"))).unwrap();
        unpacked
            .open(0, &text(&file.join("a.txt")))
            .unwrap()
            .unwrap();

        // As at the next start, after an end by force.
        let next = beside(&file);
        next.clear();

        assert!(!next.root.exists());
        assert!(file.exists());
        // One a program still holds stays, and is in nobody's way.
        let copy = next.preview(&text(&file.join("b.txt"))).unwrap();
        // FILE_SHARE_READ: not to be deleted.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&copy)
            .unwrap();
        next.clear();
        assert!(copy.exists());
        // Still not to be saved into: it goes the next time.
        assert!(fs::metadata(&copy).unwrap().permissions().readonly());
        let again = beside(&file);
        assert!(again.preview(&text(&file.join("b.txt"))).is_ok());
        drop(held);
        again.clear();
        assert!(!again.root.exists());
    }
}
