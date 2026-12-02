//! Every file name on one volume, in memory, searchable by substring.

use crate::record::Record;
use memchr::memmem::Finder;
use serde::Serialize;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// More matched than `limit` allowed.
    pub truncated: bool,
}

/// `query` over every index in turn, sharing one `limit`.
pub fn search_all(indexes: &[Index], query: &str, limit: usize) -> Found {
    let mut all = Found::default();
    for index in indexes {
        let found = index.search(query, limit - all.hits.len());
        all.hits.extend(found.hits);
        all.truncated |= found.truncated;
    }
    all
}

/// Record 5 is always the volume's root folder.
const ROOT: usize = 5;
/// Records below this are NTFS's own files (`$MFT`, `$Extend`, …). They get no
/// name here, which also cuts everything beneath them off from the root.
const FIRST_USER_RECORD: usize = 16;

#[derive(Clone, Default)]
struct Slot {
    parent: u32,
    /// Where the name starts in `names`: as shown, then lowercased.
    at: u32,
    shown_len: u16,
    lower_len: u16,
    named: bool,
    is_dir: bool,
}

// ponytail: each name is stored twice, as shown and lowercased, so matching is
// one byte search per name and still right for non-ASCII letters. That is
// roughly double the name memory; fold case while scanning if it has to shrink.
pub struct Index {
    drive: char,
    names: Vec<u8>,
    /// By record number, so a parent lookup is one array read.
    slots: Vec<Slot>,
    /// The second and later names of hard-linked files. Only files have them,
    /// so nothing here is ever a parent.
    links: Vec<Slot>,
}

impl Index {
    /// An empty index for a volume whose file table holds `records` records.
    pub fn new(drive: char, records: usize) -> Index {
        Index {
            drive,
            names: Vec::new(),
            slots: vec![Slot::default(); records],
            links: Vec::new(),
        }
    }

    /// Takes in record `number`. Numbers past the table are ignored: they come
    /// off the disk and must not be able to grow the index.
    pub fn add(&mut self, number: usize, record: Record) {
        if record.base.is_none() {
            if let Some(slot) = self.slots.get_mut(number) {
                slot.is_dir = record.is_dir;
            }
        }
        // A name found in an extension record belongs to the file's base record.
        let owner = record
            .base
            .map_or(Some(number), |base| usize::try_from(base).ok());
        let Some(owner) = owner.filter(|&owner| owner >= FIRST_USER_RECORD) else {
            return;
        };
        for name in record.names {
            let (Ok(parent), Ok(at)) =
                (u32::try_from(name.parent), u32::try_from(self.names.len()))
            else {
                return;
            };
            let Some(slot) = self.slots.get_mut(owner) else {
                return;
            };
            let lower = name.name.to_lowercase();
            // A name is at most 255 UTF-16 units, so both lengths fit.
            let named = Slot {
                parent,
                at,
                shown_len: name.name.len() as u16,
                lower_len: lower.len() as u16,
                named: true,
                is_dir: slot.is_dir,
            };
            if slot.named {
                self.links.push(named);
            } else {
                *slot = named;
            }
            self.names.extend_from_slice(name.name.as_bytes());
            self.names.extend_from_slice(lower.as_bytes());
        }
    }

    pub fn drive(&self) -> char {
        self.drive
    }

    /// How many files and folders have a name here.
    pub fn entries(&self) -> usize {
        self.slots.iter().filter(|slot| slot.named).count()
    }

    /// How many further names those files have, through hard links.
    pub fn aliases(&self) -> usize {
        self.links.len()
    }

    fn name(&self, slot: &Slot, lower: bool) -> &[u8] {
        let shown = slot.at as usize..slot.at as usize + slot.shown_len as usize;
        if lower {
            &self.names[shown.end..shown.end + slot.lower_len as usize]
        } else {
            &self.names[shown]
        }
    }

