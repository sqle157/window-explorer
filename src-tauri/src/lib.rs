pub mod listing;

use std::path::Path;
use tauri_plugin_opener::OpenerExt;

// `async` keeps a slow folder read off the main thread.
#[tauri::command(async)]
fn list_dir(path: Option<String>) -> Result<listing::Listing, String> {
    listing::list_dir(path.as_deref().map(Path::new)).map_err(|e| e.to_string())
}

/// Opens a file with its default app.
#[tauri::command]
fn open_path(app: tauri::AppHandle, path: String) -> Result<(), String> {
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![list_dir, open_path])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
