//! File lists on the Windows clipboard, in the format Explorer reads and
//! writes: a `CF_HDROP` list of paths, and "Preferred DropEffect" saying
//! whether a paste copies or moves them.

use crate::archive;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows::Win32::Foundation::{E_OUTOFMEMORY, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{
    CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{
    BHID_DataObject, SHCreateShellItemArrayFromIDLists, SHGetIDListFromObject,
};
use windows::core::w;

/// The header of a `CF_HDROP` block (`DROPFILES`): where the names start,
/// a point and a flag for drag-and-drop, and whether the names are UTF-16.
const HEADER: usize = 20;
const COPY: u32 = 1;
const MOVE: u32 = 2;

/// The standard clipboard format for a list of files.
const CF_HDROP: u32 = 15;

/// `paths` as the bytes of a `CF_HDROP` block.
pub fn pack(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::from((HEADER as u32).to_le_bytes());
    bytes.extend([0; 12]);
    bytes.extend(1u32.to_le_bytes());
    // Each name ends with a zero; an empty name ends the list.
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            bytes.extend(unit.to_le_bytes());
        }
    }
    bytes.extend([0, 0]);
    bytes
}

/// The paths in a `CF_HDROP` block, or nothing if it is not a whole,
/// UTF-16 one.
pub fn unpack(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (start, wide) = (word(0)? as usize, word(16)?);
    if start < HEADER || wide == 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .get(start..)?
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut paths = Vec::new();
    let mut names = units.split(|unit| *unit == 0);
    loop {
        // Running out before the empty name: the block was cut short. The
        // last piece `split` gives has no zero after it, so it is not a name.
        let name = names.next()?;
        names.clone().next()?;
        if name.is_empty() {
            break;
        }
        paths.push(PathBuf::from(OsString::from_wide(name)));
    }
    (!paths.is_empty()).then_some(paths)
}

/// Whether a paste moves: only if "Preferred DropEffect" says move and not
/// copy. Without one, as from programs that only put a file list, it copies.
pub fn moving(effect: Option<u32>) -> bool {
    effect.is_some_and(|effect| effect & MOVE != 0 && effect & COPY == 0)
}

/// `paths` as the bytes of the shell's own list of items, the only form in
/// which Explorer takes what is in an archive.
fn items(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    let all = paths.to_vec();
    let first = paths.first().ok_or("Nothing to copy")?;
    archive::on_shell(first, move |_| {
        let mut ids = Vec::new();
        // SAFETY: plain COM calls on objects created and kept on this thread;
        // every pointer passed outlives its call. Each id list is freed once,
        // and the block is read while locked, for no more than its own size.
        unsafe {
            let parsed = archive::items(all.iter().map(PathBuf::as_path))?
                .iter()
                .try_for_each(|item| {
                    ids.push(SHGetIDListFromObject(item)? as *const _);
                    Ok(())
                });
            let made = parsed.and_then(|()| SHCreateShellItemArrayFromIDLists(&ids));
            for id in ids {
                CoTaskMemFree(Some(id as *const _));
            }
            let data: IDataObject = made?.BindToHandler(None, &BHID_DataObject)?;
            let mut medium = data.GetData(&FORMATETC {
                cfFormat: items_format() as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            })?;
            let bytes = read(medium.u.hGlobal);
            ReleaseStgMedium(&mut medium);
            bytes.ok_or_else(|| E_OUTOFMEMORY.into())
        }
    })
}

/// The clipboard, open for this process until dropped.
struct Open;

