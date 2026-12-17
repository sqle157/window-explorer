//! Win+E brings up this app, while that is switched on: a keyboard hook takes
//! the key before Windows sees it. Windows does not give it to `RegisterHotKey`,
//! and Windows 11 26300 ignores the registry entry that used to stand for it.

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::{fs, io, ptr};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What becomes of a press or release of E.
#[derive(Debug, PartialEq)]
enum Act {
    /// It goes on to the program in front.
    Pass,
    /// It is ours, and nobody else sees it.
    Swallow,
    /// The same, and it is the press that counts.
    Take,
}

/// Follows the E key: whose it was as it went down, it is until it is up.
#[derive(Default)]
struct Keys {
    /// While E is held: whether it is ours.
    held: Option<bool>,
}

impl Keys {
    /// E went down or up, with Win held or not, and Shift, Ctrl or Alt held or not.
    fn e(&mut self, down: bool, win: bool, others: bool) -> Act {
        let before = self.held;
        let ours = before.unwrap_or(down && win && !others);
        self.held = down.then_some(ours);
        match (ours, before) {
            (false, _) => Act::Pass,
            (true, None) => Act::Take,
            (true, Some(_)) => Act::Swallow,
        }
    }
}

/// The hook's thread, with the number Windows knows it by.
static HOOK: Mutex<Option<(u32, JoinHandle<()>)>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<(u32, JoinHandle<()>)>> {
    HOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the hook works with. Windows calls it on the thread that set it.
struct Hooked {
    keys: Keys,
    pressed: Box<dyn Fn()>,
}

thread_local! {
    static HOOKED: RefCell<Option<Hooked>> = const { RefCell::new(None) };
}

/// Starts calling `pressed` for each Win+E, in whatever program. False if
/// Windows does not let it.
// shortcut: Windows drops a hook that answers too slowly, and does not tell.
// Off and on again sets it anew; do that by itself if it turns out to happen.
pub fn on(pressed: impl Fn() + Send + 'static) -> bool {
    off();
    let (tell, told) = mpsc::channel();
    // A thread of its own: every key typed waits for it, and must not wait for
    // the window.
    let thread = std::thread::spawn(move || {
        HOOKED.set(Some(Hooked {
            keys: Keys::default(),
            pressed: Box::new(pressed),
        }));
        // SAFETY: `hook` has the signature Windows asks for and is there as
        // long as the program; `message` is filled before it is read.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            // Makes the thread's queue, for the message that ends it.
            PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let set = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), ptr::null_mut(), 0);
            let _ = tell.send((!set.is_null()).then(|| GetCurrentThreadId()));
            if set.is_null() {
                return;
            }
            while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {}
            UnhookWindowsHookEx(set);
        }
    });
    let Ok(Some(id)) = told.recv() else {
        return false;
    };
    *running() = Some((id, thread));
    true
}

/// Ends it: Win+E is Windows' own again.
pub fn off() {
    if let Some((id, thread)) = running().take() {
        // SAFETY: the thread has its queue, and runs until this message.
        unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
        let _ = thread.join();
    }
}

pub fn is_on() -> bool {
    running().is_some()
}

/// Sees every key before any program does. Only E is looked at, and the keys
/// held with it; nothing is kept but whether that E is ours.
unsafe extern "system" fn hook(code: i32, what: usize, data: isize) -> isize {
    // SAFETY: with this code, `data` is the key's description, for this call.
    let e = code == HC_ACTION as i32
        && unsafe { (*(data as *const KBDLLHOOKSTRUCT)).vkCode } == u32::from(VK_E);
    if e {
        // SAFETY: takes a key's number only.
        let held = |key: u16| unsafe { GetAsyncKeyState(key.into()) } < 0;
        let down = matches!(what as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let win = held(VK_LWIN) || held(VK_RWIN);
        let others = held(VK_SHIFT) || held(VK_CONTROL) || held(VK_MENU);
        let act = HOOKED.with_borrow_mut(|hooked| match hooked {
            Some(hooked) => hooked.keys.e(down, win, others),
            None => Act::Pass,
        });
        if act == Act::Take {
            mask_win();
            HOOKED.with_borrow(|hooked| hooked.iter().for_each(|hooked| (hooked.pressed)()));
        }
        if act != Act::Pass {
            return 1;
        }
    }
    // SAFETY: hands on what came in.
    unsafe { CallNextHookEx(ptr::null_mut(), code, what, data) }
}

/// Presses a key that means nothing. Without the E, Windows would see Win
/// pressed alone and open the Start menu.
fn mask_win() {
    const NOTHING: u16 = 0xE8;
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: NOTHING,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let keys = [key(0), key(KEYEVENTF_KEYUP)];
    // SAFETY: the number and size of what `keys` holds.
    unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) };
}

/// Whether it was on last time: `file` is there.
pub fn wanted(file: &Path) -> bool {
    file.exists()
}

/// Keeps the choice for the next start.
pub fn want(file: &Path, on: bool) -> io::Result<()> {
    if on {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        return fs::write(file, "");
    }
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: bool = true;
    const UP: bool = false;

    #[test]
    fn win_e_is_taken_once_however_long_it_is_held() {
        let mut keys = Keys::default();

        assert_eq!(keys.e(DOWN, true, false), Act::Take);
        assert_eq!(keys.e(DOWN, true, false), Act::Swallow);
        assert_eq!(keys.e(UP, true, false), Act::Swallow);
        assert_eq!(keys.e(DOWN, true, false), Act::Take);
    }

    #[test]
    fn e_alone_or_with_more_keys_is_left_alone() {
        let mut keys = Keys::default();

        for (win, others) in [(false, false), (false, true), (true, true)] {
            assert_eq!(keys.e(DOWN, win, others), Act::Pass);
            assert_eq!(keys.e(UP, win, others), Act::Pass);
        }
        // Win pressed while E is held: E went down for the program in front,
        // which would think it held for ever without its release.
        assert_eq!(keys.e(DOWN, false, false), Act::Pass);
        assert_eq!(keys.e(DOWN, true, false), Act::Pass);
        assert_eq!(keys.e(UP, true, false), Act::Pass);
        assert_eq!(keys.e(DOWN, true, false), Act::Take);
    }

    #[test]
    fn e_let_go_after_win_is_still_ours_and_the_next_one_is_not() {
        let mut keys = Keys::default();
        keys.e(DOWN, true, false);

        assert_eq!(keys.e(DOWN, false, false), Act::Swallow);
        assert_eq!(keys.e(UP, false, false), Act::Swallow);
        assert_eq!(keys.e(DOWN, false, false), Act::Pass);
        assert_eq!(keys.e(UP, false, false), Act::Pass);
    }

    #[test]
    fn the_choice_is_kept_and_off_leaves_no_file() {
        let dir = std::env::temp_dir().join(format!("explorer-win-e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("not-yet").join("win-e");
        assert!(!wanted(&file));

        want(&file, false).unwrap();
        want(&file, true).unwrap();
        assert!(wanted(&file));

        want(&file, false).unwrap();
        assert!(!wanted(&file));
        assert!(!file.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn switched_off_nothing_of_the_hook_is_left_and_it_goes_on_again() {
        // `pressed` lives as long as the hook's thread does.
        let held = std::sync::Arc::new(());
        for _ in 0..2 {
            let with = held.clone();
            assert!(on(move || _ = &with));
            assert!(is_on());

            off();

            assert!(!is_on());
            assert_eq!(std::sync::Arc::strong_count(&held), 1);
        }
    }
}
