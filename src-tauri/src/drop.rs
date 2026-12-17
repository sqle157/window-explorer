//! Files dragged onto a window from anywhere, dropped into a folder it shows.
//! In place of Tauri's own handler, which offers a copy whatever is held down
//! and tells the program dragged from that its files were moved: one that
//! believes it may delete them.

use crate::{archive, fileops};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use tauri::{Emitter, Manager};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, IDropTarget, IDropTarget_Impl, RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows_core::{Ref, implement};
use windows_sys::Win32::UI::WindowsAndMessaging::EnumChildWindows;

// What a drop does, as Windows counts it (`DROPEFFECT`).
const NOTHING: u32 = 0;
const COPY: u32 = 1;
const MOVE: u32 = 2;
// What is held down (`MK_…`).
const RIGHT_BUTTON: u32 = 2;
const SHIFT: u32 = 4;
const CTRL: u32 = 8;
const ALT: u32 = 32;

/// Files let go over the window, and how: the keys held and what the program
/// they come from allows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dropped {
    paths: Vec<String>,
    keys: u32,
    allowed: u32,
    /// They are in an archive.
    packed: bool,
}

impl Dropped {
    /// Asks the disk about the archive: once, not each time the mouse moves.
    fn new(paths: Vec<String>, keys: u32, allowed: u32) -> Dropped {
        // One drag is of files from one place.
        let packed = paths.first().is_some_and(|path| archive::inside(Path::new(path)));
        Dropped { paths, keys, allowed, packed }
    }

    /// Whether these go into `dest` as a move; none if they cannot go there.
    /// As in Explorer: moved on one drive, copied to another, unless Ctrl
    /// (copy) or Shift (move) says otherwise.
    fn moving(&self, dest: &str) -> Option<bool> {
        // Windows names ignore capitals.
        let lower = |path: &str| PathBuf::from(path.to_lowercase());
        let dest = lower(dest);
        // A folder cannot go into itself.
        if self.paths.iter().any(|path| dest.starts_with(lower(path))) {
            return None;
        }
        let first = self.paths.first()?;
        let drive = |path: &Path| match path.components().next() {
            Some(Component::Prefix(prefix)) => Some(prefix.as_os_str().to_owned()),
            _ => None,
        };
        let wanted = match self.keys {
            // A shortcut, in Explorer: not offered here.
            keys if keys & ALT != 0 || keys & (CTRL | SHIFT) == CTRL | SHIFT => return None,
            _ if self.packed => COPY,
            keys if keys & CTRL != 0 => COPY,
            keys if keys & SHIFT != 0 => MOVE,
            _ if drive(&lower(first)) == drive(&dest) => MOVE,
            _ => COPY,
        };
        match wanted & self.allowed {
            MOVE => Some(true),
            COPY => Some(false),
            // A move that is not allowed is a copy, never the other way round.
            _ => (wanted == MOVE && self.allowed & COPY != 0).then_some(false),
        }
    }

    /// What to copy into `dest`, or to move there if the flag is set. None:
    /// nothing to do. `open` is as for `target`, which is asked once more.
    pub fn work(
        &self,
        dest: &str,
        open: impl Fn(&str) -> bool,
    ) -> Result<Option<(Vec<PathBuf>, bool)>, String> {
        target(dest, open)?;
        match self.moving(dest) {
            Some(moving) => Ok(Some((fileops::sources(&self.paths, moving)?, moving))),
            None => Ok(None),
        }
    }
}

/// The drag over the window, if there is one, and the files dropped last.
#[derive(Default)]
pub struct Drags(Mutex<Drag>);

#[derive(Default)]
struct Drag {
    over: Dropped,
    /// The folder under the mouse, once the page has named it.
    dest: Option<String>,
    /// How many drops there were, which is the number of the last one.
    count: u32,
    /// Its files and the folder they were dropped into, until they are taken.
    dropped: Option<(String, Dropped)>,
}

