//! Files dragged out of the window, into another program or the other pane.

use crate::archive;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, S_OK,
};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropSource, IDropSource_Impl,
    OleInitialize, OleUninitialize,
};
use windows::Win32::System::SystemServices::{
    MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS,
};
use windows::Win32::UI::Shell::SHDoDragDrop;
use windows::core::{BOOL, HRESULT};
use windows_core::implement;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOUSEEVENTF_MOVE, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON, mouse_event,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowThreadProcessId, SM_SWAPBUTTON,
};

/// What may be done with `paths`: what is in an archive can only be copied.
fn allowed(paths: &[PathBuf]) -> DROPEFFECT {
    if paths.iter().any(|path| archive::inside(path)) {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK
    }
}

/// Whether a drag goes on, with `keys` held.
fn next(escape: bool, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
    if escape || keys.0 & (MK_RBUTTON | MK_MBUTTON).0 != 0 {
        DRAGDROP_S_CANCEL
    } else if keys.0 & MK_LBUTTON.0 == 0 {
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}

/// Whether a button is down in the press `begun` saw, by its state now.
fn same_press(state: i16) -> bool {
    state < 0 && state & 1 == 0
}

/// The left button's state: negative when down, and odd when it was pressed
/// since this was last called.
fn button() -> i16 {
    // SAFETY: plain calls.
    unsafe {
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        GetAsyncKeyState(if swapped { VK_RBUTTON } else { VK_LBUTTON }.into())
    }
}

/// Whether the press that asked for a drag is still held. To be called
/// before anything that takes time: `out` then knows that press from another.
pub fn begun() -> bool {
    button() < 0
}

/// What Windows asks while the drag goes on.
#[implement(IDropSource)]
struct Source {
    /// Whether Escape is down, or was pressed since this was last called.
    escape: fn() -> bool,
}

fn escape() -> bool {
    // SAFETY: a plain call.
    unsafe { GetAsyncKeyState(VK_ESCAPE.into()) != 0 }
}

#[allow(non_snake_case)]
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        // The key press goes to WebView2, whose window has the keyboard, and
        // Windows does not hear of it here.
        next(escape.as_bool() || (self.escape)(), keys)
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Drags `paths` from the window `owner` until they are dropped or the drag
/// is called off, if the press `begun` saw is still held. Who takes the files copies or
/// moves them; nothing is ever deleted here, whatever the answer.
pub fn out(owner: isize, paths: Vec<PathBuf>) -> Result<(), String> {
    // A thread of its own: the window's would be held up by the drag.
    let worker = std::thread::spawn(move || {
        // SAFETY: plain calls on this thread; `OleInitialize` and the input
        // attached are undone below, after every COM object is released.
        unsafe {
            OleInitialize(None).map_err(|e| e.message())?;
            // The mouse was pressed in the window: without this the drag
            // would not hear of it.
            let (here, window) = (
                GetCurrentThreadId(),
                GetWindowThreadProcessId(owner as _, std::ptr::null_mut()),
            );
            let attached = AttachThreadInput(here, window, 1) != 0;
            let done = drag(owner, &paths);
            if attached {
                AttachThreadInput(here, window, 0);
            }
            OleUninitialize();
            done.map_err(|e| e.message())
        }
    });
    worker
        .join()
        .map_err(|_| "The drag stopped unexpectedly".to_string())?
}

fn drag(owner: isize, paths: &[PathBuf]) -> windows::core::Result<()> {
    let data = archive::data(paths)?;
    // SAFETY: plain calls; the objects outlive them.
    unsafe {
        // Let go by now, and maybe pressed on something else: many files
        // take a second to get here.
        if !same_press(button()) {
            return Ok(());
        }
        // Forgets an Escape pressed before.
        escape();
        let source: IDropSource = Source { escape }.into();
        // Windows looks at the button only when the mouse moves. Let go just
        // as the drag begins, it would hang until then, and drop wherever the
        // mouse had got to: so the mouse is moved, by nothing, for a second.
        std::thread::spawn(|| {
            for _ in 0..100 {
                mouse_event(MOUSEEVENTF_MOVE, 0, 0, 0, 0);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        SHDoDragDrop(Some(HWND(owner as _)), &data, &source, allowed(paths)).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{archive::tests::sample, drop};
    use std::fs;

    /// What a program that is given `paths` finds in them.
    fn received(paths: &[PathBuf]) -> Vec<String> {
        let all = paths.to_vec();
        archive::on_shell(&paths[0], move |_| drop::paths(&archive::data(&all)?)).unwrap()
    }

    #[test]
    fn a_program_receives_all_that_is_dragged_to_it() {
        let zip = sample("drag-out", "a.zip");
        let dir = zip.parent().unwrap();
        fs::create_dir_all(dir.join("one")).unwrap();
        fs::create_dir_all(dir.join("ảnh")).unwrap();
        fs::write(dir.join("one").join("a b.txt"), "").unwrap();
        // From two folders, as search hits are.
        let paths = [dir.join("one").join("a b.txt"), dir.join("ảnh"), zip];

        let names: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
        assert_eq!(received(&paths), names);
    }

    #[test]
    fn what_is_in_an_archive_can_be_dragged_out_to_be_copied() {
        let zip = sample("drag-packed", "a.zip");
        let entry = archive::list(&zip).unwrap().remove(0);
        let packed = PathBuf::from(&entry.path);

        assert_eq!(received(&[packed.clone()]), [entry.path]);
        assert_eq!(allowed(&[packed.clone()]), DROPEFFECT_COPY);
        assert_eq!(allowed(&[zip.clone(), packed]), DROPEFFECT_COPY);
        assert_eq!(
            allowed(&[zip]),
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK
        );
    }

    #[test]
    fn escape_calls_the_drag_off_though_windows_did_not_hear_of_it() {
        let asked = |escape: fn() -> bool| {
            let source: IDropSource = Source { escape }.into();
            // SAFETY: a plain call on an object of this thread.
            unsafe { source.QueryContinueDrag(false, MK_LBUTTON) }
        };
        assert_eq!(asked(|| true), DRAGDROP_S_CANCEL);
        assert_eq!(asked(|| false), S_OK);
    }

    #[test]
    fn another_press_does_not_go_on_with_the_drag_of_the_first() {
        assert!(same_press(i16::MIN));
        assert!(!same_press(0));
        // Down, and pressed since it was last asked.
        assert!(!same_press(i16::MIN | 1));
    }

    #[test]
    fn a_drag_goes_on_until_the_button_is_let_go_or_it_is_called_off() {
        assert_eq!(next(false, MK_LBUTTON), S_OK);
        assert_eq!(next(false, MODIFIERKEYS_FLAGS(0)), DRAGDROP_S_DROP);
        assert_eq!(next(true, MK_LBUTTON), DRAGDROP_S_CANCEL);
        // Escape and the button at once: called off.
        assert_eq!(next(true, MODIFIERKEYS_FLAGS(0)), DRAGDROP_S_CANCEL);
        for other in [MK_RBUTTON, MK_MBUTTON] {
            assert_eq!(next(false, MK_LBUTTON | other), DRAGDROP_S_CANCEL);
            assert_eq!(next(false, other), DRAGDROP_S_CANCEL);
        }
    }
}
