//! Keeps an index current from a volume's change journal (the USN journal
//! NTFS already keeps). The journal is only ever read: creating, resizing or
//! deleting one would be a write to the volume.

use crate::index::Index;
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::io::AsRawHandle;
use std::sync::RwLock;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
};

/// Why a journal record was written (`USN_REASON_*`). One record can carry several.
pub const CREATED: u32 = 0x100;
pub const DELETED: u32 = 0x200;
pub const RENAMED_FROM: u32 = 0x1000;
pub const RENAMED_TO: u32 = 0x2000;
pub const LINK_CHANGED: u32 = 0x1_0000;
/// The last record of one open-to-close of a file; it repeats the reasons before it.
pub const CLOSED: u32 = 0x8000_0000;

/// One journal record, reduced to what the index needs.
#[derive(Debug, PartialEq)]
pub struct Change {
    /// File record number of the file or folder.
    pub number: u64,
    /// File record number of the folder holding `name`.
    pub parent: u64,
    pub name: String,
    pub is_dir: bool,
    pub reason: u32,
}

/// What one journal read returned: where to read next, and the changes in
/// order. `None` if the buffer is too short to hold even the position.
pub fn read(buffer: &[u8]) -> Option<(i64, Vec<Change>)> {
    /// A version-2 record's fixed part; the name follows it.
    const HEADER: usize = 60;
    /// A file reference is a 48-bit record number under a 16-bit sequence number.
    const NUMBER: u64 = (1 << 48) - 1;
    const FOLDER: u32 = 0x10;
    // Every read goes through here: a length that lies yields `None`, never a panic.
    let le = |at: usize, len: usize| -> Option<u64> {
        let bytes = buffer.get(at..at.checked_add(len)?)?;
        Some(bytes.iter().rev().fold(0, |n, &b| n << 8 | b as u64))
    };
    let next = le(0, 8)? as i64;
    let mut changes = Vec::new();
    let mut at = 8;
    // Stops at the first record that does not fit: the journal is the
    // kernel's, but nothing past a wrong length can be trusted.
    let _: Option<()> = (|| {
        loop {
            let len = le(at, 4)? as usize;
            if len < HEADER || len % 8 != 0 || len > buffer.len() - at {
                return None;
            }
            if le(at + 4, 2)? == 2 {
                let (name_len, name_at) = (le(at + 56, 2)? as usize, le(at + 58, 2)? as usize);
                if name_at < HEADER || name_len % 2 != 0 || name_at + name_len > len {
                    return None;
                }
                let units: Vec<u16> = buffer[at + name_at..at + name_at + name_len]
                    .chunks_exact(2)
                    .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                    .collect();
                changes.push(Change {
                    number: le(at + 8, 8)? & NUMBER,
                    parent: le(at + 16, 8)? & NUMBER,
                    name: String::from_utf16_lossy(&units),
                    is_dir: le(at + 52, 4)? as u32 & FOLDER != 0,
                    reason: le(at + 40, 4)? as u32,
                });
            }
            at += len;
        }
    })();
    Some((next, changes))
}

/// What to do when reading the journal fails.
#[derive(Debug, PartialEq)]
pub enum After {
    /// The journal no longer holds what came after our position: read the drive again.
    Reload,
    /// Leave the index as it is.
    Stop,
}

/// `progressed`: whether any read has succeeded since the drive was last loaded.
pub fn after(error: i32, progressed: bool) -> After {
    // ERROR_JOURNAL_DELETE_IN_PROGRESS, ERROR_JOURNAL_NOT_ACTIVE,
    // ERROR_JOURNAL_ENTRY_DELETED (the journal wrapped past our position), and
    // ERROR_INVALID_PARAMETER, which is what a recreated journal's new id gets.
    let lost = matches!(error, 1178 | 1179 | 1181 | 87);
    // A reload that is followed at once by the same failure would repeat
    // forever, each time reading the whole file table.
    if lost && progressed {
        After::Reload
    } else {
        After::Stop
    }
}

/// Applies one journal read to `index`. Returns where to read next, or `None`
/// if the read was not a journal buffer at all.
pub fn step(index: &RwLock<Index>, buffer: &[u8]) -> Option<i64> {
    let (next, changes) = read(buffer)?;
    if !changes.is_empty() {
        // One lock for the batch: queries wait for all of it or none.
        let mut index = index
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for change in &changes {
            index.apply(change);
        }
    }
    Some(next)
}

/// A position in a volume's change journal. It holds no handle: a volume kept
/// open could not be checked, dismounted or safely removed.
pub struct Journal {
    drive: char,
    /// Changes when the journal is deleted and made anew; positions in one
    /// mean nothing in the other.
    id: u64,
    next: i64,
}

/// How long to leave a volume alone after a read that brought nothing new.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

