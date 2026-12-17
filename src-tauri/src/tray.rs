//! The icon in the notification area: the app's window goes there when it is
//! closed, and comes back by a click on the icon.

use crate::finder;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Webview};

const ICON: &str = "tray";
const SEARCH: &str = "search";
const QUIT: &str = "quit";

/// Puts the icon in the notification area: a click shows the window, the menu
/// opens the search box and ends the app. `ours`: Alt+Space opens the box too.
pub fn add(app: &AppHandle, ours: bool) -> tauri::Result<()> {
    let there = app.get_webview_window(finder::BOX).is_some();
    let search = match (there, ours) {
        (false, _) => "Search (not available)",
        (true, true) => "Search (Alt+Space)",
        (true, false) => "Search (Alt+Space is taken by another program)",
    };
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, SEARCH, search, there, None::<&str>)?,
            &MenuItem::with_id(app, QUIT, "Quit", true, None::<&str>)?,
        ],
    )?;
    // Without a picture it could not be seen, and is no way back.
    let picture = app
        .default_window_icon()
        .ok_or_else(|| tauri::Error::AssetNotFound("icon".into()))?;
    TrayIconBuilder::with_id(ICON)
        .icon(picture.clone())
        .tooltip("Explorer")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id() == SEARCH {
                finder::toggle(app);
            } else if event.id() == QUIT {
                app.exit(0);
            }
        })
        .on_tray_icon_event(|icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(icon.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Brings the window forward as it was, from wherever it is.
pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = AsRef::<Webview>::as_ref(&window).show();
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Hides the window, with all that is open in it. Returns false, with nothing
/// done, if there is no icon to bring it back by.
pub fn hide(app: &AppHandle) -> bool {
    let (Some(_), Some(window)) = (app.tray_by_id(ICON), app.get_webview_window("main")) else {
        return false;
    };
    let _ = window.hide();
    // The page as well: it is not told that its window is hidden, and what
    // plays in it would go on.
    let _ = AsRef::<Webview>::as_ref(&window).hide();
    true
}