impl Drags {
    /// A drag comes in. Whether there is anything in it for us.
    fn enter(&self, paths: Vec<String>, keys: u32, allowed: u32) -> bool {
        // With the right button Explorer asks what to do: not offered here.
        let ours = !paths.is_empty() && keys & RIGHT_BUTTON == 0;
        let over = if ours { Dropped::new(paths, keys, allowed) } else { Dropped::default() };
        let mut drag = self.0.lock().unwrap();
        drag.dest = None;
        drag.over = over;
        ours
    }

    /// Whether the drag over the window is one `enter` took.
    fn carries(&self) -> bool {
        !self.0.lock().unwrap().over.paths.is_empty()
    }

    /// The page names the folder under the mouse, if there is one. `open` is
    /// as for `target`; a folder that does not fit is none.
    pub fn aim(&self, dest: Option<String>, open: impl Fn(&str) -> bool) -> Result<(), String> {
        let fits = dest.as_ref().map_or(Ok(()), |dest| target(dest, open));
        self.set(dest.filter(|_| fits.is_ok()));
        fits
    }

    fn set(&self, dest: Option<String>) {
        self.0.lock().unwrap().dest = dest;
    }

    /// What letting go now would do.
    fn over(&self, keys: u32) -> u32 {
        let mut drag = self.0.lock().unwrap();
        drag.over.keys = keys;
        match drag.dest.as_ref().and_then(|dest| drag.over.moving(dest)) {
            Some(true) => MOVE,
            Some(false) => COPY,
            None => NOTHING,
        }
    }

    /// The files are let go. What to tell the program they come from, and
    /// the number of this drop, if they were taken. Never that they were moved, even if they will be: we
    /// do that, and it has nothing left to delete.
    fn release(&self, keys: u32) -> Option<(u32, u32)> {
        let does = self.over(keys);
        let mut drag = self.0.lock().unwrap();
        let dest = drag.dest.take();
        let over = std::mem::take(&mut drag.over);
        if does == NOTHING {
            return None;
        }
        drag.dropped = dest.map(|dest| (dest, over));
        drag.count += 1;
        Some((if does == COPY { COPY } else { NOTHING }, drag.count))
    }

    /// The files of drop `number` and the folder they go into, once, and
    /// only while there was no other drop since.
    pub fn take(&self, number: u32) -> Option<(String, Dropped)> {
        let mut drag = self.0.lock().unwrap();
        if drag.count == number { drag.dropped.take() } else { None }
    }
}

/// Whether files may be dropped into `dest`, and if not, why. `open` tells
/// whether the app shows a folder.
pub fn target(dest: &str, open: impl Fn(&str) -> bool) -> Result<(), String> {
    if archive::holding(Path::new(dest)).is_some() {
        return Err(format!("An archive is read only: nothing can be put into {dest}"));
    }
    let folder = fileops::ordinary(dest)
        .filter(|folder| {
            open(dest) || folder.parent().is_some_and(|parent| open(&parent.to_string_lossy()))
        })
        .ok_or_else(|| format!("Not a folder that is open here, or in one: {dest}"))?;
    if !folder.is_dir() {
        return Err(format!("Not a folder that can be dropped into: {dest}"));
    }
    Ok(())
}

/// Where the mouse is in the window, in the screen's pixels, and for a drop
/// its number.
#[derive(Clone, serde::Serialize)]
struct At {
    x: i32,
    y: i32,
    number: u32,
}

/// What Windows tells about drags over one window.
#[implement(IDropTarget)]
struct Target {
    window: tauri::WebviewWindow,
    /// Whether files can be dropped here at all.
    takes: bool,
}

impl Target_Impl {
    /// Tells the page, which knows what is at `point`.
    fn tell(&self, event: &str, point: &POINTL, number: u32) {
        let mut at = POINT { x: point.x, y: point.y };
        if let Ok(window) = self.window.hwnd() {
            // SAFETY: a plain call on a window of this process.
            let _ = unsafe { ScreenToClient(HWND(window.0 as _), &mut at) };
        }
        let _ = self.window.emit_to(self.window.label(), event, At { x: at.x, y: at.y, number });
    }
}