impl Journal {
    /// `drive`'s journal at its current end. Take this *before* reading the
    /// file table: whatever changes during that read is then replayed.
    /// Fails if the volume keeps no journal; none is created.
    pub fn open(drive: char) -> Result<Journal> {
        let volume = File::open(format!(r"\\.\{drive}:"))?;
        // SAFETY: the struct is plain integers, so all-zero is a valid value.
        let mut data: USN_JOURNAL_DATA_V0 = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        // SAFETY: the handle is open for the whole call, the output pointer
        // and size describe `data`, and no input or OVERLAPPED is passed.
        let ok = unsafe {
            DeviceIoControl(
                volume.as_raw_handle() as _,
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                &mut data as *mut _ as *mut _,
                size_of::<USN_JOURNAL_DATA_V0>() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        Ok(Journal {
            drive,
            id: data.UsnJournalID,
            next: data.NextUsn,
        })
    }

    /// Fills `buffer` with the changes after the position, without waiting
    /// for any: with none, only the position comes back. Returns how many
    /// bytes were written. The volume is open only for the call.
    fn poll(&self, buffer: &mut [u8]) -> Result<usize> {
        let volume = File::open(format!(r"\\.\{}:", self.drive))?;
        let request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.next,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: self.id,
        };
        let mut returned = 0u32;
        // SAFETY: the handle is open for the whole call; the input pointer
        // and size describe `request`, the output ones `buffer`; the handle
        // was opened for blocking use, so no OVERLAPPED is passed.
        let ok = unsafe {
            DeviceIoControl(
                volume.as_raw_handle() as _,
                FSCTL_READ_USN_JOURNAL,
                &request as *const _ as *const _,
                size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        Ok(returned as usize)
    }
}

/// Keeps `index` current with `drive` for as long as the journal can be read.
/// Never returns while it can.
pub fn follow(drive: char, mut journal: Journal, index: &RwLock<Index>) {
    let mut buffer = vec![0u8; 64 << 10];
    // True at the start too: a journal lost during the first load is worth
    // one more.
    let mut progressed = true;
    // Whether reading the drive again can make a worn index smaller.
    let mut shrinks = true;
    loop {
        let stepped = journal.poll(&mut buffer).and_then(|len| {
            step(index, &buffer[..len])
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "not a journal buffer"))
        });
        match stepped {
            Ok(next) => {
                let news = next != journal.next;
                journal.next = next;
                progressed = true;
                let worn = index
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .worn();
                if !(worn && shrinks) {
                    if !news {
                        std::thread::sleep(PAUSE);
                    }
                    continue;
                }
                eprintln!("{drive}: the index no longer fits the drive; reading the drive again");
            }
            Err(failed) => {
                if after(failed.raw_os_error().unwrap_or(0), progressed) == After::Stop {
                    eprintln!("{drive}: no longer following changes: {failed}");
                    return;
                }
                eprintln!(
                    "{drive}: the change journal was lost ({failed}); reading the drive again"
                );
            }
        }
        // Position first, table second, as at startup. Queries are answered
        // from the old index until the new one is swapped in.
        let reloaded = Journal::open(drive)
            .map_err(|e| e.to_string())
            .and_then(|journal| Ok((journal, crate::volume::load(drive)?)));
        match reloaded {
            Ok((fresh, loaded)) => {
                shrinks = !loaded.worn();
                *index
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = loaded;
                journal = fresh;
                progressed = false;
            }
            Err(e) => {
                eprintln!("{drive}: no longer following changes: {e}");
                return;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_batch_is_applied_in_order_and_returns_where_to_read_next() {
        let index = RwLock::new(Index::new('C', 100));
        let batch = buffer(
            9000,
            &[
                record(40, 5, CREATED, 0, "draft.txt"),
                record(40, 5, RENAMED_FROM, 0, "draft.txt"),
                record(40, 5, RENAMED_FROM | RENAMED_TO, 0, "final.txt"),
            ],
        );

        let next = step(&index, &batch);

        let found = index.read().unwrap().search(".txt", 500);
        assert_eq!(next, Some(9000));
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, r"C:\final.txt");
        assert_eq!(step(&index, &[1, 2, 3]), None);
    }

    const FOLDER: u32 = 0x10;

    /// One version-2 journal record as the volume writes it.
    pub(crate) fn record(
        number: u64,
        parent: u64,
        reason: u32,
        attributes: u32,
        name: &str,
    ) -> Vec<u8> {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut bytes = vec![0u8; (60 + name.len()).next_multiple_of(8)];
        let len = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&len.to_le_bytes());
        bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
        bytes[8..16].copy_from_slice(&number.to_le_bytes());
        bytes[16..24].copy_from_slice(&parent.to_le_bytes());
        bytes[40..44].copy_from_slice(&reason.to_le_bytes());
        bytes[52..56].copy_from_slice(&attributes.to_le_bytes());
        bytes[56..58].copy_from_slice(&(name.len() as u16).to_le_bytes());
        bytes[58..60].copy_from_slice(&60u16.to_le_bytes());
        bytes[60..60 + name.len()].copy_from_slice(&name);
        bytes
    }

    /// A journal read's output: the next position, then the records.
    pub(crate) fn buffer(next: i64, records: &[Vec<u8>]) -> Vec<u8> {
        [&next.to_le_bytes()[..], &records.concat()].concat()
    }

    fn change(number: u64, parent: u64, name: &str, is_dir: bool, reason: u32) -> Change {
        Change {
            number,
            parent,
            name: name.into(),
            is_dir,
            reason,
        }
    }

    #[test]
    fn reads_each_change_and_the_next_position() {
        let read = read(&buffer(
            4096,
            &[
                record(40, 30, CREATED, 0, "Báo cáo.txt"),
                record(41, 5, RENAMED_TO | CLOSED, FOLDER, "Papers"),
            ],
        ));

        assert_eq!(
            read,
            Some((
                4096,
                vec![
                    change(40, 30, "Báo cáo.txt", false, CREATED),
                    change(41, 5, "Papers", true, RENAMED_TO | CLOSED),
                ]
            ))
        );
    }

    #[test]
    fn a_read_with_no_news_is_only_the_position() {
        assert_eq!(read(&buffer(4096, &[])), Some((4096, vec![])));
        assert_eq!(read(&[0; 7]), None);
    }

    #[test]
    fn masks_the_sequence_out_of_record_numbers() {
        let sequence = 7 << 48;
        let read = read(&buffer(
            0,
            &[record(sequence | 40, sequence | 30, CREATED, 0, "a")],
        ));

        assert_eq!(read.unwrap().1, [change(40, 30, "a", false, CREATED)]);
    }

    #[test]
    fn stops_at_a_record_that_does_not_fit() {
        let good = || record(40, 30, CREATED, 0, "kept");
        let broken = |edit: fn(&mut Vec<u8>)| {
            let mut bad = record(41, 30, CREATED, 0, "bad-name");
            edit(&mut bad);
            // A sound record after the broken one must not be reached.
            read(&buffer(
                0,
                &[good(), bad, record(42, 30, CREATED, 0, "after")],
            ))
            .unwrap()
            .1
        };
        let cases: [fn(&mut Vec<u8>); 6] = [
            |r| r[0..4].copy_from_slice(&0u32.to_le_bytes()),
            |r| r[0..4].copy_from_slice(&61u32.to_le_bytes()),
            |r| r[0..4].copy_from_slice(&u32::MAX.to_le_bytes()),
            |r| r[56..58].copy_from_slice(&4000u16.to_le_bytes()),
            |r| r[58..60].copy_from_slice(&8u16.to_le_bytes()),
            |r| r[56..58].copy_from_slice(&3u16.to_le_bytes()),
        ];
        for (i, case) in cases.into_iter().enumerate() {
            assert_eq!(
                broken(case),
                [change(40, 30, "kept", false, CREATED)],
                "case {i}"
            );
        }
        // Cut off mid-record: the whole records before the cut are kept.
        let whole = buffer(0, &[good(), good()]);
        let cut = read(&whole[..whole.len() - 1]).unwrap().1;
        assert_eq!(cut, [change(40, 30, "kept", false, CREATED)]);
    }

    #[test]
    fn skips_a_record_version_it_does_not_know() {
        let mut newer = record(41, 30, CREATED, 0, "newer");
        newer[4..6].copy_from_slice(&3u16.to_le_bytes());

        let read = read(&buffer(
            0,
            &[
                record(40, 30, CREATED, 0, "a"),
                newer,
                record(42, 30, CREATED, 0, "b"),
            ],
        ));

        assert_eq!(
            read.unwrap().1,
            [
                change(40, 30, "a", false, CREATED),
                change(42, 30, "b", false, CREATED)
            ]
        );
    }

    #[test]
    fn a_lost_journal_means_read_the_drive_again() {
        // Entry deleted (wrapped past our position), delete in progress, not
        // active, and the "invalid parameter" a recreated journal's new id gets.
        for lost in [1181, 1178, 1179, 87] {
            assert_eq!(after(lost, true), After::Reload, "{lost}");
            // Straight after a reload it would only fail again: do not spin.
            assert_eq!(after(lost, false), After::Stop, "{lost}");
        }
        // Access denied, invalid handle: nothing a reload would fix.
        for other in [5, 6] {
            assert_eq!(after(other, true), After::Stop, "{other}");
        }
    }
}
