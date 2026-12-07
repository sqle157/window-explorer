pub mod clipboard;
pub mod fileops;
pub mod indexer;
pub mod listing;
pub mod search;
pub mod watch;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicU64;

// On a blocking thread: a dead network share can hold a folder read for tens
// of seconds, and that must not stall the async runtime other commands share.
#[tauri::command]
async fn list_dir(
    listed: tauri::State<'_, Listed>,
    path: Option<String>,
) -> Result<listing::Listing, String> {
    let listing = tauri::async_runtime::spawn_blocking(move || {
        listing::list_dir(path.as_deref().map(Path::new)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    listed.note(&listing.path);
    Ok(listing)
}

/// The folders listed most recently: the ones that can be on screen, and so
/// the only ones a paste may go into.
#[derive(Default)]
struct Listed(Mutex<VecDeque<String>>);

impl Listed {
    /// A few, not one: a slow listing may finish after a newer one, and later
    /// there will be tabs and two panes.
    const KEPT: usize = 8;

    fn note(&self, folder: &str) {
        let folder = folder.to_lowercase();
        let mut kept = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        kept.retain(|other| *other != folder);
        kept.push_back(folder);
        if kept.len() > Self::KEPT {
            kept.pop_front();
        }
    }

    /// Whether `folder` is one of them, whatever its capitals.
    fn holds(&self, folder: &str) -> bool {
        let kept = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        kept.contains(&folder.to_lowercase())
    }
}

/// Counts each tab's searches, so a walk can tell when a newer one from the
/// same tab has replaced it. Another tab's search leaves it running: it is
/// still wanted there.
// ponytail: a closed tab's counter stays, eight bytes each.
#[derive(Default)]
struct Searches(Mutex<HashMap<u32, Arc<AtomicU64>>>);

impl Searches {
    fn of(&self, tab: u32) -> Arc<AtomicU64> {
        let mut tabs = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        tabs.entry(tab).or_default().clone()
    }
}

/// Names under `path` matching `query`, for the tab numbered `tab`; see
/// `search::search` for the rules.
#[tauri::command]
async fn search(
    searches: tauri::State<'_, Searches>,
    tab: u32,
    path: String,
    query: String,
) -> Result<search::Found, String> {
    let superseded = search::turn(searches.of(tab));
    tauri::async_runtime::spawn_blocking(move || {
        // The indexer covers whole drives in milliseconds. Without it, or if
        // it fails in any way, walk the folder the user is in.
        if !query.trim().is_empty() {
            if let Ok(found) = indexer::ask(&query, 500) {
                return Ok(found);
            }
        }
        search::search(Path::new(&path), &query, 500, superseded).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The path, if it is something `open_path` may hand to the shell: an existing
/// file named by a full path. The shell would otherwise also launch URI
/// schemes (`ms-settings:`) and resolve relative names, which no caller needs.
fn openable(path: &str) -> Result<&Path, String> {
    let file = Path::new(path);
    if file.is_absolute() && file.is_file() {
        Ok(file)
    } else {
        Err(format!("Not a file that can be opened: {path}"))
    }
}

/// Opens a file with its default app.
#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    tauri_plugin_opener::open_path(openable(&path)?, None::<&str>).map_err(|e| e.to_string())
}

/// Sends files and folders to the Recycle Bin. `false`: the user cancelled,
/// possibly partway.
#[tauri::command]
async fn delete(window: tauri::WebviewWindow, paths: Vec<String>) -> Result<bool, String> {
    let targets = fileops::targets(&paths)?;
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || fileops::recycle(owner, &targets))
        .await
        .map_err(|e| e.to_string())?
}

/// The window's handle, for the shell to show its dialogs for.
fn owner(window: &tauri::WebviewWindow) -> Result<isize, String> {
    Ok(window.hwnd().map_err(|e| e.to_string())?.0 as isize)
}

/// Renames a file or folder where it is. Returns its new full path, or
/// nothing if the user cancelled a shell dialog.
#[tauri::command]
async fn rename(
    window: tauri::WebviewWindow,
    path: String,
    name: String,
) -> Result<Option<String>, String> {
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || fileops::rename(owner, &path, &name))
        .await
        .map_err(|e| e.to_string())?
        .map(|renamed| renamed.map(|path| path.to_string_lossy().into_owned()))
}

/// Makes a folder with a free name in `parent`. Returns its full path, or
/// nothing if the user cancelled a shell dialog.
#[tauri::command]
async fn new_folder(
    window: tauri::WebviewWindow,
    parent: String,
) -> Result<Option<String>, String> {
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || fileops::new_folder(owner, &parent))
        .await
        .map_err(|e| e.to_string())?
        .map(|made| made.map(|path| path.to_string_lossy().into_owned()))
}

/// Puts files and folders on the Windows clipboard, to be copied by a paste,
/// or moved if `cut`.
#[tauri::command]
async fn copy(window: tauri::WebviewWindow, paths: Vec<String>, cut: bool) -> Result<(), String> {
    let targets = fileops::targets(&paths)
        .map_err(|refused| refused.replace("deleted", "copied").replace("delete", "copy"))?;
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || clipboard::put(owner, &targets, cut))
        .await
        .map_err(|e| e.to_string())?
}

/// Copies or moves the files on the Windows clipboard into the folder `dest`.
/// What is pasted is never named by the caller, and `dest` must be a folder
/// `list_dir` answered for recently. `false`: the clipboard holds
/// no files, a cut was pasted where it already is, or the user cancelled,
/// possibly partway.
#[tauri::command]
async fn paste(
    window: tauri::WebviewWindow,
    listed: tauri::State<'_, Listed>,
    dest: String,
) -> Result<bool, String> {
    // Only into a folder this app has shown: the caller picks neither what is
    // pasted nor an arbitrary place for it.
    if !listed.holds(&dest) {
        return Err(format!("Not a folder that is open here: {dest}"));
    }
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(held) = clipboard::take(owner)? else {
            return Ok(false);
        };
        let done = fileops::transfer(owner, &held.paths, &dest, held.moving)?;
        if done && held.moving {
            clipboard::clear(owner, &held);
        }
        Ok(done)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The watch on the folder on screen. Replacing it ends the one before.
#[derive(Default)]
struct Watching(Mutex<Option<watch::Watch>>);

/// Watches the folder `path`, in place of the one watched before: the event
/// `folder-changed`, carrying `path`, follows each change in it, and
/// `folder-gone` says the folder was removed or renamed and is no longer
/// watched. Only a
/// folder `list_dir` answered for recently.
#[tauri::command]
async fn watch(
    app: tauri::AppHandle,
    listed: tauri::State<'_, Listed>,
    path: String,
) -> Result<(), String> {
    use tauri::{Emitter, Manager};
    if !listed.holds(&path) {
        return Err(format!("Not a folder that is open here: {path}"));
    }
    // On a blocking thread, like `list_dir`: a dead share can hold this up.
    tauri::async_runtime::spawn_blocking(move || {
        let (to, folder) = (app.clone(), path.clone());
        let started = watch::watch(Path::new(&path), move |ended| {
            let name = if ended { "folder-gone" } else { "folder-changed" };
            let _ = to.emit(name, &folder);
        })
        .map_err(|e| e.to_string())?;
        let watching = app.state::<Watching>();
        let before = watching
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(started);
        // Ended outside the lock: it waits for the old watch's thread.
        drop(before);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(Searches::default())
        .manage(Listed::default())
        .manage(Watching::default())
        .setup(|_| {
            // Off the main thread: the UAC prompt can sit unanswered for as
            // long as it likes without holding up the window.
            std::thread::spawn(indexer::start);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            copy, delete, list_dir, new_folder, open_path, paste, rename, search, watch
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_may_go_only_into_a_folder_that_was_listed() {
        let listed = Listed::default();
        assert!(!listed.holds(r"C:\Users\me"));

        listed.note(r"C:\Users\me");

        assert!(listed.holds(r"C:\Users\me"));
        assert!(listed.holds(r"c:\users\ME"));
        assert!(!listed.holds(r"C:\Users\me\Startup"));
        assert!(!listed.holds(r"C:\Users"));
        assert!(!listed.holds(""));
    }

    #[test]
    fn only_the_most_recent_listings_count() {
        let listed = Listed::default();
        listed.note(r"C:\old");
        for n in 0..Listed::KEPT {
            listed.note(&format!(r"C:\new{n}"));
            // Listing the same folder again does not push others out.
            listed.note(&format!(r"C:\new{n}"));
        }

        assert!(!listed.holds(r"C:\old"));
        assert!(listed.holds(r"C:\new0"));
        assert!(listed.holds(&format!(r"C:\new{}", Listed::KEPT - 1)));
    }

    #[test]
    fn a_search_supersedes_only_its_own_tabs_earlier_search() {
        let searches = Searches::default();
        let first = search::turn(searches.of(1));
        let other = search::turn(searches.of(2));
        assert!(!first());

        let again = search::turn(searches.of(1));

        assert!(first());
        assert!(!other());
        assert!(!again());
    }

    #[test]
    fn refuses_to_open_a_uri_scheme() {
        assert!(openable("ms-settings:").is_err());
    }

    #[test]
    fn refuses_to_open_a_relative_path() {
        assert!(openable("Cargo.toml").is_err());
    }

    #[test]
    fn refuses_to_open_a_folder() {
        assert!(openable(&std::env::temp_dir().to_string_lossy()).is_err());
    }

    #[test]
    fn allows_an_existing_file() {
        let file = std::env::current_exe().unwrap();
        assert!(openable(&file.to_string_lossy()).is_ok());
    }
}
