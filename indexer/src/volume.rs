//! Reads a volume's file table into an `Index`. This is the only code that
//! touches a disk, and it only reads.

use crate::index::Index;
use crate::record;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};

const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
/// How much of the table is read at a time.
const CHUNK: usize = 8 << 20;
/// Unbuffered reads need a buffer aligned to the disk's sector size.
const ALIGN: usize = 4096;

/// Indexes every name on NTFS volume `drive` by reading its `$MFT` directly.
/// Needs administrator rights: nothing less may open a volume.
pub fn load(drive: char) -> Result<Index, String> {
    if !drive.is_ascii_alphabetic() {
        return Err(format!("{drive}: not a drive letter"));
    }
    let drive = drive.to_ascii_uppercase();
    let io = |what: &str, e: std::io::Error| format!("{drive}: {what}: {e}");
    let unsupported = |what: &str| format!("{drive}: unsupported volume: {what}");

    // Unbuffered, so gigabytes of file table do not pass through the system cache.
    let mut volume = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(format!(r"\\.\{drive}:"))
        .map_err(|e| {
            io(
                "cannot open the volume (administrator rights are needed)",
                e,
            )
        })?;

    // SAFETY: the struct is plain integers, so all-zero is a valid value.
    let mut data: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut returned = 0u32;
    // SAFETY: the handle is open for the whole call, the output pointer and
    // size describe `data`, and no input buffer or OVERLAPPED is passed.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle() as _,
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            &mut data as *mut _ as *mut _,
            size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io("not an NTFS volume", std::io::Error::last_os_error()));
    }

    let (cluster, record_size) = (
        data.BytesPerCluster as usize,
        data.BytesPerFileRecordSegment as usize,
    );
    if record_size == 0 || cluster == 0 || cluster % record_size != 0 || CHUNK % cluster != 0 {
        return Err(unsupported(&format!(
            "{cluster}-byte clusters, {record_size}-byte records"
        )));
    }
    let table_bytes = u64::try_from(data.MftValidDataLength).unwrap_or(0);
    let records = usize::try_from(table_bytes / record_size as u64)
        .ok()
        .filter(|&records| records <= u32::MAX as usize)
        .ok_or_else(|| unsupported("file table too large"))?;
    let byte_offset = |first_cluster: u64| {
        first_cluster
            .checked_mul(cluster as u64)
            .ok_or_else(|| unsupported("extent past the disk"))
    };

    let mut raw = vec![0u8; CHUNK + ALIGN];
    let aligned = raw.as_ptr().align_offset(ALIGN);
    let buffer = &mut raw[aligned..aligned + CHUNK];
    let mut read_at = |at: u64, into: &mut [u8]| {
        volume
            .seek(SeekFrom::Start(at))
            .and_then(|_| volume.read_exact(into))
            .map_err(|e| io(&format!("read failed at byte {at}"), e))
    };

    // Record 0 describes $MFT itself: where its pieces lie on the volume.
    read_at(
        byte_offset(u64::try_from(data.MftStartLcn).unwrap_or(u64::MAX))?,
        &mut buffer[..cluster],
    )?;
    let extents =
        record::mft_extents(&mut buffer[..record_size]).map_err(|e| format!("{drive}: {e}"))?;
    let covered = extents.iter().fold(0u64, |sum, run| {
        sum.saturating_add(run.1.saturating_mul(cluster as u64))
    });
    if covered < table_bytes {
        return Err(unsupported(
            "record 0 does not describe the whole file table",
        ));
    }

    let mut index = Index::new(drive, records);
    let (mut number, mut left) = (0usize, table_bytes);
    for (first, clusters) in extents {
        let mut at = byte_offset(first)?;
        let end = at.saturating_add(clusters.saturating_mul(cluster as u64));
        while at < end && left > 0 {
            let want = (end - at)
                .min(CHUNK as u64)
                .min(left.next_multiple_of(cluster as u64)) as usize;
            read_at(at, &mut buffer[..want])?;
            // The last read is rounded up to a whole cluster; what lies past
            // the table's end is stale disk content, not file records.
            let in_table = records.saturating_sub(number);
            for bytes in buffer[..want].chunks_exact_mut(record_size).take(in_table) {
                if let Some(record) = record::parse(bytes) {
                    index.add(number, record);
                }
                number += 1;
            }
            at += want as u64;
            left = left.saturating_sub(want as u64);
        }
    }
    Ok(index)
}

/// The letters of the drives that are fixed disks: not removable, network or optical.
pub fn fixed_drives() -> Vec<char> {
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: no arguments; the result is a bit per drive letter, A first.
    let present = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|&(bit, letter)| {
            let root = [letter as u16, ':' as u16, '\\' as u16, 0];
            // SAFETY: `root` is a NUL-terminated string that outlives the call.
            present >> bit & 1 == 1 && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED
        })
        .map(|(_, letter)| letter)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_drives_include_the_system_drive() {
        let system = std::env::var("SystemDrive")
            .unwrap()
            .chars()
            .next()
            .unwrap();

        let drives = fixed_drives();

        assert!(drives.contains(&system.to_ascii_uppercase()), "{drives:?}");
        assert!(drives.iter().all(char::is_ascii_uppercase), "{drives:?}");
    }
}
