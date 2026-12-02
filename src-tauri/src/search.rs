use crate::listing::{Entry, resolve};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub hits: Vec<Entry>,
    /// More matched than `limit` allowed.
    pub truncated: bool,
    /// The hits come from walking one folder tree, not from the whole-drive index.
    pub folder_only: bool,
}

/// Takes the next turn on `latest`. The returned check says whether a later
/// turn has been taken since: what `search` wants for `superseded`.
pub fn turn(latest: Arc<AtomicU64>) -> impl Fn() -> bool {
    let mine = latest.fetch_add(1, Ordering::SeqCst) + 1;
    move || latest.load(Ordering::SeqCst) != mine
}

/// Files and folders under `root` whose names match `query`: case-insensitive,
/// every space-separated word must appear in the name, and a word containing
/// `\` is matched against the full path instead.
///
/// `superseded` is asked once per folder; when it says yes the walk gives up,
/// so a search nobody is waiting for stops using the disk.
// ponytail: one answer when the walk ends or the limit is hit, nothing before.
// On a large tree a rare word means waiting for the whole walk. Stream hits
// over a Tauri channel if that wait matters once the indexer covers NTFS.
pub fn search(
    root: &Path,
    query: &str,
    limit: usize,
    superseded: impl Fn() -> bool,
) -> std::io::Result<Found> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found = Found {
        hits: Vec::new(),
        truncated: false,
        folder_only: true,
    };
    if words.is_empty() {
        return Ok(found);
    }
    let root = resolve(root)?;
    // Paths, not open folders: a folder with thousands of subfolders would
    // otherwise hold thousands of handles at once.
    let mut pending = vec![root.clone()];
    while let Some(dir) = pending.pop() {
        if superseded() {
            return Ok(Found {
                hits: Vec::new(),
                truncated: false,
                folder_only: true,
            });
        }
        let folder = match std::fs::read_dir(&dir) {
            Ok(folder) => folder,
            // Only the root failing is an error; anything unreadable below it is skipped.
            Err(e) if dir == root => return Err(e),
            Err(_) => continue,
        };
        for item in folder.flatten() {
            let Ok(kind) = item.file_type() else { continue };
            let name = item.file_name().to_string_lossy().to_lowercase();
            let path = item.path();
            let matches = words.iter().all(|w| {
                if w.contains('\\') {
                    path.to_string_lossy().to_lowercase().contains(w)
                } else {
                    name.contains(w)
                }
            });
            if matches {
                if found.hits.len() == limit {
                    found.truncated = true;
                    return Ok(found);
                }
                found.hits.extend(Entry::read(&item));
            }
            // `is_dir` is false for junctions and folder symlinks, so a link
            // back to a parent is listed but never walked into.
            if kind.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::tests::temp;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    /// Sorted paths of everything `query` finds under `root`, relative to it.
    fn found(root: &PathBuf, query: &str) -> Vec<String> {
        let mut paths: Vec<String> = search(root, query, 500, || false)
            .unwrap()
            .hits
            .into_iter()
            .map(|e| {
                e.path
                    .strip_prefix(&*root.to_string_lossy())
                    .unwrap()
                    .to_string()
            })
            .collect();
        paths.sort();
        paths
    }

    fn tree(test: &str, files: &[&str]) -> PathBuf {
        let root = temp(test);
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        root
    }

    #[test]
    fn tells_the_ui_the_hits_cover_this_folder_only() {
        let root = tree("s-wire", &["report.txt"]);
        let sent = serde_json::to_value(search(&root, "rep", 500, || false).unwrap()).unwrap();
        fs::remove_dir_all(&root).unwrap();

        // The key the UI reads.
        assert_eq!(sent["folderOnly"], true);
    }

    #[test]
    fn finds_a_name_two_levels_down() {
        let root = tree("s-deep", &[r"a\b\report.txt", r"a\other.txt"]);
        let got = found(&root, "rep");
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(got, [r"\a\b\report.txt"]);
    }

    #[test]
    fn matches_regardless_of_case() {
        let root = tree("s-case", &["Report.TXT"]);
        let got = found(&root, "rEPort");
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(got, [r"\Report.TXT"]);
    }

    #[test]
    fn every_word_must_match() {
        let root = tree("s-words", &["annual report.txt", "report.txt"]);
        let got = found(&root, "report  annual");
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(got, [r"\annual report.txt"]);
    }

    #[test]
    fn a_word_with_a_backslash_matches_the_path() {
        let root = tree("s-path", &[r"papers\a.txt", r"other\a.txt"]);
        let got = found(&root, r"PAPERS\ a.txt");
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(got, [r"\papers\a.txt"]);
    }

    #[test]
    fn matches_folders_as_well_as_files() {
        let root = tree("s-folders", &[r"reports\x.txt"]);
        let hits = search(&root, "rep", 500, || false).unwrap().hits;
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "reports");
        assert!(hits[0].is_dir);
    }

    #[test]
    fn skips_a_folder_it_cannot_read() {
        let root = tree("s-denied", &[r"locked\match.txt", r"open\match.txt"]);
        let locked = root.join("locked");
        let user = std::env::var("USERNAME").unwrap();
        let icacls = |args: &[&str]| {
            assert!(
                Command::new("icacls")
                    .arg(&locked)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            )
        };
        icacls(&["/deny", &format!("{user}:(RX)")]);
        let precondition = fs::read_dir(&locked).is_err();

        let got = search(&root, "match", 500, || false).map(|f| f.hits.len());
        icacls(&["/remove:d", &user]);
        fs::remove_dir_all(&root).unwrap();

        assert!(
            precondition,
            "the deny rule did not make the folder unreadable"
        );
        assert_eq!(got.unwrap(), 1);
    }

    #[test]
    fn stops_at_the_limit_and_says_so() {
        let root = tree("s-limit", &["m1", "m2", "m3", "m4", "m5"]);
        let capped = search(&root, "m", 3, || false).unwrap();
        let exact = search(&root, "m", 5, || false).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!((capped.hits.len(), capped.truncated), (3, true));
        assert_eq!((exact.hits.len(), exact.truncated), (5, false));
    }

    #[test]
    fn does_not_enter_junctions() {
        let root = tree("s-loop", &[r"real\hit.txt"]);
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("real").join("back"))
            .arg(&root)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink failed: {made:?}");

        let got = found(&root, "hit");
        fs::remove_dir(root.join("real").join("back")).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(got, [r"\real\hit.txt"]);
    }

    #[test]
    fn stops_when_a_newer_search_starts() {
        let root = tree("s-superseded", &["hit.txt"]);
        let got = search(&root, "hit", 500, || true).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert!(got.hits.is_empty());
    }

    #[test]
    fn a_later_turn_supersedes_an_earlier_one() {
        let latest = Arc::new(AtomicU64::new(0));
        let first = turn(latest.clone());
        assert!(!first());

        let second = turn(latest);
        assert!(first());
        assert!(!second());
    }

    #[test]
    fn a_missing_root_is_an_error() {
        let root = temp("s-missing");
        fs::remove_dir_all(&root).unwrap();

        assert!(search(&root, "x", 500, || false).is_err());
    }
}
