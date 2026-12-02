//! Every file name on one volume, in memory, searchable by substring.

use crate::journal::{CLOSED, CREATED, Change, DELETED, LINK_CHANGED, RENAMED_FROM, RENAMED_TO};
use crate::record::Record;
use memchr::memmem::Finder;
use serde::Serialize;
use std::sync::RwLock;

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

/// `query` over every index in turn, sharing one `limit`. Each index is
/// locked only while it is searched, so a drive taking in changes holds up
/// nothing but its own turn.
pub fn search_all(indexes: &[RwLock<Index>], query: &str, limit: usize) -> Found {
    let mut all = Found::default();
    for index in indexes {
        let index = index
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
/// How far past the table it was loaded with journal changes may grow the
/// index, in all. A number beyond that marks the index `worn`, so the drive
/// is read again and the larger table becomes the new starting size.
const GROWTH: usize = 1 << 20;
/// Name bytes past which the index should be loaded afresh: offsets into
/// `names` are 32 bits, and names the journal removed are never reclaimed.
const WORN: usize = 3 << 30;

#[derive(Clone, Default)]
struct Slot {
    parent: u32,
    /// Where the name starts in `names`: as shown, then lowercased.
    at: u32,
    shown_len: u16,
    lower_len: u16,
    named: bool,
    is_dir: bool,
    /// This record has further names in `links`.
    linked: bool,
}

// ponytail: each name is stored twice, as shown and lowercased, so matching is
// one byte search per name and still right for non-ASCII letters. That is
// roughly double the name memory; fold case while scanning if it has to shrink.
pub struct Index {
    drive: char,
    names: Vec<u8>,
    /// By record number, so a parent lookup is one array read.
    slots: Vec<Slot>,
    /// The second and later names of hard-linked files, each with its record
    /// number. Only files have them, so nothing here is ever a parent.
    links: Vec<(u32, Slot)>,
    /// How many records the file table held when it was read.
    loaded: usize,
    /// A change named a record further past that than the index may grow.
    outgrown: bool,
}

impl Index {
    /// An empty index for a volume whose file table holds `records` records.
    pub fn new(drive: char, records: usize) -> Index {
        Index {
            drive,
            names: Vec::new(),
            slots: vec![Slot::default(); records],
            links: Vec::new(),
            loaded: records,
            outgrown: false,
        }
    }

    /// Whether the drive should be read again: the file table outgrew the
    /// index, or so many names have piled up that only a fresh read, which
    /// keeps the live ones, makes room.
    pub fn worn(&self) -> bool {
        self.outgrown || self.names.len() >= WORN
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
            let (Ok(parent), Some(is_dir)) = (
                u32::try_from(name.parent),
                self.slots.get(owner).map(|slot| slot.is_dir),
            ) else {
                return;
            };
            let Some(named) = self.named(parent, &name.name, is_dir) else {
                return;
            };
            self.attach(owner, named);
        }
    }

    /// Stores `name`, as shown and lowercased, and returns a slot naming it.
    fn named(&mut self, parent: u32, name: &str, is_dir: bool) -> Option<Slot> {
        let lower = name.to_lowercase();
        // A file name is at most 255 UTF-16 units, so real ones always fit.
        let (shown_len, lower_len) = (
            u16::try_from(name.len()).ok()?,
            u16::try_from(lower.len()).ok()?,
        );
        let at = u32::try_from(self.names.len()).ok()?;
        self.names.extend_from_slice(name.as_bytes());
        self.names.extend_from_slice(lower.as_bytes());
        Some(Slot {
            parent,
            at,
            shown_len,
            lower_len,
            named: true,
            is_dir,
            linked: false,
        })
    }

    /// Gives record `owner`, which must be inside the table, the name in `named`.
    fn attach(&mut self, owner: usize, named: Slot) {
        let slot = &mut self.slots[owner];
        if slot.named {
            slot.linked = true;
            self.links.push((owner as u32, named));
        } else {
            *slot = named;
        }
    }

    /// Where record `owner` holds `name` under `parent`, whatever its case:
    /// `Some(None)` for its first name, `Some(Some(i))` for `links[i]`.
    fn find(&self, owner: usize, parent: u32, name: &str) -> Option<Option<usize>> {
        let lower = name.to_lowercase();
        let is = |slot: &Slot| {
            slot.named && slot.parent == parent && self.name(slot, true) == lower.as_bytes()
        };
        let first = self.slots.get(owner)?;
        if is(first) {
            return Some(None);
        }
        // Almost every file has one name; only then is the long list searched.
        if !first.linked {
            return None;
        }
        let link = |(of, slot): &(u32, Slot)| *of as usize == owner && is(slot);
        self.links.iter().position(link).map(Some)
    }

    /// Adds a name the journal reported, unless the record already has it.
    fn insert(&mut self, number: usize, parent: u32, change: &Change) {
        if number >= self.loaded + GROWTH {
            self.outgrown = true;
            return;
        }
        if number >= self.slots.len() {
            self.slots.resize(number + 1, Slot::default());
        }
        if self.find(number, parent, &change.name).is_some() {
            return;
        }
        if let Some(named) = self.named(parent, &change.name, change.is_dir) {
            self.attach(number, named);
        }
    }

    /// Removes one name of a record; its other names stay.
    fn remove(&mut self, number: usize, parent: u32, name: &str) {
        match self.find(number, parent, name) {
            None => {}
            Some(Some(link)) => {
                self.links.swap_remove(link);
            }
            Some(None) => {
                // A further name, if there is one, becomes the first.
                let next = self.slots[number]
                    .linked
                    .then(|| self.links.iter().position(|(of, _)| *of as usize == number))
                    .flatten();
                self.slots[number] = match next {
                    Some(link) => Slot {
                        linked: true,
                        ..self.links.swap_remove(link).1
                    },
                    None => Slot::default(),
                };
            }
        }
    }

    /// Removes every name of a record.
    fn forget(&mut self, number: usize) {
        let Some(slot) = self.slots.get_mut(number) else {
            return;
        };
        if std::mem::take(slot).linked {
            self.links.retain(|(of, _)| *of as usize != number);
        }
    }

    /// Brings the index up to date with one change from the volume's journal.
    /// Applying a change the index already reflects does nothing, so the
    /// journal can be replayed from a position taken before the file table
    /// was read.
    // ponytail: names removed here stay in `names` until the drive is loaded
    // again. A machine that renames millions of files between restarts would
    // grow; compact when the dead share is large, if it ever shows.
    // ponytail: a file renamed twice through one open handle keeps its middle
    // name, because the second "renamed from" record already carries "renamed
    // to". Restarting clears it.
    pub fn apply(&mut self, change: &Change) {
        let (Ok(number), Ok(parent)) = (
            u32::try_from(change.number).map(|number| number as usize),
            u32::try_from(change.parent),
        ) else {
            return;
        };
        if number < FIRST_USER_RECORD {
            return;
        }
        let has = |reason: u32| change.reason & reason != 0;
        if has(RENAMED_FROM) && !has(RENAMED_TO) {
            // The record written at the moment of a rename: it carries the old name.
            self.remove(number, parent, &change.name);
        } else if has(DELETED) {
            self.forget(number);
        } else if has(LINK_CHANGED) {
            // Making a hard link and removing one write the same record: the
            // link's name, "hard link change | close" (seen in a real journal
            // on 2026-12-02). So a name the record has is taken to be removed
            // and one it lacks to be made, counted once, at the close.
            // ponytail: unlike everything else here this is not safe to
            // replay. A link made or removed in the seconds the file table
            // is being read can come out the wrong way round until the next
            // start; re-reading that file's record from the table would
            // settle it.
            if has(CLOSED) {
                if self.find(number, parent, &change.name).is_some() {
                    self.remove(number, parent, &change.name);
                } else {
                    self.insert(number, parent, change);
                }
            }
        } else if has(CREATED) || has(RENAMED_TO) {
            self.insert(number, parent, change);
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
        for slot in self
            .slots
            .iter()
            .chain(self.links.iter().map(|(_, slot)| slot))
        {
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
    use crate::journal::{
        CLOSED, CREATED, Change, DELETED, LINK_CHANGED, RENAMED_FROM, RENAMED_TO,
    };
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

    fn change(number: u64, parent: u64, name: &str, reason: u32) -> Change {
        Change {
            number,
            parent,
            name: name.into(),
            is_dir: false,
            reason,
        }
    }

    /// `index` after `changes`, in order.
    fn after(mut index: Index, changes: &[Change]) -> Index {
        for change in changes {
            index.apply(change);
        }
        index
    }

    #[test]
    fn a_created_file_is_found() {
        let index = after(
            index(&[(30, ROOT, "docs", true)]),
            &[change(40, 30, "New.txt", CREATED)],
        );

        assert_eq!(paths(&index, "new"), [r"C:\docs\New.txt"]);
        assert!(!index.search("new", 500).hits[0].is_dir);
    }

    #[test]
    fn a_created_folder_is_a_folder_and_a_parent() {
        let folder = Change {
            is_dir: true,
            ..change(40, ROOT, "made", CREATED)
        };
        let index = after(
            index(&[]),
            &[folder, change(41, 40, "in.txt", CREATED | CLOSED)],
        );

        assert!(index.search("made", 500).hits[0].is_dir);
        assert_eq!(paths(&index, "in.txt"), [r"C:\made\in.txt"]);
    }

    #[test]
    fn a_deleted_file_is_gone() {
        let index = after(
            index(&[(30, ROOT, "a.txt", false), (31, ROOT, "b.txt", false)]),
            &[
                change(30, ROOT, "a.txt", DELETED | CLOSED),
                change(77, ROOT, "never-seen.txt", DELETED | CLOSED),
            ],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\b.txt"]);
        assert_eq!(index.entries(), 1);
    }

    #[test]
    fn a_renamed_file_is_found_under_its_new_name_only() {
        let index = after(
            index(&[(30, ROOT, "a.txt", false)]),
            &[
                change(30, ROOT, "a.txt", RENAMED_FROM),
                change(30, ROOT, "b.txt", RENAMED_FROM | RENAMED_TO),
                change(30, ROOT, "b.txt", RENAMED_FROM | RENAMED_TO | CLOSED),
            ],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\b.txt"]);
        assert_eq!((index.entries(), index.aliases()), (1, 0));
    }

    #[test]
    fn a_rename_that_only_changes_case_is_shown_as_typed() {
        let index = after(
            index(&[(30, ROOT, "readme.txt", false)]),
            &[
                change(30, ROOT, "readme.txt", RENAMED_FROM),
                change(30, ROOT, "README.txt", RENAMED_FROM | RENAMED_TO),
            ],
        );

        assert_eq!(paths(&index, "readme"), [r"C:\README.txt"]);
    }

    #[test]
    fn a_moved_file_is_found_in_its_new_folder() {
        let index = after(
            index(&[
                (30, ROOT, "from", true),
                (31, ROOT, "to", true),
                (32, 30, "f.txt", false),
            ]),
            &[
                change(32, 30, "f.txt", RENAMED_FROM),
                change(32, 31, "f.txt", RENAMED_FROM | RENAMED_TO),
            ],
        );

        assert_eq!(paths(&index, "f.txt"), [r"C:\to\f.txt"]);
    }

    #[test]
    fn renaming_a_folder_moves_everything_under_it() {
        let folder = |name, reason| Change {
            is_dir: true,
            ..change(30, ROOT, name, reason)
        };
        let index = after(
            index(&[
                (30, ROOT, "old", true),
                (31, 30, "x", true),
                (32, 31, "f.txt", false),
            ]),
            &[
                folder("old", RENAMED_FROM),
                folder("new", RENAMED_FROM | RENAMED_TO),
            ],
        );

        assert_eq!(paths(&index, "f.txt"), [r"C:\new\x\f.txt"]);
        assert_eq!(paths(&index, r"old\ f.txt"), [] as [&str; 0]);
        assert!(index.search("new", 500).hits[0].is_dir);
    }

    #[test]
    fn replaying_a_change_already_in_the_index_changes_nothing() {
        // The journal is read from a position taken before the file table, so
        // the first changes applied are often ones the table already showed.
        let start = || index(&[(30, ROOT, "made.txt", false), (31, ROOT, "b.txt", false)]);
        let replayed = after(
            start(),
            &[
                change(30, ROOT, "made.txt", CREATED),
                change(30, ROOT, "made.txt", CREATED | CLOSED),
                change(31, ROOT, "a.txt", RENAMED_FROM),
                change(31, ROOT, "b.txt", RENAMED_FROM | RENAMED_TO),
                change(31, ROOT, "b.txt", RENAMED_FROM | RENAMED_TO | CLOSED),
                change(32, ROOT, "gone.txt", CREATED),
                change(32, ROOT, "gone.txt", DELETED | CLOSED),
            ],
        );

        assert_eq!(paths(&replayed, ".txt"), paths(&start(), ".txt"));
        assert_eq!(
            (replayed.entries(), replayed.aliases()),
            (start().entries(), start().aliases())
        );
    }

    #[test]
    fn a_reused_record_number_shows_the_new_file() {
        let index = after(
            index(&[(30, ROOT, "first.txt", false)]),
            &[
                change(30, ROOT, "first.txt", DELETED | CLOSED),
                change(30, ROOT, "second.txt", CREATED),
            ],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\second.txt"]);
    }

    #[test]
    fn a_record_past_the_table_grows_the_index() {
        // `index` makes a table of 100 records.
        let index = after(
            index(&[]),
            &[
                change(100, ROOT, "just-past.txt", CREATED),
                change(5000, ROOT, "further-past.txt", CREATED),
                change(1 << 40, ROOT, "absurdly-past.txt", CREATED),
                change(30, 1 << 40, "absurd-parent-past.txt", CREATED),
            ],
        );

        assert_eq!(
            paths(&index, "past"),
            [r"C:\just-past.txt", r"C:\further-past.txt"]
        );
        assert_eq!(index.slots.len(), 5001);
    }

    #[test]
    fn the_index_grows_only_so_far_past_the_table_it_was_loaded_with() {
        // `index` makes a table of 100 records. Each change is within reach
        // of the one before it; only the first is within reach of the load.
        let index = after(
            index(&[]),
            &[
                change((100 + GROWTH - 1) as u64, ROOT, "edge-past.txt", CREATED),
                change((100 + GROWTH) as u64, ROOT, "beyond-past.txt", CREATED),
                change(u32::MAX as u64, ROOT, "far-past.txt", CREATED),
            ],
        );

        assert_eq!(paths(&index, "past"), [r"C:\edge-past.txt"]);
        assert_eq!(index.slots.len(), 100 + GROWTH);
    }

    #[test]
    fn a_file_past_the_growth_limit_asks_for_the_drive_to_be_read_again() {
        let within = after(
            index(&[]),
            &[change((100 + GROWTH - 1) as u64, ROOT, "a.txt", CREATED)],
        );
        let beyond = after(
            index(&[]),
            &[change((100 + GROWTH) as u64, ROOT, "a.txt", CREATED)],
        );
        // Not a file record number at all: nothing a fresh read would find.
        let absurd = after(index(&[]), &[change(1 << 40, ROOT, "a.txt", CREATED)]);

        assert!(!within.worn());
        assert!(beyond.worn());
        assert!(!absurd.worn());
    }

    #[test]
    fn a_new_hard_link_is_a_second_name() {
        let index = after(
            index(&[(30, ROOT, "a", true), (40, ROOT, "one.txt", false)]),
            &[change(40, 30, "two.txt", LINK_CHANGED | CLOSED)],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\one.txt", r"C:\a\two.txt"]);
    }

    #[test]
    fn a_hard_link_change_counts_once_however_often_it_is_reported() {
        // Should a change ever be reported before its close as well, only
        // the close may count: two reports would add the name and remove it.
        let index = after(
            index(&[(40, ROOT, "one.txt", false)]),
            &[
                change(40, ROOT, "two.txt", LINK_CHANGED),
                change(40, ROOT, "two.txt", LINK_CHANGED | CLOSED),
            ],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\one.txt", r"C:\two.txt"]);
    }

    #[test]
    fn a_removed_hard_link_leaves_the_other_names() {
        // As seen in a real journal: making a link and removing one write the
        // same record, the link's name with "hard link change | close".
        let linked = || {
            after(
                index(&[(40, ROOT, "one.txt", false)]),
                &[change(40, ROOT, "two.txt", LINK_CHANGED | CLOSED)],
            )
        };

        let second_removed = after(
            linked(),
            &[change(40, ROOT, "two.txt", LINK_CHANGED | CLOSED)],
        );
        let first_removed = after(
            linked(),
            &[change(40, ROOT, "one.txt", LINK_CHANGED | CLOSED)],
        );

        assert_eq!(paths(&second_removed, ".txt"), [r"C:\one.txt"]);
        assert_eq!(paths(&first_removed, ".txt"), [r"C:\two.txt"]);
        assert_eq!((first_removed.entries(), first_removed.aliases()), (1, 0));
    }

    #[test]
    fn deleting_a_file_removes_all_its_names() {
        let index = after(
            index(&[(40, ROOT, "one.txt", false), (41, ROOT, "keep.txt", false)]),
            &[
                change(40, ROOT, "two.txt", LINK_CHANGED | CLOSED),
                change(41, ROOT, "kept-too.txt", LINK_CHANGED | CLOSED),
                change(40, ROOT, "two.txt", DELETED | CLOSED),
            ],
        );

        assert_eq!(paths(&index, ".txt"), [r"C:\keep.txt", r"C:\kept-too.txt"]);
    }

    #[test]
    fn the_volumes_own_files_stay_out() {
        let index = after(
            index(&[]),
            &[
                change(8, ROOT, "$BadClus", CREATED),
                change(30, 11, "$UsnJrnl", CREATED),
            ],
        );

        assert_eq!(paths(&index, "$"), [] as [&str; 0]);
    }
}