impl Open {
    fn new(owner: isize) -> Result<Open, String> {
        // Another program may hold it for a moment: a clipboard manager
        // reading what was just copied, for one.
        for _ in 0..10 {
            // SAFETY: a plain call; `owner` is a window handle or 0.
            if unsafe { OpenClipboard(Some(HWND(owner as _))) }.is_ok() {
                return Ok(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err("The clipboard is in use by another program".into())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful `OpenClipboard` in `new`.
        let _ = unsafe { CloseClipboard() };
    }
}

/// The format id of "Preferred DropEffect"; registering it again returns the same id.
fn effect_format() -> u32 {
    // SAFETY: a plain call with a constant string.
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// The format id of the shell's list of items.
fn items_format() -> u32 {
    // SAFETY: a plain call with a constant string.
    unsafe { RegisterClipboardFormatW(w!("Shell IDList Array")) }
}

/// Puts `bytes` on the open clipboard as `format`.
fn set(_open: &Open, format: u32, bytes: &[u8]) -> Result<(), String> {
    // SAFETY: the block is allocated here with room for `bytes`, written
    // while locked, and then owned by the clipboard, or freed if it refuses.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.message())?;
        let to = GlobalLock(block) as *mut u8;
        if to.is_null() {
            let _ = GlobalFree(Some(block));
            return Err("Out of memory for the clipboard".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
        // Reports "no error" as an error once nothing holds the lock.
        let _ = GlobalUnlock(block);
        SetClipboardData(format, Some(HANDLE(block.0))).map_err(|e| {
            let _ = GlobalFree(Some(block));
            e.message()
        })?;
    }
    Ok(())
}

/// What the open clipboard holds as `format`, copied out.
fn get(_open: &Open, format: u32) -> Option<Vec<u8>> {
    // SAFETY: the handle is the clipboard's and stays valid while it is open.
    unsafe { read(HGLOBAL(GetClipboardData(format).ok()?.0)) }
}

/// What is in `block`, copied out.
///
/// # Safety
/// `block` must be a valid handle until this returns.
unsafe fn read(block: HGLOBAL) -> Option<Vec<u8>> {
    // SAFETY: read while locked, for no more than its own size.
    unsafe {
        let from = GlobalLock(block) as *const u8;
        if from.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(from, GlobalSize(block)).to_vec();
        let _ = GlobalUnlock(block);
        Some(bytes)
    }
}

/// Replaces what is on the clipboard with `paths`, to be copied, or moved if
/// `cut`. `owner` is the window that then owns the clipboard.
pub fn put(owner: isize, paths: &[PathBuf], cut: bool) -> Result<(), String> {
    // Before the clipboard is opened: a large archive takes a while, and other
    // programs would wait.
    let packed = paths.iter().any(|path| archive::inside(path));
    let items = packed.then(|| items(paths)).transpose()?;
    let open = Open::new(owner)?;
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard() }.map_err(|e| e.message())?;
    set(&open, CF_HDROP, &pack(paths))?;
    if let Some(items) = items {
        set(&open, items_format(), &items)?;
    }
    set(
        &open,
        effect_format(),
        &(if cut { MOVE } else { COPY }).to_le_bytes(),
    )
}

/// A file list found on the clipboard.
pub struct Held {
    pub paths: Vec<PathBuf>,
    /// Cut rather than copied: a paste moves them.
    pub moving: bool,
    /// The clipboard's change count when it was read.
    change: u32,
}

/// The file list on the clipboard, if that is what it holds.
pub fn take(owner: isize) -> Result<Option<Held>, String> {
    let open = Open::new(owner)?;
    let Some(paths) = get(&open, CF_HDROP).and_then(|bytes| unpack(&bytes)) else {
        return Ok(None);
    };
    let effect = get(&open, effect_format())
        .and_then(|bytes| Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?)));
    // After the reads: a program that hands its data over only when asked
    // (Explorer) may count that as a change.
    // SAFETY: a plain call.
    let change = unsafe { GetClipboardSequenceNumber() };
    Ok(Some(Held {
        paths,
        moving: moving(effect),
        change,
    }))
}

/// Empties the clipboard after a cut was pasted, unless something else has
/// been put there since `held` was read.
pub fn clear(owner: isize, held: &Held) {
    let Ok(_open) = Open::new(owner) else { return };
    // SAFETY: plain calls; the clipboard is open.
    unsafe {
        if GetClipboardSequenceNumber() == held.change {
            let _ = EmptyClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::sample;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Com::{STGMEDIUM, STGMEDIUM_0};
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, IDropTarget, OleInitialize};
    use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON};
    use windows::Win32::UI::Shell::{
        BHID_SFUIObject, IShellItem, SHCreateDataObject, SHCreateItemFromParsingName,
    };
    use windows::core::HSTRING;

    /// Drops `bytes`, the shell's list of items, on `folder`: what Explorer
    /// does with them on a paste, without the clipboard.
    fn drop_on(folder: &Path, bytes: &[u8]) {
        // SAFETY: plain COM calls on this thread; every pointer passed
        // outlives its call, and the data object owns the block set on it.
        unsafe {
            OleInitialize(None).unwrap();
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            let to = GlobalLock(block) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
            let _ = GlobalUnlock(block);
            let data: IDataObject = SHCreateDataObject(None, None, None).unwrap();
            let format = FORMATETC {
                cfFormat: items_format() as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: block },
                pUnkForRelease: Default::default(),
            };
            data.SetData(&format, &medium, true).unwrap();
            let folder: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(folder.as_os_str()), None).unwrap();
            let target: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject).unwrap();
            let mut effect = DROPEFFECT_COPY;
            target
                .DragEnter(
                    &data,
                    MK_CONTROL | MK_LBUTTON,
                    POINTL::default(),
                    &mut effect,
                )
                .unwrap();
            effect = DROPEFFECT_COPY;
            target
                .Drop(&data, MK_CONTROL, POINTL::default(), &mut effect)
                .unwrap();
        }
    }

    #[test]
    fn explorer_takes_what_was_copied_in_an_archive() {
        let file = sample("clip-items", "a.zip");
        let out = file.with_file_name("out");
        std::fs::create_dir(&out).unwrap();

        let bytes = items(&[file.join("b.txt"), file.join("Phim ảnh")]).unwrap();
        drop_on(&out, &bytes);

        // The copy may be made after the drop was taken.
        let there = |path: &str, text: &str| {
            let start = Instant::now();
            while std::fs::read_to_string(out.join(path)).ok().as_deref() != Some(text) {
                assert!(start.elapsed() < Duration::from_secs(10), "{path}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        there("b.txt", "hello");
        there(r"Phim ảnh\ghi chú.txt", "abc");
        there(r"Phim ảnh\deep\c.txt", "");
    }

    #[test]
    fn what_is_not_in_the_archive_cannot_be_copied() {
        let file = sample("clip-gone", "a.zip");

        let refused = items(&[file.join("b.txt"), file.join("gone.txt")]);

        assert!(refused.is_err(), "{refused:?}");
    }

    #[test]
    fn a_file_list_survives_the_clipboard_format() {
        let paths = vec![
            PathBuf::from(r"C:\Users\me\notes.txt"),
            PathBuf::from(r"C:\Users\me\Báo cáo (2).txt"),
            PathBuf::from(r"\\server\share\a folder"),
        ];
        let bytes = pack(&paths);

        assert_eq!(unpack(&bytes), Some(paths));
        // What another program reading it relies on: names start after the
        // header, are marked wide, and the list ends with an empty name.
        assert_eq!(&bytes[..4], 20u32.to_le_bytes());
        assert_eq!(&bytes[16..20], 1u32.to_le_bytes());
        assert_eq!(&bytes[bytes.len() - 4..], [0, 0, 0, 0]);
    }

    #[test]
    fn refuses_bytes_that_are_not_a_file_list() {
        let whole = pack(&[PathBuf::from(r"C:\a.txt")]);

        assert_eq!(unpack(&[]), None);
        assert_eq!(unpack(&whole[..12]), None);
        // Cut off inside the name: no end of list.
        assert_eq!(unpack(&whole[..whole.len() - 6]), None);
        // Names said to start inside the header, or past the end.
        let mut inside = whole.clone();
        inside[..4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(unpack(&inside), None);
        let mut past = whole.clone();
        past[..4].copy_from_slice(&9999u32.to_le_bytes());
        assert_eq!(unpack(&past), None);
        // Not marked wide: the old one-byte form, which nothing here writes.
        let mut narrow = whole.clone();
        narrow[16..20].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(unpack(&narrow), None);
        // A list with no names in it.
        assert_eq!(unpack(&pack(&[])), None);
    }

    #[test]
    fn reads_copy_or_move_from_the_drop_effect() {
        assert!(moving(Some(MOVE)));
        assert!(!moving(Some(COPY)));
        assert!(!moving(Some(COPY | MOVE)));
        assert!(!moving(Some(0)));
        assert!(!moving(None));
    }
}
