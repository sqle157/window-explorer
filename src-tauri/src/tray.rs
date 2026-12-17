//! The icon in the notification area: the app's window goes there when it is
//! closed, and comes back by a click on the icon.

use crate::{finder, win_e};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Webview, Wry};

const ICON: &str = "tray";
const SEARCH: &str = "search";
const WIN_E: &str = "win-e";
const QUIT: &str = "quit";

/// Puts the icon in the notification area: a click shows the window, the menu
/// opens the search box, switches Win+E and ends the app. `ours`: Alt+Space
/// opens the box too.
pub fn add(app: &AppHandle, ours: bool) -> tauri::Result<()> {
    let there = app.get_webview_window(finder::BOX).is_some();
    let search = match (there, ours) {
        (false, _) => "Search (not available)",
        (true, true) => "Search (Alt+Space)",
        (true, false) => "Search (Alt+Space is taken by another program)",
    };
    let check = CheckMenuItem::with_id(
        app,
        WIN_E,
        "Win+E opens this app",
        true,
        false,
        None::<&str>,
    )?;
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, SEARCH, search, there, None::<&str>)?,
            &check,
            &MenuItem::with_id(app, QUIT, "Quit", true, None::<&str>)?,
        ],
    )?;
    // Without a picture it could not be seen, and is no way back.
    let picture = app
        .default_window_icon()
        .ok_or_else(|| tauri::Error::AssetNotFound("icon".into()))?;
    // There while Win+E is to open this app.
    let choice = app.path().app_config_dir()?.join("win-e");
    let wanted = win_e::wanted(&choice);
    let switch = check.clone();
    TrayIconBuilder::with_id(ICON)
        .icon(picture.clone())
        .tooltip("Explorer")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| {
            if event.id() == SEARCH {
                finder::toggle(app);
            } else if event.id() == WIN_E {
                let on = !win_e::is_on();
                take_win_e(app, on, &switch);
                // What came of it, not what was asked: the menu could not
                // undo a choice that never works.
                if let Err(e) = win_e::want(&choice, win_e::is_on()) {
                    eprintln!("Win+E is not remembered: {e}");
                }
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
    // Only now: without the icon it could not be switched off.
    take_win_e(app, wanted, &check);
    Ok(())
}

/// Switches Win+E on or off. The check mark shows what came of it.
fn take_win_e(app: &AppHandle, on: bool, check: &CheckMenuItem<Wry>) {
    let to = app.clone();
    if !on {
        win_e::off();
    } else if !win_e::on(move || {
        let app = to.clone();
        let _ = to.run_on_main_thread(move || show(&app));
    }) {
        eprintln!("Win+E could not be taken");
    }
    let _ = check.set_checked(win_e::is_on());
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
