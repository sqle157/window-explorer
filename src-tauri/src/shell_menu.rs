//! Windows' own menu for files: "Open with", "Properties" and what other
//! programs added to it. Their code runs in this process, so it is loaded only
//! when the menu is asked for.

use crate::{archive, fileops};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::mpsc;
use windows::Win32::Foundation::{E_ABORT, ERROR_CANCELLED, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Ole::{OleFlushClipboard, OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFOEX,
    COPYENGINE_E_USER_CANCELLED, DefSubclassProc, IContextMenu, IContextMenu3, SEE_MASK_NOASYNC,
    SEE_MASK_UNICODE, SHCreateThreadRef, SHSetThreadRef, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, HMENU, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
    QS_ALLINPUT, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, TranslateMessage, WINDOW_EX_STYLE, WM_DRAWITEM, WM_INITMENUPOPUP,
    WM_MEASUREITEM, WM_MENUCHAR, WS_POPUP,
};
use windows::core::{HSTRING, IUnknown, Interface, PCSTR, PCWSTR, w};

/// The highest number a menu was asked for with. The page numbers them: a
/// request and its being called off may arrive here in either order.
static TURN: AtomicU64 = AtomicU64::new(0);

/// Menu `turn` is asked for: those before it are not wanted any more.
pub fn ask(turn: u64) {
    TURN.fetch_max(turn, Ordering::SeqCst);
}

/// Menu `turn` is not wanted any more.
pub fn call_off(turn: u64) {
    ask(turn + 1);
}

/// Whether menu `turn` may still open over `owner`, with the window `front`
/// in front.
fn may_show(turn: u64, owner: HWND, front: HWND) -> bool {
    TURN.load(Ordering::SeqCst) == turn && front == owner
}

/// What a menu for `paths` may act on: all of them, or nothing.
pub fn targets(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let folder = paths.first().and_then(|path| Path::new(path).parent());
    paths
        .iter()
        .map(|path| match fileops::deletable(path) {
            Ok(target) if target.parent() != folder => {
                Err("Windows has a menu only for entries of one folder".into())
            }
            Ok(target) if !archive::inside(target) => Ok(target.to_path_buf()),
            _ => Err(format!("Windows has no menu for this: {path}")),
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(|all| {
            if all.is_empty() {
                Err("Nothing to show a menu for".into())
            } else {
                Ok(all)
            }
        })
}

/// A menu loaded for files. For the thread it was loaded on.
struct Loaded {
    context: IContextMenu,
    menu: HMENU,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: the menu is this one's, and not open any more.
        let _ = unsafe { DestroyMenu(self.menu) };
    }
}

impl Loaded {
    fn new(paths: &[PathBuf]) -> windows::core::Result<Loaded> {
        // SAFETY: plain COM calls on this thread.
        unsafe {
            let context = archive::array(paths)?.BindToHandler(None, &BHID_SFUIObject)?;
            let loaded = Loaded {
                context,
                menu: CreatePopupMenu()?,
            };
            // From 1: no choice is 0.
            loaded
                .context
                .QueryContextMenu(loaded.menu, 0, 1, 0x7fff, CMF_NORMAL)
                .ok()?;
            Ok(loaded)
        }
    }

    /// Opens the menu at `at` on the screen until something is chosen, or
    /// nothing (0). `owner` has the keyboard again then.
    fn choose(&self, owner: HWND, at: POINT) -> windows::core::Result<u32> {
        // SAFETY: the window and what it is told of are this thread's and
        // outlive the menu.
        unsafe {
            // Not made to belong to `owner`: that ties the two threads' input
            // together, and an extension that hangs would hang the app.
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?;
            let context = self.context.cast::<IContextMenu3>().ok();
            if let Some(context) = &context {
                let _ = SetWindowSubclass(window, Some(forward), 0, context as *const _ as usize);
            }
            // Without it the menu would not close on a click elsewhere.
            let _ = SetForegroundWindow(window);
            let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON).0;
            let chosen = TrackPopupMenuEx(self.menu, flags, at.x, at.y, window, None);
            // Before anything is run, which may open a window of its own. Not
            // if the user went to another program.
            if GetForegroundWindow() == window {
                let _ = SetForegroundWindow(owner);
            }
            let _ = DestroyWindow(window);
            Ok(chosen.0 as u32)
        }
    }

    /// Does what the entry `id` is for.
    fn run(&self, id: u32, owner: HWND, at: POINT, folder: &Path) -> windows::core::Result<()> {
        let folder = HSTRING::from(folder.as_os_str());
        // The entry's number in place of a name, as the shell wants it.
        let number = (id - 1) as usize;
        let what = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            // This thread may end right after: nothing is to be left for later.
            fMask: SEE_MASK_UNICODE | SEE_MASK_NOASYNC | CMIC_MASK_PTINVOKE,
            hwnd: owner,
            lpVerb: PCSTR(number as *const u8),
            lpVerbW: PCWSTR(number as *const u16),
            lpDirectoryW: PCWSTR(folder.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: at,
            ..Default::default()
        };
        // SAFETY: `what` is the longer form of what is asked for, says so in
        // its size, and outlives the call with all it points to.
        let done = unsafe { self.context.InvokeCommand(&what as *const _ as *const _) };
        let cancelled = [
            E_ABORT,
            COPYENGINE_E_USER_CANCELLED,
            ERROR_CANCELLED.to_hresult(),
        ];
        match done {
            Err(e) if cancelled.contains(&e.code()) => Ok(()),
            done => done,
        }
    }
}

/// Hands what Windows asks about a menu to who made it: submenus such as
/// "Open with" are filled, and some entries drawn, only as they are shown.
unsafe extern "system" fn forward(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
    _: usize,
    context: usize,
) -> LRESULT {
    // SAFETY: `choose` keeps the menu until the window is gone.
    unsafe {
        if let WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR = message {
            let context = &*(context as *const IContextMenu3);
            let mut answer = LRESULT(0);
            if context
                .HandleMenuMsg2(message, wide, long, Some(&mut answer))
                .is_ok()
            {
                return answer;
            }
        }
        DefSubclassProc(window, message, wide, long)
    }
}

/// Opens Windows' menu for `paths` over the window `owner`, at the point
/// `x`, `y` in it, and does what is chosen there. Returns then, or once it is
/// closed. `Ok(false)`: not shown. Loading takes seconds at times, and the user
/// may have gone to another program, or menu `turn` may have been called off.
pub fn open(
    owner: isize,
    paths: Vec<PathBuf>,
    (x, y): (i32, i32),
    turn: u64,
) -> Result<bool, String> {
    let (tell, told) = mpsc::channel();
    // A thread of its own: the shell needs a single-threaded COM apartment,
    // and the window's thread would be held up.
    std::thread::spawn(move || {
        let owner = HWND(owner as _);
        // SAFETY: plain calls on this thread; `OleInitialize` is undone below,
        // after every COM object is released.
        unsafe {
            if let Err(e) = OleInitialize(None) {
                let _ = tell.send(Err(e.message()));
                return;
            }
            // Who goes on after a choice, as the window of Properties does,
            // holds on to this: it would be gone with the thread.
            let held = AtomicI32::new(0);
            let mut hold: Option<IUnknown> = None;
            if SHCreateThreadRef(held.as_ptr(), &mut hold).is_ok() {
                let _ = SHSetThreadRef(hold.as_ref());
            }
            let done = (|| {
                let loaded = Loaded::new(&paths);
                if !may_show(turn, owner, GetForegroundWindow()) {
                    return Ok(false);
                }
                let loaded = loaded?;
                let mut at = POINT { x, y };
                let _ = ClientToScreen(owner, &mut at);
                let id = loaded.choose(owner, at)?;
                if id != 0 {
                    loaded.run(id, owner, at, paths[0].parent().unwrap_or(&paths[0]))?;
                }
                Ok(true)
            })();
            // What was cut or copied there would be gone with the thread, too.
            let _ = OleFlushClipboard();
            let _ = tell.send(done.map_err(|e: windows::core::Error| e.message()));
            let _ = SHSetThreadRef(None);
            drop(hold);
            // By the count alone, whatever an extension posts: `held` is
            // written to until it is 0. And looked at again without a message.
            let mut message = MSG::default();
            while held.load(Ordering::SeqCst) > 0 {
                MsgWaitForMultipleObjects(None, false, 1000, QS_ALLINPUT);
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            OleUninitialize();
        }
    });
    told.recv()
        .map_err(|_| "Windows' menu stopped unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::sample;
    use std::fs;
    use std::time::{Duration, Instant};
    use windows::Win32::UI::Shell::GCS_VERBW;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID};
    use windows::core::PSTR;

    /// The names programs know the menu's entries by, and their numbers.
    fn verbs(loaded: &Loaded) -> Vec<(String, u32)> {
        // SAFETY: plain calls; the name written is at most as long as `name`.
        unsafe {
            (0..GetMenuItemCount(Some(loaded.menu)))
                .map(|at| GetMenuItemID(loaded.menu, at))
                .filter(|id| (1..0x7fff).contains(id))
                .filter_map(|id| {
                    let mut name = [0u16; 200];
                    let to = PSTR(name.as_mut_ptr() as *mut u8);
                    let asked =
                        loaded
                            .context
                            .GetCommandString(id as usize - 1, GCS_VERBW, None, to, 199);
                    asked.ok()?;
                    let end = name.iter().position(|c| *c == 0)?;
                    Some((String::from_utf16_lossy(&name[..end]), id))
                })
                .collect()
        }
    }

    #[test]
    fn windows_menu_for_a_file_has_its_properties() {
        let file = sample("menu-one", "a.zip").with_file_name("a b.txt");
        fs::write(&file, "x").unwrap();

        let found =
            archive::on_shell(&file, |file| Ok(verbs(&Loaded::new(&[file.into()])?))).unwrap();

        for verb in ["properties", "copyaspath"] {
            assert!(
                found.iter().any(|(name, _)| name == verb),
                "{verb}: {found:?}"
            );
        }
    }

    #[test]
    fn what_is_chosen_is_done_for_all_files() {
        let dir = sample("menu-all", "a.zip").with_file_name("in");
        fs::create_dir_all(&dir).unwrap();
        let files = ["one.txt", "ảnh.txt"].map(|name| dir.join(name));
        files.iter().for_each(|file| fs::write(file, "x").unwrap());

        archive::on_shell(&dir, move |dir| {
            let loaded = Loaded::new(&files)?;
            let link = verbs(&loaded)
                .into_iter()
                .find(|(name, _)| name == "link")
                .unwrap();
            loaded.run(link.1, HWND::default(), POINT::default(), dir)
        })
        .unwrap();

        let start = Instant::now();
        while fs::read_dir(&dir).unwrap().count() < 4 {
            assert!(start.elapsed() < Duration::from_secs(10), "no shortcuts");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn windows_menu_is_only_for_files_that_are_there_in_one_folder() {
        let zip = sample("menu-refused", "a.zip");
        let dir = zip.parent().unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub").join("x.txt"), "").unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();

        assert_eq!(
            targets(&[path("a.zip"), path("sub")]),
            Ok(vec![zip.clone(), dir.join("sub")])
        );
        for refused in [
            path(r"a.zip\b.txt"),
            path("gone.txt"),
            path(r"sub\.."),
            r"C:\".into(),
            "a.txt".into(),
        ] {
            let said = targets(&[refused.clone()]).unwrap_err();
            assert_eq!(said, format!("Windows has no menu for this: {refused}"));
            assert!(targets(&[path("a.zip"), refused]).is_err());
        }
        assert!(
            targets(&[path("a.zip"), path(r"sub\x.txt")])
                .unwrap_err()
                .contains("one folder")
        );
        assert!(targets(&[]).is_err());
    }

    #[test]
    fn a_menu_still_loading_is_not_wanted_once_another_is_or_it_is_called_off() {
        let (ours, other) = (HWND(1 as _), HWND(2 as _));
        ask(5);
        assert!(may_show(5, ours, ours));
        // The user went to another program.
        assert!(!may_show(5, ours, other));
        ask(6);
        assert!(!may_show(5, ours, ours));
        assert!(may_show(6, ours, ours));
        call_off(6);
        assert!(!may_show(6, ours, ours));
        // Called off before it was even asked for, and told so late.
        call_off(7);
        ask(7);
        assert!(!may_show(7, ours, ours));
        ask(8);
        call_off(6);
        assert!(may_show(8, ours, ours));
    }
}