// All of these are called by Windows on the window's own thread, with
// pointers that are good for the call.
#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let paths = match data.as_ref() {
            Some(data) if self.takes => paths(data).unwrap_or_default(),
            _ => Vec::new(),
        };
        // SAFETY: see above.
        let allowed = unsafe { std::mem::replace(&mut *effect, DROPEFFECT(NOTHING)) };
        if self.window.state::<Drags>().enter(paths, keys.0, allowed.0) {
            self.tell("drag-over", point, 0);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let drags = self.window.state::<Drags>();
        // SAFETY: see above.
        unsafe { *effect = DROPEFFECT(drags.over(keys.0)) };
        // Also while the mouse rests: the list under it may have changed.
        if drags.carries() {
            self.tell("drag-over", point, 0);
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.window.state::<Drags>().enter(Vec::new(), 0, 0);
        self.tell("drag-leave", &POINTL::default(), 0);
        Ok(())
    }

    fn Drop(
        &self,
        _: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // shortcut: the files are fetched after this has returned, so a
        // program that removes them then (temporary ones) is too quick;
        // copying before returning, with the window kept alive meanwhile,
        // once such a program is in use.
        let told = self.window.state::<Drags>().release(keys.0);
        // SAFETY: see above.
        unsafe { *effect = DROPEFFECT(told.map_or(NOTHING, |(told, _)| told)) };
        match told {
            Some((_, number)) => self.tell("drag-drop", point, number),
            None => self.tell("drag-leave", point, 0),
        }
        Ok(())
    }
}

/// The paths of the files in `data`. Things that are not files have names
/// here too, which `fileops` refuses.
pub(crate) fn paths(data: &IDataObject) -> windows::core::Result<Vec<String>> {
    // SAFETY: plain COM calls; each name is freed once, after it was copied.
    unsafe {
        let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(data)?;
        (0..items.GetCount()?)
            .map(|at| {
                let name = items.GetItemAt(at)?.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
                let path = name.to_string();
                CoTaskMemFree(Some(name.0 as _));
                Ok(path?)
            })
            .collect()
    }
}