    /// Full path of the entry in `slot`, or `None` if its parents do not lead to the root.
    fn path<'a>(&'a self, mut slot: &'a Slot, lower: bool) -> Option<String> {
        let mut parts = Vec::new();
        loop {
            // Always valid: the bytes were copied out of a `String`.
            parts.push(std::str::from_utf8(self.name(slot, lower)).ok()?);
            if slot.parent as usize == ROOT {
                break;
            }
            // Deeper than any real path: the parent links form a loop.
            if parts.len() == 16384 {
                return None;
            }
            slot = self
                .slots
                .get(slot.parent as usize)
                .filter(|slot| slot.named)?;
        }
        let drive = if lower {
            self.drive.to_ascii_lowercase()
        } else {
            self.drive
        };
        let mut path = format!("{drive}:");
        for part in parts.iter().rev() {
            path.push('\\');
            path.push_str(part);
        }
        Some(path)
    }

    /// Entries matching `query`, in record order: case-insensitive, every
    /// space-separated word must appear in the name, and a word containing `\`
    /// is matched against the full path instead. The same rules as the folder
    /// walk in the app's core.
    // ponytail: a path word builds the path of every entry that passed the
    // name words. A query of only rare path words therefore builds every path
    // on the volume; give folders a cached path if that proves slow.
    pub fn search(&self, query: &str, limit: usize) -> Found {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut found = Found::default();
        if words.is_empty() {
            return found;
        }
        let (in_path, in_name): (Vec<&String>, Vec<&String>) =
            words.iter().partition(|word| word.contains('\\'));
        let in_name: Vec<_> = in_name
            .iter()
            .map(|word| Finder::new(word.as_bytes()))
            .collect();
        for slot in self.slots.iter().chain(&self.links) {
            if !slot.named {
                continue;
            }
            let name = self.name(slot, true);
            if !in_name.iter().all(|word| word.find(name).is_some()) {
                continue;
            }
            if !in_path.is_empty() {
                let Some(path) = self.path(slot, true) else {
                    continue;
                };
                if !in_path.iter().all(|word| path.contains(word.as_str())) {
                    continue;
                }
            }
            let Some(path) = self.path(slot, false) else {
                continue;
            };
            if found.hits.len() == limit {
                found.truncated = true;
                return found;
            }
            found.hits.push(Hit {
                path,
                is_dir: slot.is_dir,
            });
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Name;

    const ROOT: u64 = 5;

    fn entry(parent: u64, name: &str, is_dir: bool) -> Record {
        Record {
            base: None,
            is_dir,
            names: vec![Name {
                parent,
                name: name.into(),
            }],
        }
    }

    #[test]
    fn a_hard_linked_file_is_found_under_each_of_its_names() {
        let mut index = index(&[(30, ROOT, "Windows", true), (31, 30, "System32", true)]);
        let mut linked = entry(30, "notepad.exe", false);
        linked.names.extend(entry(31, "notepad.exe", false).names);
        index.add(40, linked);

        assert_eq!(
            paths(&index, "notepad"),
            [
                r"C:\Windows\notepad.exe",
                r"C:\Windows\System32\notepad.exe"
            ]
        );
        assert_eq!(
            paths(&index, r"system32\ notepad"),
            [r"C:\Windows\System32\notepad.exe"]
        );
        assert_eq!((index.entries(), index.aliases()), (3, 1));
    }

    /// An index of drive C: holding (record number, parent, name, is a folder).
    fn index(entries: &[(usize, u64, &str, bool)]) -> Index {
        let mut index = Index::new('C', 100);
        for &(number, parent, name, is_dir) in entries {
            index.add(number, entry(parent, name, is_dir));
        }
        index
    }

    fn paths(index: &Index, query: &str) -> Vec<String> {
        index
            .search(query, 500)
            .hits
            .into_iter()
            .map(|hit| hit.path)
            .collect()
    }

    #[test]
    fn rebuilds_the_full_path_from_parent_links() {
        let index = index(&[
            (32, 31, "c.txt", false),
            (30, ROOT, "a", true),
            (31, 30, "b", true),
        ]);

        assert_eq!(
            index.search("c.txt", 500).hits,
            [Hit {
                path: r"C:\a\b\c.txt".into(),
                is_dir: false
            }]
        );
        assert_eq!(
            index.search("b", 500).hits,
            [Hit {
                path: r"C:\a\b".into(),
                is_dir: true
            }]
        );
    }

    #[test]
    fn a_name_from_an_extension_record_lands_on_its_base() {
        let base = || Record {
            base: None,
            is_dir: true,
            names: Vec::new(),
        };
        let extension = || Record {
            base: Some(40),
            ..entry(ROOT, "big", false)
        };
        let mut base_first = Index::new('C', 100);
        base_first.add(40, base());
        base_first.add(41, extension());
        let mut extension_first = Index::new('C', 100);
        extension_first.add(41, extension());
        extension_first.add(40, base());

        for index in [base_first, extension_first] {
            assert_eq!(
                index.search("big", 500).hits,
                [Hit {
                    path: r"C:\big".into(),
                    is_dir: true
                }]
            );
        }
    }

    #[test]
    fn matches_every_word_regardless_of_case() {
        let index = index(&[
            (30, ROOT, "Báo Cáo ANNUAL.txt", false),
            (31, ROOT, "annual.txt", false),
        ]);

        assert_eq!(paths(&index, "annual  BÁO"), [r"C:\Báo Cáo ANNUAL.txt"]);
        assert_eq!(paths(&index, "annual xyz"), [] as [&str; 0]);
        assert_eq!(paths(&index, "   "), [] as [&str; 0]);
    }

    #[test]
    fn a_word_with_a_backslash_matches_the_path() {
        let index = index(&[
            (30, ROOT, "Papers", true),
            (31, ROOT, "other", true),
            (32, 30, "a.txt", false),
            (33, 31, "a.txt", false),
        ]);

        assert_eq!(paths(&index, r"papers\ A"), [r"C:\Papers\a.txt"]);
        assert_eq!(paths(&index, r"c:\other\a"), [r"C:\other\a.txt"]);
    }

    #[test]
    fn stops_at_the_limit_and_says_so() {
        let names = ["m1", "m2", "m3", "m4", "m5"];
        let entries: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (30 + i, ROOT, *n, false))
            .collect();
        let index = index(&entries);

        let capped = index.search("m", 3);
        let exact = index.search("m", 5);

        assert_eq!((capped.hits.len(), capped.truncated), (3, true));
        assert_eq!((exact.hits.len(), exact.truncated), (5, false));
    }

    #[test]
    fn an_entry_cut_off_from_the_root_is_not_returned() {
        // Record 99 has no name, 60 and 61 point at each other, 500 is past the table.
        let index = index(&[
            (30, 99, "orphan.txt", false),
            (60, 61, "loop-a", true),
            (61, 60, "loop-b", true),
            (62, 500, "orphan-far.txt", false),
            (63, ROOT, "orphan-not.txt", false),
        ]);

        assert_eq!(paths(&index, "orphan"), [r"C:\orphan-not.txt"]);
        assert_eq!(paths(&index, "loop"), [] as [&str; 0]);
    }

    #[test]
    fn ntfs_own_files_are_not_returned() {
        // Records below 16 are the volume's own: $MFT, the root, $Extend and the rest.
        let index = index(&[
            (0, ROOT, "$MFT", false),
            (5, ROOT, ".", true),
            (11, ROOT, "$Extend", true),
            (30, 11, "$UsnJrnl", false),
            (31, ROOT, "$Recycle.Bin", true),
        ]);

        assert_eq!(paths(&index, "$"), [r"C:\$Recycle.Bin"]);
        assert_eq!(paths(&index, "."), [r"C:\$Recycle.Bin"]);
    }

    #[test]
    fn a_record_number_past_the_table_is_ignored() {
        let mut index = Index::new('C', 100);
        index.add(100, entry(ROOT, "past.txt", false));
        index.add(
            50,
            Record {
                base: Some(1 << 40),
                ..entry(ROOT, "past-base.txt", false)
            },
        );

        assert_eq!(paths(&index, "past"), [] as [&str; 0]);
    }
}
