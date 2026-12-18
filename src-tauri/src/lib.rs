pub mod archive;
pub mod clipboard;
pub mod content;
pub mod drag;
pub mod drop;
pub mod fileops;
pub mod finder;
pub mod icons;
pub mod indexer;
pub mod listing;
pub mod places;
pub mod search;
pub mod session;
pub mod shell_menu;
pub mod tray;
pub mod unpack;
pub mod watch;
pub mod win_e;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicU64;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, VK_SPACE};

// On a blocking thread: a dead network share can hold a folder read for tens
// of seconds, and that must not stall the async runtime other commands share.
#[tauri::command]
async fn list_dir(
    listed: tauri::State<'_, Listed>,
    path: Option<String>,
    // Whether hidden entries are listed too.
    hidden: bool,
) -> Result<listing::Listing, String> {
    let listing = tauri::async_runtime::spawn_blocking(move || {
        listing::list_dir(path.as_deref().map(Path::new), hidden).map_err(|e| e.to_string())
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
    /// Not one: a slow listing may finish after a newer one, there are two
    /// panes, and the columns view lists every folder above the open one.
    const KEPT: usize = 32;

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

/// Names on every indexed drive matching `query`, for the search box. An error
/// without the indexer: one folder walked would not be every drive.
#[tauri::command]
async fn find(query: String) -> Result<Vec<listing::Entry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let found = indexer::ask(&query, 500).map_err(|e| e.to_string())?;
        Ok(finder::ranked(found.hits, &query))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Closes the search box.
#[tauri::command]
fn hide_box(app: tauri::AppHandle) {
    finder::hide(&app);
}

/// Brings the app's window forward with `folder` open in it and the entry
/// `at` selected: the event `show-entry` carries both to its page.
#[tauri::command]
fn show_in_app(app: tauri::AppHandle, folder: String, at: Option<String>) -> Result<(), String> {
    use tauri::Emitter;
    app.emit_to("main", "show-entry", (folder, at)).map_err(|e| e.to_string())?;
    // The window first: the keyboard would go back to another program between.
    tray::show(&app);
    finder::hide(&app);
    Ok(())
}

/// The first part of a text file, for a preview; nothing if it holds no text.
#[tauri::command]
async fn read_text(path: String) -> Result<Option<content::Text>, String> {
    tauri::async_runtime::spawn_blocking(move || content::text(&path))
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

/// Opens a file with its default app; one in an archive from a copy.
#[tauri::command]
async fn open_path(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    use tauri::Manager;
    let (app, owner) = (window.app_handle().clone(), owner(&window)?);
    let file = tauri::async_runtime::spawn_blocking(move || {
        if archive::inside(Path::new(&path)) {
            return app.state::<unpack::Unpacked>().open(owner, &path);
        }
        openable(&path).map(|file| Some(file.to_path_buf()))
    })
    .await
    .map_err(|e| e.to_string())??;
    // Cancelled while it was copied out.
    let Some(file) = file else { return Ok(()) };
    // On the main thread, as the shell wants it.
    let (tell, told) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let _ = tell.send(tauri_plugin_opener::open_path(file, None::<&str>));
        })
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || told.recv())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Copies a file out of an archive for a preview and returns the copy's path.
#[tauri::command]
async fn unpack(app: tauri::AppHandle, path: String) -> Result<String, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || app.state::<unpack::Unpacked>().preview(&path))
        .await
        .map_err(|e| e.to_string())?
        .map(|copy| copy.to_string_lossy().into_owned())
}

