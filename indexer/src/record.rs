//! NTFS file records, parsed from bytes. Nothing here touches a disk.

/// What one in-use file record says about a file.
#[derive(Debug, PartialEq)]
pub struct Record {
    /// Set on an extension record: the record number of the file it belongs to.
    pub base: Option<u64>,
    pub is_dir: bool,
    /// Every long name in this record: more than one for a hard-linked file.
    pub names: Vec<Name>,
}

#[derive(Debug, PartialEq)]
pub struct Name {
    /// Record number of the folder holding this name.
    pub parent: u64,
    pub name: String,
}

/// A file reference is a 48-bit record number under a 16-bit sequence number.
const RECORD_NUMBER: u64 = 0xFFFF_FFFF_FFFF;
const ATTRIBUTE_LIST: u32 = 0x20;
const FILE_NAME: u32 = 0x30;
const DATA: u32 = 0x80;

/// Little-endian integer of `n` bytes at `at`; `None` if that runs off the end.
/// Every read goes through here: the bytes come off a disk and are not trusted.
fn le(b: &[u8], at: usize, n: usize) -> Option<u64> {
    Some(
        b.get(at..at.checked_add(n)?)?
            .iter()
            .rev()
            .fold(0, |v, &x| (v << 8) | x as u64),
    )
}

/// Undoes the torn-write protection: NTFS swaps the last two bytes of each
/// 512-byte sector for a sequence number and keeps the real bytes in an array.
/// `None` if a sector does not carry the number, meaning the record was only
/// partly written, or if this is not a file record at all.
fn fixup(rec: &mut [u8]) -> Option<()> {
    if rec.get(..4)? != b"FILE" {
        return None;
    }
    let (array, count) = (le(rec, 4, 2)? as usize, le(rec, 6, 2)? as usize);
    // One entry for the sequence number, then one per sector: fewer would
    // leave a sector unchecked.
    if count != rec.len() / 512 + 1 {
        return None;
    }
    let number = [*rec.get(array)?, *rec.get(array + 1)?];
    for sector in 1..count {
        let saved = [
            *rec.get(array + sector * 2)?,
            *rec.get(array + sector * 2 + 1)?,
        ];
        let tail = rec.get_mut(sector * 512 - 2..sector * 512)?;
        if tail != number {
            return None;
        }
        tail.copy_from_slice(&saved);
    }
    Some(())
}

/// The record's attributes as (type, bytes), stopping at the first that does not fit.
fn attributes(rec: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut at = le(rec, 20, 2).map_or(rec.len(), |first| first as usize);
    std::iter::from_fn(move || {
        let kind = le(rec, at, 4)? as u32;
        let len = le(rec, at + 4, 4)? as usize;
        if kind == 0xFFFF_FFFF || len < 16 {
            return None;
        }
        let attr = rec.get(at..at.checked_add(len)?)?;
        at += len;
        Some((kind, attr))
    })
}

/// The name in a $FILE_NAME attribute, unless it is a DOS-only 8.3 alias.
fn long_name(attr: &[u8]) -> Option<Name> {
    let (len, start) = (le(attr, 16, 4)? as usize, le(attr, 20, 2)? as usize);
    let content = attr.get(start..start.checked_add(len)?)?;
    if *content.get(65)? == 2 {
        return None;
    }
    let chars = *content.get(64)? as usize;
    let wide: Vec<u16> = content
        .get(66..66 + chars * 2)?
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    Some(Name {
        parent: le(content, 0, 8)? & RECORD_NUMBER,
        name: String::from_utf16_lossy(&wide),
    })
}

/// Reads one file record in place. `None` for a free record, a torn one, or
/// anything that is not a file record.
pub fn parse(rec: &mut [u8]) -> Option<Record> {
    fixup(rec)?;
    let flags = le(rec, 22, 2)?;
    if flags & 1 == 0 {
        return None;
    }
    let base = le(rec, 32, 8)? & RECORD_NUMBER;
    Some(Record {
        base: (base != 0).then_some(base),
        is_dir: flags & 2 != 0,
        names: attributes(rec)
            .filter(|a| a.0 == FILE_NAME)
            .filter_map(|a| long_name(a.1))
            .collect(),
    })
}

/// (first cluster, cluster count) for each run of a non-resident attribute.
fn data_runs(attr: &[u8]) -> Option<Vec<(u64, u64)>> {
    let mut at = le(attr, 32, 2)? as usize;
    let (mut runs, mut cluster) = (Vec::new(), 0i64);
    loop {
        let head = *attr.get(at)?;
        if head == 0 {
            return Some(runs);
        }
        let (count_len, offset_len) = ((head & 15) as usize, (head >> 4) as usize);
        // No offset means a sparse run, which $MFT never has.
        if offset_len == 0 || offset_len > 8 || count_len > 8 {
            return None;
        }
        let count = le(attr, at + 1, count_len)?;
        // Each offset is relative to the previous run and may be negative.
        let unused = 64 - offset_len * 8;
        let offset = ((le(attr, at + 1 + count_len, offset_len)? << unused) as i64) >> unused;
        cluster = cluster.checked_add(offset)?;
        runs.push((u64::try_from(cluster).ok()?, count));
        at += 1 + count_len + offset_len;
    }
}