/// Takes the drags over `window`, or refuses them all unless it `takes` files.
/// On the window's own thread, once it has its page: the page's windows are
/// the ones Windows asks.
pub fn register(window: &tauri::WebviewWindow, takes: bool) {
    unsafe extern "system" fn note(child: windows_sys::Win32::Foundation::HWND, list: isize) -> i32 {
        // SAFETY: `list` is the vector below, which outlives the call.
        unsafe { (*(list as *mut Vec<isize>)).push(child as isize) };
        1
    }
    let Ok(top) = window.hwnd() else { return };
    let mut children: Vec<isize> = Vec::new();
    // SAFETY: `note` is called only before this returns.
    unsafe { EnumChildWindows(top.0 as _, Some(note), &raw mut children as isize) };
    let mut taken = false;
    for child in children {
        let target: IDropTarget = Target { window: window.clone(), takes }.into();
        // SAFETY: plain calls; Windows keeps its own reference to the target.
        // The first fails where nothing was registered.
        unsafe {
            let _ = RevokeDragDrop(HWND(child as _));
            taken |= RegisterDragDrop(HWND(child as _), &target).is_ok();
        }
    }
    if !taken {
        eprintln!("Files cannot be dropped on the window {}", window.label());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use windows::Win32::UI::Shell::FOF_NO_UI;

    const ALL: u32 = 7;

    fn files(paths: &[&str], keys: u32, allowed: u32) -> Dropped {
        Dropped::new(paths.iter().map(|p| p.to_string()).collect(), keys, allowed)
    }

    /// Aims at a folder that need not be there.
    fn aim(drags: &Drags, dest: &str) {
        drags.set(Some(dest.into()));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("explorer-drop-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_drop_moves_on_the_same_drive_and_copies_to_another() {
        let moving = |from: &str, dest: &str, keys| files(&[from], keys, ALL).moving(dest);

        assert_eq!(moving(r"C:\a.txt", r"c:\Docs", 1), Some(true));
        assert_eq!(moving(r"C:\a.txt", r"D:\", 1), Some(false));
        assert_eq!(moving(r"C:\a.txt", r"\\nas\files", 1), Some(false));
        assert_eq!(moving(r"\\nas\files\a.txt", r"\\NAS\files\b", 1), Some(true));
        assert_eq!(moving(r"\\nas\files\a.txt", r"\\nas\other", 1), Some(false));
        assert_eq!(moving(r"C:\a.txt", r"C:\Docs", CTRL), Some(false));
        assert_eq!(moving(r"C:\a.txt", r"D:\", SHIFT), Some(true));
    }

    #[test]
    fn a_drop_does_only_what_the_source_allows() {
        let moving = |keys, allowed| files(&[r"C:\a.txt"], keys, allowed).moving(r"C:\Docs");

        assert_eq!(moving(0, COPY), Some(false));
        assert_eq!(moving(SHIFT, COPY), Some(false));
        assert_eq!(moving(0, MOVE), Some(true));
        // What makes a shortcut in Explorer must not move anything.
        assert_eq!(moving(ALT, ALL), None);
        assert_eq!(moving(CTRL | SHIFT, ALL), None);
        // Asked for a copy: never a move instead.
        assert_eq!(moving(CTRL, MOVE), None);
        assert_eq!(files(&[r"C:\a.txt"], 0, MOVE).moving(r"D:\"), None);
        assert_eq!(moving(0, 4), None);
    }

    #[test]
    fn what_is_in_an_archive_is_copied_out_of_it() {
        let dir = scratch("packed");
        fs::write(dir.join("a.zip"), "").unwrap();
        let packed = dir.join("a.zip").join("in.txt");

        let dropped = files(&[&packed.to_string_lossy()], SHIFT, ALL);

        assert_eq!(dropped.moving(&dir.to_string_lossy()), Some(false));
    }

    #[test]
    fn a_folder_dropped_into_itself_is_left_alone() {
        let moving = |dest: &str, keys| files(&[r"C:\b.txt", r"C:\Docs"], keys, ALL).moving(dest);

        for keys in [0, CTRL, SHIFT] {
            assert_eq!(moving(r"c:\docs", keys), None);
            assert_eq!(moving(r"C:\Docs\sub\deep", keys), None);
            assert!(moving(r"C:\Docs2", keys).is_some());
        }
    }

    #[test]
    fn a_drag_with_the_right_button_or_without_files_is_not_taken() {
        let drags = Drags::default();
        for (paths, keys) in [(vec![r"C:\a.txt".to_string()], RIGHT_BUTTON), (vec![], 1)] {
            assert!(!drags.enter(paths, keys, ALL));
            aim(&drags, r"C:\Docs");
            assert_eq!(drags.over(keys), NOTHING);
            assert_eq!(drags.release(0), None);
        }
        assert!(drags.enter(vec![r"C:\a.txt".into()], 1, ALL));
    }

    #[test]
    fn the_cursor_follows_the_folder_and_the_keys() {
        let drags = Drags::default();
        drags.enter(vec![r"C:\a.txt".into()], 1, ALL);

        // Not before the page has said where the mouse is.
        assert_eq!(drags.over(1), NOTHING);
        aim(&drags, r"C:\Docs");
        assert_eq!(drags.over(1), MOVE);
        assert_eq!(drags.over(1 | CTRL), COPY);
        aim(&drags, r"D:\");
        assert_eq!(drags.over(1), COPY);
        drags.set(None);
        assert_eq!(drags.over(1), NOTHING);

        // The next drag does not start from where this one was.
        aim(&drags, r"C:\Docs");
        drags.enter(vec![r"C:\b.txt".into()], 1, ALL);
        assert_eq!(drags.over(1), NOTHING);
    }

    #[test]
    fn the_source_never_hears_that_its_files_were_moved() {
        let drags = Drags::default();
        for (keys, told) in [(0, NOTHING), (SHIFT, NOTHING), (CTRL, COPY)] {
            drags.enter(vec![r"C:\a.txt".into()], keys | 1, ALL);
            aim(&drags, r"C:\Docs");
            assert_eq!(drags.release(keys).map(|(told, _)| told), Some(told));
        }
    }

    #[test]
    fn dropped_files_are_handed_over_once() {
        let drags = Drags::default();
        drags.enter(vec![r"C:\a.txt".into()], 1, ALL);
        aim(&drags, r"C:\Docs");
        let (_, number) = drags.release(CTRL).unwrap();

        // Into the folder the cursor showed, with the keys held at the end.
        let files = files(&[r"C:\a.txt"], CTRL, ALL);
        assert_eq!(drags.take(number), Some((r"C:\Docs".to_string(), files)));
        assert_eq!(drags.take(number), None);
    }

    #[test]
    fn a_drop_asked_for_late_does_not_get_the_files_of_the_next() {
        let drags = Drags::default();
        let drop = |file: &str, dest| {
            drags.enter(vec![file.into()], 1, ALL);
            aim(&drags, dest);
            drags.release(0).unwrap().1
        };
        let (first, second) = (drop(r"C:\a.txt", r"C:\One"), drop(r"C:\b.txt", r"C:\Two"));

        assert_eq!(drags.take(first), None);
        assert_eq!(drags.take(second).unwrap().0, r"C:\Two");
    }

    #[test]
    fn a_folder_that_may_not_be_dropped_into_is_not_aimed_at() {
        let dir = scratch("aim");
        let here = dir.to_string_lossy().into_owned();
        let drags = Drags::default();
        drags.enter(vec![r"Z:\a.txt".into()], 1, ALL);

        assert_eq!(drags.aim(Some(here.clone()), |_| true), Ok(()));
        assert_eq!(drags.over(1), COPY);
        // The one before does not stay, either.
        assert!(drags.aim(Some(here.clone()), |_| false).is_err());
        assert_eq!(drags.over(1), NOTHING);

        assert_eq!(drags.aim(Some(here), |_| true), Ok(()));
        assert_eq!(drags.aim(None, |_| true), Ok(()));
        assert_eq!(drags.over(1), NOTHING);
    }

    #[test]
    fn the_folder_is_checked_again_when_the_files_are_put_there() {
        let dir = scratch("again");
        fs::write(dir.join("a.txt"), "").unwrap();
        fs::create_dir(dir.join("to")).unwrap();
        let dropped = files(&[&dir.join("a.txt").to_string_lossy()], 0, ALL);
        let dest = dir.join("to").to_string_lossy().into_owned();

        assert!(dropped.work(&dest, |_| true).unwrap().is_some());
        assert!(dropped.work(&dest, |_| false).is_err());
    }

    #[test]
    fn dropped_files_are_moved_or_copied_into_the_folder() {
        for (keys, left) in [(0, false), (CTRL, true)] {
            let dir = scratch(&format!("work-{keys}"));
            let (file, dest) = (dir.join("a.txt"), dir.join("to"));
            fs::write(&file, "one").unwrap();
            fs::create_dir(&dest).unwrap();
            let dest_name = dest.to_string_lossy();

            let (sources, moving) =
                files(&[&file.to_string_lossy()], keys, ALL).work(&dest_name, |_| true).unwrap().unwrap();
            let done = fileops::transfer_with(0, &sources, &dest_name, moving, FOF_NO_UI);

            assert_eq!(done, Ok(true));
            assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "one");
            assert_eq!(file.exists(), left);
        }
    }

    #[test]
    fn files_go_only_into_a_folder_that_is_open_or_directly_in_one() {
        let dir = scratch("target");
        fs::create_dir_all(dir.join("one").join("two")).unwrap();
        fs::write(dir.join("a.txt"), "").unwrap();
        fs::write(dir.join("a.zip"), "").unwrap();
        let shown = dir.to_string_lossy().into_owned();
        let may = |path: &Path| target(&path.to_string_lossy(), |folder| folder == shown);

        assert_eq!(may(&dir), Ok(()));
        assert_eq!(may(&dir.join("one")), Ok(()));
        for bad in [
            dir.join("one").join("two"),
            dir.parent().unwrap().to_path_buf(),
            dir.join("a.txt"),
            dir.join("gone"),
            dir.join("one").join(".."),
            PathBuf::from("one"),
        ] {
            assert!(may(&bad).is_err(), "{bad:?}");
        }
        for packed in [dir.join("a.zip"), dir.join("a.zip").join("in")] {
            assert!(may(&packed).unwrap_err().contains("read only"), "{packed:?}");
        }
    }
}