/// Where files copied out of archives go: a folder of their own in the app's
/// local one.
fn copies(identifier: &str) -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
        .join(identifier)
        .join("unpacked")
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
    let targets = fileops::sources(&paths, cut)?;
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
    watching: tauri::State<'_, Watching>,
    dest: String,
) -> Result<bool, String> {
    // Only into a folder this app has shown: the caller picks neither what is
    // pasted nor an arbitrary place for it.
    if !open_here(&listed, &watching, &dest) {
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

/// Drags files and folders out of the window, until they are dropped
/// somewhere or the drag is called off. For a mouse button that is down.
#[tauri::command]
async fn drag_out(window: tauri::WebviewWindow, paths: Vec<String>) -> Result<(), String> {
    if !drag::begun() {
        return Ok(());
    }
    let targets = fileops::sources(&paths, false)?;
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || drag::out(owner, targets))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens Windows' own menu for entries of one folder, at a point in the
/// window, and does what is chosen there. Returns once that is done or the
/// menu is closed: false if it was not shown, as when `no_more_options` came
/// for the same `turn`, a number higher than any before.
#[tauri::command]
async fn more_options(
    window: tauri::WebviewWindow,
    paths: Vec<String>,
    x: i32,
    y: i32,
    turn: u64,
) -> Result<bool, String> {
    shell_menu::ask(turn);
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        shell_menu::open(owner, shell_menu::targets(&paths)?, (x, y), turn)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The places the sidebar offers: the home folder, the user's folders and the
/// fixed drives.
#[tauri::command]
async fn places() -> Result<Vec<places::Place>, String> {
    tauri::async_runtime::spawn_blocking(places::places).await.map_err(|e| e.to_string())
}

/// Calls off Windows' menu if it is still loading.
#[tauri::command]
fn no_more_options(turn: u64) {
    shell_menu::call_off(turn);
}

/// Copies the named files and folders into the folder `dest`, or moves them
/// if `moving`, leaving the clipboard alone. `dest` must be a folder
/// `list_dir` answered for recently. `false`: nothing to do, or the user
/// cancelled, possibly partway.
#[tauri::command]
async fn send(
    window: tauri::WebviewWindow,
    listed: tauri::State<'_, Listed>,
    watching: tauri::State<'_, Watching>,
    paths: Vec<String>,
    dest: String,
    moving: bool,
) -> Result<bool, String> {
    if !open_here(&listed, &watching, &dest) {
        return Err(format!("Not a folder that is open here: {dest}"));
    }
    let targets = fileops::sources(&paths, moving)?;
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || fileops::transfer(owner, &targets, &dest, moving))
        .await
        .map_err(|e| e.to_string())?
}

/// The page says which folder the drag over it is above, if any. An error
/// says why files cannot go there.
#[tauri::command]
async fn drag_target(app: tauri::AppHandle, dest: Option<String>) -> Result<(), String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let (listed, watching) = (app.state::<Listed>(), app.state::<Watching>());
        app.state::<drop::Drags>().aim(dest, |folder| open_here(&listed, &watching, folder))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Copies or moves the files of drop `number` into the folder they were
/// dropped on. Neither is ever said by the caller. `false`: nothing to do, or
/// the user cancelled, possibly partway.
#[tauri::command]
async fn drop_here(
    window: tauri::WebviewWindow,
    drags: tauri::State<'_, drop::Drags>,
    number: u32,
) -> Result<bool, String> {
    use tauri::Manager;
    let Some((dest, dropped)) = drags.take(number) else {
        return Err("These files were not dropped in time: drop them again.".into());
    };
    let owner = owner(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (listed, watching) = (window.state::<Listed>(), window.state::<Watching>());
        match dropped.work(&dest, |folder| open_here(&listed, &watching, folder))? {
            Some((sources, moving)) => fileops::transfer(owner, &sources, &dest, moving),
            None => Ok(false),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Where the session is kept: one fixed file in the app's config folder.
fn session_file(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    let folder = app.path().app_config_dir().map_err(|e| e.to_string())?;
    Ok(folder.join("session.json"))
}

/// The tabs and panes saved last, if there is a session this build can read.
#[tauri::command]
async fn session_load(app: tauri::AppHandle) -> Result<Option<session::Session>, String> {
    let file = session_file(&app)?;
    tauri::async_runtime::spawn_blocking(move || session::load(&file))
        .await
        .map_err(|e| e.to_string())
}

/// Saves the tabs and panes, in place of the session saved before.
#[tauri::command]
async fn session_save(app: tauri::AppHandle, session: session::Session) -> Result<(), String> {
    let file = session_file(&app)?;
    tauri::async_runtime::spawn_blocking(move || session::save(&file, &session))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// The two panes a window can show.
const PANES: u32 = 2;

/// The folder showing in each pane and the watch on it, by pane number.
#[derive(Default)]
struct Watching(Mutex<HashMap<u32, (String, watch::Watch)>>);

impl Watching {
    /// Puts a folder and its watch in place of the pane's, ending the watch
    /// before.
    fn set(&self, pane: u32, watch: Option<(String, watch::Watch)>) {
        let before = {
            let mut panes = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match watch {
                Some(watch) => panes.insert(pane, watch),
                None => panes.remove(&pane),
            }
        };
        // Ended outside the lock: it waits for the old watch's thread.
        drop(before);
    }

    /// Whether `folder` is showing in a pane, whatever its capitals.
    fn holds(&self, folder: &str) -> bool {
        let panes = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        panes.values().any(|(shown, _)| shown.to_lowercase() == folder.to_lowercase())
    }
}

/// Whether `folder` is one this app is showing or showed recently: the only
/// kind files are pasted or sent into. A pane's folder counts for as long as
/// it is watched, however many folders the other pane has been through since.
fn open_here(listed: &Listed, watching: &Watching, folder: &str) -> bool {
    listed.holds(folder) || watching.holds(folder)
}

/// Ends the watch of the pane numbered `pane`.
#[tauri::command]
async fn unwatch(app: tauri::AppHandle, pane: u32) -> Result<(), String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || app.state::<Watching>().set(pane, None))
        .await
        .map_err(|e| e.to_string())
}

/// Watches the folder `path` for the pane numbered `pane`, in place of the one
/// that pane watched before: the event `folder-changed`, carrying `path`,
/// follows each change in it, and `folder-gone` says the folder was removed or
/// renamed and is no longer watched. Only a folder `list_dir` answered for
/// recently.
#[tauri::command]
async fn watch(
    app: tauri::AppHandle,
    listed: tauri::State<'_, Listed>,
    pane: u32,
    path: String,
) -> Result<(), String> {
    use tauri::{Emitter, Manager};
    if pane >= PANES {
        return Err(format!("No such pane: {pane}"));
    }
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
        .map_err(|e| {
            // The pane no longer shows the folder it watched before.
            app.state::<Watching>().set(pane, None);
            e.to_string()
        })?;
        app.state::<Watching>().set(pane, Some((path, started)));
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;
    let context = tauri::generate_context!();
    tauri::Builder::default()
        // The window library would listen to the keyboard itself, and the hook
        // for Win+E gets nothing while a window of ours is in front then.
        .device_event_filter(tauri::DeviceEventFilter::Always)
        // First: a second copy of the app hands over here and exits, before
        // it opens a window, asks for the indexer or reads the session.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // The copy already running comes forward instead.
            tray::show(app);
        }))
        .manage(Searches::default())
        .manage(Listed::default())
        .manage(Watching::default())
        .manage(drop::Drags::default())
        .manage(icons::Icons::default())
        .manage(unpack::Unpacked::new(copies(&context.config().identifier)))
        // Pictures only: the icon or the thumbnail of a full, plain path at
        // a size in `icons::SIZES`. Anything else is refused.
        .register_asynchronous_uri_scheme_protocol("icon", |context, request, responder| {
            use tauri::Manager;
            let answer = |status: u16, body: Vec<u8>| {
                tauri::http::Response::builder()
                    .status(status)
                    .header("Content-Type", "image/png")
                    // Rows are remade as the list scrolls: without this the
                    // page asks again for every one of them.
                    .header("Cache-Control", if status == 200 { "private, max-age=600" } else { "no-store" })
                    .body(body)
                    .unwrap_or_default()
            };
            let Some((path, size, thumbnail)) = icons::asked(&request.uri().to_string()) else {
                return responder.respond(answer(400, Vec::new()));
            };
            let app = context.app_handle().clone();
            // Off the main thread: the shell may read the file.
            tauri::async_runtime::spawn_blocking(move || {
                // A thumbnail is not kept here: Windows keeps its own, and
                // the page keeps the answer.
                let picture = match thumbnail {
                    true => icons::shell(&path, size, true),
                    false => app
                        .state::<icons::Icons>()
                        .get(&path, size, |path, size| icons::shell(path, size, false))
                        .map(|picture| picture.to_vec()),
                };
                responder.respond(match picture {
                    Ok(picture) => answer(200, picture),
                    Err(_) => answer(404, Vec::new()),
                });
            });
        })
        // Whole files for the previews, of the types `content::asked` lists.
        .register_asynchronous_uri_scheme_protocol("content", |_, request, responder| {
            tauri::async_runtime::spawn_blocking(move || {
                let range = request.headers().get("range").and_then(|range| range.to_str().ok());
                responder.respond(content::answer(&request.uri().to_string(), range));
            });
        })
        .on_page_load(|webview, load| {
            if let tauri::webview::PageLoadEvent::Finished = load.event()
                && let Some(window) = webview.app_handle().get_webview_window(webview.label())
            {
                // Nothing can be dropped on the search box.
                drop::register(&window, webview.label() == "main");
            }
        })
        .on_window_event(|window, event| {
            use tauri::WindowEvent::{CloseRequested, Focused};
            let app = window.app_handle();
            match event {
                Focused(false) if window.label() == finder::BOX => finder::hide(app),
                CloseRequested { api, .. } if window.label() == finder::BOX => {
                    api.prevent_close();
                    finder::hide(app);
                }
                // Closed, the window goes to the tray. The end of the Windows
                // session does not come this way, and is not held up.
                CloseRequested { api, .. } => {
                    api.prevent_close();
                    if !tray::hide(app) {
                        // The box would keep the app running, out of reach.
                        app.exit(0);
                    }
                }
                _ => {}
            }
        })
        .setup(|app| {
            // What an app that was ended left behind. Not before this: a
            // second copy of the app is gone by now.
            app.state::<unpack::Unpacked>().clear();
            // Off the main thread: the UAC prompt can sit unanswered for as
            // long as it likes without holding up the window.
            std::thread::spawn(indexer::start);
            let made = finder::make(app.handle());
            if let Err(e) = &made {
                eprintln!("No search box: {e}");
            }
            let to = app.handle().clone();
            // Without a box the key is left to other programs.
            let ours = made.is_ok() && finder::hotkey(MOD_ALT, VK_SPACE, move || {
                let app = to.clone();
                let _ = to.run_on_main_thread(move || finder::toggle(&app));
            });
            // Without it the app still works, and ends when it is closed.
            if let Err(e) = tray::add(app.handle(), ours) {
                eprintln!("No tray icon: {e}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            copy, delete, drag_out, drag_target, drop_here, find, hide_box, list_dir, more_options, new_folder, no_more_options, open_path, paste, places, read_text,
            rename, search, send, session_load, session_save, show_in_app, unpack, unwatch, watch
        ])
        .build(context)
        .expect("error while running tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<unpack::Unpacked>().clear();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A watch on a fresh folder under the temp folder, and how often it reported.
    fn watched(name: &str) -> (std::path::PathBuf, watch::Watch, Arc<AtomicUsize>) {
        let dir =
            std::env::temp_dir().join(format!("explorer-panes-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let watch = watch::watch(&dir, move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        (dir, watch, count)
    }

    /// Makes a file in each folder and gives the reports time to arrive.
    fn change(folders: &[&std::path::PathBuf]) {
        for folder in folders {
            std::fs::write(folder.join("new.txt"), "x").unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
    }

    #[test]
    fn a_folder_a_pane_watches_stays_open_however_many_others_are_listed() {
        let (listed, watching) = (Listed::default(), Watching::default());
        let (shown, on_shown, _) = watched("stays-open");
        let shown = shown.to_string_lossy().into_owned();
        listed.note(&shown);
        watching.set(1, Some((shown.clone(), on_shown)));
        // The other pane goes through more folders than `Listed` keeps.
        for other in 0..=Listed::KEPT {
            listed.note(&format!("C:\\other-{other}"));
        }

        assert!(!listed.holds(&shown));
        assert!(open_here(&listed, &watching, &shown.to_uppercase()));

        watching.set(1, None);
        assert!(!open_here(&listed, &watching, &shown));
    }

    #[test]
    fn a_panes_watch_replaces_only_its_own() {
        let watching = Watching::default();
        let (left, on_left, left_reports) = watched("replaced-left");
        let (right, on_right, right_reports) = watched("replaced-right");
        watching.set(0, Some((String::new(), on_left)));
        watching.set(1, Some((String::new(), on_right)));

        let (_, on_another, _) = watched("replaced-another");
        watching.set(0, Some((String::new(), on_another)));
        change(&[&left, &right]);

        assert_eq!(left_reports.load(Ordering::SeqCst), 0);
        assert!(right_reports.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn ending_a_panes_watch_leaves_the_other() {
        let watching = Watching::default();
        let (left, on_left, left_reports) = watched("ended-left");
        let (right, on_right, right_reports) = watched("ended-right");
        watching.set(0, Some((String::new(), on_left)));
        watching.set(1, Some((String::new(), on_right)));

        watching.set(1, None);
        change(&[&left, &right]);

        assert!(left_reports.load(Ordering::SeqCst) > 0);
        assert_eq!(right_reports.load(Ordering::SeqCst), 0);
    }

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
    fn a_folder_survives_the_columns_listed_beside_it() {
        let listed = Listed::default();
        listed.note(r"C:\own");
        // The columns view lists every folder above, and the one selected.
        for n in 0..20 {
            listed.note(&format!(r"C:\above{n}"));
        }

        assert!(listed.holds(r"C:\own"));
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