/// Where `$MFT` itself lies on the volume, read from its own record (record 0).
pub fn mft_extents(record0: &mut [u8]) -> Result<Vec<(u64, u64)>, String> {
    fixup(record0).ok_or("record 0 of $MFT is not a usable file record")?;
    // A very fragmented $MFT keeps the rest of its runs in other records.
    // Refuse rather than index the part of the disk that record 0 covers.
    if attributes(record0).any(|a| a.0 == ATTRIBUTE_LIST) {
        return Err("unsupported: $MFT is fragmented enough to need an attribute list".into());
    }
    attributes(record0)
        .find(|a| a.0 == DATA && a.1[8] == 1 && a.1[9] == 0)
        .and_then(|a| data_runs(a.1))
        .ok_or("record 0 of $MFT has no data runs".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_USE: u16 = 1;
    const FOLDER: u16 = 2;

    fn put(rec: &mut [u8], at: usize, n: usize, v: u64) {
        rec[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    /// A 1 KB file record holding `attrs`, protected the way NTFS writes it:
    /// the last two bytes of each sector swapped for the sequence number.
    fn record(flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut rec = vec![0u8; 1024];
        rec[..4].copy_from_slice(b"FILE");
        put(&mut rec, 4, 2, 48); // update sequence array
        put(&mut rec, 6, 2, 3); // sequence number + one entry per sector
        put(&mut rec, 20, 2, 56); // first attribute
        put(&mut rec, 22, 2, flags as u64);
        put(&mut rec, 32, 8, base);
        let mut at = 56;
        for attr in attrs {
            rec[at..at + attr.len()].copy_from_slice(attr);
            at += attr.len();
        }
        put(&mut rec, at, 4, 0xFFFF_FFFF);
        rec[48..50].copy_from_slice(&[0xAB, 0xCD]);
        for sector in 1..=2 {
            let tail = sector * 512 - 2;
            rec.copy_within(tail..tail + 2, 48 + sector * 2);
            rec[tail..tail + 2].copy_from_slice(&[0xAB, 0xCD]);
        }
        rec
    }

    /// A resident $FILE_NAME attribute. Namespace 1 is a long name, 2 a DOS-only one.
    fn file_name(parent: u64, name: &str, namespace: u8) -> Vec<u8> {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let content = 66 + wide.len() * 2;
        let mut attr = vec![0u8; (24 + content).next_multiple_of(8)];
        put(&mut attr, 0, 4, 0x30);
        let len = attr.len() as u64;
        put(&mut attr, 4, 4, len);
        put(&mut attr, 16, 4, content as u64);
        put(&mut attr, 20, 2, 24);
        put(&mut attr, 24, 8, parent | 7 << 48); // the top 16 bits are a sequence number
        attr[24 + 64] = wide.len() as u8;
        attr[24 + 65] = namespace;
        for (i, unit) in wide.iter().enumerate() {
            put(&mut attr, 24 + 66 + i * 2, 2, *unit as u64);
        }
        attr
    }

    /// A non-resident attribute of `kind` whose data runs are `runs`.
    fn non_resident(kind: u32, runs: &[u8]) -> Vec<u8> {
        let mut attr = vec![0u8; (64 + runs.len() + 1).next_multiple_of(8)];
        put(&mut attr, 0, 4, kind as u64);
        let len = attr.len() as u64;
        put(&mut attr, 4, 4, len);
        attr[8] = 1;
        put(&mut attr, 32, 2, 64);
        attr[64..64 + runs.len()].copy_from_slice(runs);
        attr
    }

    #[test]
    fn a_record_with_a_long_name_gives_its_name_and_parent() {
        let mut rec = record(IN_USE | FOLDER, 0, &[file_name(42, "Báo cáo", 1)]);

        assert_eq!(
            parse(&mut rec),
            Some(Record {
                base: None,
                is_dir: true,
                names: vec![Name {
                    parent: 42,
                    name: "Báo cáo".into()
                }],
            })
        );
    }

    #[test]
    fn every_long_name_of_a_hard_linked_file_is_reported() {
        let names = [
            file_name(100, "notepad.exe", 1),
            file_name(200, "notepad.exe", 1),
        ];
        let mut rec = record(IN_USE, 0, &names);

        let parents: Vec<u64> = parse(&mut rec)
            .unwrap()
            .names
            .iter()
            .map(|n| n.parent)
            .collect();

        assert_eq!(parents, [100, 200]);
    }

    #[test]
    fn bytes_swapped_out_at_a_sector_end_are_put_back() {
        // 360 bytes of another attribute push the name across byte 510.
        let mut padding = vec![0u8; 360];
        put(&mut padding, 0, 4, 0x10);
        put(&mut padding, 4, 4, 360);
        let mut rec = record(IN_USE, 0, &[padding, file_name(5, "crossing.txt", 1)]);
        assert_eq!(rec[510..512], [0xAB, 0xCD]);

        assert_eq!(parse(&mut rec).unwrap().names[0].name, "crossing.txt");
    }

    #[test]
    fn names_in_every_namespace_but_dos_only_are_kept() {
        let names = [
            file_name(5, "posix", 0),
            file_name(5, "SHORT.TXT", 3), // one name serving as both long and DOS
        ];
        let mut rec = record(IN_USE, 0, &names);

        let got: Vec<String> = parse(&mut rec)
            .unwrap()
            .names
            .into_iter()
            .map(|n| n.name)
            .collect();

        assert_eq!(got, ["posix", "SHORT.TXT"]);
    }

    #[test]
    fn a_record_checking_fewer_sectors_than_it_has_is_unusable() {
        let mut rec = record(IN_USE, 0, &[file_name(5, "a.txt", 1)]);
        put(&mut rec, 6, 2, 2); // claims one sector; the record has two

        assert_eq!(parse(&mut rec), None);
    }

    #[test]
    fn data_runs_that_overflow_are_refused() {
        let far = [0x81, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
        let runs = [far, far].concat();
        let mut rec = record(IN_USE, 0, &[non_resident(0x80, &[runs, vec![0]].concat())]);

        assert!(mft_extents(&mut rec).is_err());
    }

    #[test]
    fn a_short_dos_name_is_passed_over_for_the_long_one() {
        let names = [
            file_name(5, "LONGFI~1.TXT", 2),
            file_name(5, "long file name.txt", 1),
        ];
        let mut rec = record(IN_USE, 0, &names);

        let got = parse(&mut rec).unwrap();

        assert_eq!(got.names.len(), 1);
        assert_eq!(got.names[0].name, "long file name.txt");
        assert!(!got.is_dir);
    }

    #[test]
    fn an_extension_record_reports_its_base_record() {
        let mut rec = record(
            IN_USE,
            77 | 3 << 48,
            &[file_name(5, "many-attributes.bin", 1)],
        );

        let got = parse(&mut rec).unwrap();

        assert_eq!(got.base, Some(77));
        assert_eq!(got.names[0].name, "many-attributes.bin");
    }

    #[test]
    fn a_record_failing_its_fixup_check_is_unusable() {
        let mut rec = record(IN_USE, 0, &[file_name(5, "torn.txt", 1)]);
        assert!(parse(&mut rec.clone()).is_some());
        rec[1022] ^= 0xFF; // the second sector was not written with the first

        assert_eq!(parse(&mut rec), None);
    }

    #[test]
    fn a_free_record_is_skipped() {
        let mut rec = record(0, 0, &[file_name(5, "deleted.txt", 1)]);
        assert!(parse(&mut record(IN_USE, 0, &[file_name(5, "deleted.txt", 1)])).is_some());

        assert_eq!(parse(&mut rec), None);
    }

    #[test]
    fn lengths_pointing_outside_the_record_do_not_panic() {
        let mut long_name = record(IN_USE, 0, &[file_name(5, "a.txt", 1)]);
        long_name[56 + 24 + 64] = 255; // name length, in characters
        let mut long_attr = record(IN_USE, 0, &[file_name(5, "a.txt", 1)]);
        put(&mut long_attr, 56 + 4, 4, 0xFFFF);
        let mut far_start = record(IN_USE, 0, &[file_name(5, "a.txt", 1)]);
        put(&mut far_start, 20, 2, 0xFFF0);

        for rec in [&mut long_name, &mut long_attr, &mut far_start] {
            assert_eq!(
                parse(rec),
                Some(Record {
                    base: None,
                    is_dir: false,
                    names: Vec::new()
                })
            );
        }
    }

    #[test]
    fn data_runs_with_negative_offsets_resolve() {
        // 16 clusters at 0x100, then 8 clusters 0x80 before that.
        let runs = [0x21, 16, 0x00, 0x01, 0x21, 8, 0x80, 0xFF, 0];
        let mut rec = record(IN_USE, 0, &[non_resident(0x80, &runs)]);

        assert_eq!(mft_extents(&mut rec), Ok(vec![(0x100, 16), (0x80, 8)]));
    }

    #[test]
    fn an_mft_with_an_attribute_list_is_unsupported() {
        let attrs = [
            non_resident(0x20, &[0]),
            non_resident(0x80, &[0x21, 16, 0x00, 0x01, 0]),
        ];
        let mut rec = record(IN_USE, 0, &attrs);

        assert!(
            mft_extents(&mut rec)
                .unwrap_err()
                .contains("attribute list")
        );
    }
}
