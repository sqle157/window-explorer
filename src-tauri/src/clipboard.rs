//! File lists on the Windows clipboard, in the format Explorer reads and
//! writes: a `CF_HDROP` list of paths, and "Preferred DropEffect" saying
//! whether a paste copies or moves them.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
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
    // SAFETY: the handle is the clipboard's and stays valid while it is
    // open; it is read while locked, for no more than its own size.
    unsafe {
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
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
    let open = Open::new(owner)?;
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard() }.map_err(|e| e.message())?;
    set(&open, CF_HDROP, &pack(paths))?;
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
