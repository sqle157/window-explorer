pub mod clipboard;
pub mod fileops;
pub mod indexer;
pub mod listing;
pub mod search;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

// On a blocking thread: a dead network share can hold a folder read for tens
// of seconds, and that must not stall the async runtime other commands share.
#[tauri::command]
async fn list_dir(path: Option<String>) -> Result<listing::Listing, String> {
    tauri::async_runtime::spawn_blocking(move || {
        listing::list_dir(path.as_deref().map(Path::new)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Counts searches, so a walk can tell when a newer one has replaced it.
#[derive(Default)]
struct Searches(Arc<AtomicU64>);

/// Names under `path` matching `query`; see `search::search` for the rules.
#[tauri::command]
async fn search(
    searches: tauri::State<'_, Searches>,
    path: String,
    query: String,
) -> Result<search::Found, String> {
    let superseded = search::turn(searches.0.clone());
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
/// What is pasted is never named by the caller. `false`: the clipboard holds
/// no files, a cut was pasted where it already is, or the user cancelled,
/// possibly partway.
#[tauri::command]
async fn paste(window: tauri::WebviewWindow, dest: String) -> Result<bool, String> {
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(Searches::default())
        .setup(|_| {
            // Off the main thread: the UAC prompt can sit unanswered for as
            // long as it likes without holding up the window.
            std::thread::spawn(indexer::start);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            copy, delete, list_dir, new_folder, open_path, paste, rename, search
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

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
