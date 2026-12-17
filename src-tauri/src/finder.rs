//! The search box over any program: its window, the key that opens it, and the
//! order its hits come in.

use crate::listing::Entry;
use std::path::Path;
use tauri::{AppHandle, Manager, PhysicalPosition, Webview, WebviewUrl, WebviewWindowBuilder};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

/// The box's window, by its label.
pub const BOX: &str = "box";

/// How many hits the box shows.
const SHOWN: usize = 50;

/// The size of its window, before the screen's scale.
const SIZE: (f64, f64) = (640.0, 420.0);

/// The hits for `query`, best names first: the name itself, with or without
/// its ending, then names that start with it, then the rest as they came.
// shortcut: only among the hits the index gave, its first few hundred. For a
// word in more names than that, the order belongs in the indexer.
pub fn ranked(mut hits: Vec<Entry>, query: &str) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    hits.sort_by_cached_key(|hit| {
        let name = hit.name.to_lowercase();
        let stem = Path::new(&name).file_stem().and_then(|stem| stem.to_str());
        if name == query || stem == Some(query.as_str()) {
            0
        } else if name.starts_with(&query) {
            1
        } else {
            2
        }
    });
    hits.truncate(SHOWN);
    hits
}

/// Calls `pressed` each time the key is pressed, in whatever program. False if
/// another program has that key.
pub fn hotkey(modifiers: u32, key: u16, pressed: impl Fn() + Send + 'static) -> bool {
    let (tell, told) = std::sync::mpsc::channel();
    // A thread of its own: Windows sends the key to the one that asked for it.
    std::thread::spawn(move || {
        // SAFETY: no window is named, so the key comes as a message to this
        // thread, which takes it from here into a message of its own.
        unsafe {
            let ours = RegisterHotKey(
                std::ptr::null_mut(),
                1,
                modifiers | MOD_NOREPEAT,
                key.into(),
            );
            let _ = tell.send(ours != 0);
            if ours == 0 {
                return;
            }
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                if message.message == WM_HOTKEY {
                    pressed();
                }
            }
        }
    });
    told.recv().unwrap_or(false)
}

/// Makes the box, out of sight. Not at its first use: made then, it lost the
/// keyboard again at once.
pub fn make(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, BOX, WebviewUrl::App("index.html?box".into()))
        .title("Search")
        .inner_size(SIZE.0, SIZE.1)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        // `drop` has one of ours.
        .disable_drag_drop_handler()
        // The keyboard is the main window's, which is opening.
        .focused(false)
        .build()?;
    Ok(())
}

/// Opens the box with the keyboard in it, on the screen the mouse is on; or
/// closes it if it is open.
pub fn toggle(app: &AppHandle) {
    let Some(window) = app.get_webview_window(BOX) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        return hide(app);
    }
    let screen = app
        .cursor_position()
        .and_then(|mouse| app.monitor_from_point(mouse.x, mouse.y));
    if let Ok(Some(screen)) = screen {
        let (at, whole) = (screen.position(), screen.size());
        // As wide as it will be there: it takes on that screen's scale.
        let width = (SIZE.0 * screen.scale_factor()) as i32;
        let _ = window.set_position(PhysicalPosition::new(
            at.x + (whole.width as i32 - width) / 2,
            at.y + whole.height as i32 / 5,
        ));
    }
    let _ = AsRef::<Webview>::as_ref(&window).show();
    let _ = window.show();
    let _ = window.set_focus();
}

/// Closes the box. The keyboard goes back to the program that had it.
pub fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(BOX) {
        let _ = window.hide();
        // The page as well, which is how it knows to start empty next time.
        let _ = AsRef::<Webview>::as_ref(&window).hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_F24,
    };

    fn hit(name: &str) -> Entry {
        Entry {
            name: name.into(),
            path: format!("C:\\x\\{name}"),
            is_dir: false,
            size: 0,
            modified_ms: 0,
            hidden: false,
            online: false,
            packed: false,
        }
    }

    fn names(hits: Vec<Entry>, query: &str) -> Vec<String> {
        ranked(hits, query)
            .into_iter()
            .map(|hit| hit.name)
            .collect()
    }

    #[test]
    fn the_name_itself_comes_first_then_names_that_start_with_it() {
        let hits = [
            "my report.txt",
            "Reports.txt",
            "old report",
            "REPORT.docx",
            "report",
            "reporter",
        ];

        assert_eq!(
            names(hits.map(hit).into(), " report "),
            [
                "REPORT.docx",
                "report",
                "Reports.txt",
                "reporter",
                "my report.txt",
                "old report"
            ]
        );
    }

    #[test]
    fn the_best_names_are_kept_where_there_are_too_many() {
        let mut hits: Vec<Entry> = (0..80).map(|n| hit(&format!("a report {n}"))).collect();
        hits.push(hit("report"));

        let shown = names(hits, "report");

        assert_eq!(shown.len(), 50);
        assert_eq!(shown[0], "report");
        assert_eq!(shown[49], "a report 48");
    }

    #[test]
    fn a_key_that_is_taken_is_said_to_be() {
        let all = MOD_ALT | MOD_CONTROL | MOD_SHIFT;

        assert!(hotkey(all, VK_F24, || {}));
        assert!(!hotkey(all, VK_F24, || {}));
    }
}
